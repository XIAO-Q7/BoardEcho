//! S3 LX7 interpreter adapter. Window state is entirely in the Icicle register
//! file (and therefore its snapshots), not a process-global helper or host stack.
use icicle_vm::{
    cpu::{Config, Cpu, ExceptionCode, ValueSource},
    BuildError, Vm,
};
use pcode::{Value, VarNode};
use std::path::Path;
pub(crate) mod clock;
pub(crate) mod debug;
mod fpu;
pub(crate) mod jit;
mod pie;
mod pie_jit;
pub(crate) mod regions;
mod windows;

const WOE: u32 = 1 << 18;
const EXCM: u32 = 1 << 4;
// Immutable register layout only. Guest values live in each VM and snapshot.
// Verify each compiled language before sharing its resolved descriptors.
static WINDOW_REGS: std::sync::OnceLock<[VarNode; 64]> = std::sync::OnceLock::new();
const PS_MASK: u32 = 0x70f3f;

pub fn build(processors: &Path) -> Result<Vm, BuildError> {
    let cfg = Config {
        enable_jit: false,
        enable_shadow_stack: false,
        optimize_instructions: false,
        optimize_block: false,
        ..Config::from_target_triple("xtensa-none-elf")
    };
    let mut vm = icicle_vm::build_with_path(&cfg, processors)?;
    vm.enable_recompilation = false;
    vm.cpu
        .arch
        .sleigh
        .add_custom_reg("s3sleep", 4)
        .ok_or(BuildError::InvalidConfig)?;
    // Reject the unpatched decompiler model even for a fixture with no CALLs.
    if vm.cpu.arch.sleigh.get_varnode("s3w63").is_none()
        || vm.cpu.arch.sleigh.get_userop("s3FPAssist").is_none()
    {
        return Err(BuildError::InvalidConfig);
    }
    let layout = std::array::from_fn(|i| {
        reg(
            &vm.cpu,
            &if i < 16 {
                format!("a{i}")
            } else {
                format!("s3w{i}")
            },
        )
    });
    if WINDOW_REGS.get_or_init(|| layout) != &layout {
        return Err(BuildError::InvalidConfig);
    }
    icicle_vm::builder_register_helpers(
        &mut vm,
        &[
            ("s3CP0", fpu::guard),
            ("s3FPArith", fpu::arith),
            ("s3FPAssist", fpu::assist),
            ("s3FPCompare", fpu::compare),
            ("s3FPConvert", fpu::convert),
            ("rsr", rsr),
            ("rur", rur),
            ("wur", wur),
            ("rer", rer),
            ("wsr", wsr),
            ("xsr", xsr),
            ("s3SetBase", set_base),
            ("rotateRegWindow", entry),
            ("restoreRegWindow", retw),
            ("s3Guard", windows::check),
            ("s3AtomicGuard", atomic_guard),
            ("rfwo", windows::rfwo),
            ("rfwu", windows::rfwu),
            ("memw", ordered_barrier),
            ("isync", ordered_barrier),
            ("rsil", clock::rsil),
            ("waiti", clock::wait),
            ("rfe", clock::rfe),
        ],
    );
    pie::install(&mut vm)?;
    // Deterministic model POR values, captured separately in each CPU template.
    for n in 0..16 {
        put(&mut vm.cpu, &format!("f{n}"), 0);
    }
    for name in ["CPENABLE", "FCR", "FSR"] {
        put(&mut vm.cpu, name, 0);
    }
    access(&mut vm.cpu, 4, Some(0));
    put(&mut vm.cpu, "PS", 0x1f);
    put(&mut vm.cpu, "ATOMCTL", 0x28);
    // The S3 core has a loop instruction buffer, not a core-local L1 cache.
    // Its enable bit is visible to firmware; instruction-buffer latency isn't modelled.
    put(&mut vm.cpu, "MEMCTL", 1);
    put(&mut vm.cpu, "VECBASE", 0x40000000);
    vm.env = Box::<windows::VectorEnv>::default();
    // The pinned SLEIGH spec writes PS.CALLINC on all calls. In the
    // Xtensa ISA only windowed calls set it. A CALL0 in a vector must
    // preserve a pending CALL8 across an interrupt before ENTRY.
    let a0 = reg(&vm.cpu, "a0");
    let ps = reg(&vm.cpu, "PS");
    vm.lifter.patchers.push(Box::new(move |block| {
        // A direct call to the following instruction may already have been
        // lowered to a local jump. Match the link write and CALLINC clear.
        if block.instructions.iter().any(|s| s.output == a0 && s.op == pcode::Op::Copy)
            && block.instructions.iter().any(|s| s.op == pcode::Op::IntAnd && s.inputs.first() == ps.into()
                && matches!(s.inputs.second(), pcode::Value::Const(n,4) if n as u32 == 0xfffcffff)) {
            block.instructions.retain(|s| s.output.id != ps.id);
        }
    }));
    // NSA counts redundant sign bits. The decoder lowers it as CLZ(~x),
    // whereas CLZ(x ^ (x >>s 31)) - 1 works for both signs, including 0/-1.
    vm.lifter.patchers.push(Box::new(|block| {
        let ops = &mut block.instructions;
        if ops.len() >= 3
            && ops[1].op == pcode::Op::IntNot
            && ops[2].op == pcode::Op::IntCountLeadingZeroes
            && ops[2].inputs.first() == ops[1].output.into()
        {
            let tmp = ops[1].output;
            let src = ops[1].inputs.first();
            let dst = ops[2].output;
            ops.splice(
                1..3,
                [
                    (tmp, pcode::Op::IntSignedRight, (src, 31_u32)).into(),
                    (tmp, pcode::Op::IntXor, (src, tmp)).into(),
                    (dst, pcode::Op::IntCountLeadingZeroes, tmp).into(),
                    (dst, pcode::Op::IntSub, (dst, 1_u32)).into(),
                ],
            );
        }
    }));
    vm.add_injector(windows::Guard {
        cp3: vm
            .cpu
            .arch
            .sleigh
            .get_userop("s3CP3")
            .ok_or(BuildError::InvalidConfig)?,
        regs: std::array::from_fn(|n| reg(&vm.cpu, &format!("a{n}"))),
        op: vm
            .cpu
            .arch
            .sleigh
            .get_userop("s3Guard")
            .ok_or(BuildError::InvalidConfig)?,
    });
    regions::install(&mut vm)?;
    Ok(vm)
}
// Icicle fuel counts the instruction marker even when a synchronous exception
// prevents that instruction from committing. Do not charge a retirement for it.
pub(crate) fn took_precise_trap(vm: &mut Vm) -> bool {
    take_trap_pc(vm).is_some()
}
pub(crate) fn take_trap_pc(vm: &mut Vm) -> Option<u64> {
    let env = vm
        .env_mut::<windows::VectorEnv>()
        .expect("Xtensa vector environment");
    std::mem::take(&mut env.synchronous_trap).then_some(env.fault_pc)
}
// This interpreter retires one instruction after its bus effects are visible;
// executable alias stores flush both block caches before another fetch.
fn ordered_barrier(_: &mut Cpu, _: VarNode, _: [Value; 2]) {}

