//! Native translations may cache registers not named as p-code inputs or outputs.
//! An actual Hook op (unlike a nested Rust call_hook) spills and forgets them.
use super::*;
use icicle_vm::cpu::StoreRef;
use icicle_vm::{cpu::BlockGroup, BlockTable, CodeInjector};
use std::{cell::Cell, rc::Rc};

#[cfg(feature = "jit")]
#[path = "hot.rs"]
mod hot;

#[derive(Clone, Default)]
pub(crate) struct Native {
    enabled: Rc<Cell<bool>>,
    pub markers: Rc<Cell<u64>>,
}

impl Native {
    pub fn with_hooks(
        vm: &mut Vm,
        board: Option<(StoreRef, Rc<Cell<bool>>)>,
        executable: fn(u64) -> bool,
        outside_bus: fn(u64, u64) -> bool,
        visit: impl Fn(&mut Cpu, u64) + Clone + 'static,
        mut settle_clock: impl FnMut(&mut Cpu) + 'static,
        mut boundary: impl FnMut(&mut Cpu) + 'static,
    ) -> Self {
        let state = Self::default();
        let markers = state.markers.clone();
        let mark = move |cpu: &mut Cpu, pc: u64| {
            visit(cpu, pc);
            if cpu.jit_inst_offset != 0 {
                markers.set(markers.get() + 1);
            }
        };
        let specialization = board.map(|(store, dirty)| {
            let mark = mark.clone();
            let extra = state.markers.clone();
            let run = vm.cpu.add_hook(move |cpu: &mut Cpu, pc| {
                mark(cpu, pc);
                if cpu.jit_inst_offset != 0 {
                    // Native execution enters only with fuel for the whole
                    // block. Everything up to the last prepaid marker is pure.
                    extra.set(extra.get() + cpu.trace[store].read(8, 4).unwrap());
                }
            });
            Specialization {
                store,
                run,
                bus_guard: vm
                    .env_ref::<windows::VectorEnv>()
                    .unwrap()
                    .bus_guard
                    .clone(),
                tlb_writes: ["witlb", "wdtlb"].map(|s| vm.cpu.arch.sleigh.get_userop(s).unwrap()),
                invalidate: vm.cpu.add_hook(move |_: &mut Cpu, _| dirty.set(true)),
            }
        });
        let marker = vm.cpu.add_hook(mark.clone());
        let fence = vm.cpu.add_hook(|_: &mut Cpu, _: u64| {});
        let cp3_trap = vm
            .cpu
            .add_hook(|cpu: &mut Cpu, pc: u64| exception_entry(cpu, pc as u32, 35));
        let cpenable = reg(&vm.cpu, "CPENABLE");
        let pie_table: pie_jit::SharedPieTable = Default::default();
        let pie_only = {
            let table = pie_table.clone();
            vm.cpu.add_hook(move |cpu: &mut Cpu, pc: u64| {
                if let Some(op) = table.borrow().get(pc) {
                    pie::exec_fast(cpu, op);
                }
            })
        };
        let fetch_and_pie = {
            let table = pie_table.clone();
            regions::fetch_and_pie_hooks(vm, mark.clone(), move |cpu: &mut Cpu, pc: u64| {
                if cpu.read_var::<u32>(cpenable) & 8 == 0 {
                    exception_entry(cpu, pc as u32, 35);
                    return;
                }
                if let Some(op) = table.borrow().get(pc) {
                    pie::exec_fast(cpu, op);
                }
            })
        };
        let clock = vm
            .cpu
            .add_hook(move |cpu: &mut Cpu, _: u64| settle_clock(cpu));
        let control = vm.cpu.add_hook(move |cpu: &mut Cpu, _: u64| boundary(cpu));
        vm.env_mut::<windows::VectorEnv>()
            .expect("Xtensa environment")
            .before_vector = Some(control);
        let effects = vm.cpu.arch.sleigh.get_user_ops().map(effect).collect();
        let guard = windows::guard_hooks(vm);
        let fetch = regions::fetch_hooks(vm, mark);
        vm.add_injector(Fences {
            specialization,
            executable,
            outside_bus,
            rsr: vm.cpu.arch.sleigh.get_userop("rsr").unwrap(),
            clock,
            effects,
            guard,
            fetch,
            fetch_and_pie,
            pie_only,
            pie_table,
            guard_op: vm.cpu.arch.sleigh.get_userop("s3Guard").unwrap(),
            fetch_attr: reg(&vm.cpu, "s3IAttr"),
            region_op: vm.cpu.arch.sleigh.get_userop("s3RegionCheck").unwrap(),
            cp3_op: vm.cpu.arch.sleigh.get_userop("s3CP3").unwrap(),
            cp3_trap,
            cpenable,
            pie: pie_jit::PieLowerer::new(&vm.cpu),
            control,
            enabled: state.enabled.clone(),
            fence,
            marker,
        });
        state
    }

