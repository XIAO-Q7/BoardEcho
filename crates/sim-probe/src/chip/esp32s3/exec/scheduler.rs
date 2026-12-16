//! Single-host-thread arbitration. A cycle has one device edge followed by
//! two CPU slots; a retirement limit can leave the second slot outstanding.
use super::{
    batch::{BatchStats, ExecutionMode, Watch, MAX, QUANTUM},
    reset::CoreLine,
};
use crate::chip::esp32s3::{devices::TxBurst, executable, xtensa, RamMachine, Signature};
use icicle_vm::VmExit;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum First {
    Pro,
    App,
}
impl First {
    fn index(self) -> usize {
        usize::from(self == Self::App)
    }
}

/// Cycle numbers start at one, independent of CPU resets. Each cut overrides
/// the first core for exactly one cycle; the usual order resumes afterwards.
#[derive(Default)]
pub(in crate::chip::esp32s3) struct Scheduler {
    pub(in crate::chip::esp32s3) state: Arbitration,
    mode: ExecutionMode,
    profiling: bool,
    fence_profile: bool,
    native_sites: [Vec<u32>; 2],
    // Back off unprofitable dual proofs without discarding either VM's
    // native code or its polling certificates. A parked peer cancels the delay.
    dual_misses: u32,
    pub(in crate::chip::esp32s3) retry_at: u64,
    pub(in crate::chip::esp32s3) stats: BatchStats,
    transitions_only: bool,
    pads: Vec<(usize, crate::fabric::digital::Level)>,
    observer: Option<Box<dyn FnMut(Cursor, Event)>>,
}
#[derive(Default, Clone)]
pub(in crate::chip::esp32s3) struct Arbitration {
    pub(in crate::chip::esp32s3) cycle: u64,
    sequence: u64,
    pub(in crate::chip::esp32s3) default_first: usize,
    pub(in crate::chip::esp32s3) policy: std::rc::Rc<[(u64, First)]>,
    cuts: std::collections::BTreeMap<u64, First>,
    // Number of CPU slots remaining at this timestamp.
    remaining: u8,
    next: usize,
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Phase {
    Boundary,
    FirstSlot,
    SecondSlot,
}
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Event {
    AppResetAsserted,
    Pad {
        pin: usize,
        level: crate::fabric::digital::Level,
    },
    UartTx {
        port: usize,
        high: bool,
    },
    Reset {
        mask: u8,
        cause: u8,
    },
    Interrupt {
        core: usize,
        level: u8,
        epc: u32,
    },
    Fault {
        core: usize,
        pc: u32,
    },
    Retired {
        core: usize,
        pc: u32,
    },
}
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum EventKind {
    Control,
    Uart,
    Pad,
    Interrupt,
    Fault,
    Retired,
}
impl Event {
    pub fn kind(self) -> EventKind {
        match self {
            Event::Reset { .. } | Event::AppResetAsserted => EventKind::Control,
            Event::UartTx { .. } => EventKind::Uart,
            Event::Pad { .. } => EventKind::Pad,
            Event::Interrupt { .. } => EventKind::Interrupt,
            Event::Fault { .. } => EventKind::Fault,
            Event::Retired { .. } => EventKind::Retired,
        }
    }
}
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub struct Cursor {
    pub quanta: u64,
    pub cycle: u64,
    pub phase: Phase,
    /// Number of ordered reset, IRQ, fault and retirement events at this time.
    pub sequence: u64,
    pub next_core: Option<usize>,
}
#[derive(Default, Debug, Copy, Clone, Eq, PartialEq)]
pub struct Progress {
    /// Completed cycles, including any cycle already open at entry.
    pub cycles: u64,
    /// Guest instructions committed during this call (not a delta of resettable icounts).
    pub retired: u64,
    /// Quiescent cycles advanced without CPU slots.
    pub skipped: u64,
}
impl RamMachine {
    pub fn set_order(&mut self, default: First, cuts: &[(u64, First)]) -> Result<(), String> {
        if self.scheduler.state.cycle != 0 {
            return Err("arbitration policy is frozen after the first cycle".into());
        }
        self.configure_order(default, cuts)
    }
    pub(in crate::chip::esp32s3) fn configure_order(
        &mut self,
        default: First,
        cuts: &[(u64, First)],
    ) -> Result<(), String> {
        if self.scheduler.state.remaining != 0
            || cuts.iter().any(|c| c.0 <= self.scheduler.state.cycle)
            || cuts.windows(2).any(|p| p[0].0 >= p[1].0)
        {
            return Err(
                "order requires a cycle boundary and strictly increasing future cuts".into(),
            );
        }
        self.scheduler.state.policy = cuts.into();
        self.scheduler.state.default_first = default.index();
        self.scheduler.state.cuts = cuts.iter().copied().collect();
        Ok(())
    }
    pub fn cursor(&self) -> Cursor {
        let s = &self.scheduler.state;
        Cursor {
            quanta: self.virtual_quanta(),
            cycle: s.cycle,
            phase: match s.remaining {
                2 => Phase::FirstSlot,
                1 => Phase::SecondSlot,
                _ => Phase::Boundary,
            },
            sequence: s.sequence,
            next_core: (s.remaining != 0).then_some(s.next),
        }
    }
    /// Optional passive observer. The caller owns trace storage and its limit.
    pub fn observe_events(&mut self, observer: impl FnMut(Cursor, Event) + 'static) {
        self.scheduler.transitions_only = false;
        self.scheduler.observer = Some(Box::new(observer));
    }
    /// IRQ, fault, reset and UART events retain their original scalar cursor.
    pub fn observe_transitions(&mut self, observer: impl FnMut(Cursor, Event) + 'static) {
        self.observe_events(observer);
        self.scheduler.transitions_only = true;
    }
    pub fn observe_selected(
        &mut self,
        kinds: &[EventKind],
        mut observer: impl FnMut(Cursor, Event) + 'static,
    ) {
        let kinds = kinds.to_vec();
        let detailed = kinds.contains(&EventKind::Retired);
        self.observe_events(move |c, e| {
            if kinds.contains(&e.kind()) {
                observer(c, e)
            }
        });
        self.scheduler.transitions_only = !detailed;
    }
    pub(in crate::chip::esp32s3) fn rebase_pads(&mut self) {
        for n in 0..self.scheduler.pads.len() {
            let pin = self.scheduler.pads[n].0;
            self.scheduler.pads[n].1 = self.pad_baseline(pin).unwrap();
        }
    }
    fn pad_baseline(&self, pin: usize) -> Option<crate::fabric::digital::Level> {
        self.debug
            .unsampled
            .get(&pin)
            .copied()
            .or_else(|| self.pad_level(pin))
    }
    /// Sample resolved pin levels after the device edge and each committed slot.
    /// Passive observations share the triggering cursor and never change sequence.
    pub fn watch_pads(&mut self, pins: &[usize]) -> Result<(), String> {
        self.scheduler.pads = pins
            .iter()
            .map(|&pin| {
                self.pad_baseline(pin)
                    .map(|l| (pin, l))
                    .ok_or_else(|| format!("invalid pad {pin}"))
            })
            .collect::<Result<_, _>>()?;
        Ok(())
    }
    fn sample_watched_pads(&mut self) {
        self.debug.unsampled.clear();
        for n in 0..self.scheduler.pads.len() {
            let (pin, old) = self.scheduler.pads[n];
            let level = self.pad_level(pin).unwrap();
            if level != old {
                self.scheduler.pads[n].1 = level;
                let c = self.cursor();
                if let Some(obs) = &mut self.scheduler.observer {
                    obs(c, Event::Pad { pin, level });
                }
            }
        }
    }
    pub fn set_execution_mode(&mut self, mode: ExecutionMode) {
        let mode = if mode.native() && !cfg!(feature = "jit") {
            ExecutionMode::BoundedBatch
        } else {
            mode
        };
        if self.scheduler.mode != mode {
            self.coverage.fast.set(mode.native());
            for p in &self.batch {
                p.enable_relaxed(mode == ExecutionMode::Relaxed);
                p.shapes.enable(mode != ExecutionMode::Scalar);
            }
            self.retry_proofs();
            self.install_watch(&Watch::default());
            self.configure_native(mode.native());
        }
        self.scheduler.mode = mode;
    }
    /// Enable or disable transaction-level fast GP-SPI delivery to display parts.
    /// Automatically disabled whenever pad probes or event observers are attached.
    pub fn set_fast_spi(&mut self, enabled: bool) {
        self.devices.borrow_mut().set_fast_spi(enabled);
    }
    pub(in crate::chip::esp32s3) fn retry_proofs(&mut self) {
        self.scheduler.retry_at = 0;
        self.scheduler.dual_misses = 0;
    }
    pub fn execution_mode(&self) -> ExecutionMode {
        self.scheduler.mode
    }
    pub fn profile_batch_time(&mut self, enabled: bool) {
        self.scheduler.profiling = enabled;
    }
    pub(in crate::chip::esp32s3) fn profile_start(&self) -> Option<std::time::Instant> {
        self.scheduler.profiling.then(std::time::Instant::now)
    }
    pub(in crate::chip::esp32s3) fn profile_end(
        &mut self,
        idx: usize,
        t: Option<std::time::Instant>,
    ) {
        if let Some(t) = t {
            self.scheduler.stats.cost_ns[idx] += t.elapsed().as_nanos() as u64;
        }
    }
    /// Collect rejected mnemonics separately; disassembly lookups would skew timed profiles.
    pub fn profile_native_fences(&mut self, enabled: bool) {
        self.scheduler.fence_profile = enabled;
    }
    pub(in crate::chip::esp32s3) fn native_fence(&mut self, reason: &'static str, core: usize) {
        if self.scheduler.fence_profile {
            let vm = &self.cores[core];
            let mn = vm
                .get_disasm(vm.cpu.read_pc())
                .and_then(|d| d.split_whitespace().next())
                .unwrap_or("<cold>");
            *self
                .scheduler
                .stats
                .native_fences
                .entry((reason, mn.to_owned()))
                .or_default() += 1;
        }
    }
    pub fn batch_stats(&self) -> &BatchStats {
        &self.scheduler.stats
    }
    pub(in crate::chip::esp32s3) fn record(&mut self, event: Event) {
        self.scheduler.state.sequence += 1;
        if self.scheduler.observer.is_some()
            && !(self.scheduler.transitions_only && matches!(event, Event::Retired { .. }))
        {
            let cursor = self.cursor();
            if let Some(observer) = &mut self.scheduler.observer {
                observer(cursor, event);
            }
        }
    }
    pub(in crate::chip::esp32s3) fn begin_cycle(&mut self) -> Result<(), String> {
        if self.devices.borrow().usb_time_exhausted() {
            return Err("USB frame time exceeds exact public integer range".into());
        }
        self.scheduler.state.cycle += 1;
        self.scheduler.state.sequence = 0;
        self.deliver_inputs();
        self.retired = [None; 2];
        let held = self.control_lines().map(|l| l != CoreLine::Runnable);
        // Preserve transitions inside a slow CPU round (e.g. 80 MHz SCK
        // while the CPU uses XTAL). Observers do not affect the event order.
        let mut cursor = self.cursor();
        let scheduler = &mut self.scheduler;
        let mem = &mut self.cores[self.bus_owner].cpu.mem;
        let mut devices = self.devices.borrow_mut();
        devices.set_fast_spi_runtime_ok(scheduler.pads.is_empty());
        let before = devices.tx_levels();
        let deep = devices.rtc.sleeping();
        let mapping_changed = !deep && devices.prepare_dma(mem)?;
        let tail = devices.advance_rounds(held, 1, Some(mem), |d, now| {
            cursor.quanta = now;
            cursor.sequence += 1;
            for (pin, old) in &mut scheduler.pads {
                let level = d.pad_level(*pin).unwrap();
                if level != *old {
                    *old = level;
                    if let Some(obs) = &mut scheduler.observer {
                        obs(cursor, Event::Pad { pin: *pin, level });
                    }
                }
            }
        });
        if let Some(d) = devices.ulp_fault {
            return Err(format!("ULP-FSM stopped: {d}"));
        }
        if let Some(d) = &devices.gdma.diagnostic {
            return Err(format!("unsupported GDMA transport: {d:?}"));
        }
        let nor_changed = devices.complete_nor(mem);
        let after = devices.tx_levels();
        drop(devices);
        scheduler.state.sequence = cursor.sequence;
        if self.dirty.replace(false) || mapping_changed || nor_changed {
            self.invalidate_code();
        }
        for port in 0..3 {
            if (before ^ after) & (1 << port) != 0 {
                self.record(Event::UartTx {
                    port,
                    high: after & (1 << port) != 0,
                });
            }
        }
        self.sample_lines();
        let deep_reset = tail != 0
            && self
                .devices
                .borrow()
                .rtc
                .pending
                .iter()
                .any(|r| !matches!(r, crate::chip::esp32s3::reset::Reset::Cpu { .. }));
        self.deliver_reset()?;
        if tail != 0 {
            let mut d = self.devices.borrow_mut();
            // Rejection returns to the original clock, a wake returns to XTAL.
            let elapsed = if deep_reset {
                d.system.tree.wake_tail(tail)
            } else {
                d.system.tree.partial(tail)
            };
            let held = d.system.lines(&d.rtc).map(|l| l != CoreLine::Runnable);
            d.advance_digital(
                held,
                elapsed,
                Some(&mut self.cores[self.bus_owner].cpu.mem),
                |_, _| {},
            );
        }
        self.open_slots();
        Ok(())
    }
    fn open_slots(&mut self) {
        self.sample_watched_pads();
        for (i, vm) in self.cores.iter_mut().enumerate() {
            if self.lines[i] == CoreLine::Runnable {
                self.core_clocks[i].tick(&mut vm.cpu);
            }
        }
        let s = &mut self.scheduler.state;
        s.next = s
            .cuts
            .remove(&s.cycle)
            .map_or(s.default_first, First::index);
        s.remaining = 2;
    }
    pub(in crate::chip::esp32s3) fn slot(&mut self) -> Result<Option<u32>, String> {
        self.sample_lines();
        self.deliver_reset()?;
        let i = self.scheduler.state.next;
        if !self.bus_guard && self.devices.borrow().pms.programmed {
            self.set_bus_guard(true);
        }
        self.execute_slot(i)
            .map_err(|e| format!("{e} at {:?}", self.cursor()))?;
        if self.debug.hit.is_some() {
            return Ok(None);
        }
        // A guest reset strobe can clear the core's last-PC latch below.
        let retired = self.retired[i].map(|pc| pc as u32);
        self.deliver_reset()?;
        self.sample_lines();
        self.sample_watched_pads();
        self.scheduler.state.next ^= 1;
        self.scheduler.state.remaining -= 1;
        Ok(retired)
    }
    pub(in crate::chip::esp32s3) fn set_bus_guard(&mut self, enabled: bool) {
        self.bus_guard = enabled;
        self.instrument_bus(enabled);
    }
    fn instrument_bus(&mut self, enabled: bool) {
        if enabled != self.bus_instrumented {
            for vm in &mut self.cores {
                xtensa::regions::set_bus_guard(vm, enabled);
            }
            for p in &self.batch {
                p.set_relaxed_bus_guard(enabled);
            }
            self.bus_instrumented = enabled;
            self.invalidate_code();
        }
    }
    pub fn run_budget(&mut self, cycles: u64, instructions: u64) -> Result<Progress, String> {
        self.run_watched(cycles, instructions, false, &Watch::default(), |_, _, _| {
            Ok(false)
        })
    }
    /// Stop immediately after a committed instruction, including between CPU
    /// slots. The completion predicate also sees precise post-store state.
    pub fn run_until(
        &mut self,
        cycles: u64,
        instructions: u64,
        fast_idle: bool,
        mut stop: impl FnMut(&mut Self, usize, u32) -> Result<bool, String>,
    ) -> Result<Progress, String> {
        self.run_inner(cycles, instructions, fast_idle, None, &mut stop)
    }
    pub fn run_watched(
        &mut self,
        cycles: u64,
        instructions: u64,
        fast_idle: bool,
        sites: &Watch,
        mut stop: impl FnMut(&mut Self, usize, u32) -> Result<bool, String>,
    ) -> Result<Progress, String> {
        if self.scheduler.mode.native() && cycles > 1 {
            self.install_watch(sites);
        }
        self.run_inner(cycles, instructions, fast_idle, Some(sites), &mut stop)
    }
    fn install_watch(&mut self, watch: &Watch) {
        for (i, requested) in watch.sites.iter().enumerate() {
            let old = &mut self.scheduler.native_sites[i];
            if old == requested {
                continue;
            }
            for &pc in old.iter() {
                if executable(pc.into(), self.mask_rom) && requested.binary_search(&pc).is_err() {
                    self.cores[i].remove_breakpoint(pc.into());
                }
            }
            for &pc in requested {
                if executable(pc.into(), self.mask_rom) && old.binary_search(&pc).is_err() {
                    self.cores[i].add_breakpoint(pc.into());
                }
            }
            old.clone_from(requested);
        }
    }
    fn run_inner(
        &mut self,
        cycles: u64,
        instructions: u64,
        fast_idle: bool,
        sites: Option<&Watch>,
        stop: &mut impl FnMut(&mut Self, usize, u32) -> Result<bool, String>,
    ) -> Result<Progress, String> {
        let mut p = Progress::default();
        if cycles == 0 || instructions == 0 {
            return Ok(p);
        }
        if let Some(d) = self.model_stop() {
            return Err(format!("model stopped at {d:?}"));
        }
        self.debug.bypass = self.debug.hit.take();
        while p.cycles < cycles && p.retired < instructions {
            if self.scheduler.state.remaining == 0 {
                if fast_idle && self.debug.inputs.is_empty() && self.debug.unsampled.is_empty() {
                    let skipped = self.skip_idle(cycles - p.cycles);
                    p.cycles += skipped;
                    p.skipped += skipped;
                }
                if self.scheduler.mode != ExecutionMode::Scalar
                    && self.scheduler.state.cycle >= self.scheduler.retry_at
                    && self.debug.breakpoints.is_empty()
                    && self.time_first_lift.is_none()
                    && self.debug.unsampled.is_empty()
                {
                    if let Some(w) = sites {
                        let t = self.scheduler.profiling.then(std::time::Instant::now);
                        let attempt = self.try_batch::<false>(
                            cycles - p.cycles,
                            instructions - p.retired,
                            w,
                        )?;
                        if let Some(t) = t {
                            self.scheduler.stats.profile_ns
                                [attempt.map_or(0, |(k, r)| if r > k + 1 { 2 } else { 1 })] +=
                                t.elapsed().as_nanos() as u64;
                        }
                        match attempt {
                            Ok((k, retired)) => {
                                p.cycles += k;
                                if self.debug.hit.is_some() {
                                    break;
                                }
                                p.retired += retired;
                                continue;
                            }
                            Err(reason) => {
                                *self.scheduler.stats.fallback.entry(reason).or_default() += 1
                            }
                        }
                    }
                }
                let t = self.profile_start();
                self.begin_cycle()?;
                self.profile_end(0, t);
            }
            let core = self.scheduler.state.next;
            let retired = self.slot()?;
            if self.debug.hit.is_some() {
                break;
            }
            p.retired += u64::from(retired.is_some());
            p.cycles += u64::from(self.scheduler.state.remaining == 0);
            if let Some(pc) = retired {
                if sites.is_none_or(|w| w.contains(core, pc)) {
                    let t = self.profile_start();
                    let done = stop(self, core, pc)?;
                    self.profile_end(3, t);
                    if done {
                        break;
                    }
                    if let Some(watch) = sites.filter(|_| self.scheduler.mode.native()) {
                        self.install_watch(watch);
                    }
                }
            }
        }
        Ok(p)
    }
    pub(in crate::chip::esp32s3) fn try_batch<const ATTACHED: bool>(
        &mut self,
        cycles: u64,
        ins: u64,
        watch: &Watch,
    ) -> Result<Result<(u64, u64), &'static str>, String> {
        if cycles < 2 || ins < 2 {
            return Ok(Err("budget"));
        }
        if self.scheduler.observer.is_some() && !self.scheduler.transitions_only {
            return Ok(Err("retirement observer"));
        }
        let runnable = self.lines.map(|l| l == CoreLine::Runnable);
        let awake = std::array::from_fn::<_, 2, _>(|i| {
            runnable[i] && !self.core_clocks[i].asleep(&self.cores[i].cpu)
        });
        let count = awake.iter().filter(|&&a| a).count() as u64;
        if count == 0 {
            return Ok(Err("idle"));
        }
        let first = self.scheduler.state.default_first;
        let budget = cycles
            .min((ins - u64::from(!awake[first ^ 1])) / count)
            .min(16_777_216);
        if count == 2 && self.scheduler.mode == ExecutionMode::Relaxed {
            if let Some(i) = (0..2).find(|&i| !self.batch[i].native_candidate(&self.cores[i])) {
                self.native_fence("opcode or address", i);
                return Ok(Err("native fence"));
            }
        }
        let burst = if !ATTACHED
            && self.scheduler.mode.native()
            && self.scheduler.pads.is_empty()
            && !self.dirty.get()
            && self.debug.prepared.is_none()
        {
            self.devices
                .borrow()
                .private_tx_burst(&self.cores[self.bus_owner].cpu.mem)
        } else {
            None
        };
        let mut poll_bounds = [None; 2];
        if self.scheduler.mode != ExecutionMode::Scalar
            && !self.dirty.get()
            && self.debug.prepared.is_none()
            && (self.scheduler.mode == ExecutionMode::Relaxed && count == 2
                || (0..2).all(|i| !awake[i] || self.batch[i].shapes.available()))
        {
            // A whole period returns to the same PC. The bounded interpreter
            // suffix below materializes every live temporary at the final phase.
            let mut cap = Some(budget);
            for (i, bound) in poll_bounds
                .iter_mut()
                .enumerate()
                .filter(|(i, _)| awake[*i])
            {
                if self.batch[i].shapes.available() {
                    *bound = self.poll_bound(i, watch, budget);
                }
                cap = cap.zip(*bound).map(|(a, b)| a.min(b));
                if cap.is_none() && self.scheduler.mode != ExecutionMode::Relaxed {
                    break;
                }
            }
            let min = if self.scheduler.mode == ExecutionMode::Relaxed && count == 2 {
                2
            } else {
                12
            };
            if let Some(cap) = cap.filter(|&n| n >= min) {
                if let Ok((distance, levels)) =
                    self.quiet_bound(runnable, cap.saturating_add(1), !ATTACHED, burst)
                {
                    let k = cap.min(distance - 1);
                    if k >= min {
                        self.poll_chunk(first, k, runnable, awake, levels)?;
                        self.record_tx_grant(burst, k);
                        return Ok(Ok((k, count * k)));
                    }
                }
            }
        }
        // An instruction budget can expire before an inactive second slot.
        if count == 1 && self.scheduler.mode.native() {
            let i = usize::from(awake[1]);
            if !executable(self.cores[i].cpu.read_pc(), self.mask_rom)
                || watch.contains(i, self.cores[i].cpu.read_pc() as u32)
                || self.dirty.get()
            {
                return Ok(Err("watch or invalidation"));
            }
            let cap = cycles.min(ins - u64::from(!awake[first ^ 1])).min(16384);
            if burst.is_some() && !self.bus_instrumented {
                // Relift any native blocks whose SRAM/MMIO address guards
                // were elided before the first private DMA transfer.
                self.instrument_bus(true);
            }
            let (distance, levels) = match self.quiet_bound(runnable, cap + 1, !ATTACHED, burst) {
                Ok(x) => x,
                Err(e) => return Ok(Err(e)),
            };
            let k = cap.min(distance - 1);
            if k < 2 {
                return Ok(Err("time or cut"));
            }
            self.retry_proofs();
            return self.single_chunk(i, k, runnable, levels, burst);
        }
        if self.scheduler.mode == ExecutionMode::Relaxed {
            if let Some((k, seq)) = self.relaxed_native(
                first,
                budget.min(QUANTUM),
                watch,
                poll_bounds,
                !ATTACHED,
                burst,
            )? {
                self.record_tx_grant(burst, k);
                let s = &mut self.scheduler.state;
                s.cycle += k;
                s.sequence = 2 + seq;
                s.next = first;
                *self.scheduler.stats.dual.entry(k as usize).or_default() += 1;
                self.scheduler.dual_misses = self.scheduler.dual_misses.saturating_sub(k as u32);
                return Ok(Ok((k, 2 * k)));
            }
            self.scheduler.dual_misses += 1;
            if self.scheduler.dual_misses >= 128 {
                self.scheduler.dual_misses = 112;
                self.scheduler.retry_at =
                    self.scheduler.state.cycle.saturating_add(budget.min(256));
            }
            return Ok(Err("native fence"));
        }
        self.prefix_chunk::<MAX, ATTACHED>(budget, watch, awake, runnable, first, count)
    }
    fn prefix_chunk<const N: usize, const ATTACHED: bool>(
        &mut self,
        budget: u64,
        watch: &Watch,
        awake: [bool; 2],
        runnable: [bool; 2],
        first: usize,
        count: u64,
    ) -> Result<Result<(u64, u64), &'static str>, String> {
        let mut k = budget.min(N as u64);
        if k < 2 {
            return Ok(Err("budget"));
        }
        let mut pcs = [[0; N]; 2];
        let mut bounds = [None; 2];
        for i in [first, first ^ 1] {
            if awake[i] {
                let (n, reason) = if self.scheduler.mode == ExecutionMode::Fast {
                    self.dual_prefix(i, watch, &mut pcs[i][..k as usize])
                } else {
                    self.prefix(i, count == 1, watch, &mut pcs[i][..k as usize])
                };
                if n < 2 {
                    if self.scheduler.mode.native() {
                        self.scheduler.dual_misses = (self.scheduler.dual_misses + 1).min(128);
                        if self.scheduler.dual_misses >= 128 {
                            // Re-probe a window, not a single PC sampled at a
                            // fixed stride. Otherwise a polling loop can hide
                            // its commuting phase forever. Don't suppress
                            // opportunities beyond this caller's cycle budget.
                            self.scheduler.dual_misses = 112;
                            self.scheduler.retry_at =
                                self.scheduler.state.cycle.saturating_add(budget.min(256));
                        }
                    }
                    return Ok(Err(reason));
                }
                if n < k as usize {
                    bounds[i] = Some(reason);
                }
                k = n as u64;
            }
        }
        // Only a lone bounded interpreter can reuse the horizon. Its whitelist
        // cannot alter interrupt masks, clocks or external event scheduling.
        // Re-check every successor on live registers; never predict a branch.
        let chain = !ATTACHED
            && self.scheduler.mode == ExecutionMode::BoundedBatch
            && count == 1
            && runnable == awake
            && self.scheduler.observer.is_none()
            && self.scheduler.pads.is_empty()
            && self.debug.prepared.is_none()
            && !self.dirty.get();
        let limit = if chain { budget.min(N as u64) } else { k };
        let (distance, levels) = match self.quiet_bound(runnable, limit + 1, !ATTACHED, None) {
            Ok(x) => x,
            Err(reason) => return Ok(Err(reason)),
        };
        if distance <= 2 {
            return Ok(Err("time or cut"));
        }
        if k >= distance {
            *self.scheduler.stats.sync.entry("time or cut").or_default() += 1;
            k = distance - 1;
        }
        if self.scheduler.mode.native() {
            // Credit the scalar rounds eliminated by this proof.
            self.scheduler.dual_misses = self
                .scheduler
                .dual_misses
                .saturating_sub((k as u32 - 1) * 2);
        }
        for reason in bounds.into_iter().flatten() {
            *self.scheduler.stats.sync.entry(reason).or_default() += 1;
        }
        let end = limit.min(distance - 1);
        let mut done = 0;
        loop {
            self.run_prefix::<N, ATTACHED>(k, runnable, awake, levels, &pcs)?;
            done += k;
            if done == end || self.debug.hit.is_some() || self.debug.diagnostic.is_some() {
                break;
            }
            let i = usize::from(awake[1]);
            if self.batch[i]
                .shapes
                .contains(self.cores[i].cpu.read_pc() as u32)
            {
                break; // give the loop proof a fresh, potentially much longer grant
            }
            let left = (end - done) as usize;
            let (n, _) = self.prefix(i, true, watch, &mut pcs[i][..left]);
            if n == 0 {
                break;
            }
            k = n as u64;
        }
        Ok(Ok((done, done * count)))
    }
    fn run_prefix<const N: usize, const ATTACHED: bool>(
        &mut self,
        k: u64,
        runnable: [bool; 2],
        awake: [bool; 2],
        levels: [u32; 2],
        pcs: &[[u32; N]; 2],
    ) -> Result<(), String> {
        let first = self.scheduler.state.default_first;
        let count = u64::from(awake[0]) + u64::from(awake[1]);
        let t = self.profile_start();
        let bus_sequence = {
            let mut d = self.devices.borrow_mut();
            d.set_fast_spi_runtime_ok(self.scheduler.pads.is_empty());
            d.advance_grant(runnable.map(|v| !v), k, None)
        };
        self.profile_end(0, t);
        self.retired = [None; 2];
        for i in [first, first ^ 1] {
            if !runnable[i] {
                continue;
            }
            self.select_bus(i);
            self.devices.borrow_mut().select_initiator(i);
            let vm_time = self.profile_start();
            let vm = &mut self.cores[i];
            self.core_clocks[i].skip_quiet(&mut vm.cpu, k);
            let irq = self.core_clocks[i].sample_irq(&mut vm.cpu, levels[i]);
            if !awake[i] {
                debug_assert_eq!(irq, None);
                continue;
            }
            debug_assert_eq!(irq, Some(0));
            let start = vm.cpu.icount();
            let compile_start = self
                .scheduler
                .profiling
                .then(|| (std::time::Instant::now(), vm.compiled_blocks));
            // try_batch already excludes retirement observers. A transition
            // observer is compatible with this same quiet, single-core grant.
            let direct = if !ATTACHED
                && self.scheduler.mode == ExecutionMode::BoundedBatch
                && count == 1
                && runnable == awake
                && self.scheduler.pads.is_empty()
                && self.debug.prepared.is_none()
                && self.debug.breakpoints.is_empty()
                && !self.dirty.get()
                && !self.devices.borrow().pms.programmed
            {
                self.batch[i].execute_prefix(
                    vm,
                    &pcs[i][..k as usize],
                    &mut self.scheduler.stats,
                )?
            } else {
                0
            };
            let exit = if direct == k {
                VmExit::InstructionLimit
            } else {
                vm.step(k - direct)
            };
            if let Some((t, count)) = compile_start {
                if count != vm.compiled_blocks {
                    self.scheduler.stats.compiling_dispatch_ns += t.elapsed().as_nanos() as u64;
                }
            }
            if exit != VmExit::InstructionLimit
                || vm.cpu.icount() != start + k
                || xtensa::took_precise_trap(vm)
                || self.dirty.get()
            {
                return Err(format!(
                    "batch proof violated core{i} pc={:#x} k={k}: {exit:?}",
                    pcs[i][0]
                ));
            }
            self.profile_end(1, vm_time);
            let last = pcs[i][k as usize - 1];
            self.committed[i] += k;
            self.retired[i] = Some(last.into());
            self.devices.borrow_mut().assist.retired(i, last);
        }
        let s = &mut self.scheduler.state;
        s.cycle += k;
        s.sequence = bus_sequence + count;
        s.next = first;
        let hist = if count == 1 {
            &mut self.scheduler.stats.single
        } else {
            &mut self.scheduler.stats.dual
        };
        *hist.entry(k as usize).or_default() += 1;
        Ok(())
    }
    fn poll_chunk(
        &mut self,
        first: usize,
        k: u64,
        runnable: [bool; 2],
        awake: [bool; 2],
        levels: [u32; 2],
    ) -> Result<(), String> {
        self.scheduler.dual_misses = 0;
        let bus_sequence = {
            let mut d = self.devices.borrow_mut();
            d.set_fast_spi_runtime_ok(self.scheduler.pads.is_empty());
            d.advance_grant(
                runnable.map(|v| !v),
                k,
                Some(&mut self.cores[self.bus_owner].cpu.mem),
            )
        };
        self.retired = [None; 2];
        for i in [first, first ^ 1] {
            if !runnable[i] {
                continue;
            }
            self.select_bus(i);
            self.devices.borrow_mut().select_initiator(i);
            let vm = &mut self.cores[i];
            let irq = self.core_clocks[i].sample_irq(&mut vm.cpu, levels[i]);
            if !awake[i] {
                debug_assert!(irq.is_none());
                self.core_clocks[i].skip_quiet(&mut vm.cpu, k);
                continue;
            }
            debug_assert_eq!(irq, Some(0));
            let direct = if !runnable[i ^ 1] {
                self.batch[i].commit_poll(vm, k, Some(&self.devices.borrow()))
            } else if self.scheduler.mode == ExecutionMode::Relaxed
                && awake == [true; 2]
                && self.batch[i].pure_companion(vm)
            {
                Some(
                    self.batch[i]
                        .commit_companion(vm, k)
                        .ok_or("lost validated polling operand")?,
                )
            } else {
                None
            };
            if let Some(last) = direct {
                self.scheduler.stats.poll_skipped_instructions += k;
                self.core_clocks[i].skip_quiet(&mut vm.cpu, k);
                self.committed[i] += k;
                self.retired[i] = Some(last);
                self.devices.borrow_mut().assist.retired(i, last as u32);
                continue;
            }
            let skipped = self.batch[i].skip_poll_periods(vm, k);
            let tail = k - skipped;
            self.core_clocks[i].skip_quiet(&mut vm.cpu, skipped);
            vm.cpu.icount += skipped;
            self.scheduler.stats.poll_skipped_instructions += skipped;
            let last_pc = if vm.enable_jit {
                let start = vm.cpu.icount();
                self.chunk.start_preadvanced(i, start, tail);
                let exit = vm.step(tail);
                let state = self.chunk.finish_run(vm, self.marker_stores[i]);
                if exit != VmExit::InstructionLimit
                    || vm.cpu.icount() - start != tail
                    || state.markers != tail
                    || xtensa::took_precise_trap(vm)
                    || self.dirty.get()
                {
                    return Err(format!(
                        "invalid polling certificate: core{i}, k={k}, pc={:#x}, {exit:?}",
                        vm.cpu.read_pc()
                    ));
                }
                self.core_clocks[i].skip_quiet(&mut vm.cpu, state.remaining_ticks(tail));
                state.last
            } else {
                // Non-JIT interpreter path (e.g. WASI BoundedBatch): step the short
                // bounded suffix directly without requiring Native chunk hooks.
                let mut last = vm.cpu.read_pc();
                for _ in 0..tail {
                    self.core_clocks[i].tick(&mut vm.cpu);
                    last = vm.cpu.read_pc();
                    let exit = vm.step(1);
                    if exit != VmExit::InstructionLimit
                        || xtensa::took_precise_trap(vm)
                        || self.dirty.get()
                    {
                        return Err(format!(
                            "invalid polling certificate: core{i}, k={k}, pc={:#x}, {exit:?}",
                            vm.cpu.read_pc()
                        ));
                    }
                }
                last
            };
            self.committed[i] += k;
            self.retired[i] = Some(last_pc);
            self.devices.borrow_mut().assist.retired(i, last_pc as u32);
        }
        let s = &mut self.scheduler.state;
        s.cycle += k;
        s.sequence = bus_sequence + u64::from(awake[0]) + u64::from(awake[1]);
        s.next = first;
        let hist = if awake == [true; 2] {
            &mut self.scheduler.stats.dual
        } else {
            &mut self.scheduler.stats.single
        };
        *hist.entry(k as usize).or_default() += 1;
        Ok(())
    }
    fn record_tx_grant(&mut self, burst: Option<TxBurst>, n: u64) {
        if burst.is_some() {
            self.scheduler.stats.tx_burst_cycles += n;
            self.scheduler.stats.tx_burst_grants += 1;
        }
    }
    fn single_chunk(
        &mut self,
        i: usize,
        k: u64,
        runnable: [bool; 2],
        levels: [u32; 2],
        burst: Option<TxBurst>,
    ) -> Result<Result<(u64, u64), &'static str>, String> {
        let first = self.scheduler.state.default_first;
        let peer = i ^ 1;
        self.select_bus(i);
        // stable_mapping was checked for every runnable initiator.
        self.devices.borrow_mut().select_initiator(i);
        let vm = &mut self.cores[i];
        let irq = self.core_clocks[i].sample_irq(&mut vm.cpu, levels[i]);
        debug_assert_eq!(irq, Some(0));
        let raw = vm.cpu.icount();
        self.chunk.start(i, raw, k, runnable);
        self.chunk.protect_tx(burst.map(|b| b.window));
        let compile_start = self
            .scheduler
            .profiling
            .then(|| (std::time::Instant::now(), vm.compiled_blocks));
        #[cfg(feature = "jit")]
        let hits = vm.jit.jit_hit;
        let exit = vm.step(k);
        let mut chunk = self.chunk.finish_run(vm, self.marker_stores[i]);
        let delta = vm.cpu.icount() - raw;
        if delta != chunk.markers || delta > k {
            return Err(format!(
                "inconsistent fast markers: raw={delta} markers={} k={k} pc={:#x} exit={exit:?}",
                chunk.markers,
                vm.cpu.read_pc()
            ));
        }
        // Short or interrupted grants (including MMIO exits) do not pay for
        // a linking pass. Only consider sustained dispatch after a full grant.
        #[cfg(feature = "jit")]
        if delta >= 512
            && delta == k
            && exit == VmExit::InstructionLimit
            && vm.jit.jit_hit.wrapping_sub(hits) >= 512
            && !self.dirty.get()
        {
            xtensa::jit::link_hot_loop(vm);
        }
        if let Some((t, count)) = compile_start {
            if count != vm.compiled_blocks {
                self.scheduler.stats.compiling_dispatch_ns += t.elapsed().as_nanos() as u64;
            }
        }
        // A failed translation can precede a marker. Retire only the successful
        // prefix; replay the fetch through the original diagnostic/vector path.
        let prefetch = matches!(exit, VmExit::UnhandledException(_)) && vm.cpu.block_id == u64::MAX;
        if prefetch {
            vm.cpu.exception.clear();
        }
        if delta == 0 {
            return Ok(Err("stopped fetch"));
        }
        let n = delta;
        let pc = chunk.last;
        let prior = n - 1;
        let mut d = self.devices.borrow_mut();
        d.set_fast_spi_runtime_ok(self.scheduler.pads.is_empty());
        chunk.settle_bus(&mut d, n, Some(&mut vm.cpu.mem));
        drop(d);
        self.core_clocks[i].skip_quiet(&mut vm.cpu, chunk.remaining_ticks(n));
        if runnable[peer] {
            self.core_clocks[peer].skip_quiet(&mut self.cores[peer].cpu, n);
            if n > 1 || peer == first {
                let irq =
                    self.core_clocks[peer].sample_irq(&mut self.cores[peer].cpu, levels[peer]);
                debug_assert!(irq.is_none());
            }
        }
        // Recreate the cursor immediately before the final slot. It can fault,
        // reset, or release a peer which must still get its slot this round.
        self.retired = [None; 2];
        self.committed[i] += prior;
        let s = &mut self.scheduler.state;
        s.cycle += n;
        s.sequence = chunk.bus_sequence;
        s.remaining = if first == i { 2 } else { 1 };
        s.next = i;
        let exit = if prefetch || exit == VmExit::Breakpoint {
            VmExit::InstructionLimit
        } else {
            exit
        };
        self.finish_instruction(i, pc, exit)
            .map_err(|e| format!("{e} at {:?}", self.cursor()))?;
        let retired = prior + u64::from(self.retired[i].is_some());
        self.deliver_reset()?;
        self.sample_lines();
        self.sample_watched_pads();
        let s = &mut self.scheduler.state;
        s.remaining -= 1;
        s.next ^= 1;
        *self.scheduler.stats.single.entry(n as usize).or_default() += 1;
        if s.remaining != 0
            && self.lines[peer] != CoreLine::Runnable
            && (self.bus_guard || !self.devices.borrow().pms.programmed)
        {
            s.next ^= 1;
            s.remaining = 0;
        }
        let cycles = n - u64::from(s.remaining != 0);
        self.record_tx_grant(burst, n);
        Ok(Ok((cycles, retired)))
    }
    pub fn round(&mut self) -> Result<(), String> {
        self.run_budget(1, u64::MAX).map(|_| ())
    }
    /// Only skip complete quiescent cycles. A pending slot, changed line,
    /// pending reset or sampled IRQ must use the scalar boundary.
    pub fn advance_idle_or_round(&mut self, budget: u64) -> Result<u64, String> {
        if budget == 0 {
            return Ok(0);
        }
        let n = self.skip_idle(budget);
        self.round()?;
        Ok(n + 1)
    }
    /// Distance to the first observable edge, inclusive. All callers leave
    /// that edge (and any pending half round) to scalar arbitration.
    pub(in crate::chip::esp32s3) fn quiet_distance(
        &self,
        runnable: [bool; 2],
        limit: u64,
    ) -> Result<(u64, [u32; 2]), &'static str> {
        self.quiet_bound(runnable, limit, false, None)
    }
    pub(super) fn quiet_bound(
        &self,
        runnable: [bool; 2],
        limit: u64,
        private_edges: bool,
        burst: Option<TxBurst>,
    ) -> Result<(u64, [u32; 2]), &'static str> {
        let d = self.devices.borrow();
        if self.lines != d.system.lines(&d.rtc)
            || d.matrix.ipc_edges != [0; 2]
            || !d.rtc.pending.is_empty()
            || (!self.bus_guard && d.pms.programmed)
        {
            return Err("control");
        }
        if !d.stable_mapping(runnable) {
            return Err("mapping");
        }
        let levels = d.runnable_levels(runnable);
        let mut distance = if private_edges && self.scheduler.pads.is_empty() {
            d.event_bound_tx(runnable.map(|v| !v), limit, true, burst)
        } else {
            d.event_distance(runnable.map(|v| !v), limit)
        };
        for (i, &live) in runnable.iter().enumerate() {
            if live {
                distance = distance.min(
                    self.core_clocks[i]
                        .event_distance(&self.cores[i].cpu, levels[i])
                        .unwrap_or(1),
                );
            }
        }
        if let Some((&cut, _)) = self.scheduler.state.cuts.first_key_value() {
            distance = distance.min(cut - self.scheduler.state.cycle);
        }
        if let Some((cycle, ..)) = self.debug.inputs.front() {
            distance = distance.min(cycle - self.scheduler.state.cycle);
        }
        Ok((distance, levels))
    }

    pub(in crate::chip::esp32s3) fn skip_idle(&mut self, budget: u64) -> u64 {
        if !self.debug.inputs.is_empty() || self.scheduler.state.remaining != 0 || budget < 2 {
            return 0;
        }
        let runnable = self.lines.map(|l| l == CoreLine::Runnable);
        if (0..2).any(|i| runnable[i] && !self.core_clocks[i].asleep(&self.cores[i].cpu)) {
            return 0;
        }
        let Ok((distance, levels)) = self.quiet_distance(runnable, budget.min(64_000_000)) else {
            return 0;
        };
        let k = distance - 1;
        if k != 0 {
            self.devices
                .borrow_mut()
                .advance_quiet(runnable.map(|v| !v), k);
            let first = self.scheduler.state.default_first;
            for i in [first, first ^ 1] {
                if runnable[i] {
                    self.select_bus(i);
                    self.devices.borrow_mut().select_initiator(i);
                    let cpu = &mut self.cores[i].cpu;
                    self.core_clocks[i].skip_quiet(cpu, k);
                    let irq = self.core_clocks[i].sample_irq(cpu, levels[i]);
                    debug_assert_eq!(irq, None);
                }
            }
            self.retired = [None; 2];
            self.scheduler.state.sequence = 0;
            self.scheduler.state.next = first;
            self.scheduler.state.cycle += k;
        }
        k
    }
}

impl Arbitration {
    pub(in crate::chip::esp32s3) fn next_core(&self) -> Option<usize> {
        (self.remaining != 0).then_some(self.next)
    }
    pub(in crate::chip::esp32s3) fn valid(&self, sig: &Signature) -> bool {
        self.next < 2
            && self.remaining <= 2
            && self.default_first == sig.default_first
            && self.policy == sig.cuts
            && self.cuts.iter().map(|(c, f)| (*c, *f)).eq(self
                .policy
                .iter()
                .copied()
                .filter(|(c, _)| *c > self.cycle))
    }
}
