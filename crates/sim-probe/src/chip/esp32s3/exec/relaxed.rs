//! Admission for the two native lanes. Only the leading lane needs dynamic
//! exits: the peer has an independently guarded runway of at least that length.
use super::*;
use icicle_vm::{
    cpu::{BlockGroup, ExceptionCode},
    BlockTable, CodeInjector,
};
use std::cell::RefCell;

pub(in crate::chip::esp32s3) const QUANTUM: u64 = 2048;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rotation {
    Entry,
    Return,
}

// The hook-free arithmetic after a rotation relies on the same three empty
// successor banks as slice admission. Check the prospective bitmap too.
fn rotation_ok(rotation: Rotation, ps: u32, base: u32, live: u16, a0: u32) -> bool {
    if ps & 0x40010 != 0x40000 {
        return false;
    }
    let live = live.rotate_right(base & 15);
    let next = match rotation {
        Rotation::Entry => {
            let inc = (ps >> 16) & 3;
            if inc == 0 || live & ((2 << inc) - 2) != 0 {
                return false;
            }
            live.rotate_right(inc) | 1
        }
        Rotation::Return => {
            let n = a0 >> 30;
            if n == 0 || (1..=3).find(|i| live & (1 << (16 - i)) != 0) != Some(n) {
                return false;
            }
            (live & !1).rotate_left(n)
        }
    };
    next & 14 == 0
}

#[derive(Clone, Copy)]
struct Site {
    op: Op,
    rotation: Option<Rotation>,
    divisor: Option<(usize, usize, bool)>,
}

fn operation(text: &str) -> Option<Site> {
    // CCOUNT polls use the mathematical companion proof. Stop the
    // leader at RSR so a newly entered delay loop can use the two-loop proof.
    let (mn, args) = text.split_once(' ').unwrap_or((text, ""));
    let size = if mn.ends_with(".n") { 2 } else { 3 };
    let mut op = Op {
        size,
        dst: 0,
        terminal: false,
        jump: None,
        memory: None,
    };
    let dst = || {
        args.split(',')
            .next()?
            .trim()
            .strip_prefix('a')?
            .parse::<usize>()
            .ok()
            .filter(|&r| r < 16)
    };
    let mut rotation = None;
    let mut divisor = None;
    match mn {
        "entry" | "retw" | "retw.n" => {
            rotation = Some(if mn == "entry" {
                if dst()? >= 4 {
                    return None;
                }
                Rotation::Entry
            } else {
                Rotation::Return
            });
            op.terminal = true;
        }
        "nsau" | "mulsh" | "muluh" | "mul16u" | "mul16s" | "salt" | "saltu" | "sext" | "sll"
        | "srl" | "sra" | "moveqz" | "movnez" | "movltz" | "movgez" | "min" | "minu" | "max"
        | "maxu" | "src" | "subx2" | "subx4" | "subx8" => op.dst = 1 << dst()?,
        "ssai" | "ssl" | "ssr" | "ssa8l" | "ssa8b" => (),
        "bany" | "ball" | "bnone" | "bnall" | "bbc" | "bbs" | "bbci" | "bbsi" | "bgei" | "blti"
        | "bgez" | "bltz" | "jx" | "ret" | "ret.n" | "call0" | "call4" | "call8" | "call12"
        | "loop" | "loopnez" | "loopgtz" | "callx0" | "callx4" | "callx8" | "callx12" => {
            op.terminal = true
        }
        "quos" | "quou" | "rems" | "remu" => {
            let mut r = args.split(',').map(|s| {
                s.trim()
                    .strip_prefix('a')?
                    .parse::<usize>()
                    .ok()
                    .filter(|&v| v < 16)
            });
            op.dst = 1 << r.next()??;
            divisor = Some((r.next()??, r.next()??, mn.ends_with('s')));
        }
        "l32r" => {
            op.dst = 1 << dst()?;
            let a = args
                .trim_end_matches(',')
                .split(',')
                .nth(1)?
                .trim()
                .strip_prefix("0x")?;
            // SLEIGH may print the carry from its unsigned offset (e.g.
            // 0x4400011f0). The actual LX7 data operand is 32 bits.
            op.memory = Some((LITERAL, u64::from_str_radix(a, 16).ok()? as u32, 4, false));
        }
        _ => op = decode(text)?,
    }
    Some(Site {
        op,
        rotation,
        divisor,
    })
}