    pub fn configure(&self, vm: &mut Vm, enabled: bool, heat: u32) {
        let enabled = enabled && cfg!(feature = "jit");
        self.enabled.set(enabled);
        vm.enable_jit = enabled;
        vm.jit_hot_threshold = heat;
        #[cfg(feature = "jit")]
        {
            vm.jit_extend = enabled.then_some(hot::extend);
        }
        vm.enable_recompilation = false;
    }
}

// Keep the exhaustive adapter table separate from scheduling. Hidden helpers
// need a full spill, even when they cannot by themselves terminate the grant.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Effect {
    Explicit,
    Hidden,
    Boundary,
}
fn effect(name: &str) -> Option<Effect> {
    Some(match name {
        "s3FPArith" | "s3FPAssist" | "s3FPCompare" | "s3FPConvert" | "s3Lane" | "s3Zip"
        | "s3Window" | "s3Broadcast" | "s3Insert32" | "s3Extract32" | "s3Insert64" | "ritlb0"
        | "rdtlb0" | "memw" => Effect::Explicit,
        "s3Mac" | "s3ShiftAcc" | "s3ShiftQacc" | "s3Guard" | "rotateRegWindow"
        | "restoreRegWindow" | "s3SetBase" | "s3CP0" | "s3CP3" | "s3RegionCheck" | "s3Load128"
        | "s3Store128" | "ritlb1" | "rdtlb1" | "s3PIEStop" => Effect::Hidden,
        "rsr" | "rur" | "rer" | "wsr" | "xsr" | "wur" | "witlb" | "wdtlb" | "rfwo" | "rfwu"
        | "s3AtomicGuard" | "waiti" | "rsil" | "rfe" | "isync" | "dsync" => Effect::Boundary,
        _ => return None,
    })
}

struct Specialization {
    store: StoreRef,
    run: pcode::HookId,
    invalidate: pcode::HookId,
    tlb_writes: [pcode::PcodeOpId; 2],
    bus_guard: Rc<Cell<bool>>,
}

impl Specialization {
    /// Inside a straight-line run, the previous PC is a literal. One trace
    /// store is sufficient even if interpreter fuel or a breakpoint ends the
    /// grant in its middle. Memory, control and potentially trapping operations
    /// keep the original marker hook so observers see settled state immediately.
    fn inline_runs(&self, block: &mut pcode::Block, marker: pcode::HookId) {
        use pcode::Op;
        let mut runs = Vec::new();
        let mut prev_end = None;
        let mut current = Vec::new();
        let ins = &block.instructions;
        for (i, s) in ins
            .iter()
            .enumerate()
            .filter(|(_, s)| s.op == Op::InstructionMarker)
        {
            let pc = s.inputs.first().as_u64();
            let tail = &ins[i + 1..];
            let pure = tail.first().is_some_and(|s| s.op == Op::Hook(marker))
                && tail
                    .iter()
                    .skip(1)
                    .take_while(|s| s.op != Op::InstructionMarker)
                    .all(|s| {
                        !s.op.has_side_effects()
                            && !matches!(
                                s.op,
                                Op::IntDiv | Op::IntSignedDiv | Op::IntRem | Op::IntSignedRem
                            )
                    });
            if !pure || prev_end != Some(pc) {
                if current.len() >= 2 {
                    runs.push(std::mem::take(&mut current));
                }
                current.clear();
            }
            if pure {
                current.push((i + 1, pc));
            }
            prev_end = Some(pc + s.inputs.second().as_u64());
        }
        if current.len() >= 2 {
            runs.push(current);
        }
        let store = Op::Store(self.store.get_store_id());
        for run in runs.into_iter().rev() {
            for pair in run.windows(2) {
                let (idx, pc) = pair[1];
                block.instructions[idx] = (VarNode::NONE, store, 0u32, pair[0].1 << 32 | pc).into();
            }
            let idx = run[0].0;
            block.instructions[idx].op = Op::Hook(self.run);
            block.instructions.insert(
                idx,
                (VarNode::NONE, store, 8u32, (run.len() - 1) as u32).into(),
            );
        }
    }
}

