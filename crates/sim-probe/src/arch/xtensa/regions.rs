//! ESP32-S3 MIMIC_CACHEATTR: eight identity-mapped 512 MiB regions, with
//! independent I/D attributes per CPU (IDF v5.5 S3 core-matmap.h). This is not
//! the SoC flash page table. Guards run at execution, including on cached blocks.
use super::*;
use icicle_vm::{cpu::BlockGroup, BlockTable, CodeInjector};
const I: &str = "s3IAttr";
const D: &str = "s3DAttr";
fn shift(address: u32) -> u32 {
    (address >> 29) * 4
}
fn attr(cpu: &Cpu, bank: &str, address: u32) -> u32 {
    (get(cpu, bank) >> shift(address)) & 15
}
fn set(cpu: &mut Cpu, bank: &str, args: [Value; 2]) {
    let address = arg(cpu, args[0]);
    let value = arg(cpu, args[1]);
    let n = shift(address);
    put(
        cpu,
        bank,
        (get(cpu, bank) & !(15 << n)) | ((value & 15) << n),
    );
}
fn wi(c: &mut Cpu, _: VarNode, a: [Value; 2]) {
    set(c, I, a)
}
fn wd(c: &mut Cpu, _: VarNode, a: [Value; 2]) {
    set(c, D, a)
}
fn r0(c: &mut Cpu, d: VarNode, a: [Value; 2]) {
    c.write_var(d, arg(c, a[0]) & 0xe0000000)
}
fn r1(c: &mut Cpu, d: VarNode, a: [Value; 2], bank: &str) {
    let v = arg(c, a[0]);
    c.write_var(d, (v & 0xe0000000) | attr(c, bank, v))
}
fn ri(c: &mut Cpu, d: VarNode, a: [Value; 2]) {
    r1(c, d, a, I)
}
fn rd(c: &mut Cpu, d: VarNode, a: [Value; 2]) {
    r1(c, d, a, D)
}
pub(super) fn data_permitted(c: &Cpu, v: u32) -> bool {
    matches!(attr(c,D,v),0..=2|4..=6)
}
/// A whole-word proof also covers unaligned accesses crossing a region edge.
pub(super) fn unrestricted_data(cpu: &Cpu) -> bool {
    let attrs = get(cpu, D);
    (0..8).all(|n| matches!((attrs >> (4*n)) & 15, 0..=2 | 4..=6))
}
pub(super) fn executable_span(cpu: &Cpu, pc: u32, len: u32) -> bool {
    pc.checked_add(len - 1)
        .is_some_and(|end| shift(pc) == shift(end) && (1..=6).contains(&attr(cpu, I, pc)))
}
fn check(c: &mut Cpu, _: VarNode, args: [Value; 2]) {
    let address = arg(c, args[0]);
    let info = args[1].as_u64();
    check_span(c, address, info);
}
#[inline]
fn check_span(c: &mut Cpu, address: u32, info: u64) {
    let pc = (info >> 32) as u32;
    let cause = (info & 255) as u32;
    let len = ((info >> 8) & 255) as u32;
    // Both endpoints use the same live attribute word. Most accesses stay
    // inside one 512 MiB region; only a crossing needs the second nibble.
    // Bits 16..31 identify the installed attribute register, not its value.
    // MMIO still sees the live register even when a compiled block is reused.
    let attrs: u32 = c.read_var(VarNode::new((info >> 16) as i16, 4));
    let allowed = |addr| {
        let attr = (attrs >> shift(addr)) & 15;
        if cause == 20 {
            (1..=6).contains(&attr)
        } else {
            matches!(attr,0..=2|4..=6)
        }
    };
    let end = address.wrapping_add(len - 1);
    let denied = if !allowed(address) {
        Some(address)
    } else if shift(end) != shift(address) && !allowed(end) {
        Some(end)
    } else {
        None
    };
    if let Some(addr) = denied {
        put(c, "s3BusWidth", len);
        fault(c, pc, addr, cause);
    }
}
// Icicle normally lowers a 16-byte p-code transfer into two host accesses.
fn transfer128(c: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    use icicle_vm::cpu::mem::perm;
    let addr = u64::from(arg(c, args[0]));
    c.mem.now = c.icount().saturating_sub(1);
    c.mem.pc = c.read_pc();
    let result = if dst == VarNode::NONE {
        let v: u128 = c.read_dynamic(args[1]).zxt();
        c.mem
            .write(addr, v.to_le_bytes(), perm::WRITE)
            .map_err(ExceptionCode::from_store_error)
    } else {
        c.mem
            .read::<16>(addr, perm::READ)
            .map(|v| c.write_var(dst, u128::from_le_bytes(v)))
            .map_err(ExceptionCode::from_load_error)
    };
    if std::mem::take(&mut c.mem.exit_request) {
        c.request_exit();
    }
    if let Err(code) = result {
        c.exception.code = code as u32;
        c.exception.value = addr;
    }
}
struct MemoryGuard {
    check: pcode::PcodeOpId,
    load: pcode::PcodeOpId,
    store: pcode::PcodeOpId,
}
impl CodeInjector for MemoryGuard {
    fn inject(&mut self, cpu: &mut Cpu, group: &BlockGroup, table: &mut BlockTable) {
        let iattr = reg(cpu, I);
        let dattr = reg(cpu, D);
        let mut pc = group.start;
        for id in group.range() {
            let block = &mut table.blocks[id];
            let old = std::mem::take(&mut block.pcode.instructions);
            for mut s in old {
                let (addr, size, cause) = match s.op {
                    pcode::Op::InstructionMarker => {
                        pc = s.inputs.first().as_u64();
                        block.pcode.push(s);
                        (Value::Const(pc, 4), s.inputs.second().as_u64() as u8, 20u8)
                    }
                    pcode::Op::Load(pcode::RAM_SPACE) => (s.inputs.first(), s.output.size, 28),
                    pcode::Op::Store(pcode::RAM_SPACE) => {
                        (s.inputs.first(), s.inputs.second().size(), 29)
                    }
                    _ => {
                        block.pcode.push(s);
                        continue;
                    }
                };
                let bank = if cause == 20 { iattr } else { dattr };
                let info = (pc << 32)
                    | (u64::from(bank.id as u16) << 16)
                    | (u64::from(size) << 8)
                    | u64::from(cause);
                block
                    .pcode
                    .push((VarNode::NONE, pcode::Op::PcodeOp(self.check), addr, info));
                if cause != 20 {
                    if size == 16 {
                        s.op = pcode::Op::PcodeOp(if cause == 28 { self.load } else { self.store });
                    }
                    block.pcode.push(s)
                }
            }
            table.modified.insert(id);
        }
    }
}
pub(super) fn install(vm: &mut Vm) -> Result<(), BuildError> {
    vm.cpu
        .arch
        .sleigh
        .add_custom_reg("s3BusWidth", 4)
        .ok_or(BuildError::InvalidConfig)?;
    for bank in [I, D] {
        let r = vm
            .cpu
            .arch
            .sleigh
            .add_custom_reg(bank, 4)
            .ok_or(BuildError::InvalidConfig)?;
        vm.cpu.write_var(r, 0x22222222u32)
    }
    icicle_vm::builder_register_helpers(
        vm,
        &[
            ("witlb", wi),
            ("wdtlb", wd),
            ("ritlb0", r0),
            ("rdtlb0", r0),
            ("ritlb1", ri),
            ("rdtlb1", rd),
            ("s3RegionCheck", check),
            ("s3Load128", transfer128),
            ("s3Store128", transfer128),
            ("dsync", ordered_barrier),
        ],
    );
    let op = |n| {
        vm.cpu
            .arch
            .sleigh
            .get_userop(n)
            .ok_or(BuildError::InvalidConfig)
    };
    vm.add_injector(MemoryGuard {
        check: op("s3RegionCheck")?,
        load: op("s3Load128")?,
        store: op("s3Store128")?,
    });
    Ok(())
}

