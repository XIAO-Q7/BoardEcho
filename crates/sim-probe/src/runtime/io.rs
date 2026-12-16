//! Executor I/O adapters and DMA source-watch hooks. All model borrows are confined to a single access.
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use icicle_vm::cpu::{
    mem::{perm, IoMemory, MemError, MemResult, WriteHook},
    Mmu,
};

use crate::{arch::Nvic, component::Width, Machine};

pub(super) type MpuLatch = Rc<Cell<Option<crate::arch::mpu::MpuFault>>>;
pub(super) type FaultLatch = Rc<RefCell<Option<String>>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchpointKind {
    Write,
    Read,
    Access,
}

#[derive(Clone, Debug)]
pub(super) struct PeriphWatch {
    pub id: u32,
    pub start: u64,
    pub len: u64,
    pub kind: WatchpointKind,
}

pub(super) type PeriphWatchList = Rc<RefCell<Vec<PeriphWatch>>>;
pub(super) type WatchHitLatch = Rc<Cell<Option<(u64, WatchpointKind)>>>;

#[derive(Clone, Copy, Default)]
pub(super) struct ChunkState {
    pub base_pos: u64,
    pub base_icount: u64,
    pub horizon: u64,
    pub events_used: usize,
    pub events_budget: usize,
    pub multi_step: bool,
    pub in_cpu: bool,
    pub privileged: bool,
    pub hfnmi: bool,
    pub alias_base: Option<(u64, u64)>,
    pub pending_mmio_pos: Option<u64>,
}

pub(super) type SharedChunk = Rc<Cell<ChunkState>>;

pub(super) enum Target {
    Device(Rc<RefCell<Machine>>),
    PeripheralBitBand(Rc<RefCell<Machine>>),
    Scs(Rc<RefCell<Nvic>>),
}

pub(super) struct Adapter {
    pub big: bool,
    pub target: Target,
    pub machine: Rc<RefCell<Machine>>,
    pub nvic: Rc<RefCell<Nvic>>,
    pub chunk: SharedChunk,
    pub fault: FaultLatch,
    pub mpu_fault: MpuLatch,