struct Fences {
    specialization: Option<Specialization>,
    outside_bus: fn(u64, u64) -> bool,
    executable: fn(u64) -> bool,
    rsr: pcode::PcodeOpId,
    clock: pcode::HookId,
    effects: Vec<Option<Effect>>,
    guard_op: pcode::PcodeOpId,
    region_op: pcode::PcodeOpId,
    cp3_op: pcode::PcodeOpId,
    cp3_trap: pcode::HookId,
    cpenable: VarNode,
    pie: pie_jit::PieLowerer,
    fetch_attr: VarNode,
    guard: [pcode::HookId; 3],
    fetch: [[pcode::HookId; 2]; 2],
    fetch_and_pie: [pcode::HookId; 2],
    pie_only: pcode::HookId,
    pie_table: pie_jit::SharedPieTable,
    control: pcode::HookId,
    enabled: Rc<Cell<bool>>,
    fence: pcode::HookId,
    marker: pcode::HookId,
}

impl CodeInjector for Fences {
    fn inject(&mut self, cpu: &mut Cpu, group: &BlockGroup, code: &mut BlockTable) {
        if !self.enabled.get() {
            return;
        }
        let unguarded = self
            .specialization
            .as_ref()
            .is_some_and(|s| !s.bus_guard.get());
        let unrestricted_data = unguarded && regions::unrestricted_data(cpu);
        let flush_args = |b: &mut pcode::Block,
                          pending_args: &mut Vec<pcode::Instruction>,
                          regs_clean: &mut bool| {
            for arg_stmt in pending_args.drain(..) {
                if !matches!(arg_stmt.inputs.first(), Value::Const(_, _)) {
                    *regs_clean = false;
                }
                b.push(arg_stmt);
            }
        };
        for id in group.range() {
            let block = &mut code.blocks[id];
            let b = &mut block.pcode;
            b.recompute_next_tmp();
            let mut marker: Option<(u64, u64)> = None;
            let mut cp3_checked = false;
            let mut regs_clean = true;
            // Tracks a fusable 3-byte `Hook(fetch)` emitted for the current
            // instruction when only `s3CP3` / `Op::Arg` have intervened.
            let mut fusable_fetch: Option<(u64, bool, usize)> = None;
            let mut pie_dispatched_in_inst = false;
            let mut pending_args: Vec<pcode::Instruction> = Vec::with_capacity(4);
            for s in std::mem::take(&mut b.instructions) {
                if matches!(s.op, pcode::Op::Arg(_)) {
                    pending_args.push(s);
                    continue;
                }
                if let pcode::Op::PcodeOp(op) = s.op {
                    match self.pie.try_lower(b, op, s, &pending_args) {
                        pie_jit::Lowered::Inline => {
                            pending_args.clear();
                            fusable_fetch = None;
                            regs_clean = false;
                            continue;
                        }
                        pie_jit::Lowered::FastDispatch(fast_op) => {
                            if let Some((pc, _)) = marker {
                                if !pie_dispatched_in_inst {
                                    self.pie_table.borrow_mut().insert(pc, fast_op);
                                    pending_args.clear();
                                    pie_dispatched_in_inst = true;
                                    if let Some((f_pc, outside, fetch_idx)) = fusable_fetch.take() {
                                        if f_pc == pc {
                                            b.instructions.truncate(fetch_idx);
                                            b.push(pcode::Op::Hook(
                                                self.fetch_and_pie[usize::from(outside)],
                                            ));
                                            cp3_checked = true;
                                            regs_clean = true;
                                            continue;
                                        }
                                    }
                                    b.push(pcode::Op::Hook(self.pie_only));
                                    regs_clean = true;
                                    continue;
                                }
                            }
                        }
                        pie_jit::Lowered::None => {}
                    }
                    flush_args(b, &mut pending_args, &mut regs_clean);
                    let a = s.inputs.first();
                    let b_arg = s.inputs.second();
                    if let Some(spec) = &self.specialization {
                        if spec.tlb_writes.contains(&op) {
                            // The control fence ends the current instruction's
                            // grant. finish_instruction flushes both VMs before
                            // another fetch, including a peer slot in this round.
                            b.push(pcode::Op::Hook(spec.invalidate));
                        }
                    }
                    if op == self.region_op {
                        if let Value::Const(info, 8) = b_arg {
                            match info & 255 {
                                28 | 29 if unrestricted_data => continue,
                                // WITLB invalidates these blocks. ROM and XIP fetches
                                // cannot touch SRAM PMS or a protected GDMA span.
                                20 if self.specialization.is_some()
                                    && marker.is_some_and(|(pc, len)| {
                                        a == Value::Const(pc, 4)
                                            && (2..=3).contains(&len)
                                            && (unguarded || (self.outside_bus)(pc, len))
                                            && (self.executable)(pc)
                                            && regions::executable_span(cpu, pc as u32, len as u32)
                                    }) =>
                                {
                                    continue
                                }
                                _ => (),
                            }
                        }
                    }
                    if let Some((pc, len)) = marker {
                        if s.output == VarNode::NONE && a == Value::Const(pc, 4) {
                            if op == self.guard_op {
                                if let Value::Const(bank @ 1..=3, 4) = b_arg {
                                    b.push(pcode::Op::Hook(self.guard[bank as usize - 1]));
                                    fusable_fetch = None;
                                    regs_clean = true;
                                    continue;
                                }
                            }
                            if op == self.region_op
                                && (2..=3).contains(&len)
                                && b_arg
                                    == Value::Const(
                                        pc << 32
                                            | (u64::from(self.fetch_attr.id as u16) << 16)
                                            | len << 8
                                            | 20,
                                        8,
                                    )
                                && b.instructions
                                    .last()
                                    .is_some_and(|s| s.op == pcode::Op::Hook(self.marker))
                            {
                                let outside = (self.outside_bus)(pc, len);
                                let fetch_idx = b.instructions.len() - 1;
                                b.instructions[fetch_idx].op = pcode::Op::Hook(
                                    self.fetch[usize::from(outside)][len as usize - 2],
                                );
                                fusable_fetch = if len == 3 {
                                    Some((pc, outside, fetch_idx))
                                } else {
                                    None
                                };
                                regs_clean = true;
                                continue;
                            }
                        }
                    }
                    if op == self.cp3_op {
                        if cp3_checked {
                            continue;
                        }
                        let mask = b.alloc_tmp(4);
                        let disabled = b.alloc_tmp(1);
                        b.push((mask, pcode::Op::IntAnd, self.cpenable, 8u32));
                        b.push((disabled, pcode::Op::IntEqual, mask, 0u32));
                        b.push((VarNode::NONE, pcode::Op::HookIf(self.cp3_trap), disabled));
                        cp3_checked = true;
                        regs_clean = true;
                        continue;
                    }
                    fusable_fetch = None;
                    let e = self
                        .effects
                        .get(op as usize)
                        .copied()
                        .flatten()
                        .unwrap_or(Effect::Boundary);
                    if op == self.rsr && a == Value::Const(234, 1) {
                        b.push(pcode::Op::Hook(self.clock));
                        regs_clean = true;
                    } else if e == Effect::Boundary {
                        b.push(pcode::Op::Hook(self.control));
                        cp3_checked = false;
                        regs_clean = true;
                    } else if e == Effect::Hidden && !regs_clean {
                        b.push(pcode::Op::Hook(self.fence));
                        regs_clean = true;
                    }
                } else {
                    flush_args(b, &mut pending_args, &mut regs_clean);
                    fusable_fetch = None;
                }
                let s_op = s.op;
                b.push(s);
                match s_op {
                    pcode::Op::Hook(_) | pcode::Op::HookIf(_) => regs_clean = true,
                    pcode::Op::PcodeOp(_) => {}
                    pcode::Op::InstructionMarker => {}
                    _ => regs_clean = false,
                }
                if s_op == pcode::Op::InstructionMarker {
                    let pc = b.instructions.last().unwrap().inputs.first().as_u64();
                    let len = b.instructions.last().unwrap().inputs.second().as_u64();
                    marker = Some((pc, len));
                    fusable_fetch = None;
                    pie_dispatched_in_inst = false;
                    // A data alias can share an executable Icicle physical page.
                    // Return before its marker for the scalar board fetch check.
                    if !(self.executable)(pc) {
                        code.breakpoints.insert(pc);
                        block.breakpoints += 1;
                    }
                    b.push(pcode::Op::Hook(self.marker));
                    regs_clean = true;
                    // RFI restores PS directly in SLEIGH rather than via an RSR helper.
                    if code.disasm.get(&pc).is_some_and(|s| {
                        matches!(s.split_whitespace().next(), Some("rfi" | "rfde" | "rfme"))
                    }) {
                        b.push(pcode::Op::Hook(self.control));
                        cp3_checked = false;
                        regs_clean = true;
                    }
                }
            }
            flush_args(b, &mut pending_args, &mut regs_clean);
            if let Some(spec) = self.specialization.as_ref() {
                spec.inline_runs(b, self.marker);
            }
            code.modified.insert(id);
        }
    }
}

