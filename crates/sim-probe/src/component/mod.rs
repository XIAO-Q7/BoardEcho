//! Capabilities implemented by the phase-one timer, without a whole-machine context.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ComponentId(pub usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Access {
    /// Logical fixed-clock position, not CPU instructions or wall-clock time.
    pub position: u64,
    pub width: Width,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    Byte,
    Half,
    Word,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccessError {
    UnsupportedWidth,
    Unaligned,
    UnknownRegister(u32),
    UnsupportedValue { offset: u32, value: u32 },
    ReadOnly(u32),
    PeekUnsupported,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Effects {
    /// One update pulse, never a sticky boolean in the Fabric queue.
    pub update: bool,
}

/// When a CPU MMIO access makes its digital-network effects observable.
/// Host accesses and timed transitions always settle at their current position.
/// This capability does not delay register mutation, IRQ outputs, or trigger pulses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DigitalEffectPhase {
    Access,
    CpuRetirement,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmaEffectPhase {
    Access,
    CpuRetirement,
}

/// Observation of a successful compatibility access, never a fault or a hardware event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessLimitation {
    /// No register behaviour: reads return zero and writes are ignored.
    RegisterNotModeled,
    /// Explicit legacy generic register storage, without peripheral behaviour.
    RegisterPlaceholder,
    /// Readback storage only; no hardware behaviour is implemented.
    RegisterStoredOnly,
    /// Register-aligned bits retained without implementing their requested feature.
    BitsNotModeled {
        bits: u32,
    },
    /// EXTICR fields selecting ports absent from this topology; no input is connected.
    UnavailablePort {
        fields: u8,
    },
    ReadOnlyWriteIgnored,
    ClockDisabledWrite,
    WriteProtected,
    SerialTxDisabled,
    SerialTxOverwrite,
    KernelClockOff,
    FlashTimingApproximation,
}

pub trait MmioDevice {
    fn dma_effect_phase(&self) -> DmaEffectPhase {
        DmaEffectPhase::Access
    }
    fn digital_effect_phase(&self) -> DigitalEffectPhase {
        DigitalEffectPhase::Access
    }
    /// Pure capability query after successful access. None is a read, Some is the
    /// original write payload. No latch, peer access, clock advance, or logging.
    /// Implementations suppress zero writes (safe clears); repeated real accesses
    /// are observed separately. Machine::peek never calls or records this query.
    fn access_limitation(
        &self,
        _offset: u32,
        _value: Option<u32>,
        _access: Access,
    ) -> Option<AccessLimitation> {
        None
    }
    fn read(&mut self, offset: u32, access: Access) -> Result<u32, AccessError>;
    fn write(&mut self, offset: u32, value: u32, access: Access) -> Result<Effects, AccessError>;
    fn peek(&self, _offset: u32, _access: Access) -> Result<u32, AccessError> {
        Err(AccessError::PeekUnsupported)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetCause {
    Standby,
    Software,
    IndependentWatchdog,
    WindowWatchdog,
}
pub trait Timed {
    fn next_deadline(&self) -> Option<u64>;
    /// Called exactly at the next deadline; one bounded model transition.
    fn on_deadline(&mut self) -> Effects;
}

pub trait IrqSource {
    fn irq_level(&self) -> bool;
}

pub trait TriggerPort {
    fn trigger(&mut self, position: u64) -> Effects;
}

pub trait Resettable {
    fn reset(&mut self, position: u64);
}