    pub periph_watches: PeriphWatchList,
    pub watch_hit: WatchHitLatch,
    pub exit: bool,
    pub pc: u32,
}
impl Adapter {
    fn check_access(&self, address: u64, width: usize, write: bool) -> MemResult<()> {
        let state = self.chunk.get();
        if !state.in_cpu {
            return Ok(());
        }
        let n = self.nvic.borrow();
        if write && address == 0xe000_ef00 && width == 4 && n.usersetmpend() {
            return Ok(());
        }
        if n.mpu().allows(
            address,
            width as u64,
            if write { perm::WRITE } else { perm::READ },
            state.privileged,
            state.hfnmi,
        ) {
            return Ok(());
        }
        self.mpu_fault.set(Some(crate::arch::mpu::MpuFault {
            pc: self.pc,
            address: address as u32,
            write,
            exec: false,
        }));
        Err(if write {
            MemError::WriteViolation
        } else {
            MemError::ReadViolation
        })
    }
    fn bit_address(alias: u64, width: usize) -> Result<(u64, u32), String> {
        if width != 4 || !alias.is_multiple_of(4) || !(0x42000000..0x44000000).contains(&alias) {
            return Err("expected word-aligned peripheral bit-band access".into());
        }
        let offset = alias - 0x42000000;
        Ok((0x40000000 + (offset >> 7) * 4, 1u32 << ((offset >> 2) & 31)))
    }
    fn latch(&self, operation: &str, address: u64, width: usize, cause: String) -> MemError {
        let mut fault = self.fault.borrow_mut();
        if fault.is_none() {
            *fault = Some(format!(
                "MMIO {operation} address={address:#010x} width={width}: {cause}"
            ));
        }
        if operation == "read" {
            MemError::ReadViolation
        } else {
            MemError::WriteViolation
        }
    }
    fn width(width: usize) -> Result<Width, String> {
        match width {
            1 => Ok(Width::Byte),
            2 => Ok(Width::Half),
            4 => Ok(Width::Word),
            _ => Err(format!("unsupported access width {width}")),
        }
    }
    fn sync_mmio_time(&mut self, defer_mid_frame: bool) {
        let mut state = self.chunk.get();
        let Some(pos) = state.pending_mmio_pos.take() else {
            return;
        };
        let (interesting, steps) = self
            .machine
            .borrow_mut()
            .catch_up_for_mmio_inner(pos, defer_mid_frame);
        self.nvic.borrow_mut().advance_to(pos);
        if steps > 0 {
            state.events_used = state.events_used.saturating_add(steps);
        }
        self.chunk.set(state);
        if interesting
            || self.machine.borrow().has_diagnostic_trap()
            || state.events_used >= state.events_budget
        {
            self.exit = true;
        }
    }
}
impl IoMemory for Adapter {
    fn set_pc(&mut self, pc: u64) {
        self.pc = pc as u32;
    }
    fn set_time(&mut self, mem_now: u64) {
        let mut state = self.chunk.get();
        if !state.multi_step {
            return;
        }
        let pos = state
            .base_pos
            .saturating_add(mem_now.saturating_sub(state.base_icount));
        state.pending_mmio_pos = Some(pos);
        self.chunk.set(state);
    }
    fn take_exit_request(&mut self) -> bool {
        std::mem::take(&mut self.exit)
    }
    fn read(&mut self, address: u64, buffer: &mut [u8]) -> MemResult<()> {
        let defer = matches!(self.target, Target::Device(_))
            && self.machine.borrow().is_deferrable_spi_dma_sr_read(address);
        self.sync_mmio_time(defer);
        let state = self.chunk.get();
        let width = buffer.len();
        self.check_access(address, width, false)?;
        // Machine::read does not issue effects for GPIO. Only omit the IRQ
        // clone; time sync, diagnostics, deadlines and observers still run.
        let gpio_input = width == 4
            && matches!(self.target, Target::Device(_))
            && self
                .machine
                .borrow()
                .gpio_word(address, crate::ip::gpio::IDR);
        let irq_before = if state.multi_step
            && !self.exit
            && !gpio_input
            && matches!(
                self.target,
                Target::Device(_) | Target::PeripheralBitBand(_)
            ) {
            Some(self.machine.borrow().snapshot_irq_levels())
        } else {
            None
        };
        let value = match &self.target {
            Target::PeripheralBitBand(m) => {
                Self::bit_address(address, width).and_then(|(reg, mask)| {
                    m.borrow_mut()
                        .read(reg, Width::Word)
                        .map(|v| u32::from(v & mask != 0))
                        .map_err(|e| format!("bit-band read: {e:?}"))
                })
            }
            Target::Device(machine) => Self::width(width).and_then(|width| {
                machine
                    .borrow_mut()
                    .read(address, width)
                    .map_err(|error| format!("Machine/Fabric {error:?}"))
            }),
            Target::Scs(nvic) => nvic
                .borrow_mut()
                .read_effectful(address, width)
                .map_err(|error| format!("SCS {error}")),
        }
        .map_err(|cause| self.latch("read", address, width, cause))?;
        if state.multi_step && !self.exit {
            match &self.target {
                Target::Device(_) | Target::PeripheralBitBand(_) => {
                    let m = self.machine.borrow();
                    if m.has_immediate_work()
                        || m.has_diagnostic_trap()
                        || irq_before.as_ref().is_some_and(|b| m.irq_levels_differ(b))
                        || m.effective_deadline().is_some_and(|d| d < state.horizon)
                    {
                        self.exit = true;
                    }
                }
                Target::Scs(nvic) => {
                    if nvic
                        .borrow()
                        .next_deadline()
                        .is_some_and(|d| d < state.horizon)
                    {
                        self.exit = true;
                    }
                }
            }
        }
        if self.big && width == 4 {
            buffer.copy_from_slice(&value.to_be_bytes());
        } else {
            buffer.copy_from_slice(&value.to_le_bytes()[..width]);
        }

        if !self.periph_watches.borrow().is_empty() && self.watch_hit.get().is_none() {
            let end = address.saturating_add(width as u64);
            for w in self.periph_watches.borrow().iter() {
                if matches!(w.kind, WatchpointKind::Read | WatchpointKind::Access)
                    && address < w.start.saturating_add(w.len)
                    && end > w.start
                {
                    self.watch_hit.set(Some((address, w.kind)));
                    self.exit = true;
                    break;
                }
            }
        }
        Ok(())
    }
    fn write(&mut self, address: u64, buffer: &[u8]) -> MemResult<()> {
        self.sync_mmio_time(false);
        let state = self.chunk.get();
        let width = buffer.len();
        self.check_access(address, width, true)?;
        if !matches!(width, 1 | 2 | 4) {
            return Err(self.latch("write", address, width, "unsupported access width".into()));
        }
        let mut bytes = [0; 4];
        bytes[..width].copy_from_slice(buffer);
        let value = if self.big && width == 4 {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        };
        let result = match &self.target {
            Target::PeripheralBitBand(m) => {
                Self::bit_address(address, width).and_then(|(reg, mask)| {
                    let mut bus = m.borrow_mut();
                    let v = bus
                        .read(reg, Width::Word)
                        .map_err(|e| format!("bit-band read: {e:?}"))?;
                    bus.write(
                        reg,
                        if value & 1 != 0 { v | mask } else { v & !mask },
                        Width::Word,
                    )
                    .map_err(|e| format!("bit-band write: {e:?}"))
                })
            }
            Target::Device(machine) => Self::width(width).and_then(|width| {
                machine
                    .borrow_mut()
                    .write(address, value, width)
                    .map_err(|error| format!("Machine/Fabric {error:?}"))
            }),
            Target::Scs(nvic) => nvic
                .borrow_mut()
                .write(address, value, width)
                .map_err(|error| format!("SCS {error}")),
        };
        if state.multi_step {
            self.exit = true;
        }
        if result.is_ok() {
            if !self.periph_watches.borrow().is_empty() && self.watch_hit.get().is_none() {
                let end = address.saturating_add(width as u64);
                for w in self.periph_watches.borrow().iter() {
                    if matches!(w.kind, WatchpointKind::Write | WatchpointKind::Access)
                        && address < w.start.saturating_add(w.len)
                        && end > w.start
                    {
                        self.watch_hit.set(Some((address, w.kind)));
                        self.exit = true;
                        break;
                    }
                }
            }
        }
        result.map_err(|cause| self.latch("write", address, width, cause))
    }
}