/// The hardware LOOP check splits even straight-line LX7 code into many small
/// groups. Compile a closed ring of already-hot groups as one multi-entry unit.
/// Only the dispatch changes: every original block retains its fuel check,
/// exit request, dynamic LOOP edge, hooks and fault metadata.
#[cfg(feature = "jit")]
#[cold]
pub(crate) fn link_hot_loop(vm: &mut Vm) {
    use icicle_vm::cpu::{
        lifter::{BlockExit, Target},
        BlockKey,
    };
    // All code in a ring must have been decoded for the same LX7 mode. Limit
    // compile latency and keep the cache dependency within one 4 KiB page.
    const MAX_ENTRIES: usize = 16;
    const MAX_BLOCKS: usize = 64;
    let first = vm.cpu.read_pc();
    let mut pc = first;
    let mut blocks = Vec::new();
    let mut entries = Vec::new();
    let mut pending = Vec::new();
    loop {
        if entries.len() >= MAX_ENTRIES || pc >> 12 != first >> 12 {
            return;
        }
        let key = BlockKey {
            vaddr: pc,
            isa_mode: vm.cpu.isa_mode() as u64,
        };
        let Some(group) = vm.code.map.get(&key) else {
            return;
        };
        let Some(&entry) = vm.jit.entry_points.get(&pc) else {
            return;
        };
        // A ring may touch only one member of an earlier tiered trace. Such
        // traces always have an adjacent member; never split the set that
        // shares its invalidation record or scan the entire compiled cache.
        if [-3, -2, 2, 3].into_iter().any(|offset| {
            vm.jit
                .entry_points
                .get(&pc.wrapping_add_signed(offset))
                .is_some_and(|&other| std::ptr::fn_addr_eq(entry, other))
        }) {
            return;
        }
        // Never split an existing chain or repeatedly compile the same ring.
        if entries.iter().any(|&e| std::ptr::fn_addr_eq(e, entry)) {
            return;
        }
        entries.push(entry);
        let mut next = None;
        // A taken jump can leave a disconnected LOOP epilogue in the lifted
        // group. Follow actual edges, not the physical order of those blocks.
        pending.push(group.blocks.0);
        while let Some(id) = pending.pop() {
            if blocks.contains(&id) {
                continue;
            }
            let b = &vm.code.blocks[id];
            if blocks.len() >= MAX_BLOCKS
                || b.has_breakpoint()
                || b.entry.is_some_and(|addr| addr != pc)
                || b.instructions().any(|(addr, len)| {
                    addr >> 12 != first >> 12 || (addr + len - 1) >> 12 != first >> 12
                })
            {
                return;
            }
            let mut edge = |target| match target {
                Target::External(Value::Const(addr, _)) => {
                    next.replace(addr).is_none_or(|prev| prev == addr)
                }
                Target::Internal(i) => {
                    pending.push(i);
                    group.range().contains(&i)
                }
                Target::External(_) => true,
                Target::Invalid(..) => false,
            };
            let valid = match b.exit {
                BlockExit::Jump { target } => edge(target),
                BlockExit::Branch {
                    target,
                    fallthrough,
                    ..
                } => edge(target) && edge(fallthrough),
                _ => false,
            };
            if !valid {
                return;
            }
            blocks.push(id);
        }
        let Some(addr) = next else { return };
        if addr == first {
            break;
        }
        pc = addr;
    }
    if entries.len() > 1 {
        // compile() registers all member blocks together for invalidation. On
        // failure the original individual entries remain usable.
        let target = icicle_jit::CompilationTarget::new(&vm.code.blocks, &blocks);
        if vm.jit.compile(&target).is_ok() {
            vm.compiled_blocks += 1;
        }
    }
}

pub(crate) fn invalidate(vm: &mut Vm) {
    #[cfg(feature = "jit")]
    vm.clear_jit_heat();
    vm.jit.clear();
    vm.code.flush_code();
    vm.cpu.block_id = u64::MAX;
    vm.cpu.block_offset = 0;
    vm.cpu.jit_inst_offset = 0;
    vm.cpu.exit_requested = false;
    vm.cpu.mem.exit_request = false;
    vm.cpu.mem.clear_tlb();
}