const LITERAL: usize = 16;

fn address(cpu: &icicle_vm::cpu::Cpu, regs: &[VarNode; 16], base: usize, offset: u32) -> u32 {
    if base == LITERAL {
        offset
    } else {
        cpu.read_var::<u32>(regs[base]).wrapping_add(offset)
    }
}

#[derive(Clone, Default)]
pub(super) struct Gates {
    pub enabled: Rc<Cell<bool>>,
    pub bus_guard: Rc<Cell<bool>>,
    flag: Rc<Cell<Option<VarNode>>>,
    stop: Rc<Cell<Option<u64>>>,
    tx: Rc<Cell<Option<gdma::TxWindow>>>,
    protected: Rc<Cell<Option<(u32, u32)>>>,
    sites: Rc<RefCell<HashMap<u32, Site>>>,
}
struct Injector {
    gates: Gates,
    guard: pcode::HookId,
    stop: pcode::HookId,
}
impl CodeInjector for Injector {
    fn inject(&mut self, _: &mut icicle_vm::cpu::Cpu, group: &BlockGroup, code: &mut BlockTable) {
        if !self.gates.enabled.get() {
            return;
        }
        let mut sites = self.gates.sites.borrow_mut();
        for id in group.range() {
            let b = &mut code.blocks[id].pcode;
            let flag = self.gates.flag.get().unwrap();
            for ins in std::mem::take(&mut b.instructions) {
                b.push(ins);
                if ins.op != pcode::Op::InstructionMarker {
                    continue;
                }
                let addr = ins.inputs.first().as_u64();
                let op = code
                    .disasm
                    .get(&addr)
                    .and_then(|d| operation(d))
                    .filter(|op| u64::from(op.op.size) == ins.inputs.second().as_u64());
                // Before the marker's architectural fetch/window/data helpers.
                // A fence consumes no guest instruction and never enters MMIO.
                let hook = if let Some(site) = op {
                    sites.insert(addr as u32, site);
                    let op = site.op;
                    // ROM and mapped flash share executable region 2. Admission
                    // checked its attribute and window occupancy for the entire
                    // slice. These register operations need no dynamic hook.
                    if site.divisor.is_none()
                        && site.rotation.is_none()
                        && op.memory.is_none()
                        && ((!self.gates.bus_guard.get() && iram(addr as u32, op.size))
                            || within(
                                addr as u32,
                                op.size,
                                media::ROM,
                                media::ROM + media::ROM_SIZE as u32,
                            )
                            || within(
                                addr as u32,
                                op.size,
                                extmem::I as u32,
                                extmem::I as u32 + 0x2000000,
                            ))
                    {
                        continue;
                    }
                    self.guard
                } else {
                    self.stop
                };
                b.push((pcode::VarNode::NONE, pcode::Op::HookIf(hook), flag));
            }
        }
    }
}

fn data_aperture(a: u32, width: u32, store: bool) -> bool {
    let rom = within(a, width, media::ROM, media::ROM + media::ROM_SIZE as u32)
        || within(a, width, 0x3ff00000, 0x3ff20000)
        || [extmem::D, extmem::I]
            .iter()
            .any(|&b| within(a, width, b as u32, b as u32 + 0x2000000));
    canonical(a, width).is_some()
        || !store && rom
        || within(a, width, extmem::D as u32, extmem::D as u32 + 0x2000000)
}

