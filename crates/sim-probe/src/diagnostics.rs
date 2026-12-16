//! Per-machine software diagnostics and model-boundary observations. Actions affect
//! execution control and reporting, never hardware flags.
//! Adapted from legacy spike/probe/src/diag.rs: shared kind names, independent
//! counts and bounded first records. Machine-owned instead of thread-local DIAG.
use crate::{
    component::{AccessLimitation, ComponentId},
    fabric::{digital::Level, pinmux::PinId},
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WarningSource {
    Part(crate::board::PartId),
    Component(ComponentId),
    Pin(PinId),
    UartRx { component: ComponentId, pin: PinId },
    Exti { component: ComponentId, line: u8 },
    Memory { pc: u32, address: u32 },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoftWarningKind {
    FloatingPoint(crate::core::fpu::FpErr),
    IntDivByZero,
    MemManageFault {
        address: u32,
        write: bool,
        exec: bool,
        mmfsr: u8,
    },
    BusFault {
        address: u32,
        write: bool,
    },
    NullAccess {
        address: u32,
        len: u16,
        write: bool,
    },
    StackOverflow {
        sp: u32,
        limit: u32,
    },
    HardFault {
        cfsr: u32,
    },
    UnalignedAccess {
        address: u32,
        write: bool,
    },
    UartRxOverrun,
    WatchdogReset,
    SystemReset,
    DmaTransferError {
        channel: u8,
        address: u32,
    },
    DmaUserSetting {
        channel: u8,
    },
    AnalogSupplyOff,

    Ethernet(crate::ip::eth_f4::EthWarning),
    PartProtocol(crate::parts::PartDiagnosticKind),
    UnknownPartInput {
        port: u8,
        level: Level,
    },
    FlashMemoryChangeFailed {
        address: u32,
    },
    LegacySerialClockTransition,
    TimeRangeExhausted,
    UnknownSpiInput {
        signal: crate::ip::spi_v1::SpiSignal,
        level: Level,
    },
    UnknownI2cInput {
        port: u8,
        level: Level,
    },
    ClockPhaseApproximation,
    AccessBoundary {
        offset: u32,
        limitation: AccessLimitation,
    },
    RxWordLengthChanged {
        retained_bits: u8,
        requested_bits: u8,
    },
    StrongDriveConflict,
    UnknownAnalogInput {
        channels: u32,
    },
    UnknownTimerInput {
        channel: u8,
        level: Level,
    },
    UnknownGpioRead {
        level: Level,
    },
    UnknownUartRx {
        level: Level,
    },
    UnknownExtiInput {
        level: Level,
    },
    DmaBufferRace {
        channel: u8,
        address: u32,
        ahead: u32,
        fifo: u32,
    },
    HeapDoubleFree {
        ptr: u32,
    },
    HeapInvalidFree {
        ptr: u32,
        interior: bool,
    },
    HeapUseAfterFree {
        address: u32,
        len: u16,
        write: bool,
    },
    HeapOverflow {
        address: u32,
        len: u16,
        write: bool,
    },
    HeapUnallocatedAccess {
        address: u32,
        len: u16,
        write: bool,
    },
    ObjectBounds {
        address: u32,
        len: u16,
        write: bool,
        rel_lo: i32,
        rel_hi: i32,
    },
}
impl SoftWarningKind {
    pub fn legacy_kind(self) -> &'static str {
        match self {
            Self::FloatingPoint(kind) => kind.name(),
            Self::IntDivByZero => "int_div_by_zero",
            Self::MemManageFault { .. } => "mem_manage_fault",
            Self::BusFault { .. } => "bus_fault",
            Self::NullAccess { .. } => "null_access",
            Self::StackOverflow { .. } => "stack_overflow",
            Self::HardFault { .. } => "hard_fault",
            Self::UnalignedAccess { .. } => "unaligned_access",
            Self::UartRxOverrun => "uart_rx_overrun",
            Self::WatchdogReset => "watchdog_reset",
            Self::SystemReset => "system_reset",
            Self::DmaTransferError { .. } => "dma_transfer_error",
            Self::DmaUserSetting { .. } => "dma_user_setting",
            Self::AnalogSupplyOff => "analog_supply_off",
            Self::Ethernet(kind) => kind.legacy_kind(),
            Self::PartProtocol(kind) => kind.legacy_kind(),
            Self::AccessBoundary {
                limitation: AccessLimitation::RegisterNotModeled,
                ..
            }
            | Self::AccessBoundary {
                limitation: AccessLimitation::RegisterPlaceholder,
                ..
            } => "unmodeled_access",
            Self::AccessBoundary {
                limitation: AccessLimitation::ClockDisabledWrite,
                ..
            } => "clock_off_write",
            Self::AccessBoundary {
                limitation: AccessLimitation::WriteProtected,
                ..
            } => "write_protected",
            Self::AccessBoundary {
                limitation: AccessLimitation::SerialTxDisabled,
                ..
            } => "uart_tx_disabled",
            Self::AccessBoundary {
                limitation: AccessLimitation::SerialTxOverwrite,
                ..
            } => "uart_tx_overrun",
            Self::AccessBoundary {
                limitation: AccessLimitation::KernelClockOff,
                ..
            } => "kernel_clock_off",
            Self::AccessBoundary { .. } => "partial_model",
            Self::RxWordLengthChanged { .. }
            | Self::ClockPhaseApproximation
            | Self::LegacySerialClockTransition
            | Self::FlashMemoryChangeFailed { .. }
            | Self::TimeRangeExhausted => "partial_model",
            Self::StrongDriveConflict => "pin_contention",
            Self::DmaBufferRace { .. } => "dma_buffer_race",
            Self::HeapDoubleFree { .. } => "heap_double_free",
            Self::HeapInvalidFree { .. } => "heap_invalid_free",
            Self::HeapUseAfterFree { .. } => "heap_use_after_free",
            Self::HeapOverflow { .. } => "heap_overflow",
            Self::HeapUnallocatedAccess { .. } => "heap_unallocated_access",
            Self::ObjectBounds { .. } => "object_bounds",
            _ => "floating_input",
        }
    }
    pub fn continuation_rule(self) -> &'static str {
        match self {
            Self::Ethernet(_) => "Retain legacy functional path rules: unknown MDIO samples one; unavailable RMII clocks stall TX/reset, and disconnected data paths drop frames. No diagnostic-generated flags, IRQs, packets or time advancement.",
            Self::PartProtocol(_) => "Observe the external part's protocol violation using its documented legacy continuation rule. Never inject MCU flags, IRQs or expected pixels from a diagnostic.",
            Self::AccessBoundary { limitation: AccessLimitation::FlashTimingApproximation, .. } => "Apply the legacy Flash data change immediately and model BSY using typical operation times; same-bank CPU reads are not stalled. Timing is functional, not a hardware-validated wait-state model.",
            Self::FlashMemoryChangeFailed { .. } => "The executor could not fully apply a Flash change, including its existing executed-code limitation. Preserve the actual memory outcome and report validation limited; do not fabricate successful programming or flush code caches silently.",
            Self::LegacySerialClockTransition => "Preserve this serial version's legacy in-flight clock policy; existing deadlines are not generally rephased. Mid-frame gate/source/divider behavior is not validated against hardware. No diagnostic-generated hardware flags or IRQ.",
            Self::TimeRangeExhausted => "The future transition exceeds the logical time range. Do not wrap time or invent completion; keep current hardware state without scheduling that transition, and mark the run validation-limited.",
            Self::UnknownPartInput { .. } => "Do not turn an unknown net into a boolean edge. Retain the part's initial or last known input state; behavior through the unknown interval is validation-limited.",
            Self::UnknownSpiInput { .. } => "Keep the legacy zero fallback for unknown serial data and ignore unknown clock/select input callbacks. No diagnostic-generated error flags; transfers through unknown levels are validation-limited.",
            Self::UnknownI2cInput { .. } => "Keep the existing input policy: deliver I2C line changes only when both inputs are known. No synthetic ACK, arbitration loss or error IRQ; timing through the unknown interval is not validated.",
            Self::ClockPhaseApproximation=>"Retain remaining kernel cycles and line drives across gating; exact in-flight hardware phase is unverified. Never replay events in the past.",
            Self::AccessBoundary { .. } => "Keep the documented legacy stored/ignored register behaviour; no missing hardware activity is synthesized. See limitation detail.",
            Self::RxWordLengthChanged { .. } => "Retain the current frame's latched width; next frame uses new M. Disabling RX still discards the frame. No diagnostic-generated IRQ/error flag.",
            Self::StrongDriveConflict => "Preserve Conflict, do not arbitrate High/Low. Consumers retain their documented unknown-input rules.",
            Self::UnknownAnalogInput{..}=>"Use the legacy zero-code fallback for floating/disconnected/conflicting analog inputs; mark validation limited, without diagnostic-generated IRQ.",
            Self::UnknownTimerInput { .. } => "Ignore unknown-to-known transitions; do not invent capture, encoder count, trigger or IRQ. Resume on a later known edge.",
            Self::UnknownGpioRead { .. } => "Return zero for the unknown IDR bit; no diagnostic-generated EXTI edge or hardware error.",
            Self::UnknownUartRx { .. } => "Discard incomplete RX and cancel idle timing; no fabricated received word/error flag. Resume on a later known start edge.",
            Self::UnknownExtiInput { .. } => "Do not infer an edge through unknown level; keep existing pending flags unchanged.",
            Self::DmaBufferRace { .. } => "Keep the DMA transfer running with refreshed memory bytes without injecting faults; bytes within the channel FIFO window ahead of SAR are timing-dependent and mark the run validation-limited.",
            Self::HeapDoubleFree { .. }
            | Self::HeapInvalidFree { .. }
            | Self::HeapUseAfterFree { .. }
            | Self::HeapOverflow { .. }
            | Self::HeapUnallocatedAccess { .. } => "Software heap oracle observation (not hardware MPU enforcement). Action follows per-instance diagnostic policy (ignore/log/pause/stop).",
            Self::IntDivByZero
            | Self::MemManageFault {..}
            | Self::BusFault { .. }
            | Self::NullAccess { .. }
            | Self::StackOverflow { .. }
            | Self::HardFault { .. }
            | Self::UnalignedAccess { .. }
            | Self::UartRxOverrun
            | Self::WatchdogReset
            | Self::SystemReset
            | Self::DmaTransferError { .. }
            | Self::DmaUserSetting { .. }
            | Self::AnalogSupplyOff
            | Self::FloatingPoint(_) => "Observe the event and preserve the modeled hardware behavior.",
            Self::ObjectBounds { .. } => "Software call-guard observation (not hardware MPU enforcement). Aligned 4/8-byte trailing reads are exempt; writes are never exempt.",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticAction {
    Ignore,
    Log,
    Pause,
    Stop,
}
impl DiagnosticAction {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "ignore" => Ok(Self::Ignore),
            "log" => Ok(Self::Log),
            "pause" => Ok(Self::Pause),
            "stop" => Ok(Self::Stop),
            other => Err(format!(
                "diagnostic action must be ignore|log|pause|stop, got {other}"
            )),
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ignore => "ignore",
            Self::Log => "log",
            Self::Pause => "pause",
            Self::Stop => "stop",
        }
    }
}

pub const DIAGNOSTIC_KINDS: &[&str] = &[
    "unmodeled_access",
    "clock_off_write",
    "write_protected",
    "uart_tx_disabled",
    "uart_tx_overrun",
    "kernel_clock_off",
    "partial_model",
    "pin_contention",
    "dma_buffer_race",
    "floating_input",
    "ws2812_timing",
    "ws2812_bits",
    "display_cmd_timing",
    "display_window",
    "display_params",
    "display_not_shown",
    "display_spi_clock",
    "display_unknown_cmd",
    "phy_mdc_timing",
    "rmii_path",
    "rmii_pin_speed",
    "heap_double_free",
    "heap_invalid_free",
    "heap_use_after_free",
    "heap_overflow",
    "heap_unallocated_access",
    "object_bounds",
    "int_div_by_zero",
    "mem_manage_fault",
    "bus_fault",
    "null_access",
    "stack_overflow",
    "hard_fault",
    "unaligned_access",
    "uart_rx_overrun",
    "watchdog_reset",
    "system_reset",
    "dma_transfer_error",
    "dma_user_setting",
    "analog_supply_off",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticTrap {
    pub kind: &'static str,
    pub action: DiagnosticAction,
    pub position: u64,
    pub warning: SoftWarning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SoftWarning {
    pub source: WarningSource,
    pub kind: SoftWarningKind,
    pub first_position: u64,
    pub last_position: u64,
    pub occurrences: u64,
}
#[derive(Clone, Debug, Default)]
pub(crate) struct SoftWarnings {
    null_sites: std::collections::BTreeSet<u32>,
    first: Vec<SoftWarning>,
    counts: BTreeMap<&'static str, u64>,
    dropped_records: u64,
    actions: BTreeMap<&'static str, DiagnosticAction>,
    trap: Option<DiagnosticTrap>,
}
impl SoftWarnings {
    pub(crate) fn set_action(
        &mut self,
        kind: &str,
        action: DiagnosticAction,
    ) -> Result<(), String> {
        if kind == "all" {
            for &k in DIAGNOSTIC_KINDS {
                self.actions.insert(k, action);
            }
            return Ok(());
        }
        let canonical = DIAGNOSTIC_KINDS
            .iter()
            .copied()
            .find(|&k| k == kind)
            .ok_or_else(|| format!("unknown diagnostic kind: {kind}"))?;
        self.actions.insert(canonical, action);
        Ok(())
    }
    pub(crate) fn action(&self, kind: &str) -> DiagnosticAction {
        self.actions.get(kind).copied().unwrap_or(match kind {
            "int_div_by_zero" | "mem_manage_fault" | "bus_fault" | "null_access"
            | "stack_overflow" | "hard_fault" | "unaligned_access" | "uart_rx_overrun"
            | "watchdog_reset" | "system_reset" | "dma_transfer_error" | "dma_user_setting"
            | "analog_supply_off" => DiagnosticAction::Ignore,
            _ => DiagnosticAction::Log,
        })
    }
    pub(crate) fn actions(&self) -> &BTreeMap<&'static str, DiagnosticAction> {
        &self.actions
    }
    pub(crate) fn has_trap(&self) -> bool {
        self.trap.is_some()
    }
    pub(crate) fn take_trap(&mut self) -> Option<DiagnosticTrap> {
        self.trap.take()
    }
    pub(crate) fn record(&mut self, position: u64, source: WarningSource, kind: SoftWarningKind) {
        let legacy_kind = kind.legacy_kind();
        let action = self.action(legacy_kind);
        if action == DiagnosticAction::Ignore {
            return;
        }
        if let (SoftWarningKind::NullAccess { .. }, WarningSource::Memory { pc, .. }) =
            (kind, source)
        {
            if !self.null_sites.insert(pc) {
                return;
            }
        }
        let count = self.counts.entry(legacy_kind).or_default();
        *count = count.saturating_add(1);
        let warning_snapshot = if let Some(w) = self
            .first
            .iter_mut()
            .find(|w| w.source == source && w.kind == kind)
        {
            w.last_position = position;
            w.occurrences = w.occurrences.saturating_add(1);
            w.clone()
        } else {
            let entry = SoftWarning {
                source,
                kind,
                first_position: position,
                last_position: position,
                occurrences: 1,
            };
            if self.first.len() < 64 {
                self.first.push(entry.clone());
            } else {
                self.dropped_records = self.dropped_records.saturating_add(1);
            }
            entry
        };
        if matches!(action, DiagnosticAction::Pause | DiagnosticAction::Stop) && self.trap.is_none()
        {
            self.trap = Some(DiagnosticTrap {
                kind: legacy_kind,
                action,
                position,
                warning: warning_snapshot,
            });
        }
    }
    /// Repeat only logged GPIO samples from a proven, event-free period.
    /// Check the entire delta before updating anything: new keys, dropped
    /// entries and traps must stay on the ordinary recording path.
    pub(crate) fn repeat_gpio_reads(
        &mut self,
        before: &[SoftWarning],
        start: u64,
        period: u64,
        repeats: u64,
    ) -> bool {
        if self.trap.is_some() || self.dropped_records != 0 || self.first.len() != before.len() {
            return false;
        }
        for (old, new) in before.iter().zip(&self.first) {
            if old == new {
                continue;
            }
            if !matches!(new.kind, SoftWarningKind::UnknownGpioRead { .. })
                || !matches!(new.source, WarningSource::Pin(_))
                || self.action(new.kind.legacy_kind()) != DiagnosticAction::Log
                || old.source != new.source
                || old.kind != new.kind
                || old.first_position != new.first_position
                || new.occurrences <= old.occurrences
                || new.occurrences == u64::MAX
                || !(start..start + period).contains(&new.last_position)
            {
                return false;
            }
        }
        for (old, new) in before.iter().zip(&mut self.first) {
            if old != new {
                let extra = (new.occurrences - old.occurrences).saturating_mul(repeats);
                new.occurrences = new.occurrences.saturating_add(extra);
                new.last_position += period * repeats;
                let total = self.counts.entry(new.kind.legacy_kind()).or_default();
                *total = total.saturating_add(extra);
            }
        }
        true
    }

    pub(crate) fn records(&self) -> &[SoftWarning] {
        &self.first
    }
    pub(crate) fn counts(&self) -> &BTreeMap<&'static str, u64> {
        &self.counts
    }
    pub(crate) fn validation_limited(&self) -> bool {
        !self.counts.is_empty()
    }
    pub(crate) fn dropped_records(&self) -> u64 {
        self.dropped_records
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_kind_counts_survive_record_limit_and_keep_instances_independent() {
        let mut a = SoftWarnings::default();
        let b = SoftWarnings::default();
        for i in 0..70 {
            a.record(
                i,
                WarningSource::Pin(PinId(i as usize)),
                SoftWarningKind::StrongDriveConflict,
            );
        }
        assert_eq!(a.records().len(), 64);
        assert_eq!(a.counts().get("pin_contention"), Some(&70));
        assert!(a.validation_limited());
        assert_eq!(a.dropped_records(), 6);
        assert!(!b.validation_limited());
        a.record(
            80,
            WarningSource::Pin(PinId(0)),
            SoftWarningKind::StrongDriveConflict,
        );
        assert_eq!(a.records()[0].occurrences, 2);
        assert_eq!(a.counts().get("pin_contention"), Some(&71));
        assert_eq!(
            SoftWarningKind::UnknownUartRx {
                level: Level::Floating
            }
            .legacy_kind(),
            "floating_input"
        );
        assert_eq!(
            SoftWarningKind::RxWordLengthChanged {
                retained_bits: 8,
                requested_bits: 9
            }
            .legacy_kind(),
            "partial_model"
        );
    }
}
