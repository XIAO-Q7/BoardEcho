//! Shared heterogeneous hardware Machine. Runtime and direct MMIO use the same state/queues.
mod accel;
pub mod adapters;

pub mod arch;
pub mod board;
pub mod chip;

pub mod component;
pub mod core;
pub mod debug;
pub mod diagnostics;
pub mod dma;
mod domains;
pub mod fabric;
mod flash;
pub mod flash_map;
mod frames;
pub mod harness;
pub mod ip;
pub mod monitor;
pub mod native;
pub use native::{BootImage, NativeSession};
pub mod parts;
pub mod runtime;
pub mod session;
pub mod signals;
pub use pcode;

use component::*;
use diagnostics::{SoftWarning, SoftWarningKind, SoftWarnings, WarningSource};
use fabric::{
    address::AddressMap,
    digital::{Drive, Level},
    irq::IrqRouter,
    pinmux::{PinId, PinMux},
    trigger::TriggerRouter,
};
use ip::component::Component;
use std::collections::{BTreeMap, VecDeque};

#[cfg(test)]
mod access_policy_tests {
    use super::*;

    fn machine() -> Machine {
        let mut m = Machine::new(chip::CortexM4Minimal::io_peripherals()).unwrap();
        m.advance_to(0, 1000).unwrap();
        m.take_trace();
        m
    }

    #[test]
    fn cached_deadlines_follow_timer_queue_reset_and_clone() {
        let mut m = machine();
        let base = chip::CortexM4Minimal::TIM2_BASE;
        let check = |m: &Machine, expected| {
            let scanned = m.components.iter().filter_map(Timed::next_deadline).min();
            let reference = m.external_deadline(scanned);
            assert_eq!(reference, expected);
            assert_eq!(m.earliest_deadline(), reference);
            assert_eq!(m.effective_deadline(), reference);
            let first: Vec<_> = m
                .components
                .iter()
                .enumerate()
                .filter(|(_, c)| scanned.is_some() && c.next_deadline() == scanned)
                .map(|(i, _)| ComponentId(i))
                .collect();
            assert_eq!(
                m.components.deadlines().unique,
                match first.as_slice() {
                    [id] => Some(*id),
                    _ => None,
                }
            );
        };
        m.set_acceleration(AccelerationConfig::fast());
        check(&m, None);
        m.write(base + 0x2c, 9, Width::Word).unwrap();
        m.write(base, 1, Width::Word).unwrap();
        check(&m, Some(10));
        let saved = m.clone();
        m.schedule_pin(3, "gpioa.3", Drive::High).unwrap();
        check(&m, Some(3));
        m.advance_to(10, 1000).unwrap();
        check(&m, Some(20));
        m.reset_instance(m.component_id("tim2").unwrap()).unwrap();
        check(&m, None);
        check(&saved, Some(10));
    }

    #[test]
    fn simultaneous_deadlines_require_ordered_dispatch() {
        let mut d = DeadlineMinimum::default();
        for (id, time, expected) in [
            (1, 20, Some(1)),
            (2, 20, None),
            (3, 10, Some(3)),
            (4, 15, Some(3)),
            (5, 10, None),
        ] {
            d.include(ComponentId(id), time, id == 3);
            assert_eq!(d.unique, expected.map(ComponentId));
        }
        assert_eq!((d.all, d.non_spi), (Some(10), Some(10)));
    }

    #[test]
    fn legacy_gpio_unknown_accesses_continue_with_observations_but_peek_is_pure() {
        let mut m = machine();
        let before = format!("{m:?}");
        for _ in 0..2 {
            assert_eq!(m.peek(0x4002_002c, Width::Word), Ok(0));
        }
        assert_eq!(format!("{m:?}"), before);
        m.write(0x4002_002c, 0, Width::Word).unwrap();
        assert!(m.take_trace().is_empty(), "safe zero clears stay quiet");
        for _ in 0..2 {
            m.write(0x4002_002c, 7, Width::Word).unwrap();
            assert_eq!(m.read(0x4002_002c, Width::Word), Ok(0));
        }
        let trace = m.take_trace();
        assert_eq!(trace.len(), 4);
        for (i, event) in trace.iter().enumerate() {
            assert_eq!(event.position, 0);
            assert_eq!(
                event.kind,
                EventKind::ModelLimitation {
                    component: ComponentId(1),
                    offset: 0x2c,
                    width: Width::Word,
                    value: if i % 2 == 0 { Some(7) } else { None },
                    kind: AccessLimitation::RegisterNotModeled,
                }
            );
        }
        assert_eq!(m.position(), 0);
        assert_eq!(m.pending_count(), 0);
        assert_eq!(m.earliest_deadline(), None);
        assert!((0..64).all(|i| m.irq_level(i) == Some(false)));
    }

    #[test]
    fn stored_features_report_typed_limits_without_hardware_events_or_peek_mutation() {
        use AccessLimitation::*;
        for (base, id, offset, value, expected, kind) in [
            (
                0x4000_4400,
                5,
                0x0c,
                0x803,
                0x803,
                BitsNotModeled { bits: 0x802 },
            ),
            (
                0x4000_4400,
                5,
                0x10,
                0x4f0f,
                0x4f0f,
                BitsNotModeled { bits: 0x4f0f },
            ),
            (
                0x4000_4400,
                5,
                0x14,
                0x736,
                0x736,
                BitsNotModeled { bits: 0x736 },
            ),
            (
                0x4000_4400,
                5,
                0x18,
                0xffff_1234,
                0x1234,
                BitsNotModeled { bits: 0x1234 },
            ),
            (
                0x4001_3c00,
                4,
                0x04,
                u32::MAX,
                u32::MAX,
                BitsNotModeled { bits: u32::MAX },
            ),
            (
                0x4001_3c00,
                4,
                0x00,
                0xff7f_0000,
                0xff7f_0000,
                BitsNotModeled { bits: 0xff7f_0000 },
            ),
            (
                0x4001_3c00,
                4,
                0x08,
                0xff7f_0000,
                0xff7f_0000,
                BitsNotModeled { bits: 0xff7f_0000 },
            ),
            (
                0x4001_3c00,
                4,
                0x0c,
                0xff7f_0000,
                0xff7f_0000,
                BitsNotModeled { bits: 0xff7f_0000 },
            ),
            (
                0x4001_3c00,
                4,
                0x10,
                0xffff_0000,
                0x7f_0000,
                BitsNotModeled { bits: 0x7f_0000 },
            ),
            (
                0x4001_3800,
                3,
                0x00,
                0x1357_9bdf,
                0x1357_9bdf,
                RegisterStoredOnly,
            ),
            (
                0x4001_3800,
                3,
                0x08,
                0x0f,
                0x0f,
                UnavailablePort { fields: 1 },
            ),
        ] {
            let mut m = machine();
            let address = base + u64::from(offset);
            m.write(address, 0, Width::Word).unwrap();
            m.advance_to(0, 1000).unwrap();
            assert!(m.take_trace().is_empty());
            for _ in 0..2 {
                m.write(address, value, Width::Word).unwrap();
                m.advance_to(0, 1000).unwrap();
                let snapshot = format!("{m:?}");
                assert_eq!(m.peek(address, Width::Word), Ok(expected));
                assert_eq!(format!("{m:?}"), snapshot);
                assert_eq!(m.read(address, Width::Word), Ok(expected));
                m.advance_to(0, 1000).unwrap();
                let events = m.take_trace();
                assert_eq!(events.len(), 2, "no fabricated hardware events");
                for (event, payload) in events.iter().zip([Some(value), None]) {
                    assert_eq!(event.position, 0);
                    assert_eq!(
                        event.kind,
                        EventKind::ModelLimitation {
                            component: ComponentId(id),
                            offset,
                            width: Width::Word,
                            value: payload,
                            kind,
                        }
                    );
                }
                assert_eq!(m.position(), 0);
                assert_eq!(m.pending_count(), 0);
                assert_eq!(m.earliest_deadline(), None);
                assert!((0..64).all(|i| m.irq_level(i) == Some(false)));
            }
        }
    }

    #[test]
    fn readonly_gpio_writes_are_observed_without_mutation_and_safe_clears_are_quiet() {
        let mut m = machine();
        let idr = m.peek(0x4002_0010, Width::Word).unwrap();
        m.write(0x4002_0010, 1, Width::Byte).unwrap();
        assert_eq!(m.peek(0x4002_0010, Width::Word), Ok(idr));
        let trace = m.take_trace();
        assert_eq!(trace.len(), 1);
        assert_eq!(
            trace[0].kind,
            EventKind::ModelLimitation {
                component: ComponentId(1),
                offset: 0x10,
                width: Width::Byte,
                value: Some(1),
                kind: AccessLimitation::ReadOnlyWriteIgnored,
            }
        );
        // Truncation to an all-zero lane is also a quiet clear.
        m.write(0x4002_0010, 0x100, Width::Byte).unwrap();
        assert!(m.take_trace().is_empty());
    }

