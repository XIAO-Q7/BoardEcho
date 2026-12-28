//! Minimal single-threaded Cortex-M architecture state; no global/TLS instance slots.
mod alignment;
mod cortex_m;

pub mod mpu;

mod system;
pub(crate) use system::CoreFeatures;

pub mod xtensa;
#[cfg(test)]
mod reset_tests {
    use super::*;
    #[test]
    fn aircr_reset_requires_key_and_latches_until_serviced() {
        let mut n = Nvic::default();
        n.write(0xe000ed0c, 4, 4).unwrap();
        assert!(!n.take_reset());
        n.write(0xe000ed0c, 0x05fa0004, 4).unwrap();
        assert!(n.take_reset());
        assert!(!n.take_reset());
    }
}
pub use cortex_m::CortexM;
mod faults;
pub use faults::{FaultHistory, FaultRecord};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArchError {
    InvalidIrq(usize),
    Core(crate::core::CoreError),
    UnsupportedRegister(u64),
    UnsupportedWidth(usize),
    InvalidState(&'static str),
}
impl std::fmt::Display for ArchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for ArchError {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IrqState {
    pub enabled: bool,
    pub pending: bool,
    pub active: bool,
    pub source_level: bool,
    pub priority: u8,
}

impl IrqState {
    /// SCR.SEVONPEND signals a local event only on the transition to pending.
    fn pend(&mut self, scr: u32, event: &mut bool) {
        *event |= !self.pending && scr & (1 << 4) != 0;
        self.pending = true;
    }
}

/// Statically sized NVIC. Multiple register banks share one arbitration state.
#[derive(Clone)]
pub struct Nvic {
    system: system::System,
    reset_requested: bool,
    pending_event: bool,
    lines: Vec<IrqState>,
}
impl Default for Nvic {
    fn default() -> Self {
        Self::with_lines(32).expect("valid default IRQ count")
    }
}
impl Nvic {
    pub fn with_lines(n: usize) -> Result<Self, ArchError> {
        if !(1..=240).contains(&n) {
            return Err(ArchError::InvalidIrq(n));
        }
        Ok(Self {
            system: Default::default(),
            reset_requested: false,
            pending_event: false,
            lines: vec![IrqState::default(); n],
        })
    }
    pub fn state(&self, irq: usize) -> Result<IrqState, ArchError> {
        self.lines
            .get(irq)
            .copied()
            .ok_or(ArchError::InvalidIrq(irq))
    }
    pub fn sample_source(&mut self, irq: usize, level: bool) -> Result<(), ArchError> {
        let line = self.lines.get_mut(irq).ok_or(ArchError::InvalidIrq(irq))?;
        let rising = level && !line.source_level;
        line.source_level = level;
        // A fresh assertion latches even while active. A sustained active level
        // is only re-pended by complete(), not on every sample.
        if level && (rising || !line.active) {
            line.pend(self.system.scr, &mut self.pending_event);
        }
        Ok(())
    }
    pub fn eligible(&self, primask: bool) -> Result<Option<usize>, ArchError> {
        Ok(self
            .pending_exception(primask, 0, false)
            .and_then(|e| e.checked_sub(16)))
    }
    pub(crate) fn spin_quiet(&self) -> bool {
        !self.mpu().effectively_enabled(false) && self.spin_interrupts_quiet(0)
    }
    /// UART polling may run inside one ordinary handler. The currently
    /// executing exception is not itself a pending interrupt. Do not admit
    /// nesting, faults, a raised source, or even a masked pending line.
    pub(crate) fn spin_interrupts_quiet(&self, ipsr: usize) -> bool {
        if ipsr != 0 && (!matches!(ipsr, 11 | 14..) || self.system.active.as_slice() != [ipsr]) {
            return false;
        }
        !self.reset_requested
            && !self.pending_event
            && self
                .system
                .exceptions
                .iter()
                .chain(&self.lines)
                .enumerate()
                .all(|(i, line)| {
                    !line.pending && !line.source_level && line.active == (ipsr != 0 && i == ipsr)
                })
    }
    /// Read-only Flash polling cannot unmask a pending exception. Ask the
    /// actual arbiter, without acknowledging a line or clearing the event.
    pub(crate) fn flash_poll_quiet(&self, ipsr: usize, regs: crate::core::CpuRegisters) -> bool {
        let active_ok = if ipsr == 0 {
            self.system.active.is_empty()
        } else {
            matches!(ipsr, 11 | 14..) && self.system.active.as_slice() == [ipsr]
        };
        active_ok
            && !self.reset_requested
            && !self.pending_event
            && self
                .system
                .exceptions
                .iter()
                .chain(&self.lines)
                .enumerate()
                .all(|(i, line)| {
                    !line.source_level
                        && (i >= 14 || !line.pending)
                        && line.active == (ipsr != 0 && i == ipsr)
                })
            && self
                .pending_exception(regs.primask != 0, regs.basepri as u8, regs.faultmask != 0)
                .is_none()
    }

    pub fn wfi_wakeup(&self) -> bool {
        self.lines
            .iter()
            .chain(self.system.exceptions.iter())
            .any(|line| line.enabled && line.pending)
    }
    pub fn activate(&mut self, irq: usize) -> Result<(), ArchError> {
        self.state(irq)?;
        self.activate_exception(irq + 16)
    }
    pub fn complete(&mut self, irq: usize) -> Result<(), ArchError> {
        self.state(irq)?;
        self.complete_exception(irq + 16)
    }
    pub fn write(&mut self, address: u64, value: u32, width: usize) -> Result<(), ArchError> {
        if let Some(r) = self.system_write(address, value, width) {
            return r;
        }

        if let Some(first) = self.priority_index(address, width)? {
            for i in 0..width {
                self.lines[first + i].priority = (value >> (8 * i)) as u8 & 0xf0;
            }
            return Ok(());
        }
        if width != 4 {
            return Err(ArchError::UnsupportedWidth(width));
        }
        let (base, first) = self.bank(address)?;
        if base == 0xe000_e300 {
            return Err(ArchError::UnsupportedRegister(address));
        }
        for (bit, line) in self.lines.iter_mut().skip(first).take(32).enumerate() {
            if value & (1 << bit) == 0 {
                continue;
            }
            match base {
                0xe000_e100 => line.enabled = true,
                0xe000_e180 => line.enabled = false,
                0xe000_e200 => line.pend(self.system.scr, &mut self.pending_event),
                0xe000_e280 => line.pending = false,
                _ => unreachable!(),
            }
        }
        Ok(())
    }

    pub(crate) fn take_pending_event(&mut self) -> bool {
        std::mem::take(&mut self.pending_event)
    }

    pub(crate) fn take_reset(&mut self) -> bool {
        std::mem::take(&mut self.reset_requested)
    }
    pub fn read(&self, address: u64, width: usize) -> Result<u32, ArchError> {
        if let Some(r) = self.system_read(address, width) {
            return r;
        }

        if let Some(first) = self.priority_index(address, width)? {
            return Ok((0..width).fold(0, |value, i| {
                value | ((self.lines[first + i].priority as u32) << (8 * i))
            }));
        }
        if width != 4 {
            return Err(ArchError::UnsupportedWidth(width));
        }
        let (base, first) = self.bank(address)?;
        let flag: fn(&IrqState) -> bool = match base {
            0xe000_e100 | 0xe000_e180 => |line| line.enabled,
            0xe000_e200 | 0xe000_e280 => |line| line.pending,
            0xe000_e300 => |line| line.active,
            _ => return Err(ArchError::UnsupportedRegister(address)),
        };
        Ok(self
            .lines
            .iter()
            .skip(first)
            .take(32)
            .enumerate()
            .fold(0, |value, (bit, line)| value | ((flag(line) as u32) << bit)))
    }
    fn bank(&self, address: u64) -> Result<(u64, usize), ArchError> {
        for base in [
            0xe000_e100,
            0xe000_e180,
            0xe000_e200,
            0xe000_e280,
            0xe000_e300,
        ] {
            if (base..base + 32).contains(&address) {
                let first = ((address - base) / 4) as usize * 32;
                if !address.is_multiple_of(4) || first >= self.lines.len() {
                    return Err(ArchError::UnsupportedRegister(address));
                }
                return Ok((base, first));
            }
        }
        Err(ArchError::UnsupportedRegister(address))
    }
    fn priority_index(&self, address: u64, width: usize) -> Result<Option<usize>, ArchError> {
        if !(0xe000_e400..0xe000_e500).contains(&address) {
            return Ok(None);
        }
        if !matches!(width, 1 | 2 | 4) {
            return Err(ArchError::UnsupportedWidth(width));
        }
        if !address.is_multiple_of(width as u64)
            || address + width as u64 > 0xe000_e400 + self.lines.len() as u64
        {
            return Err(ArchError::UnsupportedRegister(address));
        }
        Ok(Some((address - 0xe000_e400) as usize))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvic_second_bank_priorities_and_shared_source_latching() {
        let mut nvic = Nvic::with_lines(64).unwrap();
        nvic.write(0xe000_e104, (1 << 6) | (1 << 8), 4).unwrap();
        nvic.write(0xe000_e426, 0x30, 1).unwrap();
        nvic.write(0xe000_e428, 0x90, 1).unwrap();
        nvic.sample_source(38, true).unwrap();
        nvic.sample_source(40, true).unwrap();
        assert_eq!(nvic.read(0xe000_e104, 4).unwrap(), (1 << 6) | (1 << 8));
        assert_eq!(nvic.read(0xe000_e204, 4).unwrap(), (1 << 6) | (1 << 8));
        assert_eq!(nvic.read(0xe000_e426, 1).unwrap(), 0x30);
        assert_eq!(nvic.eligible(false).unwrap(), Some(38));
        nvic.activate(38).unwrap();
        assert_eq!(nvic.read(0xe000_e304, 4).unwrap(), 1 << 6);
        nvic.sample_source(38, false).unwrap();
        nvic.complete(38).unwrap();
        assert_eq!(nvic.eligible(false).unwrap(), Some(40));
        assert!(nvic.read(0xe000_e108, 4).is_err());
        assert!(nvic.write(0xe000_e440, 0, 1).is_err());
        assert!(nvic.write(0xe000_e105, 0, 4).is_err());
        assert!(Nvic::with_lines(0).is_err());
        assert!(Nvic::with_lines(241).is_err());
        assert!(Nvic::default().read(0xe000_e104, 4).is_err());
        let mut partial = Nvic::with_lines(41).unwrap();
        partial.write(0xe000_e104, u32::MAX, 4).unwrap();
        assert_eq!(partial.read(0xe000_e104, 4).unwrap(), 0x1ff);
        assert!(partial.state(41).is_err());
    }

    #[test]
    fn nvic_second_bank_controls_only_its_own_interrupts() {
        let mut nvic = Nvic::with_lines(64).unwrap();
        nvic.write(0xe000_e100, 1 << 6, 4).unwrap();
        nvic.write(0xe000_e104, 1 << 6, 4).unwrap();
        assert!(nvic.state(6).unwrap().enabled);
        assert!(nvic.state(38).unwrap().enabled);
        nvic.write(0xe000_e184, 1 << 6, 4).unwrap();
        assert!(nvic.state(6).unwrap().enabled);
        assert!(!nvic.state(38).unwrap().enabled);
        nvic.write(0xe000_e204, 1 << 6, 4).unwrap();
        assert!(nvic.state(38).unwrap().pending);
        assert!(!nvic.state(6).unwrap().pending);
        nvic.write(0xe000_e104, 1 << 6, 4).unwrap();
        assert_eq!(nvic.eligible(false).unwrap(), Some(38));
        nvic.write(0xe000_e426, 0x73, 1).unwrap();
        assert_eq!(nvic.state(38).unwrap().priority, 0x70);
        assert_eq!(nvic.read(0xe000_e426, 1).unwrap(), 0x70);
        assert_eq!(nvic.state(6).unwrap().priority, 0);
        assert_eq!(
            nvic.write(0xe000_e108, 1, 4),
            Err(ArchError::UnsupportedRegister(0xe000_e108))
        );
        assert!(!nvic.state(6).unwrap().pending);
    }

    #[test]
    fn nvic_readback_priorities_and_nested_preemption_are_explicit() {
        let mut nvic = Nvic::default();
        nvic.write(0xe000_e100, 3, 4).unwrap();
        nvic.write(0xe000_e400, 0x40ff, 2).unwrap();
        nvic.write(0xe000_e200, 3, 4).unwrap();
        assert_eq!(nvic.read(0xe000_e400, 2).unwrap(), 0x40f0);
        assert_eq!(nvic.read(0xe000_e100, 4).unwrap(), 3);
        assert_eq!(nvic.read(0xe000_e200, 4).unwrap(), 3);
        assert_eq!(nvic.eligible(false).unwrap(), Some(1));
        nvic.activate(1).unwrap();
        assert_eq!(nvic.read(0xe000_e300, 4).unwrap(), 2);
        assert_eq!(
            nvic.eligible(false).unwrap(),
            None,
            "lower priority stays pending"
        );
        nvic.write(0xe000_e400, 0, 1).unwrap();
        assert_eq!(nvic.eligible(false), Ok(Some(0)));
        assert_eq!(nvic.read(0xe000_e010, 4), Ok(0));
        assert!(nvic.write(0xe000_e401, 0, 2).is_err());
    }

    #[test]
    fn nvic_clear_enable_and_pending_are_write_one_controls() {
        let mut nvic = Nvic::default();
        nvic.write(0xe000_e100, (1 << 28) | 1, 4).unwrap();
        nvic.write(0xe000_e180, 1 << 28, 4).unwrap();
        assert!(!nvic.state(28).unwrap().enabled);
        assert!(nvic.state(0).unwrap().enabled);
        nvic.write(0xe000_e200, 1 << 28, 4).unwrap();
        assert!(nvic.state(28).unwrap().pending);
        assert!(!nvic.wfi_wakeup());
        nvic.write(0xe000_e280, 1 << 28, 4).unwrap();
        assert!(!nvic.state(28).unwrap().pending);
        assert_eq!(
            nvic.write(0xe000_e100, 1, 2),
            Err(ArchError::UnsupportedWidth(2))
        );
        assert_eq!(
            nvic.write(0xe000_e100, 1, 1),
            Err(ArchError::UnsupportedWidth(1))
        );
        assert_eq!(nvic.sample_source(32, true), Err(ArchError::InvalidIrq(32)));
    }

    #[test]
    fn active_irq_latches_a_new_rising_edge_even_if_it_deasserts_before_return() {
        let mut nvic = Nvic::default();
        nvic.write(0xe000_e100, 1 << 28, 4).unwrap();
        nvic.sample_source(28, true).unwrap();
        nvic.activate(28).unwrap();
        nvic.sample_source(28, true).unwrap();
        assert!(
            !nvic.state(28).unwrap().pending,
            "sampling a sustained active level is not a new edge"
        );
        nvic.sample_source(28, false).unwrap();
        nvic.sample_source(28, true).unwrap();
        nvic.sample_source(28, false).unwrap();
        assert!(nvic.state(28).unwrap().pending);
        nvic.complete(28).unwrap();
        assert!(nvic.state(28).unwrap().pending);
    }

    #[test]
    fn active_level_repends_on_return_but_deasserted_level_does_not() {
        let mut nvic = Nvic::default();
        nvic.sample_source(28, true).unwrap();
        nvic.write(0xe000_e100, 1 << 28, 4).unwrap();
        nvic.activate(28).unwrap();
        nvic.complete(28).unwrap();
        assert!(nvic.state(28).unwrap().pending);
        nvic.activate(28).unwrap();
        nvic.sample_source(28, false).unwrap();
        nvic.complete(28).unwrap();
        assert!(!nvic.state(28).unwrap().pending);
    }

    #[test]
    fn nvic_source_pending_enable_and_active_are_distinct() {
        let mut nvic = Nvic::default();
        nvic.sample_source(28, true).unwrap();
        assert!(nvic.state(28).unwrap().pending);
        assert!(!nvic.state(28).unwrap().enabled);
        nvic.sample_source(28, false).unwrap();
        assert!(
            nvic.state(28).unwrap().pending,
            "source deassertion must not clear pending"
        );
        assert_eq!(nvic.eligible(false).unwrap(), None);
        nvic.write(0xe000_e100, 1 << 28, 4).unwrap();
        assert_eq!(
            nvic.eligible(true).unwrap(),
            None,
            "PRIMASK blocks exception entry"
        );
        assert!(
            nvic.wfi_wakeup(),
            "WFI ignores PRIMASK for enabled pending IRQ"
        );
        assert_eq!(nvic.eligible(false).unwrap(), Some(28));
        nvic.activate(28).unwrap();
        let state = nvic.state(28).unwrap();
        assert!(state.active && !state.pending && !state.source_level);
        nvic.complete(28).unwrap();
        assert!(!nvic.state(28).unwrap().active);
        assert_eq!(nvic.eligible(false).unwrap(), None);
    }
}