fn data_ok<const LEADER: bool>(
    cpu: &icicle_vm::cpu::Cpu,
    mem: &Mmu,
    devices: &devices::Devices,
    core: usize,
    regs: &[VarNode; 16],
    attr: VarNode,
    access: (usize, u32, u32, bool),
) -> bool {
    let (base, off, width, store) = access;
    let a = address(cpu, regs, base, off);
    if !data_aperture(a, width, store)
        || !a.is_multiple_of(width)
        || !matches!((cpu.read_var::<u32>(attr) >> ((a>>29)*4)) & 15,0..=2|4..=6)
        || devices
            .pms
            .denied(core, a, width, if store { 29 } else { 28 })
            .is_some()
    {
        return false;
    }
    mapped_access(mem, a, width, store, false)
        .unwrap_or_else(|| LEADER && devices.resident_psram(core, a.into(), width as usize, store))
}

impl Gates {
    pub(super) fn candidate(&self, vm: &Vm, regs: &[VarNode; 16]) -> bool {
        self.sites
            .borrow()
            .get(&(vm.cpu.read_pc() as u32))
            .is_some_and(|op| {
                op.op.memory.is_none_or(|(base, off, width, store)| {
                    data_aperture(address(&vm.cpu, regs, base, off), width, store)
                })
            })
    }
    pub(super) fn clear(&self) {
        self.sites.borrow_mut().clear();
    }
    pub(super) fn install(
        &self,
        vm: &mut Vm,
        p: &Proof,
        core: usize,
        devices: Rc<RefCell<devices::Devices>>,
        coverage: coverage::Coverage,
    ) {
        let gates = self.clone();
        let stop = move |cpu: &mut icicle_vm::cpu::Cpu, pc| {
            gates.stop.set(Some(pc));
            cpu.exception.code = ExceptionCode::SoftwareBreakpoint as u32;
        };
        // Host-only, like s3BusHook. A single conditional p-code op also
        // keeps ordered interpreter slots cheap when the lane is disabled.
        let flag = vm
            .cpu
            .arch
            .sleigh
            .add_custom_reg("s3BusLeading", 1)
            .expect("S3 lane flag");
        vm.cpu.write_var(flag, 0u8);
        self.flag.set(Some(flag));
        let stop_hook = vm.cpu.add_hook(stop.clone());
        let g = self.clone();
        let (ar, iattr, dattr) = (p.ar, p.iattr, p.dattr);
        let (ps, base, live) = (p.ps, p.base, p.live);
        let guard = vm.cpu.add_hook(move |cpu: &mut icicle_vm::cpu::Cpu, addr| {
            let pc = addr as u32;
            let site = g.sites.borrow()[&pc];
            let op = site.op;
            let d = devices.borrow();
            if site.divisor.is_some_and(|(x, y, signed)| {
                let b = cpu.read_var::<u32>(ar[y]);
                b == 0 || signed && b == u32::MAX && cpu.read_var::<u32>(ar[x]) == i32::MIN as u32
            }) || site.rotation.is_some_and(|rotation| {
                !rotation_ok(
                    rotation,
                    cpu.read_var(ps),
                    cpu.read_var(base),
                    cpu.read_var::<u32>(live) as u16,
                    cpu.read_var(ar[0]),
                )
            }) || !executable(addr, true)
                || !(1..=6).contains(&((cpu.read_var::<u32>(iattr) >> ((pc >> 29) * 4)) & 15))
                || d.pms.denied(core, pc, op.size, 20).is_some()
                || op.memory.is_some_and(|access| {
                    let (base, off, width, store) = access;
                    let a = address(cpu, &ar, base, off);
                    g.tx.get()
                        .is_some_and(|tx| tx.orders(a, width, if store { 29 } else { 28 }))
                        || !data_ok::<true>(cpu, &cpu.mem, &d, core, &ar, dattr, access)
                        || store
                            && (g.protected.get().is_some_and(|(lo, hi)| {
                                canonical(a, width)
                                    .is_some_and(|start| start < hi && lo < start + width)
                            }) || coverage.invalidate_write(
                                a.into(),
                                width as usize,
                                false,
                                false,
                            ) || cpu
                                .mem
                                .get_physical_index(a.into())
                                .is_some_and(|id| cpu.mem.get_physical(id).executed))
                })
            {
                stop(cpu, addr);
            }
        });
        vm.add_injector(Injector {
            gates: self.clone(),
            guard,
            stop: stop_hook,
        });
    }
}