    #[test]
    fn access_faults_stay_atomic_unobserved_after_timer_lane_migration() {
        let mut m = machine();
        for (address, width, error) in [
            (
                0x4000_0019,
                Width::Word,
                Error::Access(AccessError::Unaligned),
            ),
            (0x4000_0400, Width::Byte, Error::Unmapped(0x4000_0400)),
            (
                0x4002_0001,
                Width::Word,
                Error::Access(AccessError::Unaligned),
            ),
            (
                0x4002_002d,
                Width::Half,
                Error::Access(AccessError::Unaligned),
            ),
            (0x4002_03ff, Width::Half, Error::Unmapped(0x4002_03ff)),
            (0x4002_0800, Width::Word, Error::Unmapped(0x4002_0800)),
        ] {
            let before = format!("{m:?}");
            assert_eq!(m.write(address, 1, width), Err(error.clone()));
            assert_eq!(m.read(address, width), Err(error.clone()));
            assert_eq!(m.peek(address, width), Err(error));
            assert_eq!(format!("{m:?}"), before);
        }
        assert!(m.take_trace().is_empty());
    }

    #[test]
    fn unavailable_exticr_port_is_stored_but_never_receives_gpio_edges() {
        let mut m = machine();
        for (address, value) in [(0x4002_0000, 0), (0x4001_3c00, 1), (0x4001_3c08, 1)] {
            m.write(address, value, Width::Word).unwrap();
            m.advance_to(0, 1000).unwrap();
        }
        // Same public input/control experiment as the frozen legacy-library probe.
        for port in [15, 0, 15] {
            let now = m.position();
            m.write(0x4001_3c14, u32::MAX, Width::Word).unwrap();
            m.advance_to(now, 1000).unwrap();
            m.write(0x4001_3808, port, Width::Word).unwrap();
            m.advance_to(now, 1000).unwrap();
            assert_eq!(m.peek(0x4001_3808, Width::Word), Ok(port));
            m.schedule_pin(now + 1, "gpioa.0", Drive::Low).unwrap();
            m.schedule_pin(now + 2, "gpioa.0", Drive::High).unwrap();
            m.advance_to(now + 2, 1000).unwrap();
            assert_eq!(m.peek(0x4001_3c14, Width::Word), Ok(u32::from(port == 0)));
            assert_eq!(m.irq_level(6), Some(port == 0));
        }
    }