pub(super) struct DmaWatchHook {
    pub machine: Rc<RefCell<Machine>>,
    pub nvic: Rc<RefCell<Nvic>>,
    pub chunk: SharedChunk,
}
impl WriteHook for DmaWatchHook {
    fn write(&mut self, mem: &mut Mmu, addr: u64, value: &[u8]) {
        let state = self.chunk.get();
        if !state.in_cpu {
            return;
        }
        let Ok(mut m) = self.machine.try_borrow_mut() else {
            return;
        };
        let pos = if state.multi_step {
            state
                .base_pos
                .saturating_add(mem.now.saturating_sub(state.base_icount))
        } else {
            m.position()
        };
        let irq_before = state.multi_step.then(|| m.snapshot_irq_levels());
        let mut rd = |a: u32| {
            let mut b = [0u8];
            mem.read_bytes(u64::from(a), &mut b, perm::NONE)
                .ok()
                .map(|_| b[0])
        };
        m.on_cpu_dma_source_written(pos, addr as u32, value.len() as u32, &mut rd);
        if state.multi_step {
            self.nvic.borrow_mut().advance_to(pos);
            if m.has_immediate_work()
                || m.has_diagnostic_trap()
                || irq_before.as_ref().is_some_and(|b| m.irq_levels_differ(b))
            {
                mem.exit_request = true;
            }
        }
    }
}

/// Icicle decodes instructions by reading bytes *before* testing EXEC. Stop
/// translation at an I/O mapping before those reads can affect a device.
pub(super) struct FetchBoundary(pub SharedChunk);
impl icicle_vm::cpu::Environment for FetchBoundary {
    fn handle_exception(&mut self, cpu: &mut icicle_vm::cpu::Cpu) -> Option<icicle_vm::VmExit> {
        use icicle_vm::cpu::{mem::MemoryMapping, ExceptionCode as E};
        let address = match E::from_u32(cpu.exception.code) {
            E::ExternalAddr => cpu.exception.value,
            E::CodeNotTranslated => cpu.read_pc(),
            _ => return None,
        };
        if !matches!(cpu.mem.mapping.get(address), Some(MemoryMapping::Io(_))) {
            return None;
        }
        cpu.write_pc(address);
        cpu.exception.code = E::ExecViolation as u32;
        cpu.exception.value = address;
        let chunk = self.0.get();
        Some(
            if cpu.icount - chunk.base_icount >= chunk.horizon - chunk.base_pos {
                icicle_vm::VmExit::InstructionLimit
            } else {
                icicle_vm::VmExit::UnhandledException((E::ExecViolation, address))
            },
        )
    }
    fn load(&mut self, _: &mut icicle_vm::cpu::Cpu, _: &[u8]) -> Result<(), String> {
        Err("images are loaded by Core".into())
    }
    fn snapshot(&mut self) -> Box<dyn std::any::Any> {
        Box::new(())
    }
    fn restore(&mut self, _: &Box<dyn std::any::Any>) {}
}
