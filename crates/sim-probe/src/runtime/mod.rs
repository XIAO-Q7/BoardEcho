//! Scheduling policy: one successful instruction is one logical HCLK position.
//! RCC bindings may change its frequency; elapsed model time is accumulated per epoch.
//! This is not a Cortex-M cycle model. Core executes instructions, Arch owns exceptions,
//! and the original Machine owns all Machine/Fabric state and signal propagation.

mod guards;

use crate::diagnostics::{DiagnosticAction, SoftWarningKind as Kind, WarningSource};
use guards::Guards;

mod flash;

mod io;
mod phase9;
mod snapshot;
pub use snapshot::{RuntimeSnapshot, SnapshotMeta};

use std::{
    cell::{Cell, Ref, RefCell, RefMut},
    collections::BTreeSet,
    path::Path,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use crate::{
    arch::{ArchError, CortexM, IrqState},
    chip::{ChipConfig, CortexM4Minimal},
    core::{Core, CoreError, ElfSymbols, Step},
    fabric::{
        digital::{Drive, Level},
        pinmux::PinId,
    },
    ConfigError, Error, Event, Machine,
};

pub use io::WatchpointKind;
use io::{
    Adapter, ChunkState, DmaWatchHook, FaultLatch, PeriphWatch, PeriphWatchList, SharedChunk,
    Target, WatchHitLatch,
};

#[derive(Clone, Default)]
pub struct CancellationToken(Arc<AtomicBool>);
impl CancellationToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// Per-call limits, not cumulative limits. Zero events still permits event-free CPU work.
#[derive(Clone, Copy, Debug)]
pub struct RunBudget {
    pub instructions: u64,
    pub positions: u64,
    pub events: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopReason {
    Idle,
    InstructionBudget,
    LogicalBudget,
    EventBudget,
    Cancelled,
    Breakpoint,
    Watchpoint { address: u64, kind: WatchpointKind },
    DiagnosticPause(crate::diagnostics::DiagnosticTrap),
    DiagnosticStop(crate::diagnostics::DiagnosticTrap),
    NoProgress,
    ExecutionError(String),
}
#[derive(Clone, Debug, PartialEq)]
pub struct RunReport {
    pub reason: StopReason,
    /// Cumulative executor markers (including exactly represented spin iterations), including the failing
    /// instruction. Sleep time skips and host exception transitions do not add markers;
    /// failed instructions do not advance position.
    pub executed: u64,
    /// Cumulative logical position, including time skipped while sleeping.
    pub position: u64,
    /// Current HCLK (fixed 16 MHz without RCC), not executor throughput or cycle accuracy.
    pub clock_hz: u64,
    pub elapsed_model_seconds: f64,
    /// Host elapsed time for this run invocation only; never advances model time.
    pub wall_elapsed: Duration,
    /// Timer transitions and routed deliveries processed during this invocation only.
    pub events_processed: usize,
    pub pending_events: usize,
    /// A completed CPU instruction's time must be committed before another instruction runs.
    pub pending_position: Option<u64>,
    pub stable_boundary: bool,
    pub sleeping: bool,
    /// Sticky model-boundary evidence, independent of take_trace and per-call budgets.
    pub validation_limited: bool,
    pub soft_warning_records: usize,
}
impl RunReport {
    /// Cumulative model seconds for display only; scheduling uses integer positions.
    pub fn simulated_seconds(&self) -> f64 {
        self.elapsed_model_seconds
    }
}

#[derive(Debug)]
pub enum RuntimeError {
    RequiresEsp32s3BootMode,
    Core(CoreError),
    Architecture(ArchError),
    Configuration(ConfigError),
}
impl std::fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for RuntimeError {}
impl From<CoreError> for RuntimeError {
    fn from(error: CoreError) -> Self {
        Self::Core(error)
    }
}
impl From<ArchError> for RuntimeError {
    fn from(error: ArchError) -> Self {
        Self::Architecture(error)
    }
}
impl From<ConfigError> for RuntimeError {
    fn from(error: ConfigError) -> Self {
        Self::Configuration(error)
    }
}

struct ActiveWatchpoint {
    id: u32,
    start: u64,
    len: u64,
    kind: WatchpointKind,
    read_hook: Option<u32>,
    write_hook: Option<u32>,
}

mod spin;
pub use spin::{SpinMetrics, SpinWakeInfo};

pub struct Runtime {
    peripheral_bitband: bool,
    chip_identity: Option<(String, String)>,
    spin: Option<spin::Spin>,
    interpreter_batch: u64,
    guards: Guards,
    null_hooks: Option<(u32, u32)>,
    has_flash: bool,
    flash_dirty: Rc<Cell<Option<flash::Change>>>,
    chunk: SharedChunk,
    core: Core,
    arch: CortexM,
    machine: Rc<RefCell<Machine>>,
    io_fault: FaultLatch,
    mpu_fault: io::MpuLatch,
    applied_mpu: crate::core::AppliedMpu,
    irq_lines: usize,
    wait: Option<Wait>,
    exception_entry: u8,
    pending_position: Option<u64>,
    pending_stop: Option<StopReason>,
    terminal: Option<StopReason>,
    dma_hooks: Vec<u32>,
    dma_watch_ranges: Vec<(u32, u32)>,
    // Debugger state is local to this instance.
    mute_mem_hooks: Rc<Cell<u32>>,

    periph_watches: PeriphWatchList,
    watch_hit: WatchHitLatch,
    next_watch_id: u32,
    sw_breakpoints: BTreeSet<u64>,
    hw_breakpoints: BTreeSet<u64>,
    watchpoints: Vec<ActiveWatchpoint>,
    mask_irqs_once: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wait {
    Interrupt,
    Event,
}
impl Runtime {
    /// Maximum interpreter chunk size, independent of native JIT availability.
    pub fn set_interpreter_batch(&mut self, limit: u64) {
        self.interpreter_batch = limit.clamp(1, 65536);
    }
    fn next_deadline(&self) -> Option<u64> {
        self.machine
            .borrow()
            .earliest_deadline()
            .into_iter()
            .chain(self.arch.nvic().borrow().next_deadline())
            .min()
    }
    fn next_effective_deadline(&self) -> Option<u64> {
        self.machine
            .borrow()
            .effective_deadline()
            .into_iter()
            .chain(self.arch.nvic().borrow().next_deadline())
            .min()
    }
    fn sync_dma_watch(&mut self) {
        if !self.machine.borrow_mut().take_dma_watch_dirty() {
            return;
        }
        let ranges = self.machine.borrow().dma_watch_ranges();
        if ranges == self.dma_watch_ranges {
            return;
        }
        for id in self.dma_hooks.drain(..) {
            self.core.vm.cpu.mem.remove_write_hook(id);
        }
        for &(s, e) in &ranges {
            let start = u64::from(s).saturating_sub(15);
            let end = u64::from(e);
            if start < end {
                if let Some(id) = self.core.vm.cpu.mem.add_write_hook(
                    start,
                    end,
                    Box::new(DmaWatchHook {
                        machine: self.machine.clone(),
                        nvic: self.arch.nvic(),
                        chunk: self.chunk.clone(),
                    }),
                ) {
                    self.dma_hooks.push(id);
                }
            }
        }
        self.dma_watch_ranges = ranges;
    }
    fn sync_mpu(&mut self) -> Result<(), CoreError> {
        if self.machine.borrow().xip_dirty {
            let image = {
                let mut m = self.machine.borrow_mut();
                m.xip_dirty = false;
                m.xip_image()
            };
            if self.core.sync_xip(0x90000000, image)? {
                self.applied_mpu.remap(0x90000000, 1 << 20);
                self.invalidate_spin();
            }
        }
        let nvic = self.arch.nvic();
        let n = nvic.borrow();
        self.core.sync_protection(
            &mut self.applied_mpu,
            n.mpu(),
            self.arch.privileged(&self.core),
            matches!(n.current_exception(), 2 | 3),
            self.machine.borrow().sram_wp,
        )
    }
    fn standby_restart(&mut self, retained: bool) -> Result<(), RuntimeError> {
        let layout = self.core.memory();
        // Powered-off SRAM reads as deterministic zero, not a promise of
        // silicon power-on values. Do not overwrite the retained domain.
        self.core
            .write_ram_bytes(layout.ram_base, &vec![0; layout.ram_size as usize])?;
        if !retained {
            if let Some((base, end)) = self.core.extra_ram_range() {
                self.core
                    .write_ram_bytes(base, &vec![0; (end - base) as usize])?;
            }
        }
        self.reset_cause(crate::component::ResetCause::Standby)
    }
    pub fn system_reset(&mut self) -> Result<(), RuntimeError> {
        self.reset_cause(crate::component::ResetCause::Software)
    }
    fn reset_cause(&mut self, cause: crate::component::ResetCause) -> Result<(), RuntimeError> {
        self.invalidate_spin();
        self.machine.borrow_mut().system_reset_cause(cause);
        self.core.system_reset()?;
        self.arch.system_reset(&mut self.core, self.irq_lines)?;
        self.arch
            .nvic()
            .borrow_mut()
            .set_vector_base(self.core.boot_vtor as u32);
        self.arch
            .nvic()
            .borrow_mut()
            .advance_to(self.machine.borrow().position());
        self.wait = None;
        self.pending_position = None;
        self.pending_stop = None;
        self.terminal = None;
        *self.io_fault.borrow_mut() = None;
        self.mpu_fault.set(None);
        self.sync_mpu()?;
        self.watch_hit.set(None);

        Ok(())
    }
    pub fn new(processors: &Path, image: &[u8]) -> Result<Self, RuntimeError> {
        Self::with_peripherals(processors, image, CortexM4Minimal::peripherals())
    }

    /// Alternate static heterogeneous IP assembly, sharing the same Machine scheduler.
    pub fn with_peripherals(
        processors: &Path,
        image: &[u8],
        config: ChipConfig,
    ) -> Result<Self, RuntimeError> {
        Self::with_board(
            processors,
            image,
            config,
            crate::board::BoardConfig::default(),
        )
    }
    pub fn with_board(
        processors: &Path,
        image: &[u8],
        config: ChipConfig,
        board: crate::board::BoardConfig,
    ) -> Result<Self, RuntimeError> {
        Self::with_board_at(processors, image, config, board, Default::default())
    }
    pub(crate) fn with_board_at(
        processors: &Path,
        image: &[u8],
        config: ChipConfig,
        board: crate::board::BoardConfig,
        placement: crate::core::ImagePlacement,
    ) -> Result<Self, RuntimeError> {
        let memory = CortexM4Minimal::memory();
        Self::assemble(config, board, memory, 0x410fc241, || {
            Core::with_bank(processors, memory, image, None, placement)
        })
    }
    pub fn for_target(
        processors: &Path,
        image: &[u8],
        target: crate::chip::Target,
        board: crate::board::BoardConfig,
    ) -> Result<Self, RuntimeError> {
        Self::for_target_with_factory(processors, image, target, board, None)
    }

    /// Use an explicit board engineering-area image for same-board comparisons.
    /// The default target is deterministic and never looks for a physical board's UID on disk.
    pub fn for_target_with_factory(
        processors: &Path,
        image: &[u8],
        target: crate::chip::Target,
        board: crate::board::BoardConfig,
        factory: Option<&[u8; 2048]>,
    ) -> Result<Self, RuntimeError> {
        Self::for_target_at(
            processors,
            image,
            target,
            board,
            factory,
            Default::default(),
        )
    }
    pub(crate) fn for_target_at(
        processors: &Path,
        image: &[u8],
        target: crate::chip::Target,
        board: crate::board::BoardConfig,
        factory: Option<&[u8; 2048]>,
        placement: crate::core::ImagePlacement,
    ) -> Result<Self, RuntimeError> {
        Self::for_target_with_core(
            processors,
            image,
            (
                target
                    .stm32()
                    .ok_or(RuntimeError::RequiresEsp32s3BootMode)?,
                None,
            ),
            board,
            factory,
            placement,
            None,
        )
    }
    pub fn for_chip_pack(
        processors: &Path,
        image: &[u8],
        pack: &crate::chip::ChipPack,
        board: crate::board::BoardConfig,
        placement: crate::core::ImagePlacement,
    ) -> Result<Self, RuntimeError> {
        let crate::chip::ChipPack::Stm32(p) = pack else {
            return Err(RuntimeError::RequiresEsp32s3BootMode);
        };
        Self::for_stm32_pack(processors, image, p, board, placement)
    }
    pub(crate) fn for_stm32_pack(
        processors: &Path,
        image: &[u8],
        pack: &crate::chip::Stm32Pack,
        board: crate::board::BoardConfig,
        placement: crate::core::ImagePlacement,
    ) -> Result<Self, RuntimeError> {
        Self::for_target_with_core(
            processors,
            image,
            (pack.extends, Some(pack)),
            board,
            None,
            placement,
            None,
        )
    }
    fn for_target_with_core(
        processors: &Path,
        image: &[u8],
        spec: (crate::chip::Stm32, Option<&crate::chip::Stm32Pack>),
        board: crate::board::BoardConfig,
        factory: Option<&[u8; 2048]>,
        placement: crate::core::ImagePlacement,
        prepared: Option<Core>,
    ) -> Result<Self, RuntimeError> {
        let (target, pack) = spec;
        let memory = pack.map_or_else(|| target.main_memory(), |p| p.memory);
        let (flash_sizes, ram_sizes) = if pack.is_some() {
            Default::default()
        } else {
            target.partitions()
        };
        let mut rt = Self::assemble(
            pack.map_or_else(|| target.peripherals(), |p| p.chip_config.clone()),
            board,
            memory,
            pack.map_or_else(|| target.cpuid(), |p| p.cpuid),
            || match prepared {
                Some(core) => Ok(core),
                None => Core::with_partitions(
                    processors,
                    memory,
                    image,
                    pack.map_or_else(|| Some(target.extra_ram()), |p| p.extra_ram),
                    placement,
                    flash_sizes,
                    ram_sizes,
                ),
            },
        )?;
        rt.chip_identity = pack.map(|p| (p.id.clone(), p.recipe_sha256.clone()));
        if let Some(features) = target.core_features() {
            rt.arch.nvic().borrow_mut().set_features(features);
        }
        target.map_factory_data(&mut rt.core, factory, pack)?;
        if let Some(base) = pack.map_or_else(|| target.boot_alias(), |p| p.boot_alias) {
            rt.core.install_boot_alias_at(base.into())?;
        }
        if target == crate::chip::Stm32::Stm32f429zi {
            rt.peripheral_bitband = true;

            rt.core.map_io(
                0x42000000,
                0x02000000,
                Adapter {
                    big: rt.core.vm.cpu.arch.sleigh.big_endian,
                    target: Target::PeripheralBitBand(rt.machine.clone()),
                    machine: rt.machine.clone(),
                    nvic: rt.arch.nvic(),
                    chunk: rt.chunk.clone(),
                    fault: rt.io_fault.clone(),
                    mpu_fault: rt.mpu_fault.clone(),

                    periph_watches: rt.periph_watches.clone(),
                    watch_hit: rt.watch_hit.clone(),
                    exit: false,
                    pc: 0,
                },
            )?;
        }
        Ok(rt)
    }
    fn assemble(
        config: ChipConfig,
        board: crate::board::BoardConfig,
        memory: crate::core::MemoryLayout,
        cpuid: u32,
        make_core: impl FnOnce() -> Result<Core, crate::core::CoreError>,
    ) -> Result<Self, RuntimeError> {
        let irq_lines = config.irq_lines;
        let exception_entry = config.connections.exception_entry;
        let machine = Rc::new(RefCell::new(Machine::with_board(config, board)?));
        // Use the assembled map for split control and message-RAM apertures.
        let regions: Vec<_> = machine
            .borrow()
            .addresses
            .regions()
            .iter()
            .map(|r| (r.base, r.size))
            .collect();
        let mut core = make_core()?;
        let mut arch = CortexM::with_irq_lines(&mut core, irq_lines)?;
        arch.attach(&machine);
        arch.nvic()
            .borrow_mut()
            .set_vector_base(core.boot_vtor as u32);
        arch.nvic().borrow_mut().set_cpuid(cpuid);
        let big = core.vm.cpu.arch.sleigh.big_endian;
        let mpu_fault = io::MpuLatch::default();
        let io_fault = FaultLatch::default();
        let chunk = SharedChunk::default();
        core.vm.env = Box::new(io::FetchBoundary(chunk.clone()));
        let flash_dirty = Rc::new(Cell::new(None));
        let mute_mem_hooks = Rc::new(Cell::new(0));

        let periph_watches: PeriphWatchList = Rc::new(RefCell::new(Vec::new()));
        let watch_hit: WatchHitLatch = Rc::new(Cell::new(None));
        let flash_ranges = machine.borrow().flash_ranges();
        let has_flash = !flash_ranges.is_empty();
        for (component, base) in flash_ranges {
            if u64::from(base) != memory.flash_base {
                return Err(ConfigError::new(
                    "flash",
                    "controller must match the runtime Flash memory window",
                )
                .into());
            }
            core.vm
                .cpu
                .mem
                .add_rom_store_hook(
                    u64::from(base),
                    u64::from(base) + memory.flash_size,
                    Box::new(flash::RomStore {
                        machine: machine.clone(),
                        nvic: arch.nvic(),
                        chunk: chunk.clone(),
                        component,
                        memory,
                        fault: io_fault.clone(),
                        mpu_fault: mpu_fault.clone(),
                        dirty: flash_dirty.clone(),
                    }),
                )
                .ok_or_else(|| ConfigError::new("flash", "overlapping Flash controllers"))?;
        }
        for (base, size) in regions {
            core.map_io(
                base,
                size,
                Adapter {
                    target: Target::Device(machine.clone()),
                    machine: machine.clone(),
                    nvic: arch.nvic(),
                    chunk: chunk.clone(),
                    big,
                    fault: io_fault.clone(),
                    mpu_fault: mpu_fault.clone(),

                    periph_watches: periph_watches.clone(),
                    watch_hit: watch_hit.clone(),
                    exit: false,
                    pc: 0,
                },
            )?;
        }
        core.map_io(
            0xe000_e000,
            0x1000,
            Adapter {
                big,
                target: Target::Scs(arch.nvic()),
                machine: machine.clone(),
                nvic: arch.nvic(),
                chunk: chunk.clone(),
                fault: io_fault.clone(),
                mpu_fault: mpu_fault.clone(),

                periph_watches: periph_watches.clone(),
                watch_hit: watch_hit.clone(),
                exit: false,
                pc: 0,
            },
        )?;
        core.map_io(
            0xe0001000,
            0x1000,
            Adapter {
                big,
                target: Target::Scs(arch.nvic()),
                machine: machine.clone(),
                nvic: arch.nvic(),
                chunk: chunk.clone(),
                fault: io_fault.clone(),
                mpu_fault: mpu_fault.clone(),

                periph_watches: periph_watches.clone(),
                watch_hit: watch_hit.clone(),
                exit: false,
                pc: 0,
            },
        )?;
        let accel = machine.borrow().acceleration();
        core.set_jit(accel.jit, accel.jit_hot_threshold);
        Ok(Self {
            chip_identity: None,
            peripheral_bitband: false,
            spin: None,
            guards: Guards::new(core.symbols()),
            null_hooks: None,
            has_flash,
            flash_dirty,
            chunk,
            core,
            arch,
            machine,
            io_fault,
            mpu_fault,
            applied_mpu: Default::default(),
            irq_lines,
            wait: None,
            exception_entry,
            pending_position: None,
            pending_stop: None,
            terminal: None,
            dma_hooks: Vec::new(),
            interpreter_batch: 1,
            dma_watch_ranges: Vec::new(),
            mute_mem_hooks,

            periph_watches,
            watch_hit,
            next_watch_id: 1,
            sw_breakpoints: BTreeSet::new(),
            hw_breakpoints: BTreeSet::new(),
            watchpoints: Vec::new(),
            mask_irqs_once: false,
        })
    }
    pub fn acceleration(&self) -> crate::AccelerationConfig {
        self.machine.borrow().acceleration()
    }
    pub fn set_acceleration(&mut self, config: crate::AccelerationConfig) {
        self.machine.borrow_mut().set_acceleration(config);
        self.core.set_jit(config.jit, config.jit_hot_threshold);
    }
    pub fn set_fp_action(
        &mut self,
        kind: &str,
        action: crate::core::fpu::FpAction,
    ) -> Result<(), String> {
        self.core.set_fp_action(kind, action)
    }
    pub fn fp_action(&self, kind: crate::core::fpu::FpErr) -> crate::core::fpu::FpAction {
        self.fp_diag().actions()[kind as usize]
    }
    pub fn fp_counts(&self) -> &[u64; 8] {
        &self.fp_diag().counts
    }
    pub fn fp_records(&self) -> &[crate::core::fpu::FpEvent] {
        &self.fp_diag().first
    }
    pub fn fp_diag(&self) -> &crate::core::fpu::FpDiag {
        self.core.fp_diag()
    }
    pub fn set_diagnostic_action(
        &mut self,
        kind: &str,
        action: crate::diagnostics::DiagnosticAction,
    ) -> Result<(), String> {
        self.machine
            .borrow_mut()
            .set_diagnostic_action(kind, action)?;
        if matches!(kind, "null_access" | "all") {
            self.sync_null_hook();
        }
        Ok(())
    }
    pub fn diagnostic_action(&self, kind: &str) -> crate::diagnostics::DiagnosticAction {
        self.machine.borrow().diagnostic_action(kind)
    }
    pub fn fault_history(&self) -> &crate::arch::FaultHistory {
        &self.arch.faults
    }
    /// Pure read-only snapshot of Cortex-M core and special registers.
    pub fn registers(&self) -> crate::core::CpuRegisters {
        self.core.registers()
    }
    pub fn chip_identity(&self) -> Option<(&str, &str)> {
        self.chip_identity
            .as_ref()
            .map(|(id, digest)| (id.as_str(), digest.as_str()))
    }
    pub fn memory_layout(&self) -> crate::core::MemoryLayout {
        self.core.memory()
    }
    pub(crate) fn debug_regions(&self) -> Vec<(u64, u64, &'static str)> {
        let m = self.memory_layout();
        let mut regions = vec![
            (m.flash_base, m.flash_size, "rom"),
            (m.ram_base, m.ram_size, "ram"),
            (0xe000e000, 0x1000, "ram"),
            (0xe0001000, 0x1000, "ram"),
        ];
        if let Some((lo, hi)) = self.extra_ram_range() {
            regions.push((lo, hi - lo, "ram"))
        }
        if let Some((a, b)) = &self.core.xip {
            regions.push((*a, b.len() as u64, "rom"));
        }
        if let Some(a) = self.core.boot_alias {
            regions.push((a, m.flash_size, "rom"))
        }
        regions.extend(
            self.core
                .readonly_banks()
                .iter()
                .map(|&(a, n)| (a, n, "rom")),
        );
        regions.extend(
            self.machine
                .borrow()
                .addresses
                .regions()
                .iter()
                .map(|r| (r.base, r.size, "ram")),
        );
        if self.peripheral_bitband {
            regions.push((0x42000000, 0x02000000, "ram"))
        }
        regions.sort_unstable();
        regions
    }
    pub fn extra_ram_range(&self) -> Option<(u64, u64)> {
        self.core.extra_ram_range()
    }
    /// Pure read-only RAM/Flash byte slice (never invokes MMIO read handlers or memory hooks).
    pub fn read_ram_range(&mut self, address: u64, len: usize) -> Result<Vec<u8>, CoreError> {
        let prev = self.mute_mem_hooks.get();
        self.mute_mem_hooks.set(prev + 1);
        let res = self.core.read_range(address, len);
        self.mute_mem_hooks.set(prev);
        res
    }
    /// Pure MMIO/SCS peek (no read-clear, FIFO pop, or diagnostic side effects).
    pub fn peek_mmio(&self, address: u64, width: crate::component::Width) -> Result<u32, Error> {
        if (0xe000_e000..0xe000_f000).contains(&address)
            || (0xe000_1000..0xe000_2000).contains(&address)
        {
            let bytes = match width {
                crate::component::Width::Byte => 1,
                crate::component::Width::Half => 2,
                crate::component::Width::Word => 4,
            };
            return self
                .arch
                .nvic()
                .borrow()
                .read(address, bytes)
                .map_err(|_| Error::UnsupportedCapability("SCS peek"));
        }
        self.machine.borrow().peek(address, width)
    }
    /// Pure snapshot of all NVIC interrupt lines.
    pub fn irq_snapshot(&self) -> Vec<IrqState> {
        let nvic = self.arch.nvic();
        let nvic = nvic.borrow();
        (0..self.irq_lines)
            .filter_map(|i| nvic.state(i).ok())
            .collect()
    }
    /// Pure executor PC observation, without executing instructions or touching MMIO.
    pub fn pc(&self) -> u64 {
        self.core.pc()
    }
    /// Public observation is only RAM/Flash, never an executor MMIO read.
    pub fn read_u32(&mut self, address: u64) -> Result<u32, CoreError> {
        self.core.read_u32(address)
    }
    pub fn read_bytes<const N: usize>(&mut self, address: u64) -> Result<[u8; N], CoreError> {
        self.core.read_bytes(address)
    }
    pub(crate) fn insert_symbol(&mut self, name: String, addr: u64, size: u64) {
        self.core.symbols_mut().insert(name, addr, size);
    }
    pub fn fp_exact(&self) -> bool {
        self.core.fp_exact()
    }
    pub fn set_fp_exact(&mut self, exact: bool) {
        self.core.set_fp_exact(exact);
    }
    /// Deliberate test/debug SRAM write; cannot initialize peripherals or Flash.
    pub fn write_u32(&mut self, address: u64, value: u32) -> Result<(), CoreError> {
        self.invalidate_spin();
        self.core.write_u32(address, value)?;
        self.machine.borrow_mut().invalidate_dma_prefetch();
        Ok(())
    }
    pub fn peripherals(&self) -> Ref<'_, Machine> {
        self.machine.borrow()
    }
    pub fn peripherals_mut(&mut self) -> RefMut<'_, Machine> {
        self.invalidate_spin();
        self.machine.borrow_mut()
    }
    pub fn irq_state(&self, irq: usize) -> Result<IrqState, ArchError> {
        self.arch.nvic().borrow().state(irq)
    }
    pub fn schedule_pin(&mut self, position: u64, pin: &str, drive: Drive) -> Result<(), Error> {
        self.machine.borrow_mut().schedule_pin(position, pin, drive)
    }
    pub fn pin_level(&self, pin: &str) -> Result<Level, Error> {
        self.machine.borrow().pin_level(pin)
    }
    pub fn pin_id(&self, pin: &str) -> Result<PinId, Error> {
        self.machine.borrow().pin_id(pin)
    }
    pub fn take_trace(&mut self) -> Vec<Event> {
        self.machine.borrow_mut().take_trace()
    }

    fn report(&self, reason: StopReason, events_processed: usize) -> RunReport {
        let machine = self.machine.borrow();
        RunReport {
            reason,
            executed: self.core.executed_instructions(),
            position: machine.position(),
            clock_hz: machine.clock_hz(),
            elapsed_model_seconds: machine.simulated_seconds(),
            wall_elapsed: Duration::ZERO,
            events_processed,
            pending_events: machine.pending_count() + usize::from(machine.dma_pending()),
            pending_position: self.pending_position,
            stable_boundary: self.pending_position.is_none()
                && machine.pending_count() == 0
                && !machine.dma_pending()
                && self
                    .arch
                    .nvic()
                    .borrow()
                    .next_deadline()
                    .is_none_or(|d| d > machine.position())
                && machine
                    .earliest_deadline()
                    .is_none_or(|deadline| deadline > machine.position()),
            sleeping: self.wait.is_some(),
            validation_limited: machine.validation_limited(),
            soft_warning_records: machine.soft_warnings().len(),
        }
    }
    fn fail(&mut self, reason: StopReason, events: usize) -> RunReport {
        self.terminal = Some(reason.clone());
        self.report(reason, events)
    }
    fn sample_irqs(&mut self) -> Result<(), ArchError> {
        let nvic = self.arch.nvic();
        let mut nvic = nvic.borrow_mut();
        let machine = self.machine.borrow();
        for line in 0..self.irq_lines {
            nvic.sample_source(line, machine.irq_level(line).expect("validated IRQ bank"))?;
        }
        Ok(())
    }

    pub fn run(&mut self, budget: RunBudget, cancel: &CancellationToken) -> RunReport {
        self.invalidate_spin();
        let start = Instant::now();
        let mut report = self.run_inner::<false>(budget, cancel);
        report.wall_elapsed = start.elapsed();
        report
    }

    fn run_inner<const ISSUE_ONLY: bool>(
        &mut self,
        budget: RunBudget,
        cancel: &CancellationToken,
    ) -> RunReport {
        self.run_slice::<ISSUE_ONLY>(budget, cancel, false)
    }

    /// UI only: after a mirror has accelerated, the adaptive slice may be
    /// huge. Yield on a settled boundary if the workload becomes busy again.
    /// Fixed-budget runs, replay verification and debugger steps use `run`.
    pub fn run_interactive(&mut self, budget: RunBudget, cancel: &CancellationToken) -> RunReport {
        self.invalidate_spin();
        let start = Instant::now();
        let mut report = self.run_slice::<false>(budget, cancel, true);
        report.wall_elapsed = start.elapsed();
        report
    }

    fn run_slice<const ISSUE_ONLY: bool>(
        &mut self,
        budget: RunBudget,
        cancel: &CancellationToken,
        interactive: bool,
    ) -> RunReport {
        if let Some(reason) = &self.terminal {
            return self.report(reason.clone(), 0);
        }
        if self.null_hooks.is_some()
            != (self.null_guard() != 0
                && self.diagnostic_action("null_access") != DiagnosticAction::Ignore)
        {
            self.sync_null_hook();
        }
        let start_instructions = self.core.executed_instructions();
        let start_skipped = self.spin.as_ref().map_or(0, |s| s.metrics.markers);
        // Never carry a UART proof across host calls, external mutations or restores.
        let mut uart_witness = None;
        let end_position = self
            .machine
            .borrow()
            .position()
            .saturating_add(budget.positions);
        let mut events = 0;
        let mut zero_progress_iters = 0u32;
        let mut prev_progress = (start_instructions, self.machine.borrow().position(), 0usize);
        let mut first_iter = true;
        loop {
            if cancel.is_cancelled() {
                return self.report(StopReason::Cancelled, events);
            }
            let cur_progress = (
                self.core.executed_instructions(),
                self.machine.borrow().position(),
                events,
            );
            if first_iter {
                first_iter = false;
                prev_progress = cur_progress;
            } else if cur_progress == prev_progress {
                zero_progress_iters = zero_progress_iters.saturating_add(1);
                if zero_progress_iters >= 1024 {
                    return self.fail(StopReason::NoProgress, events);
                }
            } else {
                zero_progress_iters = 0;
                prev_progress = cur_progress;
            }

            // Drain CPU effects at their designated boundary and its pending time before
            // IRQ sampling/exception return/entry. A budget stop must retain the target.
            let now = self.machine.borrow().position();
            let target = self.pending_position.unwrap_or(now).min(end_position).min(
                self.arch
                    .nvic()
                    .borrow()
                    .next_deadline()
                    .unwrap_or(u64::MAX),
            );
            // A Machine budget unit is bounded, but a same-position feedback loop is not.
            // Cap each batch so cancellation remains responsive while allowing fast batched drains.
            let allowance = (budget.events - events).min(4096);
            let advance =
                self.machine
                    .borrow_mut()
                    .advance_with_memory(target, allowance, &mut self.core);
            let clear = std::mem::take(&mut self.machine.borrow_mut().ram_clear);
            if clear != 0 {
                for (bank, base, size) in [
                    (0, 0x20000000, 0x40000),
                    (1, 0x20040000, 0x10000),
                    (2, 0x20050000, 0x50000),
                    (4, 0x40036400, 4096),
                ] {
                    if clear & (1 << bank) == 0 {
                        continue;
                    }
                    if let Err(e) = self.core.write_ram_bytes(base, &vec![0; size]) {
                        return self.fail(
                            StopReason::ExecutionError(format!("RAMCFG erase: {e:?}")),
                            events,
                        );
                    }
                }
                if let Ok(n) = advance {
                    events += n;
                    continue;
                }
            }
            if self.has_flash && self.machine.borrow().flash_due {
                let memory = self.core.memory();
                let alias = self.core.boot_alias.map(|a| (memory.flash_base, a));
                flash::apply(
                    &self.machine,
                    &mut self.core.vm.cpu.mem,
                    &self.io_fault,
                    alias,
                    memory,
                    &self.flash_dirty,
                );
                self.finish_flash_write();
                if let Ok(n) = advance {
                    events += n;
                    continue;
                }
            }
            if let Some((q, j)) = self.spin.as_mut().and_then(|s| s.landing.take()) {
                if !matches!(advance, Ok(0))
                    || self.machine.borrow().position() != q
                    || self.executed_instructions() != j
                    || self.next_deadline().is_some_and(|d| d <= q)
                {
                    return self.fail(
                        StopReason::ExecutionError(
                            "spin settlement violated certified interval".into(),
                        ),
                        events,
                    );
                }
            }
            match advance {
                Ok(processed) => events += processed,
                Err(Error::BudgetExceeded { processed, .. }) => {
                    events += processed;
                    if cancel.is_cancelled() {
                        return self.report(StopReason::Cancelled, events);
                    }
                    if events == budget.events {
                        return self.report(StopReason::EventBudget, events);
                    }
                    continue;
                }
                Err(error) => {
                    return self.fail(
                        StopReason::ExecutionError(format!("Machine/Fabric {error:?}")),
                        events,
                    )
                }
            }
            let reached = self.machine.borrow().position();
            if self
                .arch
                .nvic()
                .borrow()
                .next_deadline()
                .is_some_and(|d| d <= reached)
            {
                if events == budget.events {
                    return self.report(StopReason::EventBudget, events);
                }
                events += 1;
            }
            self.arch.nvic().borrow_mut().advance_to(reached);
            if self
                .pending_position
                .is_some_and(|position| position <= target)
            {
                self.pending_position = None;
            }
            let reset = self.machine.borrow_mut().take_reset_request();
            if let Some(cause) = reset {
                if let Err(e) = self.reset_cause(cause) {
                    return self.fail(
                        StopReason::ExecutionError(format!("watchdog reset {e}")),
                        events,
                    );
                }
                continue;
            }
            if self.pending_position.is_some() {
                if target >= end_position {
                    return self.report(StopReason::LogicalBudget, events);
                }
                continue;
            }
            let reset = self.arch.nvic().borrow_mut().take_reset();
            if reset {
                self.warn(self.core.pc() as u32, 0xe000ed0c, Kind::SystemReset);
                if let Err(e) = self.system_reset() {
                    return self.fail(
                        StopReason::ExecutionError(format!("system reset {e}")),
                        events,
                    );
                }
                continue;
            }
            if let Err(error) = self.sample_irqs() {
                return self.fail(
                    StopReason::ExecutionError(format!("architecture {error}")),
                    events,
                );
            }
            // A stop observes settled hardware/NVIC, but must not enter/return a handler.
            if let Some(reason) = self.pending_stop.take() {
                let non_terminal = matches!(
                    reason,
                    StopReason::Watchpoint { .. } | StopReason::DiagnosticPause(_)
                ) || (reason == StopReason::Breakpoint
                    && self.is_debug_breakpoint(self.core.pc()));
                if non_terminal {
                    return self.report(reason, events);
                }
                return self.fail(reason, events);
            }
            if let Some((address, kind)) = self.watch_hit.take() {
                return self.report(StopReason::Watchpoint { address, kind }, events);
            }
            let trap = self.machine.borrow_mut().take_diagnostic_trap();
            if let Some(trap) = trap {
                let reason = match trap.action {
                    crate::diagnostics::DiagnosticAction::Pause => {
                        StopReason::DiagnosticPause(trap)
                    }
                    crate::diagnostics::DiagnosticAction::Stop => StopReason::DiagnosticStop(trap),
                    _ => unreachable!(),
                };
                return self.report(reason, events);
            }
            match self.arch.try_return_info(&mut self.core) {
                Ok(Some(_ipsr)) => {
                    if let Err(e) = self.sync_mpu() {
                        return self.fail(StopReason::ExecutionError(e.to_string()), events);
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    return self.fail(
                        StopReason::ExecutionError(format!("exception return {error}")),
                        events,
                    );
                }
            }
            if self.arch.nvic().borrow_mut().take_pending_event() {
                if self.wait == Some(Wait::Event) {
                    self.wait = None;
                } else {
                    self.core.signal_event();
                }
            }
            // Evaluate only after the sleep instruction has retired. A wake
            // already pending on entry must not cause a spurious Standby reset.
            let deep = self.machine.borrow().deep_sleep;
            if let Some((mode, retained)) = deep {
                if self.wait.is_none() || self.arch.wfi_wakeup() {
                    self.arch.nvic().borrow_mut().gate_core(false);
                    if mode & 1 != 0 {
                        if let Err(e) = self.standby_restart(retained) {
                            return self.fail(
                                StopReason::ExecutionError(format!("Standby {e:?}")),
                                events,
                            );
                        }
                        continue;
                    }
                    self.machine.borrow_mut().leave_stop();
                }
            } else if self.wait.is_some()
                && self.arch.nvic().borrow().deep_requested()
                && !self.arch.wfi_wakeup()
            {
                let gated = self.machine.borrow_mut().begin_deep_sleep();
                if gated {
                    self.arch.nvic().borrow_mut().gate_core(true);
                    continue;
                }
            }
            if self.wait == Some(Wait::Interrupt) && self.arch.wfi_wakeup() {
                self.wait = None;
            }
            let mask_irq = std::mem::take(&mut self.mask_irqs_once);
            if !mask_irq {
                match self.arch.try_enter_info(&mut self.core) {
                    Ok(Some((_exc, _handler))) => {
                        if let Err(e) = self.sync_mpu() {
                            return self.fail(StopReason::ExecutionError(e.to_string()), events);
                        }
                        self.wait = None;
                        // Charge basic exception entry before first handler issue. DMA and
                        // timers advance normally even when a slice ends during stacking.
                        if self.exception_entry != 0 {
                            let now = self.machine.borrow().position();
                            self.pending_position = now.checked_add(self.exception_entry.into());
                            if self.pending_position.is_none() {
                                return self.fail(
                                    StopReason::ExecutionError("exception time overflow".into()),
                                    events,
                                );
                            }
                            continue;
                        }
                        if self.machine.borrow().has_diagnostic_trap() {
                            continue;
                        }
                    }
                    Ok(None) => {}
                    Err(error) => {
                        return self.fail(
                            StopReason::ExecutionError(format!("exception entry {error}")),
                            events,
                        )
                    }
                }
            }
            if self.wait.is_some() && self.next_deadline().is_none() {
                return self.report(StopReason::Idle, events);
            }
            let done = self.core.executed_instructions() - start_instructions;
            let yield_to_ui = interactive
                && self.spin.as_ref().is_some_and(|s| {
                    s.metrics.gpio_markers != 0
                        && done.saturating_sub(s.metrics.markers.saturating_sub(start_skipped))
                            >= 4096
                });
            if done >= budget.instructions || yield_to_ui {
                return self.report(StopReason::InstructionBudget, events);
            }
            let now = self.machine.borrow().position();
            if now >= end_position {
                return self.report(StopReason::LogicalBudget, events);
            }
            if self.wait.is_some() {
                let accel = self.machine.borrow().acceleration();
                let deadline = if accel.spi_batch && budget.events.saturating_sub(events) >= 2 {
                    self.next_effective_deadline()
                        .or_else(|| self.next_deadline())
                } else {
                    self.next_deadline()
                }
                .expect("sleep with future event");
                self.pending_position = Some(deadline.min(end_position));
                if ISSUE_ONLY {
                    return self.report(StopReason::Idle, events);
                }
                continue;
            }

            // Apply any scheduled architectural perturbation BEFORE this instruction executes.

            self.sync_dma_watch();
            let accel = self.machine.borrow().acceleration();

            let instrumented = false;
            let div_diag = self.diagnostic_action("int_div_by_zero") != DiagnosticAction::Ignore;
            let posted_until = self.machine.borrow().posted_until;
            let posted = posted_until > now;
            let single_step_required = posted
                || self.core.it_state() != 0
                || div_diag
                || instrumented
                || !self.watchpoints.is_empty();
            let max_steps = if !single_step_required
                && (accel.jit || self.interpreter_batch > 1)
                && budget.events.saturating_sub(events) >= 2
            {
                let next_eff = if accel.spi_batch {
                    self.next_effective_deadline()
                } else {
                    self.next_deadline()
                };
                if next_eff.is_some_and(|d| d <= now) {
                    let (_, replayed) = self.machine.borrow_mut().catch_up_batched(now);
                    events = events.saturating_add(replayed);
                    if replayed > 0 {
                        continue;
                    }
                }
                let inst_left = budget
                    .instructions
                    .saturating_sub(self.core.executed_instructions() - start_instructions);
                let pos_left = end_position.saturating_sub(now);
                let dl_left = next_eff.map_or(u64::MAX, |d| d.saturating_sub(now));
                inst_left.min(pos_left).min(dl_left).clamp(
                    1,
                    if accel.jit {
                        65536
                    } else {
                        self.interpreter_batch
                    },
                )
            } else {
                1
            };

            let before = self.core.executed_instructions();
            let start_pc = self.core.pc() as u32;
            // DSB SY: only look at ordinary executable memory and never issue a
            // speculative device read. The instruction itself still executes.
            let drain = posted
                && self.core.it_state() == 0
                && self
                    .core
                    .read_bytes::<4>(start_pc.into())
                    .is_ok_and(|b| b == [0xbf, 0xf3, 0x4f, 0x8f]);
            self.arch.sync_fp_policy(&mut self.core);
            if let Err(e) = self.sync_mpu() {
                return self.fail(StopReason::ExecutionError(e.to_string()), events);
            }
            let memory = self.core.memory();
            let alias_base = self
                .core
                .boot_alias
                .map(|a| (self.core.memory().flash_base, a));
            self.chunk.set(ChunkState {
                base_pos: now,
                base_icount: before,
                horizon: now.saturating_add(max_steps),
                events_used: events,
                events_budget: budget.events,
                multi_step: max_steps > 1,
                in_cpu: true,
                privileged: self.arch.privileged(&self.core),
                hfnmi: matches!(self.arch.nvic().borrow().current_exception(), 2 | 3),
                alias_base,
                pending_mmio_pos: None,
            });
            self.machine.borrow_mut().begin_cpu_instruction();
            if div_diag {
                self.arch.take_div_zero(&mut self.core);
            }
            let step = if !ISSUE_ONLY && self.spin.as_ref().is_some_and(|s| s.running) {
                let left =
                    (end_position - now).min(budget.instructions - (before - start_instructions));
                self.spin_step(
                    max_steps,
                    left,
                    now,
                    single_step_required,
                    &mut uart_witness,
                )
            } else {
                self.core.run_steps(max_steps)
            };
            if div_diag && self.arch.take_div_zero(&mut self.core) {
                self.warn(start_pc, start_pc, Kind::IntDivByZero);
            }
            self.check_stack();
            events = self.chunk.get().events_used;
            self.chunk.set(ChunkState::default());
            if self.has_flash {
                flash::apply(
                    &self.machine,
                    &mut self.core.vm.cpu.mem,
                    &self.io_fault,
                    alias_base,
                    memory,
                    &self.flash_dirty,
                );
                self.finish_flash_write();
            }
            // The concrete I/O cause is more useful than the executor's generic memory exit.
            let fault = self.io_fault.borrow_mut().take();
            let latched = self.mpu_fault.take();
            let fetch_fault = self.core.vm.cpu.exception.code
                == icicle_vm::cpu::ExceptionCode::ExecViolation as u32;
            let mpu_fault = latched.or_else(|| {
                if step.is_err() {
                    self.arch.mpu_violation(&mut self.core)
                } else {
                    None
                }
            });
            if let Some(f) = mpu_fault {
                if latched.is_none() {
                    self.check_null_fault();
                }
                self.core.redirect_pc(f.pc.into());
            }
            let delta = self.core.executed_instructions() - before;
            let retired_position = now.checked_add(delta).map(|at| {
                if drain && delta == 1 {
                    at.max(posted_until)
                } else {
                    at
                }
            });
            let finish_pos = if (step.is_ok() || matches!(step, Err(CoreError::FpDiagnostic(..))))
                && mpu_fault.is_none()
                && fault.is_none()
            {
                retired_position.unwrap_or(now)
            } else {
                let fp = now
                    .saturating_add(delta.saturating_sub(u64::from(!fetch_fault)))
                    .max(self.machine.borrow().position());
                if fp > self.machine.borrow().position() {
                    let (_, replayed) = self.machine.borrow_mut().catch_up_for_mmio(fp);
                    events = events.saturating_add(replayed);
                    self.arch.nvic().borrow_mut().advance_to(fp);
                }
                fp
            };
            self.machine.borrow_mut().finish_cpu_instruction(finish_pos);
            if let Some(error) = fault {
                return self.fail(StopReason::ExecutionError(error), events);
            }
            let step = match mpu_fault {
                Some(f) => Err(CoreError::Execution {
                    pc: u64::from(f.pc),
                    exit: format!("MPU violation at {:#010x}", f.address),
                }),
                None => step,
            };
            let step = match step {
                Ok(step) => step,
                Err(CoreError::FpDiagnostic(ev, action)) => {
                    let pos = finish_pos;
                    let trap = crate::diagnostics::DiagnosticTrap {
                        kind: ev.kind.name(),
                        action,
                        position: pos,
                        warning: crate::diagnostics::SoftWarning {
                            source: WarningSource::Memory {
                                pc: ev.pc as u32,
                                address: ev.pc as u32,
                            },
                            kind: Kind::FloatingPoint(ev.kind),
                            first_position: pos,
                            last_position: pos,
                            occurrences: 1,
                        },
                    };
                    self.pending_position = Some(finish_pos);
                    self.pending_stop = Some(if action == DiagnosticAction::Stop {
                        StopReason::DiagnosticStop(trap)
                    } else {
                        StopReason::DiagnosticPause(trap)
                    });
                    continue;
                }
                Err(CoreError::NoProgress { .. }) => {
                    return self.fail(StopReason::NoProgress, events)
                }
                Err(error) => {
                    let handled = if let Some(f) = mpu_fault {
                        self.arch.handle_mpu_fault(&mut self.core, f)
                    } else {
                        self.check_null_fault();
                        self.arch.handle_fault(&mut self.core)
                    };
                    let error = match handled {
                        Ok(true) => continue,
                        Err(fault) => format!("{error}; {fault}"),
                        Ok(false) => error.to_string(),
                    };
                    let reason = StopReason::ExecutionError(error);
                    let trap = self.machine.borrow_mut().take_diagnostic_trap();
                    if let Some(trap) = trap {
                        self.terminal = Some(if trap.action == DiagnosticAction::Stop {
                            StopReason::DiagnosticStop(trap.clone())
                        } else {
                            reason
                        });
                        return self.report(
                            if trap.action == DiagnosticAction::Stop {
                                StopReason::DiagnosticStop(trap)
                            } else {
                                StopReason::DiagnosticPause(trap)
                            },
                            events,
                        );
                    }
                    return self.fail(reason, events);
                }
            };
            if delta == 0 && step != Step::Breakpoint {
                return self.fail(StopReason::NoProgress, events);
            }
            self.pending_position = match retired_position {
                Some(position) => Some(position),
                None => {
                    return self.fail(
                        StopReason::ExecutionError("logical position overflow".into()),
                        events,
                    )
                }
            };
            if matches!(step, Step::Wfi | Step::Wfe) {
                if let Some(s) = &mut self.spin {
                    s.metrics.sleep_entries += 1;
                }
            }
            match step {
                Step::Svc => {
                    if let Err(e) = self.arch.svc(&self.core) {
                        return self.fail(StopReason::ExecutionError(format!("SVC {e}")), events);
                    }
                }
                Step::Executed => {}
                Step::Wfi => self.wait = Some(Wait::Interrupt),
                Step::Wfe => self.wait = Some(Wait::Event),
                Step::Breakpoint => self.pending_stop = Some(StopReason::Breakpoint),
            }
            if ISSUE_ONLY {
                return self.report(StopReason::InstructionBudget, events);
            }
        }
    }
}
