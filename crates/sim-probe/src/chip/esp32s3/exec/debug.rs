//! Synchronous native debugger. Between calls the whole machine is paused;
//! no host thread, device or clock continues in the background.
use crate::chip::esp32s3::*;
use crate::fabric::digital::Drive;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreState {
    Runnable,
    Waiti,
    ResetHeld,
    Stalled,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreView {
    pub core_id: usize,
    pub pc: u32,
    pub cursor: Cursor,
    pub state: CoreState,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Fetch,
    Read,
    Write,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cause {
    GuestVector(u32),
    WindowVector(u32),
    UnmappedMemory,
    UnimplementedMmio,
    Peripheral(&'static str),
    UnimplementedInstruction,
    UnimplementedPie { mnemonic: String, bytes: Vec<u8> },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub core_id: usize,
    pub pc: u32,
    pub quanta: u64,
    pub cycle: u64,
    pub phase: Phase,
    pub sequence: u64,
    pub access: Option<Access>,
    pub addr: Option<u32>,
    pub width: Option<usize>,
    pub cause: Cause,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DebugStop {
    Retired,
    Budget,
    Cancelled,
    Blocked(CoreState),
    Breakpoint { core_id: usize, pc: u32 },
    Diagnostic(Diagnostic),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepReport {
    pub stop: DebugStop,
    pub retired: [u64; 2],
    pub before: Cursor,
    pub after: Cursor,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::chip::esp32s3) struct DebugState {
    // Resolved levels at the last committed sample, before direct host drives.
    // Restore these baselines, not the source's list of subscriptions.
    pub(in crate::chip::esp32s3) unsampled: BTreeMap<usize, crate::fabric::digital::Level>,
    pub(in crate::chip::esp32s3) breakpoints: BTreeSet<(usize, u32)>,
    pub(in crate::chip::esp32s3) hit: Option<(usize, u32)>,
    pub(in crate::chip::esp32s3) prepared: Option<usize>,
    pub(in crate::chip::esp32s3) bypass: Option<(usize, u32)>,
    pub(in crate::chip::esp32s3) diagnostic: Option<Diagnostic>,
    pub(in crate::chip::esp32s3) inputs: VecDeque<(u64, u64, usize, Drive)>,
    pub(in crate::chip::esp32s3) delivered: u64,
    next_input: u64,
}
/// Recover the decoded access size on VM faults which did not enter the
/// MMIO port (an unmapped Flash page, for example). Never read guest memory.
pub(in crate::chip::esp32s3) fn instruction_width(
    vm: &Vm,
    pc: u64,
    access: Access,
) -> Option<usize> {
    let group = vm.get_block_info(pc)?;
    let mut at = None;
    for (_, block) in group.blocks() {
        for inst in &block.pcode.instructions {
            match inst.op {
                pcode::Op::InstructionMarker => {
                    at = Some(inst.inputs.first().as_u64());
                    if at == Some(pc) && access == Access::Fetch {
                        return Some(inst.inputs.second().as_u64() as usize);
                    }
                }
                pcode::Op::Load(pcode::RAM_SPACE) if at == Some(pc) && access == Access::Read => {
                    return Some(inst.output.size as usize)
                }
                pcode::Op::Store(pcode::RAM_SPACE) if at == Some(pc) && access == Access::Write => {
                    return Some(inst.inputs.second().size() as usize)
                }
                pcode::Op::PcodeOp(op)
                    if at == Some(pc)
                        && (access == Access::Read
                            && Some(op) == vm.cpu.arch.sleigh.get_userop("s3Load128")
                            || access == Access::Write
                                && Some(op) == vm.cpu.arch.sleigh.get_userop("s3Store128")) =>
                {
                    return Some(16)
                }
                _ => (),
            }
        }
    }
    None
}
impl DebugState {
    pub(in crate::chip::esp32s3) fn valid(&self, cycle: u64, next: Option<usize>) -> bool {
        let mut last = cycle;
        self.breakpoints.iter().all(|(i, _)| *i < 2)
            && self.unsampled.keys().copied().all(pads::Pads::valid)
            && self.prepared == self.hit.map(|h| h.0)
            && self.prepared.is_none_or(|i| Some(i) == next)
            && self.next_input.checked_sub(self.delivered) == Some(self.inputs.len() as u64)
            && self
                .inputs
                .iter()
                .enumerate()
                .all(|(i, &(when, seq, pin, _))| {
                    let ok = when > cycle
                        && when >= last
                        && seq == self.delivered + i as u64
                        && pads::Pads::valid(pin);
                    last = when;
                    ok
                })
    }
}
impl RamMachine {
    pub fn pause(&self) -> Cursor {
        self.cursor()
    }
    pub fn cores(&self) -> [CoreView; 2] {
        let sleeping = self.sleeping();
        std::array::from_fn(|i| CoreView {
            core_id: i,
            pc: self.cores[i].cpu.read_pc() as u32,
            cursor: self.cursor(),
            state: match self.lines[i] {
                reset::CoreLine::ResetHeld => CoreState::ResetHeld,
                reset::CoreLine::Stalled => CoreState::Stalled,
                _ if sleeping[i] => CoreState::Waiti,
                _ => CoreState::Runnable,
            },
        })
    }
    pub fn read_regs(&self, core: usize) -> Result<(CoreView, BTreeMap<String, u32>), String> {
        let vm = self.cores.get(core).ok_or("invalid core_id")?;
        Ok((self.cores()[core].clone(), xtensa::debug::read(&vm.cpu)))
    }
    pub fn write_regs(&mut self, core: usize, updates: &[(&str, u32)]) -> Result<CoreView, String> {
        let vm = self.cores.get_mut(core).ok_or("invalid core_id")?;
        xtensa::debug::write(&mut vm.cpu, updates)?;
        if updates
            .iter()
            .any(|(name, _)| *name == "CPENABLE" || *name == "PC")
        {
            vm.cpu.block_id = u64::MAX;
            vm.cpu.block_offset = 0;
        }
        self.batch[core].clear_operands();
        Ok(self.cores()[core].clone())
    }
    pub(crate) fn gdb_register(&self, core: usize, n: usize) -> u128 {
        xtensa::debug::gdb::read(&self.cores[core].cpu, n)
    }
    pub(crate) fn set_gdb_register(&mut self, core: usize, n: usize, v: u128) {
        let vm = &mut self.cores[core];
        xtensa::debug::gdb::write(&mut vm.cpu, n, v);
        vm.cpu.block_id = u64::MAX;
        vm.cpu.block_offset = 0;
        self.batch[core].clear_operands();
    }

    /// Write only internal RAM. Both cores share the bus owner's backing pages,
    /// including the IRAM/DRAM alias. Never dispatch a debugger store to MMIO.
    pub fn poke(&mut self, core: usize, addr: u32, bytes: &[u8]) -> Result<(), String> {
        if core >= 2 {
            return Err("invalid core_id".into());
        }
        if bytes.is_empty() {
            return Ok(());
        }
        let len = u32::try_from(bytes.len()).map_err(|_| "invalid write length")?;
        if canonical(addr, len).is_none() && !rtc_ram(addr, len) {
            return Err("outside writable internal RAM".into());
        }
        let mem = &mut self.cores[self.bus_owner].cpu.mem;
        if (u64::from(addr)..u64::from(addr) + u64::from(len))
            .any(|a| mem.get_perm(a) & perm::WRITE == 0)
        {
            return Err("unwritable debug RAM".into());
        }
        mem.write_bytes(addr.into(), bytes, perm::WRITE)
            .map_err(|e| format!("debug RAM write: {e:?}"))?;
        self.invalidate_code();
        self.dirty.set(false);
        Ok(())
    }
    pub fn breakpoints(&mut self, sites: &[(usize, u32)]) -> Result<(), String> {
        if sites.iter().any(|(i, _)| *i >= 2) {
            return Err("invalid breakpoint core_id".into());
        }
        self.debug.breakpoints = sites.iter().copied().collect();
        Ok(())
    }
    pub fn breakpoint_hit(&self) -> Option<(usize, u32)> {
        self.debug.hit
    }
    pub(in crate::chip::esp32s3) fn model_stop(&self) -> Option<Diagnostic> {
        self.debug
            .diagnostic
            .as_ref()
            .filter(|d| !matches!(d.cause, Cause::GuestVector(_) | Cause::WindowVector(_)))
            .cloned()
    }
    pub fn diagnostic(&self) -> Option<Diagnostic> {
        self.debug.diagnostic.clone()
    }
    pub(in crate::chip::esp32s3) fn diagnose(
        &mut self,
        core_id: usize,
        pc: u32,
        access: Option<Access>,
        addr: Option<u32>,
        width: Option<usize>,
        cause: Cause,
    ) {
        let Cursor {
            quanta,
            cycle,
            phase,
            sequence,
            ..
        } = self.cursor();
        self.debug.diagnostic = Some(Diagnostic {
            core_id,
            pc,
            quanta,
            cycle,
            phase,
            sequence,
            access,
            addr,
            width,
            cause,
        });
    }
    /// Queue a pin drive before the device edge of a future cycle. Ties
    /// retain acceptance order, including across checkpoints.
    pub fn queue_pad(&mut self, cycle: u64, pin: usize, drive: Drive) -> Result<u64, String> {
        if cycle <= self.cursor().cycle
            || self.debug.inputs.back().is_some_and(|x| x.0 > cycle)
            || !pads::Pads::valid(pin)
        {
            return Err("invalid input cycle or pin".into());
        }
        let seq = self.debug.next_input;
        self.debug.next_input = seq.checked_add(1).ok_or("input sequence exhausted")?;
        self.debug.inputs.push_back((cycle, seq, pin, drive));
        Ok(seq)
    }
    pub fn input_cursor(&self) -> (u64, u64) {
        (self.debug.delivered, self.debug.next_input)
    }
    pub(in crate::chip::esp32s3) fn deliver_inputs(&mut self) {
        while self
            .debug
            .inputs
            .front()
            .is_some_and(|x| x.0 == self.scheduler.state.cycle)
        {
            let (_, _, pin, drive) = self.debug.inputs.pop_front().unwrap();
            let last = self
                .debug
                .inputs
                .front()
                .is_none_or(|x| x.0 != self.scheduler.state.cycle);
            self.devices.borrow_mut().drive_grouped(pin, drive, last);
            self.debug.delivered += 1;
        }
    }
    pub fn page_generations(&self) -> Vec<u64> {
        self.pages.borrow().clone()
    }
    pub fn peek<const N: usize>(&self, core: usize, addr: u32) -> Result<[u8; N], String> {
        if core >= 2 {
            return Err("invalid core_id".into());
        }
        if (0x60000000..0x60100000).contains(&addr) && !rtc_ram(addr, N as u32) {
            if N != 4 || addr & 3 != 0 {
                return Err("MMIO peek requires an aligned word".into());
            }
            if usb_otg::handles(addr.into())
                && self
                    .devices
                    .borrow()
                    .pms
                    .denied(core, addr, 4, 28)
                    .is_some()
            {
                return Err("USB OTG peek denied".into());
            }
            if u64::from(addr) >> 12 == sdmmc::BASE >> 12
                && self
                    .devices
                    .borrow()
                    .pms
                    .denied(core, addr, 4, 28)
                    .is_some()
            {
                return Err("SDMMC peek denied".into());
            }
            let v = self
                .devices
                .borrow()
                .peek(addr.into())
                .ok_or_else(|| format!("unknown MMIO peek {addr:#x}"))?;
            let mut out = [0; N];
            out.copy_from_slice(&v.to_le_bytes());
            Ok(out)
        } else {
            self.observe_for(core, addr)
        }
    }
    /// Stop at one retirement of the selected core, or an earlier debug event.
    pub fn step(&mut self, core: usize) -> Result<StepReport, String> {
        self.step_with_budget(core, Self::DEFAULT_STEP_CYCLES)
    }
    pub const DEFAULT_STEP_CYCLES: u64 = 10_000;
    pub fn step_with_budget(&mut self, core: usize, cycles: u64) -> Result<StepReport, String> {
        self.debug_run(Some(core), cycles, &Default::default())
    }
    pub fn debug_run(
        &mut self,
        core: Option<usize>,
        cycles: u64,
        cancel: &crate::runtime::CancellationToken,
    ) -> Result<StepReport, String> {
        if core.is_some_and(|i| i >= 2) {
            return Err("invalid core_id".into());
        }
        let before = self.cursor();
        let counts = self.committed;
        let mut left = cycles;
        let stop = loop {
            if left == 0 {
                break DebugStop::Budget;
            }
            if cancel.is_cancelled() {
                break DebugStop::Cancelled;
            }
            if let Some(d) = self.model_stop() {
                break DebugStop::Diagnostic(d);
            }
            if let Some(i) = core {
                let state = self.cores()[i].state;
                if matches!(state, CoreState::ResetHeld | CoreState::Stalled) {
                    break DebugStop::Blocked(state);
                }
            }
            self.debug.bypass = self.debug.hit.take();
            self.debug.diagnostic = None;
            if core.is_none()
                && self.cursor().phase == Phase::Boundary
                && left >= 2
                && self.execution_mode() != ExecutionMode::Scalar
                && self.scheduler.state.cycle >= self.scheduler.retry_at
                && self.debug.breakpoints.is_empty()
                && self.time_first_lift.is_none()
                && self.debug.unsampled.is_empty()
            {
                let watch = Watch::default();
                match self.try_batch::<false>(left.min(65536), u64::MAX, &watch) {
                    Ok(Ok((k, _))) => {
                        left -= k;
                        if let Some(d) = self.debug.diagnostic.clone() {
                            break DebugStop::Diagnostic(d);
                        }
                        if let Some((core_id, pc)) = self.debug.hit {
                            break DebugStop::Breakpoint { core_id, pc };
                        }
                        continue;
                    }
                    Ok(Err(reason)) => {
                        *self.scheduler.stats.fallback.entry(reason).or_default() += 1;
                    }
                    Err(e) => {
                        if let Some(d) = self.debug.diagnostic.clone() {
                            break DebugStop::Diagnostic(d);
                        }
                        return Err(e);
                    }
                }
            }
            if self.cursor().phase == Phase::Boundary {
                self.begin_cycle()?;
            }
            let result = self.slot();
            if let Some(d) = self.debug.diagnostic.clone() {
                break DebugStop::Diagnostic(d);
            }
            result?;
            if let Some((core_id, pc)) = self.debug.hit {
                break DebugStop::Breakpoint { core_id, pc };
            }
            if core.is_some_and(|i| self.committed[i] != counts[i]) {
                break DebugStop::Retired;
            }
            if self.cursor().phase == Phase::Boundary {
                left -= 1;
            }
        };
        Ok(StepReport {
            stop,
            before,
            after: self.cursor(),
            retired: std::array::from_fn(|i| self.committed[i] - counts[i]),
        })
    }
}