// The virtual bus can add permissions independently of the LX7 region attributes.
pub(crate) fn attach_bus(
    vm: &mut Vm,
    mut permit: impl FnMut(&mut Cpu, u32, u32, u32) -> bool + 'static,
) -> Result<(), String> {
    let reg = vm
        .cpu
        .arch
        .sleigh
        .add_custom_reg("s3BusHook", 4)
        .ok_or("bus guard register")?;
    let denied = vm
        .cpu
        .arch
        .sleigh
        .add_custom_reg("s3BusDenied", 4)
        .ok_or("bus guard result")?;
    let id = vm.cpu.add_hook(move |cpu: &mut Cpu, info: u64| {
        let addr = (info >> 32) as u32;
        let n = (info >> 8) & 255;
        let rejected = !permit(cpu, addr, n as u32, info as u32 & 255);
        cpu.write_var(denied, u32::from(rejected));
    });
    vm.cpu.write_var(reg, u32::from(id));
    Ok(())
}
pub(crate) fn set_bus_guard(vm: &mut Vm, enabled: bool) {
    vm.env_ref::<windows::VectorEnv>()
        .unwrap()
        .bus_guard
        .set(enabled);
    // MemoryGuard already records the live attribute register in every access.
    // On the standard S3 layout the two board guard registers immediately follow
    // IAttr/DAttr. Verify that layout per interpreter, including after restore:
    // this avoids two register-name lookups per access without caching a PMS
    // decision or a hook from a different machine.
    let helper = if !enabled {
        check
    } else {
        let i = reg(&vm.cpu, I).id;
        let contiguous = reg(&vm.cpu, D).id == i + 1
            && reg(&vm.cpu, "s3BusHook").id == i + 2
            && reg(&vm.cpu, "s3BusDenied").id == i + 3;
        if contiguous {
            check_bus::<true>
        } else {
            check_bus::<false>
        }
    };
    icicle_vm::builder_register_helpers(vm, &[("s3RegionCheck", helper)]);
}
fn check_bus<const CONTIGUOUS: bool>(c: &mut Cpu, _: VarNode, args: [Value; 2]) {
    // The LX7 region and SoC PMS guards examine the very same access.
    let addr = arg(c, args[0]);
    let info = args[1].as_u64(); // emitted as a literal by MemoryGuard
    check_span(c, addr, info);
    if c.exception.code != 0 {
        return;
    }
    let (hook, denied) = if CONTIGUOUS {
        let attrs = (info >> 16) as i16;
        let id = attrs + if info & 255 == 20 { 2 } else { 1 };
        (VarNode::new(id, 4), VarNode::new(id + 1, 4))
    } else {
        (reg(c, "s3BusHook"), reg(c, "s3BusDenied"))
    };
    c.call_hook(
        c.read_var::<u32>(hook) as _,
        (u64::from(addr) << 32) | (info & 65535),
    );
    if c.read_var::<u32>(denied) != 0 {
        put(c, "s3BusWidth", ((info >> 8) & 255) as u32);
        fault(c, (info >> 32) as u32, addr, info as u32 & 255)
    }
}