// Immutable instruction shape for the matching lane. Dynamic addresses,
// permissions, hardware loop end and debug sites are never cached.
pub(super) struct Runway {
    pcs: Vec<u32>,
    accesses: Vec<(usize, (usize, u32, u32, bool))>,
    repeats: bool,
    cold: bool,
    blocks: usize,
}
impl Runway {
    fn new(vm: &Vm, start: u32) -> Self {
        let mut r = Self {
            pcs: vec![start],
            accesses: Vec::new(),
            repeats: false,
            cold: false,
            blocks: vm.code.blocks.len(),
        };
        let (mut writes, mut bases) = (0, 0);
        for j in 0..64 {
            let pc = r.pcs[j];
            let Some(text) = vm.get_disasm(pc.into()) else {
                r.cold = true;
                break;
            };
            // This lane must retire the entire certified runway. A rotation
            // depends on values produced *during* it; only the leader can fence.
            let Some(Site {
                op,
                rotation: None,
                divisor: None,
            }) = operation(text)
            else {
                break;
            };
            if !executable(pc.into(), true) || !executable((pc + op.size - 1).into(), true) {
                break;
            }
            if let Some(access) = op.memory {
                if access.0 != LITERAL {
                    if writes & (1 << access.0) != 0 {
                        break;
                    }
                    bases |= 1 << access.0;
                }
                r.accesses.push((j, access));
            }
            writes |= op.dst;
            r.pcs.push(pc + op.size);
            if op.terminal {
                r.repeats = bases & writes == 0
                    && op
                        .jump
                        .is_some_and(|t| r.pcs[..=j].binary_search(&t).is_ok());
                break;
            }
        }
        r
    }
}
impl RamMachine {
    fn relaxed_window(&self, i: usize) -> bool {
        let p = &self.batch[i];
        let cpu = &self.cores[i].cpu;
        let r = |v| cpu.read_var::<u32>(v);
        (1..=6).contains(&((r(p.iattr) >> 8) & 15))
            && cpu.pending_exception.is_none()
            && matches!(
                ExceptionCode::from_u32(cpu.exception.code),
                ExceptionCode::None | ExceptionCode::InstructionLimit
            )
            && (r(p.ps) & 0x40010 != 0x40000
                || (r(p.live) as u16).rotate_right(r(p.base) & 15) & 14 == 0)
    }
    /// One core has hit an ordered fence. Its polling peer still consumes
    /// exactly its original scalar slot, after device time and IRQ sampling.
    pub(in crate::chip::esp32s3) fn ordered_poll_slot(&mut self, i: usize) -> bool {
        let p = &self.batch[i];
        if !p.shapes.available() || !self.relaxed_window(i) {
            return false;
        }
        let vm = &mut self.cores[i];
        let r = |v| vm.cpu.read_var::<u32>(v);
        let attrs = [r(p.iattr), r(p.dattr)];
        let state = (r(p.lend), r(p.count)); // begin_cycle already ticked
        p.shapes
            .ordered_slot(vm, &p.ar, i, &self.devices.borrow().pms, attrs, state)
    }
    pub(in crate::chip::esp32s3) fn peer_runway(
        &mut self,
        i: usize,
        cap: u64,
        watch: &Watch,
        tx: Option<gdma::TxWindow>,
    ) -> u64 {
        let vm = &self.cores[i];
        let pc = vm.cpu.read_pc() as u32;
        let p = &mut self.batch[i];
        let plan = p.runways.entry(pc).or_insert_with(|| Runway::new(vm, pc));
        if plan.cold && plan.blocks != vm.code.blocks.len() {
            *plan = Runway::new(vm, pc);
        }
        let mut n = (plan.pcs.len() - 1).min(cap as usize);
        let r = |v| vm.cpu.read_var::<u32>(v);
        if n == 0 || !(1..=6).contains(&((r(p.iattr) >> ((pc >> 29) * 4)) & 15)) {
            return 0;
        }
        let d = self.devices.borrow();
        let lend = r(p.lend);
        let mut repeats = plan.repeats;
        for (j, pair) in plan.pcs[..=n].windows(2).enumerate() {
            if vm.code.breakpoints.contains(&u64::from(pair[0]))
                || watch.contains(i, pair[0])
                || d.pms.denied(i, pair[0], pair[1] - pair[0], 20).is_some()
            {
                n = j;
                repeats = false;
                break;
            }
            if pair[1] == lend {
                n = j + 1;
                repeats = false;
                break;
            }
        }
        let mem = &self.cores[self.bus_owner].cpu.mem;
        for &(j, access) in &plan.accesses {
            if j >= n {
                break;
            }
            let (base, off, width, store) = access;
            let a = address(&vm.cpu, &p.ar, base, off);
            // The leader may translate a new block before the peer starts.
            // Admit peer stores only in dedicated data RAM with no I-bus
            // alias, so a first-time decoder read cannot revoke the runway.
            if tx.is_some_and(|tx| tx.orders(a, width, if store { 29 } else { 28 }))
                || !data_ok::<false>(&vm.cpu, mem, &d, i, &p.ar, p.dattr, access)
                || store && !within(a, width, D2, END_D)
            {
                n = j;
                repeats = false;
                break;
            }
        }
        if repeats {
            cap
        } else {
            n as u64
        }
    }
    pub(in crate::chip::esp32s3) fn relaxed_native(
        &mut self,
        first: usize,
        budget: u64,
        watch: &Watch,
        poll_bounds: [Option<u64>; 2],
        private: bool,
        burst: Option<devices::TxBurst>,
    ) -> Result<Option<(u64, u64)>, String> {
        if self.dirty.get() || self.debug.prepared.is_some() {
            self.native_fence("control", first);
            return Ok(None);
        }
        if let Some(i) = (0..2).find(|&i| !self.relaxed_window(i)) {
            self.native_fence("window or fetch state", i);
            return Ok(None);
        }
        let cap = budget.min(QUANTUM);
        let mut leader = first;
        let mut peer = first ^ 1;
        let mut poll = None;
        // A read-only spin or ROM delay can be the companion on either CPU:
        // it commutes with the leader until the first overlapping store. This
        // is the same period proof as poll_chunk, with a dynamic write fence.
        for i in [peer, first] {
            let Some(n) = poll_bounds[i].filter(|&n| n >= 2) else {
                continue;
            };
            let vm = &self.cores[i];
            let p = &self.batch[i];
            if let Some(dep) = p
                .shapes
                .dependency(vm.cpu.read_pc() as u32, |r| vm.cpu.read_var::<u32>(p.ar[r]))
            {
                poll = Some((cap.min(n), dep));
                peer = i;
                leader = i ^ 1;
                break;
            }
        }
        // Avoid entering the VM just to take a fence at its first marker.
        if !self.batch[leader]
            .gates
            .sites
            .borrow()
            .contains_key(&(self.cores[leader].cpu.read_pc() as u32))
        {
            self.native_fence("no leader site", leader);
            return Ok(None);
        }
        let mut k = poll.map_or_else(
            || self.peer_runway(peer, cap, watch, burst.map(|b| b.window)),
            |(n, _)| n,
        );
        if k < 2 || watch.contains(leader, self.cores[leader].cpu.read_pc() as u32) {
            self.native_fence("peer runway or watch", peer);
            return Ok(None);
        }
        let Ok((distance, levels)) = self.quiet_bound([true; 2], k + 1, private, burst) else {
            self.native_fence("device admission", leader);
            return Ok(None);
        };
        k = k.min(distance - 1);
        if k < 2 {
            self.native_fence("deadline", leader);
            return Ok(None);
        }
        let mut last = [0; 2];
        let owner = self.bus_owner;
        for i in [leader, peer] {
            self.select_bus(i);
            let old_initiator = self.devices.borrow_mut().select_initiator(i);
            let vm = &mut self.cores[i];
            if i == peer && poll.is_some() {
                last[i] = self.batch[i]
                    .commit_companion(vm, k)
                    .ok_or("lost validated companion poll")?;
                let irq = self.core_clocks[i].sample_irq(&mut vm.cpu, levels[i]);
                debug_assert_eq!(irq, Some(0));
                self.core_clocks[i].skip_quiet(&mut vm.cpu, k);
                self.scheduler.stats.poll_skipped_instructions += k;
                continue;
            }
            let raw = vm.cpu.icount();
            self.chunk.start_preadvanced(i, raw, k);
            let gates = &self.batch[i].gates;
            let flag = gates.flag.get().unwrap();
            vm.cpu.write_var(flag, u8::from(i == leader));
            gates.tx.set(burst.map(|b| b.window));
            gates.protected.set(poll.and_then(|(_, dep)| dep));
            let exit = vm.step(k);
            vm.cpu.write_var(flag, 0u8);
            if let Some(pc) = gates.stop.take() {
                // The VM charged the marker just before our pre-effect hook.
                // No architectural helper or memory access ran for that marker.
                if exit != VmExit::Breakpoint || vm.cpu.icount() <= raw {
                    return Err(format!("invalid native slice exit {pc:x}: {exit:?}"));
                }
                vm.cpu.icount -= 1;
                vm.cpu.write_pc(pc);
                vm.cpu.exception.clear();
            } else if exit != VmExit::InstructionLimit && exit != VmExit::Breakpoint {
                if matches!(exit, VmExit::UnhandledException(_))
                    && vm.cpu.block_id == u64::MAX
                    && i == leader
                {
                    vm.cpu.exception.clear();
                } else {
                    return Err(format!("unexpected native slice exit: core{i} {exit:?}"));
                }
            }
            let state = self.chunk.finish_run(vm, self.marker_stores[i]);
            let n = vm.cpu.icount() - raw;
            if state.markers != n
                || n > k
                || i == peer && n != k
                || self.dirty.get()
                || xtensa::took_precise_trap(vm)
            {
                return Err(format!(
                    "invalid native slice: core{i} {n}/{k} markers={}",
                    state.markers
                ));
            }
            if n == 0 {
                self.select_bus(owner);
                self.devices.borrow_mut().select_initiator(old_initiator);
                self.native_fence("pre-effect guard", i);
                return Ok(None);
            }
            // quiet_distance ruled out a serviceable interrupt and none of
            // these instructions reads or writes INTERRUPT. Sample only on
            // commit so an empty dynamic prefix leaves the scalar slot intact.
            let irq = self.core_clocks[i].sample_irq(&mut vm.cpu, levels[i]);
            debug_assert_eq!(irq, Some(0));
            k = n;
            self.core_clocks[i].skip_quiet(&mut vm.cpu, state.remaining_ticks(n));
            last[i] = state.last;
        }
        self.select_bus(first ^ 1);
        self.devices.borrow_mut().select_initiator(first ^ 1);
        let sequence = self.devices.borrow_mut().advance_grant(
            [false; 2],
            k,
            Some(&mut self.cores[self.bus_owner].cpu.mem),
        );
        self.retired = last.map(Some);
        for i in [leader, peer] {
            self.committed[i] += k;
            self.devices.borrow_mut().assist.retired(i, last[i] as u32);
        }
        Ok(Some((k, sequence)))
    }
}