fn reg(cpu: &Cpu, name: &str) -> VarNode {
    cpu.arch
        .sleigh
        .get_varnode(name)
        .expect("locked LX7 language register")
}
fn get(cpu: &Cpu, name: &str) -> u32 {
    cpu.read_var(reg(cpu, name))
}
fn put(cpu: &mut Cpu, name: &str, v: u32) {
    let r = reg(cpu, name);
    cpu.write_var(r, v)
}
fn arg(cpu: &Cpu, v: Value) -> u32 {
    cpu.read_dynamic(v).zxt()
}
fn stop(cpu: &mut Cpu, v: u32) {
    cpu.exception.code = ExceptionCode::UnimplementedOp as u32;
    cpu.exception.value = u64::from(v)
}

/// a0..a15 and the 48 hidden registers form one ring; there are no duplicate
/// versions of the live sixteen. Moving in groups of four preserves aliases.
fn rotate(cpu: &mut Cpu, next: u32) {
    let next = next & 15;
    let delta = 4 * (next.wrapping_sub(get(cpu, "WindowBase")) & 15) as usize;
    if delta != 0 {
        let vars = WINDOW_REGS.get().expect("LX7 register layout");
        let mut values = vars.map(|r| cpu.read_var::<u32>(r));
        values.rotate_left(delta);
        for (&r, v) in vars.iter().zip(values) {
            cpu.write_var(r, v)
        }
    }
    put(cpu, "WindowBase", next);
}
// S3 has no core-local data cache. S32C1I consults the bypass control field.
fn atomic_guard(cpu: &mut Cpu, _: VarNode, args: [Value; 2]) {
    let addr = arg(cpu, args[0]);
    let pc = arg(cpu, args[1]);
    if addr & 3 != 0 {
        put(cpu, "s3BusWidth", 4);
        fault(cpu, pc, addr, 9);
    } else if !regions::data_permitted(cpu, addr) {
        put(cpu, "s3BusWidth", 4);
        fault(cpu, pc, addr, 29);
    } else if get(cpu, "ATOMCTL") & 3 == 0 {
        put(cpu, "s3BusWidth", 4);
        fault(cpu, pc, addr, 3);
    }
}
pub(crate) fn bus_fault(cpu: &mut Cpu, pc: u32, addr: u32, cause: u32) {
    fault(cpu, pc, addr, cause);
    let vector = cpu.exception.value;
    cpu.exception.clear();
    cpu.write_pc(vector);
}
pub(crate) fn fault_width(cpu: &Cpu) -> usize {
    get(cpu, "s3BusWidth") as usize
}
fn fault(cpu: &mut Cpu, pc: u32, addr: u32, cause: u32) {
    put(cpu, "EXCVADDR", addr);
    exception_entry(cpu, pc, cause);
}
fn exception_entry(cpu: &mut Cpu, pc: u32, cause: u32) {
    let ps = get(cpu, "PS");
    let off = if ps & EXCM != 0 {
        put(cpu, "DEPC", pc);
        0x3c0
    } else {
        put(cpu, "EPC1", pc);
        if ps & 32 != 0 {
            0x340
        } else {
            0x300
        }
    };
    put(cpu, "EXCCAUSE", cause);
    put(cpu, "PS", ps | EXCM);
    cpu.exception.code = ExceptionCode::Environment as u32;
    cpu.exception.value = u64::from(get(cpu, "VECBASE").wrapping_add(off));
}
fn set_base(cpu: &mut Cpu, _: VarNode, args: [Value; 2]) {
    let n = arg(cpu, args[0]);
    rotate(cpu, n)
}
fn sreg(n: u32) -> Option<(&'static str, u32)> {
    Some(match n {
        0 => ("LBEG", u32::MAX),
        1 => ("LEND", u32::MAX),
        2 => ("LCOUNT", u32::MAX),
        3 => ("SAR", 63),

        16 => ("ACCLO", u32::MAX),
        17 => ("ACCHI", 255),
        32 => ("M0", u32::MAX),
        33 => ("M1", u32::MAX),
        34 => ("M2", u32::MAX),
        35 => ("M3", u32::MAX),
        224 => ("CPENABLE", 9),
        12 => ("SCOMPARE1", u32::MAX),
        99 => ("ATOMCTL", 0x3f),
        97 => ("MEMCTL", 1),
        238 => ("EXCVADDR", u32::MAX),
        72 => ("WindowBase", 15),
        73 => ("WindowStart", 65535),
        230 => ("PS", PS_MASK),
        231 => ("VECBASE", !1023),
        177 => ("EPC1", u32::MAX),
        178 => ("EPC2", u32::MAX),
        179 => ("EPC3", u32::MAX),
        180 => ("EPC4", u32::MAX),
        181 => ("EPC5", u32::MAX),
        182 => ("EPC6", u32::MAX),
        183 => ("EPC7", u32::MAX),
        192 => ("DEPC", u32::MAX),
        194 => ("EPS2", PS_MASK),
        195 => ("EPS3", PS_MASK),
        196 => ("EPS4", PS_MASK),
        197 => ("EPS5", PS_MASK),
        198 => ("EPS6", PS_MASK),
        199 => ("EPS7", PS_MASK),
        209 => ("EXCSAVE1", u32::MAX),
        210 => ("EXCSAVE2", u32::MAX),
        211 => ("EXCSAVE3", u32::MAX),
        212 => ("EXCSAVE4", u32::MAX),
        213 => ("EXCSAVE5", u32::MAX),
        214 => ("EXCSAVE6", u32::MAX),
        215 => ("EXCSAVE7", u32::MAX),
        235 => ("PRID", u32::MAX),
        226 => ("INTERRUPT", u32::MAX),
        228 => ("INTENABLE", u32::MAX),
        232 => ("EXCCAUSE", u32::MAX),
        234 => ("CCOUNT", u32::MAX),
        240 => ("CCOMPARE0", u32::MAX),
        241 => ("CCOMPARE1", u32::MAX),
        242 => ("CCOMPARE2", u32::MAX),
        _ => return None,
    })
}
const B: [&str; 16] = [
    "b0", "b1", "b2", "b3", "b4", "b5", "b6", "b7", "b8", "b9", "b10", "b11", "b12", "b13", "b14",
    "b15",
];
pub(crate) fn logical_br(cpu: &Cpu) -> u32 {
    B.iter().enumerate().fold(0, |v, (i, b)| {
        v | (u32::from(cpu.read_var::<u8>(reg(cpu, b)) & 1) << i)
    })
}
fn access(cpu: &mut Cpu, n: u32, value: Option<u32>) -> Option<u32> {
    if let (227, Some(v)) = (n, value) {
        put(cpu, "INTERRUPT", get(cpu, "INTERRUPT") & !(v & 0x70400480));
        return Some(0);
    }
    if n == 4 {
        let old = logical_br(cpu);
        if let Some(v) = value {
            for (i, b) in B.iter().enumerate() {
                let r = reg(cpu, b);
                cpu.write_var(r, ((v >> i) & 1) as u8);
            }
        }
        return Some(old);
    }
    let Some((name, mask)) = sreg(n) else {
        stop(cpu, n);
        return None;
    };
    let old = get(cpu, name) & mask;
    if let Some(v) = value {
        if n == 235 {
            stop(cpu, n);
            return None;
        }
        if n == 72 {
            rotate(cpu, v)
        } else if (240..=242).contains(&n) {
            clock::write_compare(cpu, (n - 240) as usize, v);
        } else if n == 226 {
            put(cpu, name, old | (v & 0x20000080));
        } else {
            put(cpu, name, v & mask)
        }
    }
    Some(old)
}
// External debug control is clear on this board (no debugger attached).
fn rur(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let n = arg(cpu, args[0]);
    if n == 231 {
        cpu.write_var(dst, get(cpu, "THREADPTR"))
    } else {
        stop(cpu, n)
    }
}
fn wur(cpu: &mut Cpu, _: VarNode, args: [Value; 2]) {
    let n = arg(cpu, args[0]);
    if n == 231 {
        put(cpu, "THREADPTR", arg(cpu, args[1]))
    } else {
        stop(cpu, n)
    }
}
fn rer(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let addr = arg(cpu, args[0]);
    if addr == 0x10200c {
        cpu.write_var(dst, 0u32)
    } else {
        stop(cpu, addr)
    }
}
fn rsr(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    if let Some(v) = access(cpu, arg(cpu, args[0]), None) {
        cpu.write_var(dst, v)
    }
}
fn wsr(cpu: &mut Cpu, _: VarNode, args: [Value; 2]) {
    access(cpu, arg(cpu, args[0]), Some(arg(cpu, args[1])));
}
fn xsr(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    if let Some(v) = access(cpu, arg(cpu, args[0]), Some(arg(cpu, args[1]))) {
        cpu.write_var(dst, v)
    }
}
fn entry(cpu: &mut Cpu, _: VarNode, args: [Value; 2]) {
    let inc = arg(cpu, args[0]);
    let base = get(cpu, "WindowBase");
    let ws = get(cpu, "WindowStart");
    if windows::overflow(cpu, cpu.read_pc() as u32, inc) {
        return;
    }
    if get(cpu, "PS") & (WOE | EXCM) != WOE {
        stop(cpu, 0x100);
        return;
    }
    let next = (base + inc) & 15;
    rotate(cpu, next);
    put(cpu, "WindowStart", ws | (1 << next));
}
fn retw(cpu: &mut Cpu, _: VarNode, _: [Value; 2]) {
    let n = get(cpu, "a0") >> 30;
    let base = get(cpu, "WindowBase");
    let ws = get(cpu, "WindowStart");
    let next = base.wrapping_sub(n) & 15;
    if n == 0
        || get(cpu, "PS") & (WOE | EXCM) != WOE
        || (1..=3)
            .find(|i| ws & (1 << (base.wrapping_sub(*i) & 15)) != 0)
            .is_some_and(|m| m != n)
    {
        stop(cpu, 0x101);
        return;
    }
    if ws & (1 << next) == 0 {
        windows::trap(cpu, cpu.read_pc() as u32, next, (n - 1) * 128 + 64);
        return;
    }
    put(cpu, "WindowStart", ws & !(1 << base));
    rotate(cpu, next);
}