// The post-injector verifies marker PC, length and access kind before using
// these hooks. Permissions and the board callback remain live at execution.
pub(super) fn fetch_hooks(
    vm: &mut Vm,
    mark: impl Fn(&mut Cpu, u64) + Clone + 'static,
) -> [[pcode::HookId; 2]; 2] {
    let attrs = reg(&vm.cpu, I);
    let width = reg(&vm.cpu, "s3BusWidth");
    let bus = vm.cpu.arch.sleigh.get_varnode("s3BusHook").map(|v| {
        (
            vm.cpu.read_var::<u32>(v) as pcode::HookId,
            reg(&vm.cpu, "s3BusDenied"),
            vm.env_ref::<windows::VectorEnv>()
                .unwrap()
                .bus_guard
                .clone(),
        )
    });
    [false, true].map(|outside_bus| {
        [2u32, 3].map(|len| {
            let core_check = move |c: &mut Cpu, pc: u32| {
                let attrs = c.read_var::<u32>(attrs);
                for end in [pc, pc.wrapping_add(len - 1)] {
                    if !(1..=6).contains(&((attrs >> shift(end)) & 15)) {
                        c.write_var(width, len);
                        fault(c, pc, end, 20);
                        return false;
                    }
                }
                true
            };
            let mark = mark.clone();
            match bus.clone() {
                None => vm.cpu.add_hook(move |c: &mut Cpu, pc: u64| {
                    mark(c, pc);
                    core_check(c, pc as u32);
                }),
                Some((hook, denied, enabled)) => vm.cpu.add_hook(move |c: &mut Cpu, pc: u64| {
                    mark(c, pc);
                    if core_check(c, pc as u32) && enabled.get() {
                        if outside_bus {
                            // Same architectural result as the board returning permit.
                            c.write_var(denied, 0u32);
                            return;
                        }
                        c.call_hook(hook, (pc << 32) | u64::from(len << 8 | 20));
                        if c.read_var::<u32>(denied) != 0 {
                            c.write_var(width, len);
                            fault(c, pc as u32, pc as u32, 20);
                        }
                    }
                }),
            }
        })
    })
}

