//! Core reset and stall signals sampled before the next instruction. WAITI is
//! architectural state inside a runnable interpreter, not a reset/stall line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::chip::esp32s3) enum CoreLine {
    ResetHeld,
    Stalled,
    Runnable,
}
impl CoreLine {
    // rev0 SOC_APPCPU_HAS_CLOCK_GATING_BUG: CLKGATE_EN reads back,
    // but clearing it alone is not a reliable hardware stop.
    pub(in crate::chip::esp32s3) fn with_stall(self, stalled: bool) -> Self {
        if self == Self::Runnable && stalled {
            Self::Stalled
        } else {
            self
        }
    }
    pub(in crate::chip::esp32s3) fn app(ctrl: u32) -> Self {
        if ctrl & 4 != 0 {
            Self::ResetHeld
        } else if ctrl & 1 != 0 {
            Self::Stalled
        } else {
            Self::Runnable
        }
    }
}

// TRM 7.1: Core means both CPUs and the digital peripherals, excluding RTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::chip::esp32s3) enum Reset {
    /// Explicit board power cycle. Only this reset also drops NOR power.
    Chip,
    DeepWake,
    System(u8),
    Core(u8),
    Cpu {
        mask: u8,
        cause: u8,
    },
}
impl Reset {
    pub(in crate::chip::esp32s3) fn cpus(self) -> u8 {
        match self {
            Self::Cpu { mask, .. } => mask,
            _ => 3,
        }
    }
    pub(in crate::chip::esp32s3) fn cause(self) -> u8 {
        match self {
            Self::Chip => 1,
            Self::DeepWake => 5,
            Self::System(c) | Self::Core(c) | Self::Cpu { cause: c, .. } => c,
        }
    }
}