    #[test]
    fn unmodeled_access_observations_preserve_original_lane_and_payload() {
        for (base, id) in [(0x4002_0000, 1), (0x4001_3c00, 4), (0x4000_4400, 5)] {
            let mut m = machine();
            for (width, lanes) in [
                (Width::Byte, vec![0, 1, 2, 3]),
                (Width::Half, vec![0, 2]),
                (Width::Word, vec![0]),
            ] {
                for lane in lanes {
                    let offset = 0x80 + lane;
                    let address = base + u64::from(offset);
                    let raw = 0xffff_0001;
                    m.write(address, raw, width).unwrap();
                    m.advance_to(0, 1000).unwrap();
                    assert_eq!(m.read(address, width), Ok(0));
                    m.advance_to(0, 1000).unwrap();
                    let events = m.take_trace();
                    assert_eq!(events.len(), 2);
                    for (event, value) in events.iter().zip([Some(raw), None]) {
                        assert_eq!(
                            event.kind,
                            EventKind::ModelLimitation {
                                component: ComponentId(id),
                                offset,
                                width,
                                value,
                                kind: AccessLimitation::RegisterNotModeled,
                            }
                        );
                    }
                    let snapshot = format!("{m:?}");
                    assert_eq!(m.peek(address, width), Ok(0));
                    assert_eq!(format!("{m:?}"), snapshot);
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError {
    pub location: String,
    pub message: String,
}
impl ConfigError {
    pub(crate) fn new(location: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            location: location.into(),
            message: message.into(),
        }
    }
}
impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.location, self.message)
    }
}
impl std::error::Error for ConfigError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    BoardConfiguration(ConfigError),
    UnknownPart(String),
    StalePart(board::PartId),
    Access(AccessError),
    Unmapped(u64),
    UnknownComponent(ComponentId),
    UnsupportedCapability(&'static str),
    PendingEvents,
    TimeReversal,
    UnknownPin(String),
    UnsupportedReconfiguration,
    BudgetExceeded {
        position: u64,
        processed: usize,
        pending: usize,
    },
}
impl From<AccessError> for Error {
    fn from(value: AccessError) -> Self {
        Self::Access(value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SerialFault {
    Spi(crate::ip::spi_v1::SpiFault),
    I2c(crate::ip::i2c::I2cFault),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventKind {
    Frame {
        component: ComponentId,
        kind: fabric::frame::FrameKind,
        incoming: bool,
        bytes: usize,
    },
    BoardChanged {
        generation: u64,
        parts: usize,
        cancelled_inputs: usize,
    },
    PartInput {
        part: board::PartId,
        input: parts::PartInput,
    },
    FlashMemory {
        component: ComponentId,
        address: u32,
        length: u32,
        applied: bool,
    },
    SerialFault {
        component: ComponentId,
        fault: SerialFault,
    },
    SerialByte {
        component: ComponentId,
        byte: u8,
        flags: u32,
        incoming: bool,
    },
    Dma {
        controller: ComponentId,
        channel: u8,
        operation: crate::ip::gpdma::DmaOperation,
        success: bool,
    },
    ModelLimitation {
        component: ComponentId,
        offset: u32,
        width: Width,
        /// None for reads, original (unshifted) payload for writes.
        value: Option<u32>,
        kind: AccessLimitation,
    },
    Update(ComponentId),
    TimerPulse {
        source: ComponentId,
        port: u8,
    },
    Trigger {
        source: ComponentId,
        target: ComponentId,
    },
    Irq {
        source: ComponentId,
        port: u8,
        level: bool,
    },
    Pin {
        pin: PinId,
        level: Level,
    },
    Input {
        pin: PinId,
        drive: Drive,
    },
    Reset(ComponentId),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub position: u64,
    pub sequence: u64,
    pub kind: EventKind,
}
#[derive(Clone, Debug)]
enum Work {
    DmaRetirement,
    Frame {
        component: ComponentId,
        input: fabric::frame::FrameInput,
    },
    PartInput {
        part: board::PartId,
        input: parts::PartInput,
    },
    PartDeadline(board::PartId),
    SerialFault {
        component: ComponentId,
        fault: SerialFault,
    },
    SerialByte {
        component: ComponentId,
        byte: u8,
        flags: u32,
    },
    DmaYield,
    Analog {
        pin: PinId,
        value: crate::ip::adc::AnalogValue,
    },
    Deadline(ComponentId),
    Input {
        pin: PinId,
        drive: Drive,
    },
    Digital(usize),
    Trigger {
        source: ComponentId,
        target: ComponentId,
        port: u8,
        rising: Option<bool>,
    },
}

/// Observational output, separate from hardware trace and model-limit warnings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeripheralLog {
    pub component: ComponentId,
    pub position: u64,
    pub kind: Option<&'static str>,
    pub message: String,
}

/// Per-instance execution acceleration policy. No process-global switches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccelerationConfig {
    /// Enable multi-instruction execution chunks and tiered Cranelift JIT with `PcodeOpEffect`.
    pub jit: bool,
    /// Block-group entry count before Cranelift compilation (0 = compile on first entry).
    pub jit_hot_threshold: u32,
    /// Defer non-observable SPI master SCK edges and replay them lazily on boundaries/MMIO.
    pub spi_batch: bool,
    /// Permit DMA-aware scheduling optimizations only at certified boundaries.
    /// No preset permits an inline transfer past the next bus grant.
    pub dma_batch: bool,
    /// Enable transaction-level SPI delivery for point-to-point display targets (e.g. ST7789)
    /// when no pin probes or external observers are attached. Automatically falls back to
    /// per-edge mode on any probe, unknown part/plugin, or mid-frame interruption.
    pub spi_tx_fast: bool,
}
impl AccelerationConfig {
    /// Phase 1-6 single-instruction interpreter, per-edge SPI, and split-transaction DMA baseline.
    pub const fn slow() -> Self {
        Self {
            jit: false,
            jit_hot_threshold: 0,
            spi_batch: false,
            dma_batch: false,
            spi_tx_fast: false,
        }
    }
    /// Full Phase 7 bit-exact acceleration preset (tiered JIT + SPI batching,
    /// preserving full per-edge `EventKind::Pin` and `EventKind::Dma` trace parity with `slow()`).
    pub const fn fast() -> Self {
        Self {
            jit: true,
            jit_hot_threshold: 50,
            spi_batch: true,
            dma_batch: true,
            spi_tx_fast: false,
        }
    }
    /// Transaction-level fast preset (tiered JIT + SPI/DMA batching + whole-burst SPI display
    /// delivery when no pin probes or trace observers require per-edge SPI pin events).
    pub const fn transaction_fast() -> Self {
        Self {
            jit: true,
            jit_hot_threshold: 50,
            spi_batch: true,
            dma_batch: true,
            spi_tx_fast: true,
        }
    }
    /// Non-JIT acceleration preset for WASI/interpreter targets (SPI/DMA batching + fast SPI).
    pub const fn wasi_fast() -> Self {
        Self {
            jit: false,
            jit_hot_threshold: 0,
            spi_batch: true,
            dma_batch: true,
            spi_tx_fast: true,
        }
    }
}
impl Default for AccelerationConfig {
    fn default() -> Self {
        Self::slow()
    }
}

// MMIO, clock fanout and reset all borrow the bank mutably. Invalidate there
// so even a new component mutation path cannot leave a stale deadline.
#[derive(Clone)]
struct ComponentBank {
    devices: Vec<Component>,
    minimum: std::cell::Cell<Option<DeadlineMinimum>>,
}
impl std::fmt::Debug for ComponentBank {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.devices, f)
    }
}
#[derive(Clone, Copy, Debug, Default)]
struct DeadlineMinimum {
    all: Option<u64>,
    non_spi: Option<u64>,
    // Only an unambiguous minimum can bypass the ordered tie scan.
    unique: Option<ComponentId>,
}
impl DeadlineMinimum {
    fn include(&mut self, id: ComponentId, t: u64, spi: bool) {
        if self.all.is_none_or(|old| t < old) {
            self.all = Some(t);
            self.unique = Some(id);
        } else if self.all == Some(t) {
            self.unique = None;
        }
        if !spi {
            self.non_spi = Some(self.non_spi.map_or(t, |old| old.min(t)));
        }
    }
}
// Component kinds are fixed by the chip assembly.
impl ComponentBank {
    fn deadlines(&self) -> DeadlineMinimum {
        if let Some(d) = self.minimum.get() {
            return d;
        }
        let mut d = DeadlineMinimum::default();
        for (i, comp) in self.devices.iter().enumerate() {
            if let Some(t) = comp.next_deadline() {
                d.include(ComponentId(i), t, comp.is_spi());
            }
        }
        self.minimum.set(Some(d));
        d
    }
}
impl std::ops::Deref for ComponentBank {
    type Target = [Component];
    fn deref(&self) -> &[Component] {
        &self.devices
    }
}
impl std::ops::DerefMut for ComponentBank {
    fn deref_mut(&mut self) -> &mut [Component] {
        self.minimum.set(None);
        &mut self.devices
    }
}

#[derive(Clone, Debug)]
pub struct Machine {
    accel: AccelerationConfig,
    topology_gen: u64,
    spi_batch_cache: Vec<(u64, Option<Vec<fabric::pinmux::BatchedSpiPin>>)>,
    spi_fast_cache: Vec<(u64, Option<fabric::pinmux::FastSpiTarget>)>,
    spi_fast_buf: Vec<u8>,
    spi_pin_scratch: Vec<(PinId, Level)>,
    spi_part_scratch: Vec<(board::PartId, bool)>,
    dma_watch_dirty: bool,
    cpu_dma_dirty: bool,
    cpu_dma_settle_at: Option<u64>,
    frame_inputs: BTreeMap<(u64, u64), (ComponentId, fabric::frame::FrameInput)>,
    frames: Vec<fabric::frame::FrameRecord>,
    board: board::Board,
    board_logs: Vec<board::BoardLog>,
    part_inputs: BTreeMap<(u64, u64), (board::PartId, parts::PartInput)>,
    peripheral_logs: Vec<PeripheralLog>,
    serial_inputs: BTreeMap<(u64, u64), Work>,
    flash_due: bool,
    deep_sleep: Option<(u32, bool)>,
    fd_bus: Vec<ComponentId>,
    ram_clear: u8,
    posted_until: u64,
    ospi: Option<ComponentId>,
    octo_pads: &'static [(&'static str, u8, u8)],
    xip_dirty: bool,
    sram_wp: u64,
    reset_request: Option<crate::component::ResetCause>,
    dma_bus: dma::DmaBus,
    domains: crate::chip::connections::Domains,
    spi_ids: Vec<ComponentId>,
    components: ComponentBank,
    component_names: BTreeMap<String, ComponentId>,
    pins: PinMux,
    addresses: AddressMap,
    irqs: IrqRouter,
    triggers: TriggerRouter,
    now: u64,
    pending: VecDeque<Work>,
    cpu_active: bool,
    cpu_nets: VecDeque<usize>,
    cpu_settle_at: Option<u64>,
    // MMIO takes a short-lived snapshot. Copy only when an actual IRQ edge
    // occurs during that observation, not on every peripheral poll.
    levels: std::sync::Arc<Vec<Vec<bool>>>,
    inputs: BTreeMap<(u64, u64), (PinId, Drive)>,
    analog_inputs: BTreeMap<(u64, u64), (PinId, crate::ip::adc::AnalogValue)>,
    analog_values: BTreeMap<PinId, crate::ip::adc::AnalogValue>,
    input_sequence: u64,
    trace: Vec<Event>,
    probe: Option<Box<signals::Probe>>,
    sequence: u64,
    soft_warnings: SoftWarnings,
}
impl Machine {
    pub fn new(config: chip::ChipConfig) -> Result<Self, ConfigError> {
        Self::with_board(config, board::BoardConfig::default())
    }
    pub fn from_chip_pack(pack: &chip::ChipPack) -> Result<Self, ConfigError> {
        let chip::ChipPack::Stm32(pack) = pack else {
            return Err(ConfigError::new(
                "chip",
                "ESP32-S3 requires an explicit boot mode",
            ));
        };
        Self::with_board(pack.chip_config.clone(), pack.reference_board.clone())
    }
    pub fn with_board(
        config: chip::ChipConfig,
        board_config: board::BoardConfig,
    ) -> Result<Self, ConfigError> {
        let component_names: BTreeMap<String, ComponentId> = config
            .instances
            .iter()
            .enumerate()
            .map(|(i, inst)| (inst.name.clone(), ComponentId(i)))
            .collect();
        let octo_pads = config.connections.octo_pads;
        let ospi = config
            .instances
            .iter()
            .position(|p| matches!(p.model, crate::chip::ModelConfig::OctoSpi { .. }))
            .map(ComponentId);
        let mut dma_bus = dma::DmaBus::new(&config);
        let mut assembly = config.assemble()?;
        dma_bus.set_masters(assembly.domains.controllers.len());
        let board = board::Board::new(&board_config, 1)?;
        let has_board = !board.parts.is_empty() || !board_config.nets.is_empty();
        let board_work = if has_board {
            assembly
                .pins
                .configure_board(&board_config, &board, &assembly.domains.analog)?
        } else {
            Vec::new()
        };
        let levels = assembly
            .components
            .iter()
            .map(|c| vec![false; c.irq_ports() as usize])
            .collect();
        let spi_batch_cache = vec![(0, None); assembly.components.len()];
        let spi_fast_cache = vec![(0, None); assembly.components.len()];
        let mut machine = Self {
            accel: AccelerationConfig::default(),
            topology_gen: 1,
            spi_batch_cache,
            spi_fast_cache,
            spi_fast_buf: Vec::new(),
            spi_pin_scratch: Vec::new(),
            spi_part_scratch: Vec::new(),
            dma_watch_dirty: false,
            cpu_dma_dirty: false,
            cpu_dma_settle_at: None,
            frame_inputs: BTreeMap::new(),
            frames: Vec::new(),
            board,
            board_logs: Vec::new(),
            part_inputs: BTreeMap::new(),
            peripheral_logs: Vec::new(),
            serial_inputs: BTreeMap::new(),
            flash_due: false,
            deep_sleep: None,
            fd_bus: Vec::new(),
            ram_clear: 0,
            posted_until: 0,
            ospi,
            octo_pads,
            xip_dirty: false,
            sram_wp: 0,
            reset_request: None,
            dma_bus,
            spi_ids: assembly
                .components
                .iter()
                .enumerate()
                .filter(|(_, c)| c.is_spi())
                .map(|(i, _)| ComponentId(i))
                .collect(),
            components: ComponentBank {
                devices: assembly.components,
                minimum: Default::default(),
            },
            component_names,
            domains: assembly.domains,
            pins: assembly.pins,
            addresses: assembly.addresses,
            irqs: assembly.irqs,
            triggers: assembly.triggers,
            now: 0,
            pending: board_work.into_iter().map(Work::Digital).collect(),
            cpu_active: false,
            cpu_nets: VecDeque::new(),
            cpu_settle_at: None,
            levels: std::sync::Arc::new(levels),
            inputs: BTreeMap::new(),
            analog_inputs: BTreeMap::new(),
            analog_values: BTreeMap::new(),
            input_sequence: 0,
            trace: Vec::new(),
            probe: None,
            sequence: 0,
            soft_warnings: SoftWarnings::default(),
        };
        for i in 0..machine.components.len() {
            machine.refresh_digital(ComponentId(i));
        }
        machine.apply_domains();
        if has_board {
            machine.record(EventKind::BoardChanged {
                generation: 1,
                parts: machine.board.parts.len(),
                cancelled_inputs: 0,
            });
        }
        Ok(machine)
    }
    pub fn take_reset_request(&mut self) -> Option<crate::component::ResetCause> {
        self.reset_request.take()
    }
    pub fn acceleration(&self) -> AccelerationConfig {
        self.accel
    }
    pub fn set_acceleration(&mut self, config: AccelerationConfig) {
        self.accel = config;
        self.topology_gen = self.topology_gen.wrapping_add(1);
        if !config.dma_batch {
            self.invalidate_dma_prefetch();
        }
    }
    pub(crate) fn bump_topology(&mut self) {
        self.topology_gen = self.topology_gen.wrapping_add(1);
    }
    fn last_uart_input(&self, id: ComponentId) -> Option<u64> {
        self.serial_inputs
            .iter()
            .rev()
            .find_map(|(&(at, _), work)| {
                matches!(work,Work::SerialByte {component,..} if *component == id).then_some(at)
            })
    }
    /// Queue debugger RX input in order, leaving the CPU time to service RXNE between bytes.
    pub(crate) fn queue_uart_bytes(&mut self, name: &str, bytes: &[u8]) -> Result<(), String> {
        // Same logical-position spacing as the harness UART frame injector.
        const BYTE_GAP: u64 = 200;
        let id = self
            .component_id(name)
            .ok_or_else(|| format!("unknown component {name}"))?;
        if !matches!(
            self.components[id.0],
            Component::Usart(_) | Component::UsartV2(_)
        ) {
            return Err(format!("{name} is not a UART"));
        }
        let last = self.last_uart_input(id);
        let start = match last {
            Some(last) => last
                .checked_add(BYTE_GAP)
                .ok_or("UART input time overflow")?,
            None => self.now,
        };
        let mut at = start;
        for (index, &byte) in bytes.iter().enumerate() {
            if index != 0 {
                at = at.checked_add(BYTE_GAP).ok_or("UART input time overflow")?;
            }
            self.schedule_usart_byte(at, id, byte, 0)
                .map_err(|e| format!("queue UART {name}: {e:?}"))?;
        }
        Ok(())
    }
    pub fn schedule_usart_byte(
        &mut self,
        at: u64,
        id: ComponentId,
        byte: u8,
        flags: u32,
    ) -> Result<(), Error> {
        if at < self.now {
            return Err(Error::TimeReversal);
        }
        if !matches!(
            self.components.get(id.0),
            Some(Component::UsartV2(_) | Component::Usart(_))
        ) {
            return Err(Error::UnsupportedCapability("USART byte input"));
        }
        if flags & !6 != 0 {
            return Err(Error::UnsupportedCapability("USART FE/NE flags only"));
        }
        let sequence = self.input_sequence;
        self.input_sequence = sequence
            .checked_add(1)
            .ok_or(Error::UnsupportedCapability("input sequence overflow"))?;
        self.serial_inputs.insert(
            (at, sequence),
            Work::SerialByte {
                component: id,
                byte,
                flags,
            },
        );
        Ok(())
    }
    /// Schedule a real model condition; mode-specific preconditions are checked at delivery.
    /// Future external stimuli survive device/system resets, like pin and byte inputs.
    pub fn schedule_serial_fault(
        &mut self,
        at: u64,
        id: ComponentId,
        fault: SerialFault,
    ) -> Result<(), Error> {
        if at < self.now {
            return Err(Error::TimeReversal);
        }
        match (self.components.get(id.0), fault) {
            (Some(Component::SpiV1(_) | Component::SpiV2(_)), SerialFault::Spi(_))
            | (Some(Component::I2c(_) | Component::I2cV1(_)), SerialFault::I2c(_)) => {}
            (None, _) => return Err(Error::UnknownComponent(id)),
            _ => {
                return Err(Error::UnsupportedCapability(
                    "serial fault kind does not match component",
                ))
            }
        }
        let sequence = self.input_sequence;
        self.input_sequence = sequence
            .checked_add(1)
            .ok_or(Error::UnsupportedCapability("input sequence overflow"))?;
        self.serial_inputs.insert(
            (at, sequence),
            Work::SerialFault {
                component: id,
                fault,
            },
        );
        Ok(())
    }
    pub fn position(&self) -> u64 {
        self.now
    }
    pub(crate) fn component_count(&self) -> usize {
        self.components.len()
    }
    pub fn pending_count(&self) -> usize {
        self.pending.len() + self.cpu_nets.len() + usize::from(self.cpu_dma_dirty)
    }
    /// Model accesses stay at `now`; only CpuRetirement network effects wait.
    /// Access-phase work stays in `pending`, draining at `now` before time advances.
    /// Runtime enters from a settled boundary and brackets one real executor step.
    pub(crate) fn begin_cpu_instruction(&mut self) {
        debug_assert!(!self.cpu_active && self.pending_count() == 0);
        self.cpu_active = true;
    }
    pub(crate) fn finish_cpu_instruction(&mut self, position: u64) {
        debug_assert!(self.cpu_active && position >= self.now);
        self.cpu_active = false;
        // On a fault Runtime passes the unadvanced position. Already accepted MMIO
        // effects remain pending for inspection; a failed instruction never retires.
        self.cpu_settle_at = (!self.cpu_nets.is_empty()).then_some(position);
        self.cpu_dma_settle_at = self.cpu_dma_dirty.then_some(position);
    }
    /// Earliest scheduled transition across all components; routing remains owned here.
    pub fn earliest_deadline(&self) -> Option<u64> {
        self.external_deadline(self.components.deadlines().all)
    }
    fn external_deadline(&self, components: Option<u64>) -> Option<u64> {
        components
            .into_iter()
            .chain(self.cpu_settle_at)
            .chain(self.dma_bus.next)
            .chain(self.inputs.first_key_value().map(|((p, _), _)| *p))
            .chain(self.analog_inputs.first_key_value().map(|((p, _), _)| *p))
            .chain(self.serial_inputs.first_key_value().map(|((p, _), _)| *p))
            .chain(self.part_inputs.first_key_value().map(|((p, _), _)| *p))
            .chain(self.frame_inputs.first_key_value().map(|((p, _), _)| *p))
            .chain(self.cpu_dma_settle_at)
            .chain(self.board.deadlines(self.clock_hz()).map(|(_, p)| p))
            .min()
    }
    pub fn component_id(&self, name: &str) -> Option<ComponentId> {
        self.component_names.get(name).copied()
    }
    pub fn component_name(&self, id: ComponentId) -> Option<&str> {
        self.component_names
            .iter()
            .find_map(|(name, cid)| (*cid == id).then_some(name.as_str()))
    }
    pub fn pin_id(&self, pin: &str) -> Result<PinId, Error> {
        self.pins
            .pin_id(pin)
            .ok_or_else(|| Error::UnknownPin(pin.into()))
    }
    pub fn pin_level(&self, pin: &str) -> Result<Level, Error> {
        Ok(self.pins.level(self.pin_id(pin)?))
    }
    /// One independent external driver per named pin, resolved alongside every MCU driver.
    pub fn schedule_pin(&mut self, position: u64, pin: &str, drive: Drive) -> Result<(), Error> {
        if position < self.now {
            return Err(Error::TimeReversal);
        }
        let pin = self.pin_id(pin)?;
        let sequence = self.input_sequence;
        self.input_sequence = self
            .input_sequence
            .checked_add(1)
            .expect("input sequence exhausted");
        self.inputs.insert((position, sequence), (pin, drive));
        Ok(())
    }
    pub fn irq_level(&self, line: usize) -> Option<bool> {
        self.irqs.level(line)
    }
    pub fn take_trace(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.trace)
    }
    pub fn take_peripheral_logs(&mut self) -> Vec<PeripheralLog> {
        std::mem::take(&mut self.peripheral_logs)
    }
    /// Sticky for this Machine lifetime, including across trace drains/local resets.
    /// Empty means no soft boundary observed, not proof of full hardware equivalence.
    pub fn soft_warnings(&self) -> &[SoftWarning] {
        self.soft_warnings.records()
    }
    pub fn schedule_voltage(
        &mut self,
        position: u64,
        pin: &str,
        value: crate::ip::adc::AnalogValue,
    ) -> Result<(), Error> {
        if position < self.now {
            return Err(Error::TimeReversal);
        }
        if matches!(value,crate::ip::adc::AnalogValue::Volts(v) if !v.is_finite()) {
            return Err(Error::UnsupportedCapability("nonfinite voltage"));
        }
        let pin = self.pin_id(pin)?;
        let seq = self.input_sequence;
        self.input_sequence = self
            .input_sequence
            .checked_add(1)
            .ok_or(Error::UnsupportedCapability("input sequence overflow"))?;
        self.analog_inputs.insert((position, seq), (pin, value));
        Ok(())
    }
    fn sample_analog(&mut self, id: ComponentId) {
        let vdda = match &self.components[id.0] {
            Component::Adc(a) => a.reference_voltage(),
            Component::AdcF4(a) => a.reference_voltage(),
            _ => return,
        };
        let mut values = self.analog_values.clone();
        for &(dac, ch, pin) in &self.domains.dac {
            if !self.pins.analog_mode(pin, &self.components) {
                continue;
            }
            if let Component::Dac(d) = &self.components[dac.0] {
                if let Some(v) = d.output(ch) {
                    let val = crate::ip::adc::AnalogValue::Volts(v);
                    // Legacy precedence on one pin: DAC, external voltage, digital driver.
                    values.insert(pin, val);
                }
            }
        }
        for &(adc, ch, pin) in &self.domains.analog {
            if adc != id {
                continue;
            }
            let v = self.pins.analog_value(
                pin,
                &self.components,
                &values,
                vdda,
                &self.board,
                self.simulated_seconds(),
            );
            match &mut self.components[id.0] {
                Component::Adc(a) => a.set_input(usize::from(ch), v),
                Component::AdcF4(a) => a.set_input(usize::from(ch), v),
                _ => unreachable!(),
            }
        }
    }
    pub fn set_analog_input(
        &mut self,
        id: ComponentId,
        ch: usize,
        value: crate::ip::adc::AnalogValue,
    ) -> Result<(), Error> {
        if self.pending_count() != 0 {
            return Err(Error::PendingEvents);
        }
        if ch >= 20 || matches!(value,crate::ip::adc::AnalogValue::Volts(v) if !v.is_finite()) {
            return Err(Error::UnsupportedCapability("analog input"));
        }
        match self.components.get_mut(id.0) {
            Some(Component::Adc(a)) => a.set_input(ch, value),
            Some(Component::AdcF4(a)) if ch < 16 => a.set_input(ch, value),
            _ => return Err(Error::UnsupportedCapability("ADC input")),
        }
        Ok(())
    }
    pub fn timer_dma_request(&self, id: ComponentId, port: u8) -> Result<bool, Error> {
        let Some(Component::Timer(t)) = self.components.get(id.0) else {
            return Err(Error::UnsupportedCapability("timer DMA"));
        };
        if !matches!(port, 0..=4 | 6) {
            return Err(Error::UnsupportedCapability("timer DMA port"));
        }
        Ok(t.dma_request(port))
    }
    /// Bind a chip-provided TI1 oscillator ratio; numerator zero means source off.
    pub fn set_timer_ti1_source(
        &mut self,
        id: ComponentId,
        selection: u8,
        half_period: (u64, u64),
        gate: Option<(u32, u8)>,
    ) -> Result<(), Error> {
        if self.pending_count() != 0 {
            return Err(Error::PendingEvents);
        }
        if !(1..16).contains(&selection)
            || half_period.1 == 0
            || gate.is_some_and(|(o, b)| o >= 0x400 || o % 4 != 0 || b >= 32)
        {
            return Err(Error::UnsupportedCapability("TI1 clock binding"));
        }
        let Some(Component::Timer(t)) = self.components.get_mut(id.0) else {
            return Err(Error::UnsupportedCapability("timer TI1"));
        };
        t.set_ti1_source(selection, half_period.0, half_period.1, gate, self.now);
        Ok(())
    }
    pub fn timer_dma_ack(&mut self, id: ComponentId, port: u8) -> Result<(), Error> {
        if self.pending_count() != 0 {
            return Err(Error::PendingEvents);
        }
        self.timer_dma_request(id, port)?;
        let Component::Timer(t) = &mut self.components[id.0] else {
            unreachable!()
        };
        t.dma_ack(port);
        Ok(())
    }
    pub fn set_timer_clock(
        &mut self,
        id: ComponentId,
        on: bool,
        divider: u32,
    ) -> Result<(), Error> {
        if self.pending_count() != 0 {
            return Err(Error::PendingEvents);
        }
        if divider == 0 {
            return Err(Error::UnsupportedCapability("zero clock divider"));
        }
        let Some(Component::Timer(t)) = self.components.get_mut(id.0) else {
            return Err(Error::UnsupportedCapability("timer clock"));
        };
        t.set_clock(on, divider, self.now);
        self.effects(id, Effects::default());
        Ok(())
    }
    pub fn soft_warning_counts(&self) -> &BTreeMap<&'static str, u64> {
        self.soft_warnings.counts()
    }
    pub fn dropped_soft_warning_records(&self) -> u64 {
        self.soft_warnings.dropped_records()
    }
    pub fn validation_limited(&self) -> bool {
        self.soft_warnings.validation_limited()
    }
    pub fn set_diagnostic_action(
        &mut self,
        kind: &str,
        action: diagnostics::DiagnosticAction,
    ) -> Result<(), String> {
        self.soft_warnings.set_action(kind, action)
    }
    pub fn diagnostic_action(&self, kind: &str) -> diagnostics::DiagnosticAction {
        self.soft_warnings.action(kind)
    }
    pub fn diagnostic_actions(&self) -> &BTreeMap<&'static str, diagnostics::DiagnosticAction> {
        self.soft_warnings.actions()
    }
    pub fn has_diagnostic_trap(&self) -> bool {
        self.soft_warnings.has_trap()
    }
    pub fn take_diagnostic_trap(&mut self) -> Option<diagnostics::DiagnosticTrap> {
        self.soft_warnings.take_trap()
    }
    pub(crate) fn record_external_warning(&mut self, source: WarningSource, kind: SoftWarningKind) {
        self.soft_warnings.record(self.now, source, kind);
    }
    pub fn next_deadline(&self, id: ComponentId) -> Result<Option<u64>, Error> {
        Ok(self
            .components
            .get(id.0)
            .ok_or(Error::UnknownComponent(id))?
            .next_deadline())
    }
    pub fn reconfigure_routes(&mut self, _routes: &[chip::Route]) -> Result<(), Error> {
        Err(Error::UnsupportedReconfiguration)
    }
    fn record(&mut self, kind: EventKind) {
        if self.probe.is_some() {
            self.observe_signal(&kind);
        }
        self.trace.push(Event {
            position: self.now,
            sequence: self.sequence,
            kind,
        });
        self.sequence = self
            .sequence
            .checked_add(1)
            .expect("event sequence exhausted");
    }
    fn refresh_irqs(&mut self, id: ComponentId) -> bool {
        let mut changed = false;
        for port in 0..self.components[id.0].irq_ports() {
            let level = self.components[id.0].irq_level(port);
            if self.levels[id.0][port as usize] != level {
                std::sync::Arc::make_mut(&mut self.levels)[id.0][port as usize] = level;
                self.irqs.set(id, port, level);
                self.record(EventKind::Irq {
                    source: id,
                    port,
                    level,
                });
                changed = true;
            }
        }
        changed
    }
    fn refresh_digital(&mut self, id: ComponentId) {
        let defer = self.cpu_active
            && self.components[id.0].digital_effect_phase() == DigitalEffectPhase::CpuRetirement;
        for net in self.pins.refresh(id, &self.components, self.now) {
            if defer {
                self.cpu_nets.push_back(net);
            } else {
                self.pending.push_back(Work::Digital(net));
            }
        }
    }
    fn sram_protected(&self, address: u32, width: u8) -> bool {
        if self.sram_wp == 0 {
            return false;
        }
        (address..address.saturating_add(width.into())).any(|a| {
            (0x20040000..0x20050000).contains(&a)
                && self.sram_wp & (1 << ((a - 0x20040000) / 1024)) != 0
        })
    }
    fn octo_peer(&self, lines: u32) -> Option<board::PartId> {
        self.pins
            .octo_peer(self.octo_pads, &self.components, &self.board, lines)
    }
    fn xip_image(&self) -> Option<std::rc::Rc<Vec<u8>>> {
        let Component::OctoSpi(x) = &self.components[self.ospi?.0] else {
            return None;
        };
        let (size, lines) = x.mapped()?;
        let image = self
            .board
            .get(self.octo_peer(lines)?)
            .ok()?
            .nor()?
            .image()?;
        (size == image.len() as u64).then_some(image)
    }
    fn effects(&mut self, id: ComponentId, effects: Effects) {
        if self.ospi.is_some()
            && matches!(
                self.components[id.0],
                Component::Rcc(_) | Component::Gpio(_) | Component::OctoSpi(_)
            )
        {
            self.xip_dirty = true;
        }
        if let Component::H5Control(c) = &mut self.components[id.0] {
            if c.kind == crate::ip::h5_control::Kind::Ramcfg {
                self.sram_wp = c.wp();
                self.ram_clear |= std::mem::take(&mut c.cleared);
            }
        }
        self.refresh_ethernet_paths();
        self.sync_can_filters(id);
        self.sync_adcs(id);
        let request_lsi = match &mut self.components[id.0] {
            Component::Iwdg(w) => w.take_lsi_request(),
            _ => false,
        };
        if request_lsi {
            for c in self.components.iter_mut() {
                if let Component::Rcc(r) = c {
                    r.request_watchdog_lsi(self.now);
                }
            }
        }
        self.frame_effects(id);
        if let Component::Eth(eth) = &mut self.components[id.0] {
            for (at, kind) in eth.take_notes() {
                self.soft_warnings.record(
                    at,
                    WarningSource::Component(id),
                    SoftWarningKind::Ethernet(kind),
                );
            }
        }
        let time_exhausted = match &mut self.components[id.0] {
            Component::Eth(m) => m.take_time_exhausted(),
            Component::FdCan(m) => m.time.take_exhausted(),
            Component::SpiV1(m) => m.time.take_exhausted(),
            Component::SpiV2(m) => m.time.take_exhausted(),
            Component::I2cV1(m) => m.time.take_exhausted(),
            Component::I2c(m) => m.time.take_exhausted(),
            Component::UsartV2(m) => m.time.take_exhausted(),
            _ => false,
        };
        if time_exhausted {
            self.soft_warnings.record(
                self.now,
                WarningSource::Component(id),
                crate::diagnostics::SoftWarningKind::TimeRangeExhausted,
            );
        }
        let (logs, kind) = match &mut self.components[id.0] {
            Component::Eth(m) => (m.take_log(), None),
            Component::OtgFs(m) => (m.take_log(), None),
            Component::FlashU5(m) => (m.take_log(), None),
            Component::FlashF4(m) => (m.take_log(), None),
            Component::System(m) => (m.take_log(), None),
            Component::Rng(m) => (m.take_log(), None),
            Component::I2c(m) => (m.take_log(), None),
            Component::SpiV1(m) => (m.take_log(), None),
            Component::UsartV2(m) => (m.take_log(), Some("uart_rx_overrun")),
            Component::Usart(m) => (m.take_log(), Some("uart_rx_overrun")),
            _ => (Vec::new(), None),
        };
        if let Component::Usart(u) = &mut self.components[id.0] {
            if let Some(at) = u.overrun_at.take() {
                self.soft_warnings.record(
                    at,
                    WarningSource::Component(id),
                    SoftWarningKind::UartRxOverrun,
                );
            }
        } else if kind == Some("uart_rx_overrun") {
            for (at, _) in &logs {
                self.soft_warnings.record(
                    *at,
                    WarningSource::Component(id),
                    SoftWarningKind::UartRxOverrun,
                );
            }
        }
        let diagnostic = match &mut self.components[id.0] {
            Component::DmaF4(d) => d.warning.take(),
            Component::Gpdma(d) => d.warning.take(),
            Component::Adc(a) if a.supply_warning => {
                a.supply_warning = false;
                Some(SoftWarningKind::AnalogSupplyOff)
            }
            _ => None,
        };
        if let Some(kind) = diagnostic {
            self.record_external_warning(WarningSource::Component(id), kind);
        }
        self.peripheral_logs
            .extend(logs.into_iter().map(|(position, message)| PeripheralLog {
                component: id,
                position,
                kind,
                message,
            }));
        let seconds = self.simulated_seconds();
        let hz = self.clock_hz();
        if let Some(f) = self.components[id.0].flash_mut() {
            f.set_time(self.now, seconds, hz);
            for (offset, limitation) in f.take_limits() {
                self.soft_warnings.record(
                    self.now,
                    WarningSource::Component(id),
                    crate::diagnostics::SoftWarningKind::AccessBoundary { offset, limitation },
                );
            }
        }
        match &mut self.components[id.0] {
            Component::Iwdg(w) => {
                w.set_time(self.now, seconds, hz);
                if let Some(r) = w.take_reset() {
                    self.soft_warnings.record(
                        self.now,
                        WarningSource::Component(id),
                        SoftWarningKind::WatchdogReset,
                    );
                    self.reset_request = Some(r);
                }
            }
            Component::Wwdg(w) => {
                if let Some(r) = w.take_reset() {
                    self.soft_warnings.record(
                        self.now,
                        WarningSource::Component(id),
                        SoftWarningKind::WatchdogReset,
                    );
                    self.reset_request = Some(r);
                }
            }
            Component::RtcU5(r) => r.set_time(self.now, seconds, hz),
            Component::Rtc(r) => r.set_time(self.now, seconds, hz),
            _ => {}
        }
        // Model borrow has ended before routing any output.
        self.pins
            .observe_monitor(id, &self.components, self.now, &mut self.soft_warnings);
        self.refresh_irqs(id);
        if let Component::Gpdma(d) = &mut self.components[id.0] {
            let (mut changed, flags) = d.tcf_transitions();
            while changed != 0 {
                let port = changed.trailing_zeros() as u8;
                changed &= changed - 1;
                for &(target, input) in self.triggers.targets(id, port) {
                    self.pending.push_back(Work::Trigger {
                        source: id,
                        target,
                        port: input,
                        rising: Some(flags & (1 << port) != 0),
                    });
                }
            }
        }
        let mut pulses = match &mut self.components[id.0] {
            Component::Timer(t) => t.take_triggers(),
            _ => Vec::new(),
        };
        if effects.update {
            pulses.push(0);
        }
        for port in pulses {
            if port == 0 {
                self.record(EventKind::Update(id));
            } else {
                self.record(EventKind::TimerPulse { source: id, port });
            }
            for &(target, input) in self.triggers.targets(id, port) {
                self.pending.push_back(Work::Trigger {
                    source: id,
                    target,
                    port: input,
                    rising: None,
                });
            }
        }
        self.refresh_digital(id);
    }
    fn resolve(&self, address: u64, width: Width) -> Result<(ComponentId, u32), Error> {
        // A multi-access instruction may read/write more than one register before
        // its effects are drained. Host accesses retain the explicit settle contract.
        if !self.cpu_active && self.pending_count() != 0 {
            return Err(Error::PendingEvents);
        }
        self.addresses
            .resolve_access(
                address,
                match width {
                    Width::Byte => 1,
                    Width::Half => 2,
                    Width::Word => 4,
                },
            )
            .ok_or(Error::Unmapped(address))
    }
    // A gated register read returns zero without latching calendar shadows
    // or consuming words from a crypto peripheral.
    fn read_clock_gated(&self, id: ComponentId) -> bool {
        !self.domains.enabled[id.0]
            && matches!(
                self.components[id.0],
                Component::RtcU5(_)
                    | Component::Tamp(_)
                    | Component::HashU5(_)
                    | Component::AesU5(_)
            )
    }
    /// Direct word accesses only. Use the actual target map, not a peripheral
    /// address pattern (other devices have registers at these offsets too).
    pub(crate) fn gpio_word(&self, address: u64, offset: u32) -> bool {
        if address % 4 != 0 {
            return false;
        }
        self.resolve(address, Width::Word).is_ok_and(|(id, off)| {
            off == offset
                && matches!(self.components[id.0], Component::Gpio(_))
                && self.domains.enabled[id.0]
                && !self.domains.held[id.0]
        })
    }
    pub fn read(&mut self, address: u64, width: Width) -> Result<u32, Error> {
        let (id, offset) = self.resolve(address, width)?;
        if self.read_clock_gated(id) {
            crate::ip::access::check(
                offset,
                Access {
                    position: self.now,
                    width,
                },
                0x400,
            )?;
            return Ok(0);
        }
        let access = Access {
            position: self.now,
            width,
        };
        // GPIO::read is peek. Avoid invalidating the whole deadline cache on
        // every poll, but keep the observation and unknown-input policy below.
        let value = if let Component::Gpio(g) = &self.components[id.0] {
            g.peek(offset, access)?
        } else {
            self.components[id.0].read(offset, access)?
        };
        self.observe_access(id, offset, None, width);
        for (pin, level) in self
            .pins
            .unknown_gpio_read(id, offset, width, &self.components)
        {
            self.soft_warnings.record(
                self.now,
                WarningSource::Pin(pin),
                SoftWarningKind::UnknownGpioRead { level },
            );
        }
        if !matches!(self.components[id.0], Component::Gpio(_)) {
            self.effects(id, Effects::default());
        }
        Ok(value)
    }
    pub(crate) fn spin_cluster_clock_ok(&self) -> bool {
        {
            true
        }
    }
    /// Returns `Some(value)` iff reading 32-bit `address` is a pure, side-effect-free
    /// `GPIOx->IDR` read whose value cannot change until an external pin input or
    /// peripheral event occurs, and produces zero soft warnings.
    pub(crate) fn pure_gpio_idr_read(&self, address: u64) -> Option<u32> {
        if address % 4 != 0 {
            return None;
        }
        let (id, offset) = self.resolve(address, Width::Word).ok()?;
        if offset != crate::ip::gpio::IDR {
            return None;
        }
        if !matches!(self.components[id.0], Component::Gpio(_)) {
            return None;
        }
        if self.read_clock_gated(id) {
            return Some(0);
        }
        if !self
            .pins
            .unknown_gpio_read(id, offset, Width::Word, &self.components)
            .is_empty()
        {
            return None;
        }
        self.components[id.0]
            .peek(
                offset,
                Access {
                    position: self.now,
                    width: Width::Word,
                },
            )
            .ok()
    }
    /// Pure read of a status register eligible for `spin_ff` fast-forward:
    /// GPIO IDR, SPIv1 SR (when OVR/MODF clear), SPIv2 SR, or GPDMA CxSR.
    /// Returns `(value, optional_change_deadline)` where `Some(t)` is a safe lower
    /// bound on when the polled register may change due to active SPI/DMA transfers.
    pub(crate) fn pure_spin_mmio_read(&self, address: u64) -> Option<(u32, Option<u64>)> {
        if let Some(v) = self.pure_gpio_idr_read(address) {
            return Some((v, None));
        }
        if !self.accel.spi_batch || address % 4 != 0 {
            return None;
        }
        let (id, offset) = self.resolve(address, Width::Word).ok()?;
        if self.read_clock_gated(id) {
            return None;
        }
        match &self.components[id.0] {
            Component::SpiV1(s) if offset == 0x08 && s.sr_read_is_pure() => {
                let fast = self.spi_fast_eligible(id);
                let v = s
                    .peek(
                        offset,
                        Access {
                            position: self.now,
                            width: Width::Word,
                        },
                    )
                    .ok()?;
                Some((v, s.sr_change_deadline(fast)))
            }
            Component::SpiV2(s) if offset == 0x14 => {
                let fast = self.spi_fast_eligible(id);
                let v = s
                    .peek(
                        offset,
                        Access {
                            position: self.now,
                            width: Width::Word,
                        },
                    )
                    .ok()?;
                Some((v, s.sr_change_deadline(fast)))
            }
            Component::Gpdma(d) if crate::ip::gpdma::Gpdma::is_pure_sr_offset(offset) => {
                let v = d
                    .peek(
                        offset,
                        Access {
                            position: self.now,
                            width: Width::Word,
                        },
                    )
                    .ok()?;
                let due = self.spin_bus_quiet_until()?;
                Some((v, (due != u64::MAX).then_some(due)))
            }
            _ => None,
        }
    }
    /// True when reading `address` is a side-effect-free SPI/GPDMA status poll that
    /// does not need a mid-frame fast-SPI transfer to be split into half-bit edges.
    pub(crate) fn is_deferrable_spi_dma_sr_read(&self, address: u64) -> bool {
        if !self.transaction_spi() || address % 4 != 0 {
            return false;
        }
        let Ok((id, offset)) = self.resolve(address, Width::Word) else {
            return false;
        };
        if self.read_clock_gated(id) {
            return false;
        }
        match &self.components[id.0] {
            Component::SpiV1(s) => offset == 0x08 && s.sr_read_is_pure(),
            Component::SpiV2(_) => offset == 0x14,
            Component::Gpdma(_) => crate::ip::gpdma::Gpdma::is_pure_sr_offset(offset),
            _ => false,
        }
    }
    pub fn peek(&self, address: u64, width: Width) -> Result<u32, Error> {
        let (id, offset) = self.resolve(address, width)?;
        if self.read_clock_gated(id) {
            crate::ip::access::check(
                offset,
                Access {
                    position: self.now,
                    width,
                },
                0x400,
            )?;
            return Ok(0);
        }
        Ok(self.components[id.0].peek(
            offset,
            Access {
                position: self.now,
                width,
            },
        )?)
    }
    pub fn write(&mut self, address: u64, value: u32, width: Width) -> Result<(), Error> {
        let (id, offset) = self.resolve(address, width)?;
        if !self.domains.enabled[id.0] || self.domains.held[id.0] {
            crate::ip::access::check(
                offset,
                Access {
                    position: self.now,
                    width,
                },
                u32::MAX,
            )?;
            self.soft_warnings.record(
                self.now,
                WarningSource::Component(id),
                crate::diagnostics::SoftWarningKind::AccessBoundary {
                    offset,
                    limitation: AccessLimitation::ClockDisabledWrite,
                },
            );
            return Ok(());
        }
        let warning = match &self.components[id.0] {
            Component::Usart(u) => u.rx_width_warning(
                offset,
                value,
                Access {
                    position: self.now,
                    width,
                },
            ),
            _ => None,
        };
        let e = self.components[id.0].write(
            offset,
            value,
            Access {
                position: self.now,
                width,
            },
        )?;
        if let Some(kind) = warning {
            self.soft_warnings
                .record(self.now, WarningSource::Component(id), kind);
        }
        if let Component::Timer(timer) = &self.components[id.0] {
            if let Some(due) = timer.posted_update() {
                self.posted_until = self.posted_until.max(due);
            }
        }
        self.observe_access(id, offset, Some(value), width);
        if self.cpu_active
            && self.components[id.0].dma_effect_phase() == DmaEffectPhase::CpuRetirement
        {
            self.cpu_dma_dirty = true;
        }
        if matches!(self.components[id.0], Component::Rcc(_) | Component::Pwr(_))
            || (matches!(offset & !3, 0x24 | 0x38)
                && matches!(&self.components[id.0], Component::System(s) if s.h5_power().is_some()))
        {
            self.apply_domains();
        }
        if matches!(
            self.components[id.0],
            Component::Gpio(_)
                | Component::Exti(_)
                | Component::Syscfg(_)
                | Component::SpiV1(_)
                | Component::SpiV2(_)
                | Component::Rcc(_)
        ) {
            self.bump_topology();
        }
        if self.is_component_gpdma(id) {
            self.mark_dma_watch_dirty();
        }
        self.effects(id, e);
        Ok(())
    }
    fn observe_access(&mut self, id: ComponentId, offset: u32, value: Option<u32>, width: Width) {
        let access = Access {
            position: self.now,
            width,
        };
        let limitation = self.components[id.0].access_limitation(offset, value, access);

        if let Some(kind) = limitation {
            // Keep the raw observation ABI; share a bounded legacy-kind summary.
            if kind != AccessLimitation::ReadOnlyWriteIgnored {
                self.soft_warnings.record(
                    self.now,
                    WarningSource::Component(id),
                    SoftWarningKind::AccessBoundary {
                        offset: offset & !3,
                        limitation: kind,
                    },
                );
            }
            self.record(EventKind::ModelLimitation {
                component: id,
                offset,
                width,
                value,
                kind,
            });
        }
    }
    /// Local reset: clear that instance's registers, IRQ source and queued work involving it.
    /// Other sources, clocks, pending deliveries and the global position are preserved.
    pub fn reset_instance(&mut self, id: ComponentId) -> Result<(), Error> {
        if let Some(i) = self.domains.controllers.iter().position(|&c| c == id) {
            self.dma_bus.cancel(i);
        }
        self.components
            .get_mut(id.0)
            .ok_or(Error::UnknownComponent(id))?
            .reset(self.now);
        self.pins
            .reset_timer_inputs(id, &mut self.components, self.now);
        self.pending.retain(|work| match *work {
            Work::Deadline(target) => target != id,
            Work::Trigger { source, target, .. } => source != id && target != id,
            Work::Input { .. }
            | Work::Analog { .. }
            | Work::Digital(_)
            | Work::DmaYield
            | Work::DmaRetirement
            | Work::PartInput { .. }
            | Work::PartDeadline(_)
            | Work::Frame { .. }
            | Work::SerialFault { .. }
            | Work::SerialByte { .. } => true,
        });
        self.effects(id, Effects::default());
        self.record(EventKind::Reset(id));
        if matches!(self.components[id.0], Component::Rcc(_)) {
            self.apply_domains();
        }
        if matches!(self.components[id.0], Component::Pwr(_)) {
            self.refresh_supplies();
        }
        self.bump_topology();
        self.mark_dma_watch_dirty();
        Ok(())
    }
    /// Drain each logical boundary before advancing again. Deadline work follows component
    /// declaration order, then effects propagate FIFO in route declaration order.
    /// A budget unit is one IP transition, trigger, external input, or net propagation.
    pub fn advance_to(&mut self, target: u64, budget: usize) -> Result<usize, Error> {
        if target < self.now {
            return Err(Error::TimeReversal);
        }
        let mut processed = 0;
        loop {
            if self.reset_request.is_some() {
                return Ok(processed);
            }
            if self.pending.is_empty() {
                let next = self.earliest_deadline();
                match next {
                    Some(next) if next <= target => {
                        if budget.saturating_sub(processed) >= 2 {
                            if let Some(spi_id) = self.single_batched_spi_at(next) {
                                let _ = self.step_batched_spi_cached(spi_id, next);
                                processed += 1;
                                continue;
                            }
                        }
                        self.now = next;
                        if self.cpu_dma_settle_at == Some(next) {
                            self.pending.push_back(Work::DmaRetirement);
                        }
                        if self.dma_bus.next == Some(next) {
                            self.pending.push_back(Work::DmaYield);
                        }
                        let due = self.components.deadlines();
                        if due.all == Some(next) {
                            if let Some(id) = due.unique {
                                self.pending.push_back(Work::Deadline(id));
                            } else {
                                for (i, component) in self.components.iter().enumerate() {
                                    if component.next_deadline() == Some(next) {
                                        self.pending.push_back(Work::Deadline(ComponentId(i)));
                                    }
                                }
                            }
                        }
                        for (part, deadline) in self.board.deadlines(self.clock_hz()) {
                            if deadline == next {
                                self.pending.push_back(Work::PartDeadline(part));
                            }
                        }
                        // Due components keep their original timestamps/order. CPU
                        // networks settle at the completed instruction boundary,
                        // before the first external input at that same position.
                        if self.cpu_settle_at == Some(next) {
                            self.cpu_settle_at = None;
                            self.pending
                                .extend(self.cpu_nets.drain(..).map(Work::Digital));
                        }
                        // All external kinds share one insertion sequence. Dispatch just
                        // one, then drain its causal work before the next same-time input.
                        let input = [
                            self.inputs.first_key_value().map(|(k, _)| (*k, 0)),
                            self.analog_inputs.first_key_value().map(|(k, _)| (*k, 1)),
                            self.serial_inputs.first_key_value().map(|(k, _)| (*k, 2)),
                            self.part_inputs.first_key_value().map(|(k, _)| (*k, 3)),
                            self.frame_inputs.first_key_value().map(|(k, _)| (*k, 4)),
                        ]
                        .into_iter()
                        .flatten()
                        .filter(|((position, _), _)| *position == next)
                        .min();
                        match input.map(|(_, kind)| kind) {
                            Some(0) => {
                                let (_, (pin, drive)) = self.inputs.pop_first().unwrap();
                                self.pending.push_back(Work::Input { pin, drive });
                            }
                            Some(1) => {
                                let (_, (pin, value)) = self.analog_inputs.pop_first().unwrap();
                                self.pending.push_back(Work::Analog { pin, value });
                            }
                            Some(2) => {
                                let (_, work) = self.serial_inputs.pop_first().unwrap();
                                self.pending.push_back(work);
                            }
                            Some(3) => {
                                let (_, (part, input)) = self.part_inputs.pop_first().unwrap();
                                self.pending.push_back(Work::PartInput { part, input });
                            }
                            Some(4) => {
                                let (_, (component, input)) =
                                    self.frame_inputs.pop_first().unwrap();
                                self.pending.push_back(Work::Frame { component, input });
                            }
                            _ => {}
                        }
                    }
                    _ => {
                        self.now = target;
                        return Ok(processed);
                    }
                }
            }
            if processed == budget {
                return Err(Error::BudgetExceeded {
                    position: self.now,
                    processed,
                    pending: self.pending_count(),
                });
            }
            match self.pending.pop_front().expect("nonempty work queue") {
                Work::DmaRetirement => {
                    self.cpu_dma_settle_at = None;
                    self.cpu_dma_dirty = false;
                }
                Work::Frame { component, input } => self.deliver_frame(component, input)?,
                Work::PartInput { part, input } => {
                    let hz = self.clock_hz();
                    let changed = self
                        .board
                        .get_mut(part)?
                        .input(input.clone(), self.now, hz)
                        .map_err(Error::UnsupportedCapability)?;
                    self.record(EventKind::PartInput { part, input });
                    self.part_effects(part, changed);
                }
                Work::PartDeadline(part) => {
                    let hz = self.clock_hz();
                    let changed = self.board.get_mut(part)?.on_deadline(self.now, hz);
                    if self.board.get(part)?.nor().is_some() {
                        self.xip_dirty = true;
                    }
                    self.part_effects(part, changed);
                }
                Work::SerialFault { component, fault } => {
                    match (&mut self.components[component.0], fault) {
                        (Component::SpiV1(s), SerialFault::Spi(f)) => {
                            s.inject_fault(f).map_err(Error::UnsupportedCapability)?
                        }
                        (Component::SpiV2(s), SerialFault::Spi(f)) => {
                            s.inject_fault(f).map_err(Error::UnsupportedCapability)?
                        }
                        (Component::I2cV1(i), SerialFault::I2c(f)) => i.inject_fault(f),
                        (Component::I2c(i), SerialFault::I2c(f)) => i.inject_fault(f, self.now),
                        _ => unreachable!("fault type validated before scheduling"),
                    }
                    self.record(EventKind::SerialFault { component, fault });
                    self.effects(component, Effects::default());
                }
                Work::SerialByte {
                    component,
                    byte,
                    flags,
                } => {
                    match &mut self.components[component.0] {
                        Component::UsartV2(u) => {
                            u.enqueue_rx(self.now, byte, flags).map_err(Error::Access)?;
                            u.run_to(self.now);
                        }
                        Component::Usart(u) => {
                            u.inject_rx_byte(self.now, byte, flags)
                                .map_err(Error::Access)?;
                        }
                        _ => unreachable!(),
                    }
                    self.record(EventKind::SerialByte {
                        component,
                        byte,
                        flags,
                        incoming: true,
                    });
                    self.effects(component, Effects::default());
                }
                Work::DmaYield => {
                    self.dma_bus.release(self.now);
                }
                Work::Analog { pin, value } => {
                    self.analog_values.insert(pin, value);
                }
                Work::Deadline(id) => {
                    self.sample_analog(id);
                    if matches!(self.components[id.0], Component::FdCan(_)) {
                        self.finish_can_bus(id);
                    }
                    if let Component::OctoSpi(x) = &self.components[id.0] {
                        if x.transfer_due(self.now) {
                            let peer = self.octo_peer(x.lines());
                            let hz = self.clock_hz();
                            let Component::OctoSpi(x) = &mut self.components[id.0] else {
                                unreachable!()
                            };
                            let nor = peer.and_then(|p| self.board.get_mut(p).ok()?.nor_mut());
                            x.shift(self.now, hz, nor);
                            if let Some(peer) = peer {
                                self.part_effects(peer, false);
                            }
                        }
                    }
                    let e = if let Component::OctoSpi(x) = &mut self.components[id.0] {
                        if x.next_deadline() == Some(self.now) {
                            x.on_deadline()
                        } else {
                            Effects::default()
                        }
                    } else {
                        self.components[id.0].on_deadline()
                    };
                    self.flash_due |= matches!(self.components[id.0], Component::FlashH5(_));
                    match &mut self.components[id.0] {
                        Component::UsartV2(u) => {
                            let out = u.take_tx();
                            for (_, byte) in out {
                                self.record(EventKind::SerialByte {
                                    component: id,
                                    byte,
                                    flags: 0,
                                    incoming: false,
                                });
                            }
                        }
                        Component::Usart(u) => {
                            let out = u.take_tx();
                            for (_, byte) in out {
                                self.record(EventKind::SerialByte {
                                    component: id,
                                    byte,
                                    flags: 0,
                                    incoming: false,
                                });
                            }
                        }
                        _ => {}
                    }
                    if matches!(self.components[id.0], Component::Rcc(_)) {
                        self.apply_domains();
                    }
                    {
                        let invalid = match &mut self.components[id.0] {
                            Component::Adc(a) => std::mem::take(&mut a.invalid_inputs),
                            Component::AdcF4(a) => std::mem::take(&mut a.invalid_inputs),
                            _ => 0,
                        };
                        if invalid != 0 {
                            self.soft_warnings.record(
                                self.now,
                                WarningSource::Component(id),
                                crate::diagnostics::SoftWarningKind::UnknownAnalogInput {
                                    channels: invalid,
                                },
                            );
                        }
                    }
                    self.effects(id, e);
                }
                Work::Trigger {
                    source,
                    target,
                    port,
                    rising,
                } => {
                    self.record(EventKind::Trigger { source, target });
                    let e = self.components[target.0].trigger(port, self.now, rising);
                    self.effects(target, e);
                }
                Work::Input { pin, drive } => {
                    self.bump_topology();
                    self.record(EventKind::Input { pin, drive });
                    for net in self.pins.input(pin, drive) {
                        self.pending.push_back(Work::Digital(net));
                    }
                }
                Work::Digital(net) => {
                    self.bump_topology();
                    let hz = self.clock_hz();
                    let (changes, affected, timer_effects, part_effects) = self.pins.propagate(
                        net,
                        &mut self.components,
                        &mut self.board,
                        self.now,
                        hz,
                        &mut self.soft_warnings,
                    );
                    for (part, changed) in part_effects {
                        self.part_effects(part, changed);
                    }
                    for (pin, level) in changes {
                        self.record(EventKind::Pin { pin, level });
                    }
                    for id in affected {
                        self.refresh_irqs(id);
                    }
                    for (id, e) in timer_effects {
                        self.effects(id, e);
                    }
                }
            }
            processed += 1;
        }
    }
}