/// Fused 3-byte instruction fetch + CP3 enable check + direct PIE fast-dispatch
/// hooks (`[outside_bus = false, outside_bus = true]`), preserving exact fetch
/// and CPENABLE exception ordering with a single JIT hook transition.
pub(super) fn fetch_and_pie_hooks(
    vm: &mut Vm,
    mark: impl Fn(&mut Cpu, u64) + Clone + 'static,
    after_fetch: impl Fn(&mut Cpu, u64) + Clone + 'static,
) -> [pcode::HookId; 2] {
    let attrs = reg(&vm.cpu, I);
    let width = reg(&vm.cpu, "s3BusWidth");
    let bus = vm.cpu.arch.sleigh.get_varnode("s3BusHook").map(|v| {
        (
            vm.cpu.read_var::<u32>(v) as pcode::HookId,
            reg(&vm.cpu, "s3BusDenied"),
            vm.env_ref::<windows::VectorEnv>()
                .unwrap()
                .bus_guard
                .clone(),
        )
    });
    const LEN: u32 = 3;
    [false, true].map(|outside_bus| {
        let core_check = move |c: &mut Cpu, pc: u32| {
            let attrs = c.read_var::<u32>(attrs);
            for end in [pc, pc.wrapping_add(LEN - 1)] {
                if !(1..=6).contains(&((attrs >> shift(end)) & 15)) {
                    c.write_var(width, LEN);
                    fault(c, pc, end, 20);
                    return false;
                }
            }
            true
        };
        let mark = mark.clone();
        let after_fetch = after_fetch.clone();
        match bus.clone() {
            None => vm.cpu.add_hook(move |c: &mut Cpu, pc: u64| {
                mark(c, pc);
                if core_check(c, pc as u32) && c.exception.code == 0 {
                    after_fetch(c, pc);
                }
            }),
            Some((hook, denied, enabled)) => vm.cpu.add_hook(move |c: &mut Cpu, pc: u64| {
                mark(c, pc);
                if !core_check(c, pc as u32) {
                    return;
                }
                if enabled.get() {
                    if outside_bus {
                        c.write_var(denied, 0u32);
                    } else {
                        c.call_hook(hook, (pc << 32) | u64::from(LEN << 8 | 20));
                        if c.read_var::<u32>(denied) != 0 {
                            c.write_var(width, LEN);
                            fault(c, pc as u32, pc as u32, 20);
                            return;
                        }
                    }
                }
                if c.exception.code == 0 {
                    after_fetch(c, pc);
                }
            }),
        }
    })
}
