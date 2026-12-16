//! Only previously translated instructions from this core's current code generation
//! qualify. The whitelist describes fallthrough, AR writes and optional data access;
//! unknown successors may be the last instruction but never have guessed followers.
use crate::chip::esp32s3::*;
use pcode::VarNode;
use std::collections::{BTreeMap, HashMap};

#[path = "compact.rs"]
mod compact;
use compact::Action;
#[path = "relaxed.rs"]
mod relaxed;
pub(in crate::chip::esp32s3) use relaxed::QUANTUM;
pub(in crate::chip::esp32s3) const MAX: usize = 128;
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum ExecutionMode {
    #[default]
    Scalar,
    BoundedBatch,
    Fast,
    /// Group ordinary RAM operations by core; peripheral and atomic accesses
    /// still use the ordered scheduler.
    Relaxed,
}
impl ExecutionMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Scalar => "scalar",
            Self::BoundedBatch => "bounded_batch",
            Self::Fast => "fast",
            Self::Relaxed => "relaxed",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        [Self::Scalar, Self::BoundedBatch, Self::Fast, Self::Relaxed]
            .into_iter()
            .find(|m| m.name() == s)
    }

    pub(crate) fn native(self) -> bool {
        matches!(self, Self::Fast | Self::Relaxed)
    }
}
#[derive(Default, Debug)]
pub struct BatchStats {
    /// Guest instructions executed directly in an approved bounded prefix.
    pub compact_alu: u64,
    pub compact_ram: u64,
    /// Certified guest iterations accounted for without entering either VM.
    pub poll_skipped_instructions: u64,
    /// Grants certified to cross private SPI/GDMA byte handoffs.
    pub tx_burst_cycles: u64,
    pub tx_burst_grants: u64,
    /// Optional profiling: failed proof, single batch, dual batch (nanoseconds).
    pub profile_ns: [u64; 3],
    /// Inclusive VM time in dispatches which compiled at least one group.
    pub compiling_dispatch_ns: u64,
    /// Device boundary, VM dispatch, scalar mapping sync, declared PC callbacks.
    pub cost_ns: [u64; 4],
    /// Index = exact number of complete rounds in the batch.
    pub single: BTreeMap<usize, u64>,
    pub dual: BTreeMap<usize, u64>,
    /// Zero-progress Relaxed attempts by rejection site and actual mnemonic
    /// (only populated when native fence profiling is enabled).
    pub native_fences: BTreeMap<(&'static str, String), u64>,
    pub fallback: BTreeMap<&'static str, u64>,
    pub sync: BTreeMap<&'static str, u64>,
}
/// Only these retired PCs invoke the runner callback (after that scalar slot).
/// Without a filter observe_events still observes every single retirement.
#[derive(Default)]
pub struct Watch {
    pub(in crate::chip::esp32s3) sites: [Vec<u32>; 2],
}
impl Watch {
    pub fn new(sites: &[(usize, u32)]) -> Self {
        let mut w = Self::default();
        for &(c, pc) in sites {
            w.sites[c].push(pc);
        }
        for s in &mut w.sites {
            s.sort_unstable();
            s.dedup();
        }
        w
    }
    pub(in crate::chip::esp32s3) fn contains(&self, c: usize, pc: u32) -> bool {
        self.sites[c].binary_search(&pc).is_ok()
    }
}

#[derive(Clone, Copy)]
struct Op {
    size: u32,
    dst: u16,
    terminal: bool,
    jump: Option<u32>,
    memory: Option<(usize, u32, u32, bool)>,
}
fn args_for_jump(s: &str) -> Option<u32> {
    let dst = s.split_whitespace().nth(1)?;
    u32::from_str_radix(dst.strip_prefix("0x")?, 16).ok()
}
fn decode(s: &str) -> Option<Op> {
    let (mn, args) = s
        .trim()
        .split_once(char::is_whitespace)
        .unwrap_or((s.trim(), ""));
    let size = if mn.ends_with(".n") { 2 } else { 3 };
    let mn = mn.strip_suffix(".n").unwrap_or(mn);
    let mut args = args.split(',').map(str::trim);
    let ar = |s: &str| {
        s.strip_prefix('a')?
            .parse::<usize>()
            .ok()
            .filter(|&i| i < 16)
    };
    let reg = args.next().and_then(ar);
    let mut op = Op {
        size,
        dst: 0,
        terminal: false,
        jump: None,
        memory: None,
    };
    match mn {
        "add" | "addi" | "addmi" | "addx2" | "addx4" | "addx8" | "sub" | "and" | "or" | "xor"
        | "neg" | "abs" | "movi" | "mov" | "extui" | "slli" | "srli" | "srai" | "mull" => {
            op.dst = 1 << reg?
        }
        "nop" => (),
        "j" => {
            op.terminal = true;
            op.jump = args_for_jump(s);
        }
        "beqz" | "bnez" | "beq" | "bne" | "bge" | "blt" | "bgeu" | "bltu" | "bgeui" | "bltui"
        | "beqi" | "bnei" => op.terminal = true,
        "l32i" | "s32i" | "l16ui" | "l16si" | "s16i" | "l8ui" | "s8i" => {
            let base = ar(args.next()?)?;
            let off = args.next()?;
            let disp = if let Some(h) = off.strip_prefix("0x") {
                u32::from_str_radix(h, 16).ok()?
            } else {
                off.parse().ok()?
            };
            let store = mn.starts_with('s');
            if !store {
                op.dst = 1 << reg?;
            }
            op.memory = Some((
                base,
                disp,
                if mn.contains("32") {
                    4
                } else if mn.contains("16") {
                    2
                } else {
                    1
                },
                store,
            ));
        }
        _ => return None,
    }
    Some(op)
}

pub(in crate::chip::esp32s3) struct Proof {
    gates: relaxed::Gates,
    runways: HashMap<u32, relaxed::Runway>,
    ops: HashMap<u32, Option<(Op, Action)>>,
    // Scratch only. Each successful prefix writes every slot it authorizes.
    direct: [(Action, u32); MAX],
    generation: u64,
    dual: HashMap<(u64, u64, u64), DualRun>,
    pub(in crate::chip::esp32s3) shapes: poll::Shapes,
    count: VarNode,
    ps: VarNode,
    base: VarNode,
    live: VarNode,
    lend: VarNode,
    iattr: VarNode,
    dattr: VarNode,
    ar: [VarNode; 16],
}
impl Proof {
    pub(in crate::chip::esp32s3) fn new(vm: &mut Vm) -> Self {
        let shapes = poll::Shapes::default();
        vm.add_injector(shapes.clone());
        let r = |n: &str| vm.cpu.arch.sleigh.get_varnode(n).unwrap();
        Self {
            shapes,
            count: r("CCOUNT"),
            gates: Default::default(),
            runways: Default::default(),
            ops: Default::default(),
            direct: [(Action::Vm, 0); MAX],
            generation: 0,
            dual: Default::default(),
            ps: r("PS"),
            base: r("WindowBase"),
            live: r("WindowStart"),
            lend: r("LEND"),
            iattr: r("s3IAttr"),
            dattr: r("s3DAttr"),
            ar: std::array::from_fn(|i| r(&format!("a{i}"))),
        }
    }
    pub(in crate::chip::esp32s3) fn install_relaxed(
        &self,
        vm: &mut Vm,
        core: usize,
        d: Rc<std::cell::RefCell<devices::Devices>>,
        coverage: coverage::Coverage,
    ) {
        self.gates.install(vm, self, core, d, coverage);
    }
    pub(in crate::chip::esp32s3) fn native_candidate(&self, vm: &Vm) -> bool {
        self.gates.candidate(vm, &self.ar) || self.shapes.contains(vm.cpu.read_pc() as u32)
    }
    pub(in crate::chip::esp32s3) fn pure_companion(&self, vm: &Vm) -> bool {
        let pc = vm.cpu.read_pc() as u32;
        // A certified pure branch can leave the loop on the final retirement.
        self.shapes
            .dependency(pc, |r| vm.cpu.read_var::<u32>(self.ar[r]))
            .is_some()
    }
    pub(in crate::chip::esp32s3) fn skip_poll_periods(&self, vm: &mut Vm, k: u64) -> u64 {
        self.shapes.skip_periods(vm, &self.ar, k)
    }
    pub(in crate::chip::esp32s3) fn commit_companion(&self, vm: &mut Vm, k: u64) -> Option<u64> {
        self.commit_poll(vm, k, None)
    }
    pub(in crate::chip::esp32s3) fn commit_poll(
        &self,
        vm: &mut Vm,
        k: u64,
        single: Option<&devices::Devices>,
    ) -> Option<u64> {
        self.shapes
            .materialize(vm, &self.ar, vm.cpu.read_var::<u32>(self.count), k, single)
            .map(u64::from)
    }
    pub(in crate::chip::esp32s3) fn set_relaxed_bus_guard(&self, on: bool) {
        self.gates.bus_guard.set(on);
    }
    pub(in crate::chip::esp32s3) fn enable_relaxed(&self, on: bool) {
        self.gates.enabled.set(on);
    }
    pub(in crate::chip::esp32s3) fn clear(&mut self) {
        self.shapes.clear();
        self.gates.clear();
        self.clear_operands();
    }
    pub(in crate::chip::esp32s3) fn clear_operands(&mut self) {
        self.generation += 1;
        self.runways.clear();
        self.dual.clear();
        self.ops.clear();
    }
}
/// PCs in the certified register-only fallthrough, plus its exclusive end.
struct DualRun {
    known_blocks: usize,
    pcs: Vec<u32>,
    reason: &'static str,
}
impl DualRun {
    fn decode(vm: &Vm, rom: bool, mut pc: u32) -> Self {
        let mut pcs = Vec::new();
        let reason = loop {
            let Some(dis) = vm.get_disasm(pc.into()) else {
                break "cold fetch";
            };
            let Some(op) = decode(dis) else {
                break "instruction";
            };
            if op.memory.is_some() {
                break "shared memory";
            }
            if !(iram(pc, op.size)
                || rtc_ram(pc, op.size)
                || rom
                    && (within(pc, op.size, media::ROM, media::ROM + media::ROM_SIZE as u32)
                        || within(pc, op.size, extmem::I as u32, extmem::I as u32 + 0x2000000)))
            {
                break "fetch guard";
            }
            pcs.push(pc);
            pc += op.size;
            if op.terminal || pcs.len() == MAX {
                break "prefix end";
            }
        };
        pcs.push(pc);
        Self {
            pcs,
            reason,
            known_blocks: vm.code.blocks.len(),
        }
    }
}
impl RamMachine {
    pub(in crate::chip::esp32s3) fn dual_prefix(
        &mut self,
        i: usize,
        watch: &Watch,
        out: &mut [u32],
    ) -> (usize, &'static str) {
        let vm = &self.cores[i];
        let Some((id, off)) = vm.get_current_block() else {
            return (0, "cold fetch");
        };
        let pc = vm.cpu.read_pc() as u32;
        let p = &mut self.batch[i];
        let run = p
            .dual
            .entry((p.generation, id, off))
            .or_insert_with(|| DualRun::decode(vm, self.mask_rom, pc));
        if run.reason == "cold fetch" && run.known_blocks != vm.code.blocks.len() {
            *run = DualRun::decode(vm, self.mask_rom, pc);
        }
        if run.reason == "shared memory" && run.pcs.len() <= out.len() {
            return self.prefix(i, false, watch, out);
        }
        debug_assert_eq!(run.pcs[0], pc);
        let mut n = out.len().min(run.pcs.len() - 1);
        if n < 2 {
            return (n, run.reason);
        }
        let r = |v| vm.cpu.read_var::<u32>(v);
        if !(1..=6).contains(&(r(p.iattr) >> ((pc >> 29) * 4) & 15)) {
            return (0, "fetch guard");
        }
        if r(p.ps) & 0x40010 == 0x40000 && (r(p.live) as u16).rotate_right(r(p.base) & 15) & 14 != 0
        {
            return (0, "window");
        }
        if let Ok(end) = run.pcs[1..n + 1].binary_search(&r(p.lend)) {
            n = end + 1;
        }
        if let Some(idx) = run.pcs[..n]
            .iter()
            .position(|pc| vm.code.breakpoints.contains(&u64::from(*pc)))
        {
            n = idx;
        }
        let sites = &watch.sites[i];
        let at = sites.partition_point(|a| *a < pc);
        for site in sites[at..].iter().take_while(|a| **a < run.pcs[n]) {
            if let Ok(idx) = run.pcs[..n].binary_search(site) {
                out[..idx].copy_from_slice(&run.pcs[..idx]);
                return (idx, "watch");
            }
        }
        let d = self.devices.borrow();
        if d.pms.programmed {
            for j in 0..n {
                if d.pms
                    .denied(i, run.pcs[j], run.pcs[j + 1] - run.pcs[j], 20)
                    .is_some()
                {
                    out[..j].copy_from_slice(&run.pcs[..j]);
                    return (j, "fetch guard");
                }
            }
        }
        out[..n].copy_from_slice(&run.pcs[..n]);
        (n, run.reason)
    }
}
/// A naturally aligned 1/2/4-byte operand must stay in one mapping. Check
/// each permission byte there without walking the virtual map for each byte.
/// Only an actual IO mapping returns None (for the relaxed PSRAM guard).
fn mapped_access(mem: &Mmu, a: u32, width: u32, store: bool, protect_code: bool) -> Option<bool> {
    let need = if store {
        perm::WRITE
    } else {
        perm::READ | perm::INIT
    };
    let a = u64::from(a);
    let Some((_, end, mapping)) = mem.get_mapping().get_with_range(a) else {
        return Some(false);
    };
    if end < a + u64::from(width - 1) {
        return Some(false);
    }
    use icicle_vm::cpu::mem::MemoryMapping;
    Some(match mapping {
        MemoryMapping::Physical(p) => {
            let page = mem.get_physical(p.index);
            let at = (a % mem.page_size()) as usize;
            !(protect_code && store && page.executed)
                && page.data().perm[at..at + width as usize]
                    .iter()
                    .all(|v| v & need == need)
        }
        MemoryMapping::Unallocated(p) => p.perm & need == need,
        MemoryMapping::Io(_) => return None,
    })
}

impl RamMachine {
    pub(in crate::chip::esp32s3) fn prefix(
        &mut self,
        i: usize,
        single: bool,
        sites: &Watch,
        pcs: &mut [u32],
    ) -> (usize, &'static str) {
        let vm = &self.cores[i];
        let mem = &self.cores[self.bus_owner].cpu.mem;
        let p = &mut self.batch[i];
        let r = |v| vm.cpu.read_var::<u32>(v);
        let mut pc = vm.cpu.read_pc() as u32;
        // Conservative: any occupied successor bank could trigger a window guard.
        if r(p.ps) & 0x40010 == 0x40000 && (r(p.live) as u16).rotate_right(r(p.base) & 15) & 14 != 0
        {
            return (0, "window");
        }
        let mut written = 0u16;
        let dev = self.devices.borrow();
        for (n, slot) in pcs.iter_mut().enumerate() {
            if sites.contains(i, pc) || vm.code.breakpoints.contains(&(pc as u64)) {
                return (n, "watch");
            }
            let op = match p.ops.get(&pc) {
                Some(op) => *op,
                None => {
                    let Some(dis) = vm.get_disasm(pc.into()) else {
                        return (n, "cold fetch");
                    };
                    let op =
                        decode(dis).map(|op| (op, Action::decode(dis, op).unwrap_or(Action::Vm)));
                    p.ops.insert(pc, op);
                    op
                }
            };
            let Some((op, action)) = op else {
                return (n, "instruction");
            };
            // Icicle inserts disassembly only after ensure_exec(pc, decoded_len).
            // Allocation changes, remaps, reset, restore and physical SMC flush
            // that certificate. quiet_distance additionally checks every owner
            // can keep the current view. Region and PMS permissions are dynamic.
            // Keep fetch within one region and within the precise executable aperture.
            if !(iram(pc, op.size)
                || rtc_ram(pc, op.size)
                || self.mask_rom
                    && (within(pc, op.size, media::ROM, media::ROM + media::ROM_SIZE as u32)
                        || within(pc, op.size, extmem::I as u32, extmem::I as u32 + 0x2000000)))
                || !(1..=6).contains(&(r(p.iattr) >> ((pc >> 29) * 4) & 15))
                || dev.pms.denied(i, pc, op.size, 20).is_some()
            {
                return (n, "fetch guard");
            }
            if let Some((base, off, width, store)) = op.memory {
                if written & (1 << base) != 0 {
                    return (n, "data dependency");
                }
                let a = r(p.ar[base]).wrapping_add(off);
                // Only a physically installed, readable, non-writable page
                // qualifies. In particular PSRAM IO aliases do not qualify.
                let readonly = !store
                    && self.mask_rom
                    && (within(a, width, media::ROM, media::ROM + media::ROM_SIZE as u32)
                        || within(a, width, 0x3ff00000, 0x3ff20000)
                        || [extmem::D, extmem::I]
                            .iter()
                            .any(|&b| within(a, width, b as u32, b as u32 + 0x2000000)))
                    && (a..a + width).all(|v| mem.get_perm(v.into()) & perm::WRITE == 0);
                if !(single || readonly) {
                    return (n, "shared memory");
                }
                if !a.is_multiple_of(width) {
                    return (n, "data aperture");
                }
                // APB words have no RAM page permissions. The VM still performs
                // every access. Only inert staging stores and pure status reads
                // can commute with quiet time, never a peer or a FIFO pop.
                let memory = readonly || canonical(a, width).is_some();
                if !memory {
                    let allowed = single
                        && width == 4
                        && if store {
                            dev.spi_staging(a.into()).is_some()
                        } else {
                            dev.grant_status(a.into(), false).is_some()
                        };
                    if !allowed {
                        return (n, "data aperture");
                    }
                }
                let attr = r(p.dattr) >> ((a >> 29) * 4) & 15;
                if !matches!(attr,0..=2|4..=6)
                    || dev
                        .pms
                        .denied(i, a, width, if store { 29 } else { 28 })
                        .is_some()
                    || memory && mapped_access(mem, a, width, store, true) != Some(true)
                    || store
                        && self
                            .coverage
                            .invalidate_write(a.into(), width as usize, false, false)
                {
                    return (n, "data guard");
                }
            }
            written |= op.dst;
            *slot = pc;
            pc += op.size;
            p.direct[n] = (action, pc);
            if op.terminal || pc == r(p.lend) {
                return (n + 1, "control flow");
            }
        }
        (pcs.len(), "limit")
    }
}

impl RamMachine {
    pub(in crate::chip::esp32s3) fn poll_bound(
        &self,
        i: usize,
        watch: &Watch,
        cap: u64,
    ) -> Option<u64> {
        let p = &self.batch[i];
        let vm = &self.cores[i];
        let r = |v| vm.cpu.read_var::<u32>(v);
        if vm.cpu.pending_exception.is_some()
            || !matches!(
                icicle_vm::cpu::ExceptionCode::from_u32(vm.cpu.exception.code),
                icicle_vm::cpu::ExceptionCode::None
                    | icicle_vm::cpu::ExceptionCode::InstructionLimit
            )
            || r(p.ps) & 0x40010 == 0x40000
                && (r(p.live) as u16).rotate_right(r(p.base) & 15) & 14 != 0
        {
            return None;
        }
        p.shapes.bound(
            &poll::Inputs {
                vm,
                core: i,
                watch,
                devices: &self.devices.borrow(),
                memory: &self.cores[self.bus_owner].cpu.mem,
                regs: &p.ar,
                count: r(p.count),
                lend: r(p.lend),
                iattr: r(p.iattr),
                dattr: r(p.dattr),
            },
            cap,
        )
    }
}
