//! Independent fixed-clock USART subset; pin RX and optional byte injection.
use crate::component::*;
use crate::fabric::digital::{Drive, Level};

pub const SR: u32 = 0x00;
pub const DR: u32 = 0x04;
pub const BRR: u32 = 0x08;
pub const CR1: u32 = 0x0c;
pub const CR2: u32 = 0x10;
pub const CR3: u32 = 0x14;
pub const GTPR: u32 = 0x18;
pub const SR_PE: u32 = 1;
pub const SR_FE: u32 = 1 << 1;
pub const SR_NF: u32 = 1 << 2;
pub const SR_ORE: u32 = 1 << 3;
pub const SR_IDLE: u32 = 1 << 4;
pub const SR_RXNE: u32 = 1 << 5;
pub const SR_TC: u32 = 1 << 6;
pub const SR_TXE: u32 = 1 << 7;
pub const SR_LBD: u32 = 1 << 8;
const RX_ERRORS: u32 = SR_PE | SR_FE | SR_NF | SR_ORE;
const SR_READ_CLEAR: u32 = RX_ERRORS | SR_IDLE;

// Legacy board-derived load lead in core/model positions, not PCLK ticks.
const TX_LEAD: u64 = 18;
const SBK: u32 = 1;
const RE: u32 = 1 << 2;
const TE: u32 = 1 << 3;
const IDLEIE: u32 = 1 << 4;
const RXNEIE: u32 = 1 << 5;
const TCIE: u32 = 1 << 6;
const TXEIE: u32 = 1 << 7;
const PEIE: u32 = 1 << 8;
const PS: u32 = 1 << 9;
const PCE: u32 = 1 << 10;
const M: u32 = 1 << 12;
const UE: u32 = 1 << 13;
const OVER8: u32 = 1 << 15;
const CR1_MASK: u32 = 0xbfff;
const CR2_MASK: u32 = 0x7f6f;
const CR3_MASK: u32 = 0x0fff;
// Storage compatibility does not implement mute/wake, synchronous/full LIN,
// IrDA/smartcard/flow control, guard time, or DMA transport.
const CR1_UNMODELED: u32 = 0x802;
const CR2_UNMODELED: u32 = 0x4f0f;
const CR3_UNMODELED: u32 = 0x736;
const LBDL: u32 = 1 << 5;
const LBDIE: u32 = 1 << 6;
const STOP: u32 = 3 << 12;
const LINEN: u32 = 1 << 14;
const ONEBIT: u32 = 1 << 11;
const HDSEL: u32 = 1 << 3;
const EIE: u32 = 1;
// Configuration/readback and error-IRQ gating only; no DMA transport is implemented.
const DMAR: u32 = 1 << 6;
const DMAT: u32 = 1 << 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsartParams {
    pub clock_divider: u32,
}

#[derive(Clone, Copy, Debug)]
enum TxState {
    Idle,
    Preamble,
    Pending,
    Data(TxFrame),
    Break(TxBreak),
}

#[derive(Clone, Copy, Debug)]
struct TxBreak {
    stop: bool,
    period: u64,
}

#[derive(Clone, Copy, Debug)]
struct TxFrame {
    data: u16,
    bits: u8,
    bit: u8,
    period: u64,
    stop_period: u64,
}

#[derive(Clone, Copy, Debug)]
struct RxFrame {
    // Last edge admitted to this frame. Clock-gated physical changes update
    // rx_line but are absent from the legacy frame's accepted-edge history.
    line: Level,
    start: u64,
    period: u64,
    bit: u8,
    sample: u8,
    highs: u8,
    data: u16,
    bits: u8,
    errors: u32,
    // Keep both vote results: legacy chooses ONEBIT at start validation and
    // frame completion, not at the initial falling edge. No edge history needed.
    middle_high: bool,
    single_data: u16,
    single_errors: u32,
}

impl RxFrame {
    fn deadline(&self) -> Option<u64> {
        let offset = self.period * u64::from(self.bit)
            + if self.bit == self.bits + 2 {
                0
            } else {
                // Commit after the vote position: legacy includes edges stamped
                // exactly at that position and validates start at 19/32 + 1.
                self.period * (15 + 2 * u64::from(self.sample)) / 32 + 1
            };
        // The period and frame offset fit u64 for all supported parameters;
        // a future event outside the model-position domain is not schedulable.
        self.start.checked_add(offset)
    }
}

#[derive(Clone, Debug)]
pub struct Usart {
    traffic: crate::monitor::Traffic,
    pub(crate) overrun_at: Option<u64>,
    clock_on: bool,

    params: UsartParams,
    sr: u32,
    brr: u32,
    cr1: u32,
    cr2: u32,
    cr3: u32,
    gtpr: u32,
    rdr: u16,
    sr_read: u32,
    tdr: Option<u16>,
    tx: TxState,
    tx_due: Option<u64>,
    tx_anchor: Option<u64>,
    tdr_at: u64,
    preamble_pending: bool,
    rx_line: Level,
    low_since: Option<u64>,
    rx: Option<RxFrame>,
    rx_restart: Option<u64>,
    idle_due: Option<u64>,
    idle_armed: bool,
    tx_log: Vec<(u64, u8)>,
    log: Vec<(u64, String)>,
}

impl Usart {
    pub(crate) fn clock_transition_limited(&self, on: bool, div: u32) -> bool {
        (self.tx_due.is_some() || self.rx.is_some() || self.idle_due.is_some())
            && (self.clock_on != on || self.params.clock_divider != div.max(1))
    }
    pub fn set_clock(&mut self, on: bool, divider: u32, now: u64) {
        if self.params.clock_divider != divider && self.tx_due.is_none() && self.tdr.is_none() {
            self.tx_anchor = Some(now);
        }
        self.params.clock_divider = divider.max(1);
        self.clock_on = on;
    }
    pub fn dma_request(&self, port: u8) -> bool {
        match port {
            0 => self.cr3 & DMAR != 0 && self.sr & SR_RXNE != 0,
            1 => self.cr3 & DMAT != 0 && self.sr & SR_TXE != 0,
            _ => false,
        }
    }

    #[cfg(test)]
    fn test_clock_dma() {
        let mut u = Self::new(UsartParams { clock_divider: 1 });
        u.cr3 = 128;
        assert!(u.dma_request(1));
        u.set_clock(false, 2, 10);
        assert_eq!(u.tx_drive(), Drive::HighZ);
        u.set_clock(true, 2, 20);
        assert_eq!(u.params.clock_divider, 2);
    }
    pub(crate) fn external_rx_enabled(&self) -> bool {
        self.enabled(RE) && self.cr3 & HDSEL == 0
    }
    /// Query before a write; caller records only if the real access succeeds.
    pub(crate) fn rx_width_warning(
        &self,
        offset: u32,
        value: u32,
        access: Access,
    ) -> Option<crate::diagnostics::SoftWarningKind> {
        let frame = self.rx?;
        let (offset, shift, mask) = Self::check_access(offset, access).ok()?;
        let value = (value & mask) << shift;
        if offset != CR1 || (self.cr1 ^ value) & M == 0 {
            return None;
        }
        Some(crate::diagnostics::SoftWarningKind::RxWordLengthChanged {
            retained_bits: frame.bits,
            requested_bits: if value & M == 0 { 8 } else { 9 },
        })
    }

    pub fn new(params: UsartParams) -> Self {
        assert!(params.clock_divider > 0);
        Self {
            traffic: Default::default(),
            clock_on: true,

            params,
            sr: SR_TXE | SR_TC,
            brr: 0,
            cr1: 0,
            cr2: 0,
            cr3: 0,
            gtpr: 0,
            rdr: 0,
            sr_read: 0,
            tdr: None,
            tx: TxState::Idle,
            tx_due: None,
            tx_anchor: Some(0),
            tdr_at: 0,
            preamble_pending: false,
            rx_line: Level::Floating,
            low_since: None,
            rx: None,
            overrun_at: None,
            rx_restart: None,
            idle_due: None,
            idle_armed: false,
            tx_log: Vec::new(),
            log: Vec::new(),
        }
    }
    /// Direct byte injection for test harnesses/fuzzers (equivalent to UsartV2::enqueue_rx).
    /// `flags` may set `SR_FE` (bit 1) and/or `SR_NF` (bit 2).
    pub fn inject_rx_byte(&mut self, now: u64, byte: u8, flags: u32) -> Result<(), AccessError> {
        if flags & !(SR_FE | SR_NF) != 0 {
            return Err(AccessError::UnsupportedValue {
                offset: SR,
                value: flags,
            });
        }
        if !self.clock_on {
            return Ok(());
        }
        let was_rxne = self.sr & SR_RXNE != 0;
        self.receive_word(now, u16::from(byte), flags);
        if was_rxne && self.enabled(RE) {
            self.log.push((
                now,
                format!("USART v1 RX overrun dropping byte 0x{byte:02x}"),
            ));
        }
        Ok(())
    }
    // A real SR read arms the subsequent DR read/write clear sequences.
    // Only repeats of that exact latched value can leave the latch alone.
    pub(crate) fn stable_poll_status(&self) -> Option<u32> {
        (self.clock_on && self.cr1 & UE != 0 && self.sr == self.sr_read).then_some(self.sr)
    }
    pub(crate) fn monitor(&self) -> crate::monitor::Config {
        crate::monitor::Config {
            model: "USART v1",
            clock: self.clock_on,
            enabled: self.cr1 & UE != 0,
            cr1: self.cr1,
            cr2: self.cr2,
            cr3: self.cr3,
            status: self.sr,
            brr: self.brr,
            presc: 0,
            bit_cycles: self.bit_period(),
            traffic: self.traffic,
        }
    }
    pub fn take_tx(&mut self) -> Vec<(u64, u8)> {
        std::mem::take(&mut self.tx_log)
    }
    pub fn take_log(&mut self) -> Vec<(u64, String)> {
        std::mem::take(&mut self.log)
    }
    pub fn rx_level(&mut self, position: u64, level: Level) {
        if !self.clock_on {
            self.rx_line = level;
            return;
        }
        if self.cr3 & HDSEL != 0 {
            return; // Legacy single-wire mode ignores the separate RX pin entirely.
        }
        // A caller may apply an input before same-position scheduled work. The
        // votes due now belong to the previous position, hence use the old line.
        // At most three votes share a deadline; completion remains a timed event.
        while self
            .rx
            .is_some_and(|frame| frame.bit < frame.bits + 2 && frame.deadline() == Some(position))
        {
            self.step_rx(position);
        }
        let falling = self.rx_line == Level::High && level == Level::Low;
        let rising = self.rx_line == Level::Low && level == Level::High;
        if self.rx_line != level && self.enabled(RE) {
            if let Some(frame) = &mut self.rx {
                frame.line = level;
            }
        }
        self.rx_line = level;
        if level.as_bool().is_none() {
            // The four-state fabric cannot establish idle across an unknown line.
            self.idle_due = None;
            self.rx = None;
            self.rx_restart = None;
            self.low_since = None;
        } else if falling && self.enabled(RE) {
            self.low_since = Some(position);
            if self.idle_due.is_some_and(|due| due > position) {
                self.idle_due = None;
            }
            if self.rx.is_none() {
                self.start_rx(position);
            } else if self.rx.is_some_and(|frame| {
                frame.bit == frame.bits + 2 && frame.deadline().is_some_and(|due| position <= due)
            }) {
                // After the stop bit's final sample (bit == bits + 2), a falling edge
                // before or at the nominal frame end is a back-to-back start bit from
                // an equal-rate or slightly faster transmitter (standard UART clock
                // tolerance). Capture the edge; step_rx starts the next frame at `due`.
                if self.rx_restart.is_none() {
                    self.rx_restart = Some(position);
                }
            }
        } else if rising && self.enabled(RE) {
            if self.rx_restart.is_some() {
                // A pulse that returns high before the current frame completes is
                // shorter than half a bit time and cannot be a valid start bit.
                self.rx_restart = None;
            }
            if let Some(start) = self.low_since.take() {
                let n = if self.cr2 & LBDL != 0 { 11 } else { 10 };
                let period = self.bit_period();
                if position.saturating_sub(start) > (n - 1) * period + period * 19 / 32 {
                    self.sr |= SR_LBD;
                }
            }
        }
    }
    pub fn tx_drive(&self) -> Drive {
        if !self.clock_on {
            return Drive::HighZ;
        }

        if self.cr3 & HDSEL != 0 && !matches!(self.tx, TxState::Data(_) | TxState::Break(_)) {
            return Drive::HighZ;
        }
        if !self.enabled(TE) && !matches!(self.tx, TxState::Data(_) | TxState::Break(_)) {
            return Drive::HighZ;
        }
        let high = match self.tx {
            TxState::Data(TxFrame { bit: 0, .. }) => false,
            TxState::Data(TxFrame {
                bit, bits, data, ..
            }) if bit <= bits => data & (1 << (bit - 1)) != 0,
            TxState::Break(TxBreak { stop: false, .. }) => false,
            _ => true,
        };
        if high {
            Drive::High
        } else {
            Drive::Low
        }
    }
    fn enabled(&self, direction: u32) -> bool {
        self.cr1 & (UE | direction) == UE | direction
    }
    fn data_bits(&self) -> u8 {
        if self.cr1 & M != 0 {
            9
        } else {
            8
        }
    }
    pub(crate) fn frame_period(&self) -> u64 {
        self.bit_period() * u64::from(self.data_bits() + 1) + self.stop_period()
    }
    fn stop_period(&self) -> u64 {
        self.bit_period() * [2, 1, 4, 3][((self.cr2 & STOP) >> 12) as usize] / 2
    }
    fn tx_word(&self, value: u32) -> u16 {
        let mut word = value as u16 & ((1 << self.data_bits()) - 1);
        if self.cr1 & PCE != 0 {
            let msb = self.data_bits() - 1;
            word &= (1 << msb) - 1;
            let parity = (word.count_ones() & 1 != 0) != (self.cr1 & PS != 0);
            word |= u16::from(parity) << msb;
        }
        word
    }
    fn bit_period(&self) -> u64 {
        // Legacy accepts all 16-bit BRR values, including zero while enabled.
        // Zero divisor is clamped to one PCLK, not a zero-time frame.
        let clocks = if self.cr1 & OVER8 != 0 {
            (self.brr >> 4) * 8 + (self.brr & 7)
        } else {
            self.brr
        };
        u64::from(clocks.max(1)) * u64::from(self.params.clock_divider)
    }
    fn control(&mut self, value: u32, now: u64) {
        let was_transmitting = self.enabled(TE);
        let was_te = self.cr1 & TE != 0;
        self.cr1 = value;
        if !self.enabled(RE) {
            self.rx = None;
            self.rx_restart = None;
            self.low_since = None;
        }
        if was_te && self.cr1 & (UE | TE) == UE && !matches!(self.tx, TxState::Idle) {
            self.tx = TxState::Idle;
            self.tx_due = None;
            self.tdr = None;
            self.preamble_pending = false;
            self.sr |= SR_TXE;
            // An aborted frame is not a transmission completion: do not set TC.
        } else if !was_transmitting && self.enabled(TE) {
            if matches!(self.tx, TxState::Idle | TxState::Pending) {
                self.tx_anchor = now.checked_add((self.bit_period() / 9).max(1));
                self.start_preamble(self.tx_anchor);
            } else {
                self.preamble_pending = true;
            }
        } else if self.enabled(TE) && self.cr1 & SBK != 0 && matches!(self.tx, TxState::Idle) {
            self.start_break(now);
        }
    }
    fn start_rx(&mut self, now: u64) {
        self.rx = Some(RxFrame {
            line: self.rx_line,
            start: now,
            period: self.bit_period(),
            bit: 0,
            sample: 0,
            highs: 0,
            data: 0,
            bits: self.data_bits(),
            errors: 0,
            middle_high: false,
            single_data: 0,
            single_errors: 0,
        });
    }
    fn step_rx(&mut self, now: u64) {
        let Some(mut frame) = self.rx.take() else {
            return;
        };
        if frame.bit == frame.bits + 2 {
            let (data, mut errors) = if self.cr3 & ONEBIT != 0 {
                (frame.single_data, frame.single_errors)
            } else {
                (frame.data, frame.errors)
            };
            if self.cr1 & PCE != 0 && (data.count_ones() & 1 != 0) != (self.cr1 & PS != 0) {
                errors |= SR_PE;
            }
            self.receive_word(now, data, errors);
            if let Some(start) = self.rx_restart.take() {
                self.idle_due = None;
                self.start_rx(start);
            }
            return;
        }
        let Some(high) = frame.line.as_bool() else {
            return;
        };
        frame.highs += u8::from(high);
        if frame.sample == 1 {
            frame.middle_high = high;
        }
        if frame.sample < 2 {
            frame.sample += 1;
        } else {
            let high = frame.highs >= 2;
            let start_high = if self.cr3 & ONEBIT != 0 {
                frame.middle_high
            } else {
                high
            };
            if frame.bit == 0 && start_high {
                return; // False start; no byte and no receive flags.
            }
            if matches!(frame.highs, 1 | 2) {
                frame.errors |= SR_NF;
            }
            if (1..=frame.bits).contains(&frame.bit) {
                if high {
                    frame.data |= 1 << (frame.bit - 1);
                }
                if frame.middle_high {
                    frame.single_data |= 1 << (frame.bit - 1);
                }
            }
            if frame.bit == frame.bits + 1 && !high {
                frame.errors |= SR_FE;
            }
            if frame.bit == frame.bits + 1 && !frame.middle_high {
                frame.single_errors |= SR_FE;
            }
            frame.bit += 1;
            frame.sample = 0;
            frame.highs = 0;
        }
        self.rx = Some(frame);
    }
    fn receive_word(&mut self, now: u64, data: u16, errors: u32) {
        if !self.enabled(RE) {
            return;
        }
        if self.sr & SR_RXNE != 0 {
            self.traffic.overruns = self.traffic.overruns.saturating_add(1);
            self.overrun_at = Some(now);
            self.sr |= SR_ORE; // Unread RDR survives; lost word's errors do not attach.
        } else {
            self.traffic.rx = self.traffic.rx.saturating_add(1);
            self.rdr = data & ((1 << self.data_bits()) - 1);
            self.sr |= SR_RXNE | errors;
            self.idle_armed = true;
        }
        self.idle_due = now.checked_add(self.frame_period());
    }
    fn start_preamble(&mut self, anchor: Option<u64>) {
        self.tx = TxState::Preamble;
        self.tx_due = anchor.and_then(|at| {
            self.frame_period()
                .checked_add(self.bit_period())
                .and_then(|span| at.checked_add(span))
        });
    }
    fn next_tx_boundary(&self, position: u64) -> Option<u64> {
        let anchor = self.tx_anchor?;
        let period = self.bit_period();
        if position <= anchor {
            return Some(anchor);
        }
        (position - anchor)
            .div_ceil(period)
            .checked_mul(period)
            .and_then(|offset| anchor.checked_add(offset))
    }
    fn pend_tx(&mut self) {
        self.tx = TxState::Pending;
        self.tx_due = self
            .tdr_at
            .checked_add(TX_LEAD)
            .and_then(|ready| self.next_tx_boundary(ready));
    }
    fn break_low_bits(&self) -> u64 {
        // RM0090 30.3.2 / 30.3.13: 10 low bits (M=0), 11 low bits (M=1), 13 low bits (LINEN=1).
        if self.cr2 & LINEN != 0 {
            13
        } else if self.cr1 & M != 0 {
            11
        } else {
            10
        }
    }
    fn start_break(&mut self, now: u64) {
        let period = self.bit_period();
        self.tx = TxState::Break(TxBreak {
            stop: false,
            period,
        });
        self.tx_due = period
            .checked_mul(self.break_low_bits())
            .and_then(|span| now.checked_add(span));
    }
    fn start_tx(&mut self, now: u64) {
        if let Some(data) = self.tdr.take() {
            let period = self.bit_period();
            self.tx = TxState::Data(TxFrame {
                data,
                bits: self.data_bits(),
                bit: 0,
                period,
                stop_period: self.stop_period(),
            });
            self.tx_due = now.checked_add(period);
            // Legacy TC clears only through SR rc_w0 / SR-read then DR-write,
            // not implicitly when the shifter loads (including a stale reset TC).
            self.sr |= SR_TXE;
        }
    }
    fn step_tx(&mut self, now: u64) {
        match &mut self.tx {
            TxState::Pending => self.start_tx(now),
            TxState::Data(frame) if frame.bit < frame.bits + 1 => {
                frame.bit += 1;
                self.tx_due = now.checked_add(if frame.bit == frame.bits + 1 {
                    frame.stop_period
                } else {
                    frame.period
                });
            }
            TxState::Break(frame) if !frame.stop => {
                frame.stop = true;
                // RM0090 30.6.4: SBK is reset by hardware during the stop bit of break.
                self.cr1 &= !SBK;
                self.tx_due = now.checked_add(frame.period);
            }
            _ => {
                let completed = matches!(self.tx, TxState::Data(_));
                if let TxState::Data(frame) = self.tx {
                    self.traffic.tx = self.traffic.tx.saturating_add(1);
                    self.tx_log.push((now, (frame.data & 0xff) as u8));
                    if self.cr3 & HDSEL != 0 {
                        // Internal completed-frame path, not pin or public byte injection.
                        self.receive_word(now, frame.data, 0);
                    }
                }
                self.tx = TxState::Idle;
                self.tx_due = None;
                self.tx_anchor = Some(now);
                if !self.enabled(TE) {
                    // UE off drains the current frame, discards queued data, no TC.
                    self.tdr = None;
                    self.preamble_pending = false;
                    self.sr |= SR_TXE;
                } else if self.preamble_pending {
                    if completed && self.tdr.is_none() {
                        self.sr |= SR_TC;
                    }
                    self.preamble_pending = false;
                    self.start_preamble(Some(now));
                } else if self.cr1 & SBK != 0 {
                    if completed && self.tdr.is_none() {
                        self.sr |= SR_TC;
                    }
                    self.start_break(now);
                } else if self.tdr.is_some() {
                    if self
                        .tdr_at
                        .checked_add(TX_LEAD)
                        .is_some_and(|ready| ready <= now)
                    {
                        self.start_tx(now);
                    } else {
                        self.pend_tx();
                    }
                } else if completed {
                    self.sr |= SR_TC;
                }
            }
        }
    }
    fn check_access(offset: u32, access: Access) -> Result<(u32, u32, u32), AccessError> {
        let (bytes, mask) = match access.width {
            Width::Byte => (1, 0xff),
            Width::Half => (2, 0xffff),
            Width::Word => (4, u32::MAX),
        };
        if !offset.is_multiple_of(bytes) {
            return Err(AccessError::Unaligned);
        }
        Ok((offset & !3, (offset & 3) * 8, mask))
    }
    fn image(&self, offset: u32) -> u32 {
        match offset {
            SR => self.sr,
            DR => u32::from(self.rdr),
            BRR => self.brr,
            CR1 => self.cr1,
            CR2 => self.cr2,
            CR3 => self.cr3,
            GTPR => self.gtpr,
            _ => 0,
        }
    }
}
impl MmioDevice for Usart {
    fn access_limitation(
        &self,
        offset: u32,
        value: Option<u32>,
        access: Access,
    ) -> Option<AccessLimitation> {
        let (offset, shift, mask) = Self::check_access(offset, access).ok()?;
        let value = value.map(|v| (v & mask) << shift);
        if value == Some(0) {
            return None;
        }
        let unmodeled = match offset {
            SR | DR | BRR => return None,
            CR1 => CR1_UNMODELED,
            CR2 => CR2_UNMODELED,
            CR3 => CR3_UNMODELED,
            GTPR => 0xffff,
            _ => return Some(AccessLimitation::RegisterNotModeled),
        };
        let bits = value.unwrap_or(self.image(offset) & (mask << shift)) & unmodeled;
        (bits != 0).then_some(AccessLimitation::BitsNotModeled { bits })
    }
    fn read(&mut self, offset: u32, access: Access) -> Result<u32, AccessError> {
        let (offset, shift, mask) = Self::check_access(offset, access)?;
        let value = self.image(offset);
        match offset {
            SR => self.sr_read = value,
            DR => {
                self.sr &= !(SR_RXNE | (self.sr_read & SR_READ_CLEAR));
                // RX read-clear and TC write-clear sequences are independent.
                self.sr_read &= !SR_READ_CLEAR;
            }
            _ => {}
        }
        // Legacy bus reads the whole register once (including side effects),
        // then extracts the selected little-endian byte/halfword lane.
        Ok((value >> shift) & mask)
    }
    fn peek(&self, offset: u32, access: Access) -> Result<u32, AccessError> {
        let (offset, shift, mask) = Self::check_access(offset, access)?;
        Ok((self.image(offset) >> shift) & mask)
    }
    fn write(&mut self, offset: u32, value: u32, access: Access) -> Result<Effects, AccessError> {
        let (offset, shift, mask) = Self::check_access(offset, access)?;
        // This is deliberately NOT RMW: the old bus zero-pads every other lane.
        // In particular a high-byte SR write also clears low-byte rc_w0 flags.
        let value = (value & mask) << shift;
        match offset {
            SR => self.sr &= value | !(SR_TC | SR_RXNE | SR_LBD),
            DR => {
                self.sr &= !(self.sr_read & (SR_TC | SR_PE));
                self.sr_read &= !(SR_TC | SR_PE);
                // Disabled TX drops the write, without changing RDR or queued data.
                // Diagnostics for this legacy drop are outside the fixed-clock IP subset.
                if self.enabled(TE) {
                    self.tdr = Some(self.tx_word(value));
                    self.tdr_at = access.position;
                    self.sr &= !SR_TXE;
                    // An out-of-domain deadline still represents a busy shifter.
                    if matches!(self.tx, TxState::Idle) {
                        self.pend_tx();
                    }
                }
            }
            BRR => self.brr = value & 0xffff,
            CR1 => self.control(value & CR1_MASK, access.position),
            CR2 => self.cr2 = value & CR2_MASK,
            CR3 => self.cr3 = value & CR3_MASK,
            GTPR => self.gtpr = value & 0xffff,
            _ => {}
        }
        Ok(Effects::default())
    }
}
impl Timed for Usart {
    fn next_deadline(&self) -> Option<u64> {
        self.tx_due
            .into_iter()
            .chain(self.rx.and_then(|f| f.deadline()))
            .chain(self.idle_due)
            .min()
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(now) = self.next_deadline() {
            // At BRR=0/1, a half stop can have zero integer positions. Consume
            // its completion in this bounded turn rather than requeueing `now`.
            while self.tx_due == Some(now) {
                self.step_tx(now);
            }
            // Low divisors can put multiple (at most three) votes at one position.
            while self.rx.is_some_and(|frame| frame.deadline() == Some(now)) {
                self.step_rx(now);
            }
            if self.idle_due == Some(now) {
                self.idle_due = None;
                if self.idle_armed && self.enabled(RE) {
                    self.sr |= SR_IDLE;
                    self.idle_armed = false;
                }
            }
        }
        Effects::default()
    }
}
impl IrqSource for Usart {
    fn irq_level(&self) -> bool {
        // All legacy latched sources are combinational, not gated by UE or RE.
        (self.cr1 & IDLEIE != 0 && self.sr & SR_IDLE != 0)
            || (self.cr1 & TXEIE != 0 && self.sr & SR_TXE != 0)
            || (self.cr1 & TCIE != 0 && self.sr & SR_TC != 0)
            || (self.cr2 & LBDIE != 0 && self.sr & SR_LBD != 0)
            || (self.cr1 & PEIE != 0 && self.sr & SR_PE != 0)
            || (self.cr1 & RXNEIE != 0 && self.sr & (SR_RXNE | SR_ORE) != 0)
            || (self.cr3 & (EIE | DMAR) == EIE | DMAR && self.sr & (SR_FE | SR_NF | SR_ORE) != 0)
    }
}
impl Resettable for Usart {
    fn reset(&mut self, _position: u64) {
        *self = Self::new(self.params);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn clock_and_dma_contract() {
        super::Usart::test_clock_dma();
    }
    use super::*;
    fn access(position: u64) -> Access {
        Access {
            position,
            width: Width::Word,
        }
    }
    fn configured(brr: u32, clock_divider: u32) -> Usart {
        let mut uart = Usart::new(UsartParams { clock_divider });
        uart.write(BRR, brr, access(0)).unwrap();
        uart.write(CR1, UE | TE | RE | RXNEIE, access(0)).unwrap();
        uart
    }

    fn through(uart: &mut Usart, limit: u64, inclusive: bool) {
        let mut steps = 0;
        while uart
            .next_deadline()
            .is_some_and(|t| t < limit || (inclusive && t == limit))
        {
            let before = uart.next_deadline().unwrap();
            uart.on_deadline();
            assert!(uart.next_deadline().is_none_or(|after| after > before));
            steps += 1;
            assert!(
                steps < 100,
                "test driver cannot hide an unbounded model transition"
            );
        }
    }

    // Independently generate physical LSB-first start/data/stop edges. This helper
    // never reaches into RDR, SR, RX state or any other model internals.
    fn waveform(uart: &mut Usart, start: u64, period: u64, byte: u8, stop: Level) -> u64 {
        for bit in 0..10 {
            let now = start + bit * period;
            through(uart, now, false);
            let level = match bit {
                0 => Level::Low,
                9 => stop,
                _ if byte & (1 << (bit - 1)) != 0 => Level::High,
                _ => Level::Low,
            };
            uart.rx_level(now, level);
            through(uart, now, true);
        }
        let finish = start + period * 10;
        through(uart, finish, false);
        finish
    }

    #[test]
    fn onebit_change_during_rx_uses_completion_mode_for_data_and_noise() {
        for initial in [0, ONEBIT] {
            for change_at in [1200, 2000, 2599] {
                let mut uart = configured(160, 1);
                uart.write(CR1, UE | RE | RXNEIE, access(0)).unwrap();
                uart.write(CR3, initial, access(0)).unwrap();
                for now in 1..=2600 {
                    through(&mut uart, now, true);
                    if let Some(high) = match now {
                        1 | 1240 | 1320 => Some(true),
                        1000 | 1250 => Some(false),
                        _ => None,
                    } {
                        uart.rx_level(now, if high { Level::High } else { Level::Low });
                    }
                    if now == change_at {
                        uart.write(CR3, initial ^ ONEBIT, access(now)).unwrap();
                    }
                }
                let (data, noise) = if initial == 0 {
                    (0xff, 0)
                } else {
                    (0xfe, SR_NF)
                };
                assert_eq!(
                    uart.peek(DR, access(2600)),
                    Ok(data),
                    "initial={initial} change={change_at}"
                );
                assert_eq!(
                    uart.peek(SR, access(2600)).unwrap() & (RX_ERRORS | SR_RXNE),
                    SR_RXNE | noise
                );
                assert!(uart.irq_level());
            }
        }
    }

    #[test]
    fn onebit_change_rechecks_stop_vote_at_completion_without_retaining_old_fe() {
        for initial in [0, ONEBIT] {
            let mut uart = configured(160, 1);
            uart.write(CR1, UE | RE | RXNEIE, access(0)).unwrap();
            uart.write(CR3, initial, access(0)).unwrap();
            for now in 1..=2600 {
                through(&mut uart, now, true);
                if let Some(high) = match now {
                    1 | 1160 | 2520 => Some(true),
                    1000 | 2440 | 2530 => Some(false),
                    _ => None,
                } {
                    uart.rx_level(now, if high { Level::High } else { Level::Low });
                }
                if now == 2599 {
                    uart.write(CR3, initial ^ ONEBIT, access(now)).unwrap();
                }
            }
            assert_eq!(uart.peek(DR, access(2600)), Ok(0xff));
            assert_eq!(
                uart.peek(SR, access(2600)).unwrap() & RX_ERRORS,
                if initial == 0 { 0 } else { SR_FE | SR_NF }
            );
        }
    }

    #[test]
    fn onebit_change_before_start_validation_uses_current_start_vote() {
        for initial in [0, ONEBIT] {
            let mut uart = configured(160, 1);
            uart.write(CR1, UE | RE, access(0)).unwrap();
            uart.write(CR3, initial, access(0)).unwrap();
            uart.rx_level(1, Level::High);
            uart.rx_level(1000, Level::Low);
            through(&mut uart, 1080, true);
            uart.rx_level(1080, Level::High); // middle high, side votes low
            through(&mut uart, 1090, true);
            uart.rx_level(1090, Level::Low);
            uart.write(CR3, initial ^ ONEBIT, access(1090)).unwrap();
            through(&mut uart, 1096, true);
            assert_eq!(uart.rx.is_some(), initial != 0);
            assert_eq!(
                uart.peek(SR, access(1096)).unwrap() & (RX_ERRORS | SR_RXNE),
                0
            );
        }
    }

    #[test]
    fn e_access_halfword_nine_bit_tx_rx_and_high_byte_read_clear() {
        let half = |position| Access {
            position,
            width: Width::Half,
        };
        let byte = |position| Access {
            position,
            width: Width::Byte,
        };
        for high_byte in [false, true] {
            let mut uart = configured(160, 1);
            uart.write(CR1, UE | TE | RE | M | RXNEIE, access(0))
                .unwrap();
            uart.read(SR + 3, byte(0)).unwrap(); // Arms TC despite returning zero.
            uart.write(DR, 0xf155, half(0)).unwrap(); // Mask to nine data bits.
            through(&mut uart, 1777 + 9 * 160, true);
            assert_eq!(uart.tx_drive(), Drive::High, "halfword TX ninth bit");
            through(&mut uart, 4000, true);
            uart.rx_level(4000, Level::High);
            for bit in 0..11 {
                let now = 4100 + bit * 160;
                through(&mut uart, now, false);
                let high = bit == 10 || (bit > 0 && 0x155 & (1 << (bit - 1)) != 0);
                uart.rx_level(now, if high { Level::High } else { Level::Low });
                through(&mut uart, now, true);
            }
            through(&mut uart, 7620, true); // RXNE and IDLE are both latched.
            assert_eq!(uart.peek(DR, half(9000)), Ok(0x155));
            assert_eq!(uart.peek(DR + 1, byte(9000)), Ok(1));
            assert!(uart.irq_level(), "peek must not clear RXNE");
            assert_ne!(uart.peek(SR, access(0)).unwrap() & SR_IDLE, 0);
            assert_eq!(uart.read(SR + 3, byte(7620)), Ok(0));
            if high_byte {
                assert_eq!(uart.read(DR + 1, byte(7620)), Ok(1));
            } else {
                assert_eq!(uart.read(DR, half(7620)), Ok(0x155));
            }
            assert_eq!(uart.peek(SR, access(0)).unwrap() & (SR_RXNE | SR_IDLE), 0);
            assert!(!uart.irq_level());
            assert_ne!(uart.peek(SR, access(0)).unwrap() & SR_TC, 0);
            uart.write(DR, 0, half(7620)).unwrap();
            assert_eq!(uart.peek(SR, access(0)).unwrap() & SR_TC, 0);
        }
    }

    #[test]
    fn e_access_cr1_high_byte_write_zero_pads_other_lanes() {
        let mut uart = configured(160, 1);
        assert_eq!(uart.tx_drive(), Drive::High);
        uart.write(
            CR1 + 1,
            0x30,
            Access {
                position: 1,
                width: Width::Byte,
            },
        )
        .unwrap();
        assert_eq!(uart.peek(CR1, access(1)), Ok(UE | M));
        assert_eq!(
            uart.tx_drive(),
            Drive::HighZ,
            "TE cleared, not retained by RMW"
        );
        assert_eq!(uart.next_deadline(), None);
        assert!(!uart.irq_level());
    }

    #[test]
    fn e_access_sr_reserved_ones_preserve_flags_and_zero_clear_lbd() {
        let mut uart = configured(160, 1);
        uart.write(CR1, UE | RE, access(0)).unwrap();
        uart.write(CR2, LBDIE, access(0)).unwrap();
        uart.rx_level(0, Level::High);
        uart.rx_level(100, Level::Low);
        through(&mut uart, 1700, true);
        uart.rx_level(1701, Level::High);
        let before = uart.peek(SR, access(1701)).unwrap();
        assert_ne!(before & SR_LBD, 0);
        assert!(uart.irq_level());
        uart.write(SR, u32::MAX, access(1701)).unwrap();
        assert_eq!(uart.peek(SR, access(1701)), Ok(before));
        uart.write(SR, !SR_LBD, access(1701)).unwrap();
        assert_eq!(uart.peek(SR, access(1701)), Ok(before & !SR_LBD));
        assert!(!uart.irq_level());
    }

    #[test]
    fn e_access_reserved_bits_mask_and_subword_lanes_replace_payload() {
        for (reg, value, implemented) in [
            (BRR, 0xfedc_ba98, 0xffff),
            (CR1, u32::MAX, 0xbfff),
            (CR2, u32::MAX, 0x7f6f),
            (CR3, u32::MAX, 0xfff),
            (GTPR, u32::MAX, 0xffff),
        ] {
            for (width, lane, mask) in [
                (Width::Word, 0, u32::MAX),
                (Width::Half, 0, 0xffff),
                (Width::Half, 2, 0xffff),
                (Width::Byte, 0, 0xff),
                (Width::Byte, 1, 0xff),
                (Width::Byte, 2, 0xff),
                (Width::Byte, 3, 0xff),
            ] {
                let mut uart = configured(160, 1);
                let acc = Access { position: 0, width };
                let payload = value >> (lane * 8);
                uart.write(reg + lane, payload, acc).unwrap();
                let expected = ((payload & mask) << (lane * 8)) & implemented;
                assert_eq!(uart.peek(reg, access(0)), Ok(expected));
                assert_eq!(
                    uart.peek(reg + lane, acc),
                    Ok((expected >> (lane * 8)) & mask)
                );
                assert_eq!(
                    uart.read(reg + lane, acc),
                    Ok((expected >> (lane * 8)) & mask)
                );
            }
        }
    }

    #[test]
    fn e_access_sr_subword_zero_padding_and_peek_do_not_arm_read_clear() {
        let byte = Access {
            position: 1701,
            width: Width::Byte,
        };
        let mut uart = configured(160, 1);
        uart.rx_level(0, Level::High);
        let end = waveform(&mut uart, 100, 160, 0xa5, Level::Low);
        through(&mut uart, end, true);
        assert_ne!(uart.peek(SR + 3, byte), Err(AccessError::UnsupportedWidth));
        assert_eq!(uart.peek(DR + 1, byte), Ok(0));
        assert_ne!(uart.peek(SR, access(end)).unwrap() & SR_RXNE, 0);
        uart.read(DR + 1, byte).unwrap();
        assert_eq!(
            uart.peek(SR, access(end)).unwrap() & (SR_FE | SR_RXNE),
            SR_FE
        );
        assert_eq!(uart.read(SR + 3, byte), Ok(0));
        uart.read(DR + 1, byte).unwrap();
        assert_eq!(uart.peek(SR, access(end)).unwrap() & (SR_FE | SR_RXNE), 0);
        assert_ne!(uart.peek(SR, access(end)).unwrap() & SR_TC, 0);
        uart.write(SR + 1, 0xff, byte).unwrap();
        assert_eq!(uart.peek(SR, access(end)).unwrap() & SR_TC, 0);
    }

    #[test]
    fn e_access_unmodeled_bits_store_and_observe_without_protocol_side_effects() {
        for (reg, bits, stored_mask) in [
            (CR1, 0x802, 0xbfff),
            (CR2, 0x4f0f, 0x7f6f),
            (CR3, 0x736, 0xfff),
            (GTPR, 0xffff, 0xffff),
        ] {
            for bit in 0..32 {
                if bits & (1 << bit) == 0 {
                    continue;
                }
                let mut uart = configured(160, 1);
                uart.read(SR, access(0)).unwrap();
                uart.write(DR, 0xa5, access(0)).unwrap();
                uart.rx_level(0, Level::High);
                uart.rx_level(100, Level::Low);
                let original = uart.peek(reg, access(100)).unwrap();
                let value = original | (1 << bit);
                let before = format!("{uart:?}");
                for _ in 0..2 {
                    uart.write(reg, value, access(101)).unwrap();
                    assert_eq!(uart.peek(reg, access(101)), Ok(value & stored_mask));
                    assert_eq!(
                        uart.access_limitation(reg, Some(value), access(101)),
                        Some(AccessLimitation::BitsNotModeled { bits: 1 << bit })
                    );
                    let snapshot = format!("{uart:?}");
                    assert_eq!(uart.read(reg, access(101)), Ok(value & stored_mask));
                    uart.access_limitation(reg, None, access(101));
                    assert_eq!(format!("{uart:?}"), snapshot, "pure observation");
                }
                uart.write(reg, original, access(101)).unwrap();
                assert_eq!(format!("{uart:?}"), before, "only stored bits changed");
            }
        }
    }

    #[test]
    fn e_access_unknown_registers_ignore_while_alignment_errors_are_atomic() {
        let mut uart = configured(160, 1);
        let before = format!("{uart:?}");
        for width in [Width::Byte, Width::Half, Width::Word] {
            let acc = Access {
                position: 101,
                width,
            };
            for offset in [0x1c, 0x80, 0x3fc] {
                assert_eq!(uart.write(offset, u32::MAX, acc), Ok(Effects::default()));
                assert_eq!(uart.read(offset, acc), Ok(0));
                assert_eq!(uart.peek(offset, acc), Ok(0));
                assert_eq!(
                    uart.access_limitation(offset, None, acc),
                    Some(AccessLimitation::RegisterNotModeled)
                );
                assert_eq!(format!("{uart:?}"), before);
            }
        }
        for (width, offsets) in [
            (Width::Word, vec![1, 2, 3, 0x1d, u32::MAX]),
            (Width::Half, vec![1, 3, 0x1b, 0x1d, u32::MAX]),
        ] {
            for offset in offsets {
                let acc = Access {
                    position: 101,
                    width,
                };
                assert_eq!(uart.write(offset, 0, acc), Err(AccessError::Unaligned));
                assert_eq!(uart.read(offset, acc), Err(AccessError::Unaligned));
                assert_eq!(uart.peek(offset, acc), Err(AccessError::Unaligned));
                assert_eq!(uart.access_limitation(offset, None, acc), None);
                assert_eq!(format!("{uart:?}"), before);
            }
        }
    }

    #[test]
    fn e_nine_bit_half_stop_tx_completion_checks_unsigned_position_domain() {
        for (brr, clock_divider) in [(159, 1), (0xffff, u32::MAX)] {
            let period = u64::from(brr) * u64::from(clock_divider);
            for (stop, halves) in [(0, 2), (1, 1), (2, 4), (3, 3)] {
                let frame = 10 * period + period * halves / 2;
                let lead = (period / 9).max(1) + frame + period;
                for remaining in [frame - 1, frame, frame + 1] {
                    let start = u64::MAX - remaining;
                    let enable = start - lead;
                    let mut uart = Usart::new(UsartParams { clock_divider });
                    uart.write(BRR, brr, access(enable)).unwrap();
                    uart.write(CR2, stop << 12, access(enable)).unwrap();
                    uart.write(CR1, UE | TE | M | TCIE, access(enable)).unwrap();
                    uart.read(SR, access(enable)).unwrap();
                    uart.write(DR, 0xffff_0155, access(enable)).unwrap();
                    assert_eq!(uart.next_deadline(), Some(start));
                    through(&mut uart, start + 9 * period, true);
                    assert_eq!(uart.tx_drive(), Drive::High, "ninth bit");
                    through(&mut uart, u64::MAX, true);
                    assert_eq!(
                        uart.peek(SR, access(u64::MAX)).unwrap() & SR_TC,
                        if remaining >= frame { SR_TC } else { 0 }
                    );
                    assert_eq!(uart.irq_level(), remaining >= frame);
                    assert_eq!(uart.next_deadline(), None);
                    let state = format!("{uart:?}");
                    uart.on_deadline();
                    assert_eq!(format!("{uart:?}"), state);
                }
            }
        }
    }

    #[test]
    fn e_nine_bit_rx_half_stop_idle_checks_unsigned_position_domain() {
        for (brr, clock_divider) in [(159, 1), (0xffff, u32::MAX)] {
            let period = u64::from(brr) * u64::from(clock_divider);
            for (stop, halves) in [(0, 2), (1, 1), (2, 4), (3, 3)] {
                let frame = 10 * period + period * halves / 2;
                let samples = (0..11).flat_map(|bit| {
                    (0..3).map(move |sample| bit * period + period * (15 + sample * 2) / 32 + 1)
                });
                let boundaries = samples.chain([11 * period, 11 * period + frame]);
                let starts = boundaries
                    .flat_map(|t| [u64::MAX - (t - 1), u64::MAX - t, u64::MAX - (t + 1)])
                    .chain([i64::MAX as u64 - 5 * period]);
                for start in starts {
                    let mut uart = Usart::new(UsartParams { clock_divider });
                    uart.write(BRR, brr, access(0)).unwrap();
                    uart.write(CR2, stop << 12, access(0)).unwrap();
                    uart.write(CR1, UE | RE | M | IDLEIE, access(0)).unwrap();
                    uart.rx_level(start - 1, Level::High);
                    for bit in 0..11 {
                        let Some(now) = start.checked_add(bit * period) else {
                            break;
                        };
                        through(&mut uart, now, false);
                        let high = bit == 10 || (bit > 0 && 0x155 & (1 << (bit - 1)) != 0);
                        uart.rx_level(now, if high { Level::High } else { Level::Low });
                        assert!(uart.next_deadline().is_none_or(|d| d >= now));
                        through(&mut uart, now, true);
                    }
                    through(&mut uart, u64::MAX, true);
                    let received = start.checked_add(11 * period).is_some();
                    let idle = start.checked_add(11 * period + frame).is_some();
                    let sr = uart.peek(SR, access(u64::MAX)).unwrap();
                    assert_eq!(
                        sr & (SR_RXNE | SR_IDLE | RX_ERRORS),
                        if received { SR_RXNE } else { 0 } | if idle { SR_IDLE } else { 0 }
                    );
                    assert_eq!(
                        uart.peek(DR, access(u64::MAX)),
                        Ok(if received { 0x155 } else { 0 })
                    );
                    assert_eq!(uart.irq_level(), idle);
                    assert_eq!(uart.next_deadline(), None);
                    uart.on_deadline();
                    assert_eq!(uart.peek(SR, access(u64::MAX)), Ok(sr));
                }
            }
        }
    }

    #[test]
    fn e_nine_bit_tx_and_pin_rx_preserve_bit_eight() {
        let mut uart = configured(160, 1);
        uart.write(CR1, UE | TE | RE | (1 << 12), access(0))
            .unwrap();
        uart.read(SR, access(0)).unwrap();
        uart.write(DR, 0x155, access(0)).unwrap();
        let start = 1777; // Already-running 8N1 preamble retains its deadline.
        through(&mut uart, start + 9 * 160, true);
        assert_eq!(uart.tx_drive(), Drive::High, "ninth data bit");
        through(&mut uart, start + 10 * 160, true);
        assert_eq!(uart.peek(SR, access(0)).unwrap() & SR_TC, 0);
        through(&mut uart, start + 11 * 160, true);
        assert_ne!(uart.peek(SR, access(0)).unwrap() & SR_TC, 0);
        uart.rx_level(4000, Level::High);
        for bit in 0..11 {
            let now = 4100 + bit * 160;
            through(&mut uart, now, false);
            let high = bit == 10 || (bit > 0 && (0x155 & (1 << (bit - 1))) != 0);
            uart.rx_level(now, if high { Level::High } else { Level::Low });
            through(&mut uart, now, true);
        }
        through(&mut uart, 4100 + 11 * 160, true);
        assert_eq!(uart.read(DR, access(6000)), Ok(0x155));
        assert_eq!(uart.next_deadline(), Some(4100 + 22 * 160));
    }

    #[test]
    fn e_break_requires_low_samples_and_delimiter_and_is_rc_w0() {
        for long in [false, true] {
            let threshold = if long { 10 * 160 + 95 } else { 9 * 160 + 95 };
            for extra in [0, 1] {
                let mut uart = configured(160, 1);
                uart.write(CR1, UE | RE, access(0)).unwrap();
                uart.write(CR2, (1 << 6) | if long { 1 << 5 } else { 0 }, access(0))
                    .unwrap();
                uart.rx_level(0, Level::High);
                uart.rx_level(100, Level::Low);
                through(&mut uart, 100 + threshold + extra, true);
                assert_eq!(uart.peek(SR, access(0)).unwrap() & (1 << 8), 0);
                uart.rx_level(100 + threshold + extra, Level::High);
                assert_eq!(uart.irq_level(), extra == 1);
                uart.read(SR, access(0)).unwrap();
                uart.read(DR, access(0)).unwrap();
                assert_eq!(uart.irq_level(), extra == 1, "SR/DR does not clear LBD");
                uart.write(SR, SR_TXE | SR_TC, access(0)).unwrap();
                assert!(!uart.irq_level());
            }
        }
    }

    #[test]
    fn e_parity_replaces_msb_and_pe_clear_preserves_independent_tc_latch() {
        for nine in [false, true] {
            for odd in [false, true] {
                let config = UE
                    | TE
                    | RE
                    | (1 << 10)
                    | (1 << 8)
                    | if nine { M } else { 0 }
                    | if odd { 1 << 9 } else { 0 };
                let bits = if nine { 9 } else { 8 };
                let mut uart = configured(160, 1);
                uart.write(CR1, config, access(0)).unwrap();
                uart.write(DR, 1 | (1 << (bits - 1)), access(0)).unwrap();
                through(&mut uart, 1777 + bits * 160, true);
                assert_eq!(uart.tx_drive(), if odd { Drive::Low } else { Drive::High });
                through(&mut uart, 4000, true);
                uart.rx_level(4000, Level::High);
                let word = 1 | if odd { 1 << (bits - 1) } else { 0 };
                for bit in 0..bits + 2 {
                    let now = 4100 + bit * 160;
                    through(&mut uart, now, false);
                    let high = bit == bits + 1 || (bit > 0 && word & (1 << (bit - 1)) != 0);
                    uart.rx_level(now, if high { Level::High } else { Level::Low });
                    through(&mut uart, now, true);
                }
                through(&mut uart, 4100 + (bits + 2) * 160, true);
                assert!(uart.irq_level());
                assert_eq!(uart.peek(DR, access(0)), Ok(word));
                assert_ne!(uart.read(SR, access(0)).unwrap() & 1, 0);
                uart.read(DR, access(0)).unwrap();
                assert!(!uart.irq_level());
                assert_ne!(uart.peek(SR, access(0)).unwrap() & SR_TC, 0);
                uart.write(DR, 0, access(6000)).unwrap();
                assert_eq!(uart.peek(SR, access(0)).unwrap() & SR_TC, 0);
            }
        }
    }

    #[test]
    fn e_stop_halfbits_change_tx_preamble_and_idle_but_not_rx_delivery() {
        for period in [159u64, 160] {
            for (stop, halves) in [(0, 2), (1, 1), (2, 4), (3, 3)] {
                let mut uart = Usart::new(UsartParams { clock_divider: 1 });
                uart.write(BRR, period as u32, access(0)).unwrap();
                uart.write(CR2, stop << 12, access(0)).unwrap();
                uart.write(CR1, UE | TE | RE, access(0)).unwrap();
                uart.read(SR, access(0)).unwrap();
                uart.write(DR, 0x55, access(0)).unwrap();
                let frame = period * (18 + halves) / 2;
                let start = period / 9 + frame + period;
                assert_eq!(uart.next_deadline(), Some(start));
                through(&mut uart, start + frame - 1, true);
                assert_eq!(uart.peek(SR, access(0)).unwrap() & SR_TC, 0);
                through(&mut uart, start + frame, true);
                assert_ne!(uart.peek(SR, access(0)).unwrap() & SR_TC, 0);
                uart.rx_level(4000, Level::High);
                let end = waveform(&mut uart, 4100, period, 0xa5, Level::High);
                assert_eq!(uart.peek(SR, access(0)).unwrap() & SR_RXNE, 0);
                through(&mut uart, end, true);
                assert_eq!(uart.read(DR, access(end)), Ok(0xa5));
                assert_eq!(uart.next_deadline(), Some(end + frame));
            }
        }
    }

    #[test]
    fn e_over8_ignores_fraction_bit_three() {
        for brr in [0x140, 0x148, 0x147, 0x14f] {
            let mut uart = Usart::new(UsartParams { clock_divider: 3 });
            uart.write(BRR, brr, access(0)).unwrap();
            uart.write(CR1, UE | TE | RE | (1 << 15), access(0))
                .unwrap();
            let period = u64::from(160 + (brr & 7)) * 3;
            assert_eq!(uart.next_deadline(), Some(period / 9 + 11 * period));
            uart.rx_level(0, Level::High);
            let end = waveform(&mut uart, 100, period, 0xa3, Level::High);
            through(&mut uart, end, true);
            assert_eq!(uart.read(DR, access(end)), Ok(0xa3));
            assert_eq!(uart.peek(SR, access(end)).unwrap() & RX_ERRORS, 0);
            assert_eq!(uart.peek(BRR, access(end)), Ok(brr));
        }
    }

    #[test]
    fn e_onebit_uses_middle_sample_without_nf() {
        for one in [false, true] {
            let mut uart = configured(160, 1);
            uart.write(CR3, if one { 1 << 11 } else { 0 }, access(0))
                .unwrap();
            uart.rx_level(0, Level::High);
            uart.rx_level(100, Level::Low);
            through(&mut uart, 260, true);
            uart.rx_level(260, Level::High);
            through(&mut uart, 344, true);
            uart.rx_level(344, Level::Low); // only middle vote of data bit 0 is low
            through(&mut uart, 345, true);
            uart.rx_level(346, Level::High);
            through(&mut uart, 1700, true);
            assert_eq!(
                uart.read(DR, access(1700)),
                Ok(if one { 0xfe } else { 0xff })
            );
            assert_eq!(
                uart.peek(SR, access(0)).unwrap() & SR_NF,
                if one { 0 } else { SR_NF }
            );
        }
    }

    #[test]
    fn e_hdsel_releases_idle_and_echoes_nine_bit_word_only_at_tx_end() {
        let mut uart = configured(160, 1);
        uart.write(CR1, UE | TE | RE | M | RXNEIE, access(0))
            .unwrap();
        uart.write(CR3, 8, access(0)).unwrap();
        assert_eq!(uart.tx_drive(), Drive::HighZ);
        uart.read(SR, access(0)).unwrap();
        uart.write(DR, 0x155, access(0)).unwrap();
        uart.rx_level(0, Level::High);
        waveform(&mut uart, 10, 160, 0xaa, Level::High);
        through(&mut uart, 1777, true);
        assert_eq!(uart.tx_drive(), Drive::Low);
        assert_eq!(
            uart.peek(SR, access(0)).unwrap() & SR_RXNE,
            0,
            "RX pin ignored"
        );
        through(&mut uart, 1777 + 1760, false);
        assert!(!uart.irq_level());
        through(&mut uart, 1777 + 1760, true);
        assert_eq!(uart.tx_drive(), Drive::HighZ);
        assert!(uart.irq_level());
        assert_eq!(uart.read(DR, access(0)), Ok(0x155));
        assert_eq!(uart.next_deadline(), Some(1777 + 3520));
    }

    #[test]
    fn e_error_irq_requires_eie_and_dmar_and_latched_rx_irq_survives_ue_off() {
        for cr3 in [0, 1, 64, 65, 193] {
            let mut uart = configured(160, 1);
            uart.write(CR1, UE | RE, access(0)).unwrap();
            uart.write(CR3, cr3, access(0)).unwrap();
            uart.rx_level(0, Level::High);
            waveform(&mut uart, 100, 160, 0x55, Level::Low);
            through(&mut uart, 1700, true);
            assert_eq!(uart.irq_level(), cr3 & 65 == 65);
            uart.write(CR1, 0, access(1701)).unwrap();
            assert_eq!(uart.irq_level(), cr3 & 65 == 65);
            uart.write(CR3, 0, access(1702)).unwrap();
            uart.write(CR1, RXNEIE, access(1702)).unwrap();
            assert!(uart.irq_level());
            uart.read(SR, access(1703)).unwrap();
            uart.read(DR, access(1703)).unwrap();
            assert!(!uart.irq_level());
            assert_eq!(uart.peek(CR3, access(0)), Ok(0));
        }
    }

    #[test]
    fn e_low_brr_samples_include_edges_at_the_vote_position() {
        // Legacy decodes its edge history after 19/32 + 1, so same-position
        // input edges count even when scheduled work was drained first.
        for brr in 0..16 {
            let period = u64::from(brr.max(1));
            let mut uart = configured(brr, 1);
            uart.rx_level(0, Level::High);
            for bit in 0..10 {
                let now = 200 + bit * period;
                through(&mut uart, now, true);
                let high = bit == 9 || (bit > 0 && 0x55 & (1 << (bit - 1)) != 0);
                uart.rx_level(now, if high { Level::High } else { Level::Low });
                through(&mut uart, now, true);
            }
            let end = 200 + 10 * period;
            through(&mut uart, end, true);
            assert_eq!(uart.read(DR, access(end)), Ok(0x55), "BRR={brr}");
            assert_eq!(uart.peek(SR, access(end)).unwrap() & RX_ERRORS, 0);
        }
    }

    #[test]
    fn e_low_brr_including_zero_has_bounded_deadlines_and_real_rx() {
        for brr in 0..16 {
            for stop in 0..4 {
                let mut uart = configured(brr, 1);
                uart.write(CR2, stop << 12, access(0)).unwrap();
                uart.read(SR, access(0)).unwrap();
                uart.write(DR, 0x55, access(0)).unwrap();
                through(&mut uart, 500, true);
                assert_ne!(uart.peek(SR, access(500)).unwrap() & SR_TC, 0);
                uart.rx_level(500, Level::High);
                let end = waveform(&mut uart, 600, u64::from(brr.max(1)), 0x55, Level::High);
                through(&mut uart, end, true);
                assert_eq!(uart.read(DR, access(end)), Ok(0x55));
                assert_eq!(uart.peek(SR, access(end)).unwrap() & RX_ERRORS, 0);
            }
        }
    }

    #[test]
    fn legacy_tx_irq_latched_flags_are_not_gated_by_ue() {
        for interrupt in [TXEIE, TCIE] {
            let mut uart = configured(160, 1);
            uart.write(CR1, UE | TE | interrupt, access(0)).unwrap();
            assert!(uart.irq_level());
            uart.write(CR1, TE | interrupt, access(100)).unwrap();
            assert!(
                uart.irq_level(),
                "legacy TX flags still drive IRQ with UE off"
            );
            uart.write(CR1, TE, access(101)).unwrap();
            assert!(!uart.irq_level());
        }
    }

    #[test]
    fn legacy_busy_brr_keeps_current_tx_deadline_and_changes_next_frame() {
        for (brr, next_brr) in [(139, 278), (160, 139), (278, 16), (16, 0xffff)] {
            let period = u64::from(brr);
            let next_period = u64::from(next_brr);
            let preamble = period / 9 + 11 * period;
            for phase in 0..3 {
                let mut uart = configured(brr, 1);
                let now = match phase {
                    0 => 1,                 // Preamble, followed by a frame at the new rate.
                    1 => preamble + 1,      // Idle TDR wait: its chosen boundary stays put.
                    _ => preamble + period, // Data bits retain the latched old rate.
                };
                if phase == 2 {
                    uart.read(SR, access(0)).unwrap();
                    uart.write(DR, 0x55, access(0)).unwrap();
                }
                through(&mut uart, now, true);
                uart.write(DR, 0xa3, access(now)).unwrap();
                let due = uart.next_deadline();
                assert_eq!(
                    uart.write(BRR, next_brr, access(now)),
                    Ok(Effects::default())
                );
                assert_eq!(uart.peek(BRR, access(now)), Ok(next_brr));
                assert_eq!(
                    uart.next_deadline(),
                    due,
                    "BRR must not shift the chosen deadline"
                );
                let next_start = match phase {
                    0 => preamble,
                    1 => preamble + 18u64.div_ceil(period) * period,
                    _ => preamble + 10 * period,
                };
                through(&mut uart, next_start, true);
                assert_eq!(uart.tx_drive(), Drive::Low);
                assert_eq!(uart.next_deadline(), Some(next_start + next_period));
            }
        }
    }

    #[test]
    fn legacy_tx_disabled_dr_is_dropped_but_consumes_tc_clear_latch() {
        for off in [0, UE, TE, UE | RE] {
            for read_sr in [false, true] {
                let mut uart = Usart::new(UsartParams { clock_divider: 1 });
                uart.write(BRR, 160, access(0)).unwrap();
                uart.write(CR1, off, access(0)).unwrap();
                if read_sr {
                    uart.read(SR, access(1)).unwrap();
                } else {
                    uart.peek(SR, access(1)).unwrap();
                }
                uart.write(DR, 0x55, access(1)).unwrap();
                let status = SR_TXE | if read_sr { 0 } else { SR_TC };
                assert_eq!(uart.peek(SR, access(1)), Ok(status));
                assert_eq!(uart.peek(DR, access(1)), Ok(0));
                uart.write(CR1, UE | TE, access(2)).unwrap();
                through(&mut uart, 4000, true);
                assert_eq!(uart.peek(SR, access(4000)), Ok(status));
                assert_eq!(uart.tx_drive(), Drive::High);
                assert_eq!(uart.next_deadline(), None);
            }
        }
    }

    #[test]
    fn legacy_tx_reenable_finishes_current_frame_before_pending_preamble() {
        let period = 160;
        let start = period / 9 + 11 * period;
        for data in [false, true] {
            for queued in [false, true] {
                let mut uart = configured(period as u32, 1);
                uart.read(SR, access(1)).unwrap();
                uart.write(SR, SR_TXE, access(1)).unwrap();
                if data {
                    uart.write(DR, 0x55, access(1)).unwrap();
                }
                let off = if data { start + 320 } else { 10 };
                through(&mut uart, off, true);
                if queued {
                    uart.write(DR, 0xa3, access(off)).unwrap();
                }
                let due = uart.next_deadline();
                uart.write(CR1, 0, access(off)).unwrap();
                uart.write(CR1, UE | TE, access(off + 1)).unwrap();
                assert_eq!(
                    uart.next_deadline(),
                    due,
                    "re-enable cannot replace current frame"
                );
                uart.write(CR1, UE | TE | RE, access(off + 2)).unwrap();
                assert_eq!(uart.next_deadline(), due, "RE writes preserve TX phase");
                let end = if data { start + 1600 } else { start };
                through(&mut uart, end, true);
                assert_eq!(uart.tx_drive(), Drive::High);
                let tc = if data && !queued { SR_TC } else { 0 };
                assert_eq!(uart.peek(SR, access(end)).unwrap() & SR_TC, tc);
                assert_eq!(uart.next_deadline(), Some(end + 11 * period));
                through(&mut uart, end + 11 * period, true);
                assert_eq!(
                    uart.tx_drive(),
                    if queued { Drive::Low } else { Drive::High }
                );
            }
        }
    }

    #[test]
    fn legacy_tx_te_abort_differs_from_ue_drain() {
        for off in [UE, 0, TE] {
            let mut uart = configured(160, 1);
            uart.read(SR, access(20)).unwrap();
            uart.write(DR, 0x55, access(20)).unwrap();
            let start = 160 / 9 + 11 * 160;
            through(&mut uart, start + 320, true);
            uart.write(DR, 0xa3, access(start + 320)).unwrap();
            uart.write(CR1, off, access(start + 320)).unwrap();
            if off == UE {
                assert_eq!(uart.tx_drive(), Drive::HighZ);
                assert_eq!(uart.next_deadline(), None);
                assert_eq!(uart.peek(SR, access(start + 320)), Ok(SR_TXE));
            } else {
                assert_eq!(uart.tx_drive(), Drive::Low, "clearing UE drains this frame");
                assert_eq!(uart.peek(SR, access(start + 320)), Ok(0));
                through(&mut uart, start + 1600, false);
                assert_eq!(uart.tx_drive(), Drive::High, "last stop is still driven");
                through(&mut uart, start + 1600, true);
                assert_eq!(uart.tx_drive(), Drive::HighZ);
                assert_eq!(uart.peek(SR, access(start + 1600)), Ok(SR_TXE));
                assert_eq!(uart.next_deadline(), None);
            }
        }
    }

    #[test]
    fn legacy_tx_load_boundary_has_eighteen_position_lead() {
        for brr in [16, 17, 139, 160, 278, 0xffff] {
            for div in [1, 2, 4] {
                let period = u64::from(brr) * u64::from(div);
                let preamble_end = period / 9 + 11 * period;
                for boundary in [
                    preamble_end,
                    preamble_end + 10 * period,
                    preamble_end + 30 * period,
                ] {
                    for lead in [19, 18, 17, 1, 0] {
                        let mut uart = configured(brr, div);
                        if boundary == preamble_end + 10 * period {
                            uart.read(SR, access(0)).unwrap();
                            uart.write(DR, 0xa5, access(0)).unwrap();
                        }
                        let write_at = boundary - lead;
                        through(&mut uart, write_at, true);
                        uart.read(SR, access(write_at)).unwrap();
                        uart.write(DR, 0x55, access(write_at)).unwrap();
                        let start =
                            boundary + (18u64.saturating_sub(lead)).div_ceil(period) * period;
                        through(&mut uart, start, false);
                        assert_eq!(uart.peek(SR, access(start)).unwrap() & SR_TXE, 0);
                        assert_eq!(uart.tx_drive(), Drive::High);
                        assert_eq!(
                            uart.next_deadline(),
                            Some(start),
                            "BRR={brr} div={div} boundary={boundary} lead={lead}"
                        );
                        uart.on_deadline();
                        assert_eq!(uart.tx_drive(), Drive::Low);
                        assert_eq!(uart.peek(SR, access(start)), Ok(SR_TXE));
                    }
                }
            }
        }
    }

    #[test]
    fn legacy_tx_preamble_precedes_the_first_data_frame() {
        // Same register/pin input as the independent old/new minimal probe.
        let mut uart = configured(160, 1);
        uart.rx_level(0, Level::High);
        uart.read(SR, access(20)).unwrap();
        uart.write(DR, 0x55, access(20)).unwrap();
        let start = 160 / 9 + 11 * 160;
        assert_eq!(uart.next_deadline(), Some(start));
        assert_eq!(uart.tx_drive(), Drive::High);
        through(&mut uart, start, false);
        assert_eq!(uart.peek(SR, access(start)), Ok(0));
        through(&mut uart, start, true);
        assert_eq!(uart.tx_drive(), Drive::Low);
        assert_eq!(uart.peek(SR, access(start)), Ok(SR_TXE));
        through(&mut uart, start + 1600, false);
        assert_eq!(uart.peek(SR, access(start)), Ok(SR_TXE));
        through(&mut uart, start + 1600, true);
        assert_eq!(uart.peek(SR, access(start)), Ok(SR_TXE | SR_TC));
    }

    #[test]
    fn idle_arrives_one_frame_after_rx_once_without_interrupt_enable() {
        let mut uart = configured(160, 1);
        uart.rx_level(0, Level::High);
        through(&mut uart, 1000, true);
        assert_eq!(
            uart.next_deadline(),
            Some(1777),
            "only the TX preamble is pending"
        );
        assert_eq!(uart.peek(SR, access(1000)), Ok(SR_TXE | SR_TC));
        through(&mut uart, 1999, true);
        assert_eq!(uart.next_deadline(), None, "no receive history, no IDLE");
        let end = waveform(&mut uart, 2000, 160, 0x55, Level::High);
        through(&mut uart, end, true);
        uart.read(DR, access(end)).unwrap();
        through(&mut uart, end + 1600, false);
        assert_eq!(uart.peek(SR, access(end)).unwrap() & (1 << 4), 0);
        through(&mut uart, end + 1600, true);
        assert_eq!(uart.peek(SR, access(end)).unwrap() & (1 << 4), 1 << 4);
        assert!(!uart.irq_level(), "IDLEIE is still disabled");
        assert_eq!(uart.next_deadline(), None);
        uart.on_deadline();
        assert_eq!(
            uart.next_deadline(),
            None,
            "one transition, not a periodic timer"
        );
    }

    #[test]
    fn idle_interrupt_can_be_enabled_late_and_masked_without_clearing_status() {
        let mut uart = configured(160, 1);
        uart.rx_level(0, Level::High);
        waveform(&mut uart, 100, 160, 0x55, Level::High);
        through(&mut uart, 3300, true);
        uart.read(DR, access(3300)).unwrap();
        assert!(!uart.irq_level());
        for cr1 in [UE | RE | IDLEIE, UE | IDLEIE, UE | RE, RE | IDLEIE] {
            uart.write(CR1, cr1, access(3300)).unwrap();
            assert_eq!(
                uart.irq_level(),
                cr1 & IDLEIE != 0,
                "legacy latched IDLE IRQ is masked by IDLEIE, not UE or RE"
            );
            assert_ne!(uart.peek(SR, access(3300)).unwrap() & SR_IDLE, 0);
        }
    }

    #[test]
    fn idle_latched_irq_survives_ue_disable_until_masked_or_read_cleared() {
        let mut uart = configured(160, 1);
        uart.write(CR1, UE | RE | IDLEIE, access(0)).unwrap();
        uart.rx_level(0, Level::High);
        waveform(&mut uart, 1000, 160, 0x55, Level::High);
        through(&mut uart, 4200, true);
        let latched = SR_TXE | SR_TC | SR_RXNE | SR_IDLE;
        assert_eq!(uart.peek(SR, access(4200)).unwrap(), latched);
        assert!(uart.irq_level());

        uart.write(CR1, RE | IDLEIE, access(4300)).unwrap();
        assert_eq!(uart.peek(SR, access(4300)).unwrap(), latched);
        assert!(
            uart.irq_level(),
            "clearing UE must preserve the legacy already-latched IDLE source"
        );
        assert_eq!(uart.read(DR, access(4300)), Ok(0x55));
        assert!(uart.irq_level(), "DR without an SR read cannot clear IDLE");

        uart.write(CR1, RE, access(4301)).unwrap();
        assert!(
            !uart.irq_level(),
            "IDLEIE still masks the source with UE off"
        );
        assert_eq!(
            uart.peek(SR, access(4301)).unwrap(),
            SR_TXE | SR_TC | SR_IDLE
        );
        uart.write(CR1, RE | IDLEIE, access(4302)).unwrap();
        assert!(uart.irq_level(), "late IDLEIE unmasks the latched source");
        assert_eq!(
            uart.read(SR, access(4302)).unwrap(),
            SR_TXE | SR_TC | SR_IDLE
        );
        assert!(uart.irq_level(), "SR read alone cannot clear IDLE");
        assert_eq!(uart.read(DR, access(4302)), Ok(0x55));
        assert_eq!(uart.peek(SR, access(4302)).unwrap(), SR_TXE | SR_TC);
        assert!(!uart.irq_level(), "SR then DR clears IDLE with UE off");
        uart.write(CR1, UE | RE | IDLEIE, access(4303)).unwrap();
        through(&mut uart, 10000, true);
        assert_eq!(uart.peek(SR, access(10000)).unwrap(), SR_TXE | SR_TC);
        assert!(!uart.irq_level(), "enabling UE does not rearm cleared IDLE");
        assert_eq!(uart.next_deadline(), None);
    }

    #[test]
    fn idle_interrupt_without_receive_history_stays_low_across_enable_changes() {
        let mut uart = configured(160, 1);
        uart.rx_level(0, Level::High);
        for (position, cr1) in [
            (100, UE | RE | IDLEIE),
            (2000, RE | IDLEIE),
            (4000, IDLEIE),
            (6000, UE | IDLEIE),
            (8000, UE | RE | IDLEIE),
        ] {
            uart.write(CR1, cr1, access(position)).unwrap();
            through(&mut uart, position + 1600, true);
            assert_eq!(
                uart.peek(SR, access(position + 1600)).unwrap(),
                SR_TXE | SR_TC
            );
            assert!(!uart.irq_level(), "no receive history, no IDLE source");
            assert_eq!(uart.next_deadline(), None);
        }
    }

    #[test]
    fn idle_sr_dr_clear_is_latched_read_only_and_requires_a_new_rx_to_repeat() {
        let mut uart = configured(160, 1);
        uart.write(CR1, UE | RE | IDLEIE, access(0)).unwrap();
        uart.rx_level(0, Level::High);
        waveform(&mut uart, 100, 160, 0x55, Level::High);
        through(&mut uart, 1700, true);
        uart.read(SR, access(1700)).unwrap(); // IDLE not yet present in the latch.
        through(&mut uart, 3300, true);
        assert!(uart.irq_level());
        for _ in 0..2 {
            uart.peek(SR, access(3300)).unwrap();
            uart.read(DR, access(3300)).unwrap();
            assert!(uart.irq_level(), "only DR / peek SR cannot clear IDLE");
        }
        uart.read(SR, access(3300)).unwrap();
        uart.peek(DR, access(3300)).unwrap();
        assert!(uart.irq_level(), "only SR / peek DR cannot clear IDLE");
        uart.read(DR, access(3300)).unwrap();
        assert_eq!(uart.peek(SR, access(3300)).unwrap(), SR_TXE | SR_TC);
        assert!(!uart.irq_level());
        through(&mut uart, 10000, true);
        assert!(!uart.irq_level(), "clearing does not rearm IDLE");
        assert_eq!(uart.next_deadline(), None);
        waveform(&mut uart, 11000, 160, 0xa3, Level::High);
        through(&mut uart, 14200, true);
        assert!(uart.irq_level(), "a newly accepted byte rearms IDLE");
    }

    #[test]
    fn idle_sr_write_is_read_only_and_tc_clear_sequences_remain_independent() {
        for write_first in [false, true] {
            let mut uart = configured(160, 1);
            uart.write(CR1, UE | RE, access(0)).unwrap(); // No TX transitions in this check.
            uart.rx_level(0, Level::High);
            waveform(&mut uart, 100, 160, 0xa3, Level::Low);
            through(&mut uart, 3300, true);
            let status = SR_TXE | SR_TC | SR_RXNE | SR_FE | SR_IDLE;
            assert_eq!(uart.peek(SR, access(3300)).unwrap(), status);
            uart.write(SR, status, access(3300)).unwrap(); // Accepted read/modify/write.
            assert_eq!(uart.peek(SR, access(3300)).unwrap(), status);
            uart.write(SR, status & !SR_IDLE, access(3300)).unwrap();
            assert_eq!(
                uart.peek(SR, access(3300)).unwrap(),
                status,
                "IDLE is not rc_w0"
            );
            uart.read(SR, access(3300)).unwrap();
            if write_first {
                uart.write(DR, 0x55, access(3300)).unwrap();
                assert_eq!(
                    uart.peek(SR, access(3300)).unwrap(),
                    SR_TXE | SR_RXNE | SR_FE | SR_IDLE
                );
                uart.read(DR, access(3300)).unwrap();
            } else {
                uart.read(DR, access(3300)).unwrap();
                assert_eq!(uart.peek(SR, access(3300)).unwrap(), SR_TXE | SR_TC);
                uart.write(DR, 0x55, access(3300)).unwrap();
            }
            // TE is off: DR clears the latched TC, but is dropped, not staged.
            assert_eq!(uart.peek(SR, access(3300)).unwrap(), SR_TXE);
        }
    }

    #[test]
    fn idle_unknown_line_cancels_pending_detection_without_inventing_a_new_frame() {
        for unknown in [Level::Floating, Level::Conflict] {
            let mut uart = configured(160, 1);
            uart.rx_level(0, Level::High);
            waveform(&mut uart, 100, 160, 0xa3, Level::High);
            through(&mut uart, 1700, true);
            through(&mut uart, 2000, true); // Finish TX preamble before this input.
            uart.rx_level(2000, unknown);
            assert_eq!(
                uart.next_deadline(),
                None,
                "unknown cannot prove an idle line"
            );
            uart.rx_level(2001, Level::High);
            through(&mut uart, 5000, true);
            assert_eq!(uart.peek(SR, access(5000)).unwrap() & SR_IDLE, 0);
            uart.read(DR, access(5000)).unwrap();
            waveform(&mut uart, 5100, 160, 0x55, Level::High);
            through(&mut uart, 8300, true);
            assert_ne!(uart.peek(SR, access(8300)).unwrap() & SR_IDLE, 0);
            uart.rx_level(8301, unknown);
            assert_ne!(
                uart.peek(SR, access(8301)).unwrap() & SR_IDLE,
                0,
                "already latched status survives"
            );
        }
    }

    #[test]
    fn idle_warm_deadline_preserves_legacy_disable_then_enable_rule() {
        // Legacy write_cr1 aborts RX, but retains idle_at/idle_armed. A warm
        // enable before expiry can still report IDLE; expiry while off consumes
        // the deadline without reporting. This is not a receiver-reset rule.
        for off in [UE | IDLEIE, RE | IDLEIE, 0] {
            for warm in [false, true] {
                let mut uart = configured(160, 1);
                uart.rx_level(0, Level::High);
                waveform(&mut uart, 100, 160, 0x55, Level::High);
                through(&mut uart, 1700, true);
                uart.read(DR, access(1700)).unwrap();
                through(&mut uart, 1800, true);
                uart.write(CR1, off, access(1800)).unwrap();
                assert_eq!(uart.next_deadline(), Some(3300));
                if warm {
                    uart.write(CR1, UE | RE | IDLEIE, access(2000)).unwrap();
                }
                through(&mut uart, 3300, true);
                assert_eq!(
                    uart.peek(SR, access(3300)).unwrap() & SR_IDLE,
                    if warm { SR_IDLE } else { 0 }
                );
                assert_eq!(uart.irq_level(), warm);
                assert_eq!(uart.next_deadline(), None);
                if !warm {
                    uart.write(CR1, UE | RE | IDLEIE, access(3400)).unwrap();
                    through(&mut uart, 5000, true);
                    assert!(!uart.irq_level(), "expired deadline is not resurrected");
                }
            }
        }
    }

    #[test]
    fn idle_reset_discards_deadline_status_and_latch_only_for_that_instance() {
        let mut a = configured(160, 1);
        let mut b = configured(160, 1);
        for uart in [&mut a, &mut b] {
            uart.rx_level(0, Level::High);
            waveform(uart, 100, 160, 0x55, Level::High);
            through(uart, 1700, true);
            uart.read(SR, access(1700)).unwrap();
        }
        a.reset(1800);
        assert_eq!(a.next_deadline(), None);
        assert_eq!(a.peek(SR, access(1800)), Ok(SR_TXE | SR_TC));
        through(&mut b, 3300, true);
        assert_ne!(b.peek(SR, access(3300)).unwrap() & SR_IDLE, 0);
        b.read(SR, access(3300)).unwrap();
        b.reset(3301);
        b.write(BRR, 160, access(3301)).unwrap();
        b.write(CR1, UE | RE | IDLEIE, access(3301)).unwrap();
        b.rx_level(3301, Level::High);
        through(&mut b, 10000, true);
        assert_eq!(b.next_deadline(), None);
        assert!(!b.irq_level());
    }

    #[test]
    fn idle_overrun_does_not_rearm_until_a_new_byte_sets_rxne() {
        let mut uart = configured(160, 1);
        uart.rx_level(0, Level::High);
        waveform(&mut uart, 100, 160, 0x55, Level::High);
        through(&mut uart, 3300, true);
        assert_eq!(
            uart.read(SR, access(3300)).unwrap(),
            SR_TXE | SR_TC | SR_RXNE | SR_IDLE
        );
        // Keep RDR full: the next received frame overruns instead of setting RXNE anew.
        waveform(&mut uart, 3400, 160, 0xa3, Level::High);
        through(&mut uart, 5000, true);
        assert_eq!(uart.read(DR, access(5000)), Ok(0x55));
        assert_eq!(
            uart.peek(SR, access(5000)).unwrap(),
            SR_TXE | SR_TC | SR_ORE
        );
        through(&mut uart, 6600, true);
        assert_eq!(uart.peek(SR, access(6600)).unwrap() & SR_IDLE, 0);
        waveform(&mut uart, 6700, 160, 0xa3, Level::High);
        through(&mut uart, 9900, true);
        assert_eq!(
            uart.read(SR, access(9900)).unwrap(),
            SR_TXE | SR_TC | SR_RXNE | SR_ORE | SR_IDLE
        );
        assert_eq!(uart.read(DR, access(9900)), Ok(0xa3));
        assert_eq!(uart.peek(SR, access(9900)).unwrap(), SR_TXE | SR_TC);
    }

    #[test]
    fn idle_noise_and_overrun_clear_with_the_latched_status_not_tc() {
        let mut uart = configured(160, 1);
        uart.rx_level(0, Level::High);
        uart.rx_level(100, Level::Low);
        through(&mut uart, 260, true);
        uart.rx_level(260, Level::High);
        through(&mut uart, 335, false);
        uart.rx_level(335, Level::Low);
        through(&mut uart, 335, true);
        uart.rx_level(336, Level::High);
        through(&mut uart, 1700, true);
        waveform(&mut uart, 1800, 160, 0x55, Level::Low);
        through(&mut uart, 5000, true);
        // Lost frame's FE is not attached to the old RDR; old NF survives ORE.
        assert_eq!(
            uart.read(SR, access(5000)).unwrap(),
            SR_TXE | SR_TC | SR_RXNE | SR_NF | SR_ORE | SR_IDLE
        );
        uart.read(DR, access(5000)).unwrap();
        assert_eq!(uart.peek(SR, access(5000)).unwrap(), SR_TXE | SR_TC);
    }

    #[test]
    fn idle_deadline_crosses_signed_boundary_and_never_wraps_u64_domain() {
        for (brr, divider) in [(160, 1), (0xffff, u32::MAX)] {
            let period = u64::from(brr) * u64::from(divider);
            for (start, available) in [
                (i64::MAX as u64 - period * 15, period * 20),
                (u64::MAX - period * 20 - 1, period * 20 + 1),
                (u64::MAX - period * 20, period * 20),
                (u64::MAX - period * 20 + 1, period * 20 - 1),
            ] {
                let mut uart = configured(brr, divider);
                uart.rx_level(start - 1, Level::High);
                let end = waveform(&mut uart, start, period, 0xa3, Level::High);
                through(&mut uart, end, true);
                let due = end.checked_add(period * 10);
                assert_eq!(uart.next_deadline(), due);
                if let Some(due) = due {
                    through(&mut uart, due, false);
                    assert_eq!(uart.peek(SR, access(due)).unwrap() & SR_IDLE, 0);
                }
                through(&mut uart, u64::MAX, true);
                assert_eq!(
                    uart.peek(SR, access(u64::MAX)).unwrap() & SR_IDLE,
                    if available >= period * 20 { SR_IDLE } else { 0 }
                );
                assert_eq!(uart.next_deadline(), None);
                let status = uart.read(SR, access(u64::MAX)).unwrap();
                uart.on_deadline();
                assert_eq!(uart.peek(SR, access(u64::MAX)).unwrap(), status);
                uart.read(DR, access(u64::MAX)).unwrap();
                uart.write(CR1, UE | RE | IDLEIE, access(u64::MAX)).unwrap();
                uart.on_deadline();
                assert!(!uart.irq_level());
                assert_eq!(uart.next_deadline(), None);
            }
        }
    }

    #[test]
    fn idle_is_cancelled_by_back_to_back_short_gap_and_false_start_activity() {
        for gap in [0, 1, 1599] {
            let mut uart = configured(160, 1);
            uart.rx_level(0, Level::High);
            let end = waveform(&mut uart, 100, 160, 0x55, Level::High);
            through(&mut uart, end, true);
            uart.read(DR, access(end)).unwrap();
            let end2 = waveform(&mut uart, end + gap, 160, 0xa3, Level::High);
            assert_eq!(
                uart.peek(SR, access(end2)).unwrap() & SR_IDLE,
                0,
                "gap={gap}"
            );
            through(&mut uart, end2, true);
            assert_eq!(uart.peek(SR, access(end2)).unwrap() & SR_IDLE, 0);
            assert_eq!(uart.next_deadline(), Some(end2 + 1600));
            // A false start cancels the pending idle, but does not rearm a timer.
            uart.rx_level(end2 + 1, Level::Low);
            uart.rx_level(end2 + 2, Level::High);
            through(&mut uart, end2 + 4000, true);
            assert_eq!(uart.peek(SR, access(end2)).unwrap() & SR_IDLE, 0);
            assert_eq!(uart.next_deadline(), None);
        }
    }

    #[test]
    fn rx_samples_pin_frames_with_odd_brr_and_clears_irq_on_dr_read() {
        let mut uart = configured(161, 3);
        uart.rx_level(0, Level::High);
        let period = 161 * 3;
        for (n, byte) in [0x55u8, 0xa3, 0x00].into_iter().enumerate() {
            let start = 100 + n as u64 * period * 12;
            let finish = waveform(&mut uart, start, period, byte, Level::High);
            assert_eq!(uart.peek(SR, access(finish)).unwrap() & SR_RXNE, 0);
            assert!(
                !uart.irq_level(),
                "stop sample is not complete-frame delivery"
            );
            assert_eq!(uart.next_deadline(), Some(finish));
            through(&mut uart, finish, true);
            assert_eq!(
                uart.peek(SR, access(finish)).unwrap() & (RX_ERRORS | SR_RXNE),
                SR_RXNE
            );
            assert_eq!(uart.peek(DR, access(finish)), Ok(u32::from(byte)));
            assert!(uart.irq_level());
            assert!(uart.irq_level(), "peek must not remove RXNE");
            assert_eq!(uart.read(DR, access(finish)), Ok(u32::from(byte)));
            assert_eq!(uart.peek(SR, access(finish)).unwrap() & SR_RXNE, 0);
            assert!(!uart.irq_level());
            if n == 0 {
                // Full duplex: RX completed before the initial TX preamble.
                let preamble = period / 9 + 11 * period;
                assert_eq!(uart.next_deadline(), Some(preamble));
                through(&mut uart, preamble, true);
                assert_eq!(uart.peek(SR, access(preamble)), Ok(SR_TXE | SR_TC));
            }
            assert_eq!(uart.next_deadline(), Some(finish + period * 10));
        }
    }

    #[test]
    fn back_to_back_rx_accepts_input_before_or_after_same_position_completion() {
        for input_first in [false, true] {
            let mut uart = configured(160, 1);
            uart.rx_level(0, Level::High);
            let finish = waveform(&mut uart, 100, 160, 0x55, Level::High);
            assert_eq!(finish, 1700);
            if input_first {
                uart.rx_level(finish, Level::Low);
                through(&mut uart, finish, true);
            } else {
                through(&mut uart, finish, true);
                uart.rx_level(finish, Level::Low);
            }
            assert_eq!(uart.read(DR, access(finish)), Ok(0x55));
            assert_eq!(uart.next_deadline(), Some(finish + 160 * 15 / 32 + 1));
            let end = waveform(&mut uart, finish, 160, 0xa3, Level::High);
            through(&mut uart, end, true);
            assert_eq!(uart.read(DR, access(end)), Ok(0xa3));
            assert_eq!(uart.peek(SR, access(end)).unwrap() & RX_ERRORS, 0);
            assert_eq!(uart.next_deadline(), Some(end + 1600));
        }
    }

    #[test]
    fn back_to_back_rx_tolerates_slightly_faster_transmitter_clock() {
        // Reproduces real STM32F429 (16 MHz / 139 = 115108 bps) receiving
        // continuous back-to-back bytes from ESP32-S3 (115201 bps, ~0.08% faster,
        // and even up to ~1% faster at period=138), where each next start bit
        // arrives after the stop-bit vote (~9.59 bit times) but before 10.0 bits.
        for tx_period in [138u64, 139] {
            let mut uart = configured(139, 1);
            uart.rx_level(0, Level::High);
            let msg = b"S3OK\n";
            let mut cur = 500u64;
            let mut received = Vec::new();
            for &byte in msg {
                let mut at = cur;
                for bit in 0..10u64 {
                    let level = match bit {
                        0 => Level::Low,
                        1..=8 => {
                            if (byte >> (bit - 1)) & 1 != 0 {
                                Level::High
                            } else {
                                Level::Low
                            }
                        }
                        _ => Level::High,
                    };
                    through(&mut uart, at, false);
                    if uart.peek(SR, access(at)).unwrap() & SR_RXNE != 0 {
                        received.push(uart.read(DR, access(at)).unwrap() as u8);
                    }
                    uart.rx_level(at, level);
                    at += tx_period;
                }
                cur = at;
            }
            through(&mut uart, cur + 200, true);
            if uart.peek(SR, access(cur + 200)).unwrap() & SR_RXNE != 0 {
                received.push(uart.read(DR, access(cur + 200)).unwrap() as u8);
            }
            assert_eq!(
                received.as_slice(),
                msg,
                "tx_period={tx_period} corrupted back-to-back RX"
            );
            assert_eq!(
                uart.peek(SR, access(cur + 200)).unwrap() & RX_ERRORS,
                0,
                "tx_period={tx_period} raised unexpected RX errors"
            );
        }

        // A brief glitch during the post-vote stop tail that returns High before
        // nominal frame completion must be cancelled and must not shift a later
        // real start bit.
        let mut uart = configured(160, 1);
        uart.rx_level(0, Level::High);
        let finish = waveform(&mut uart, 100, 160, 0x55, Level::High);
        assert_eq!(finish, 1700);
        // Stop-bit final sample completes at 100 + 9*160 + 160*19/32 + 1 = 1636;
        // nominal finish is 1700. Inject a short glitch [1650..1660], then a real
        // slightly-early start bit at 1690.
        through(&mut uart, 1650, true);
        uart.rx_level(1650, Level::Low);
        through(&mut uart, 1660, true);
        uart.rx_level(1660, Level::High);
        through(&mut uart, 1690, true);
        let end2 = waveform(&mut uart, 1690, 160, 0xa3, Level::High);
        through(&mut uart, 1700, true);
        assert_eq!(uart.read(DR, access(1700)), Ok(0x55));
        through(&mut uart, end2, true);
        assert_eq!(uart.read(DR, access(end2)), Ok(0xa3));
        assert_eq!(uart.peek(SR, access(end2)).unwrap() & RX_ERRORS, 0);
    }

    #[test]
    fn rx_deadlines_at_position_limit_never_wrap_or_deliver_an_incomplete_frame() {
        let period = 160u64;
        let samples = (0..10).flat_map(|bit| {
            (0..3).map(move |sample| period * bit + period * (15 + 2 * sample) / 32 + 1)
        });
        // Straddle every sample and complete-frame deadline, including the
        // parent's MAX-7 start and an initial sample exactly at MAX.
        let remaining = std::iter::once(7)
            .chain(samples.flat_map(|offset| [offset - 1, offset, offset + 1]))
            .chain([period * 10 - 1, period * 10, period * 10 + 1]);
        for remaining in remaining {
            let mut uart = configured(period as u32, 1);
            let start = u64::MAX - remaining;
            uart.rx_level(start - 1, Level::High);
            for bit in 0..10 {
                let Some(now) = start.checked_add(bit * period) else {
                    break;
                };
                through(&mut uart, now, false);
                let high = bit == 9 || (bit != 0 && 0xa3 & (1 << (bit - 1)) != 0);
                uart.rx_level(now, if high { Level::High } else { Level::Low });
                assert!(
                    uart.next_deadline().is_none_or(|due| due >= now),
                    "RX deadline wrapped into the past with {remaining} positions left"
                );
                through(&mut uart, now, true);
            }
            through(&mut uart, u64::MAX, true);
            assert_eq!(uart.next_deadline(), None);
            let status = uart.peek(SR, access(u64::MAX)).unwrap();
            assert_eq!(status & RX_ERRORS, 0);
            assert_eq!(
                status & SR_RXNE,
                if remaining >= period * 10 { SR_RXNE } else { 0 },
                "a frame needs all ten bits, remaining={remaining}"
            );
            if remaining >= period * 10 {
                assert_eq!(uart.peek(DR, access(u64::MAX)), Ok(0xa3));
            }
            uart.on_deadline();
            assert_eq!(uart.next_deadline(), None, "no repeated MAX deadline");
            assert_eq!(uart.peek(SR, access(u64::MAX)), Ok(status));
        }
    }

    #[test]
    fn same_position_tx_and_rx_work_is_one_bounded_deadline() {
        let mut uart = configured(160, 1);
        uart.rx_level(0, Level::High);
        let start = 160 / 9 + 11 * 160;
        uart.read(SR, access(20)).unwrap();
        uart.write(DR, 0xff, access(20)).unwrap();
        // First RX vote is committed exactly at the preamble -> start-bit boundary.
        through(&mut uart, start - 76, true);
        uart.rx_level(start - 76, Level::Low);
        assert_eq!(uart.next_deadline(), Some(start));
        uart.on_deadline();
        assert_eq!(uart.tx_drive(), Drive::Low);
        assert_eq!(
            uart.peek(SR, access(start)).unwrap() & (SR_TXE | SR_TC),
            SR_TXE
        );
        assert_eq!(uart.next_deadline(), Some(start + 10));
        uart.on_deadline();
        assert_eq!(
            uart.tx_drive(),
            Drive::Low,
            "must not chase a future TX bit"
        );
        assert_eq!(uart.next_deadline(), Some(start + 20));
    }

    #[test]
    fn overrun_preserves_rdr_and_only_status_read_flags_clear_on_dr() {
        let mut uart = configured(160, 1);
        uart.rx_level(0, Level::High);
        let finish = waveform(&mut uart, 20, 160, 0x55, Level::High);
        through(&mut uart, finish, true);
        assert_eq!(uart.read(SR, access(finish)).unwrap() & RX_ERRORS, 0);
        // An SR read before ORE exists must not clear a newly generated ORE.
        let finish = waveform(&mut uart, 2000, 160, 0xa3, Level::Low);
        through(&mut uart, finish, true);
        assert_eq!(uart.peek(DR, access(finish)), Ok(0x55));
        assert_eq!(uart.peek(SR, access(finish)).unwrap() & RX_ERRORS, SR_ORE);
        assert_eq!(uart.read(DR, access(finish)), Ok(0x55));
        assert!(uart.irq_level(), "ORE interrupts even after RXNE clears");
        assert_eq!(
            uart.peek(SR, access(finish)).unwrap() & (RX_ERRORS | SR_RXNE),
            SR_ORE
        );
        uart.peek(SR, access(finish)).unwrap(); // Does not arm the sequence.
        uart.read(DR, access(finish)).unwrap();
        assert!(uart.irq_level());
        uart.read(SR, access(finish)).unwrap();
        uart.peek(DR, access(finish)).unwrap(); // Does not consume the sequence.
        uart.read(DR, access(finish)).unwrap();
        assert!(!uart.irq_level());
        assert_eq!(uart.peek(SR, access(finish)).unwrap() & RX_ERRORS, 0);

        uart.rx_level(4000, Level::High);
        let finish = waveform(&mut uart, 4020, 160, 0xa3, Level::Low);
        through(&mut uart, finish, true);
        assert_eq!(
            uart.peek(SR, access(finish)).unwrap() & (SR_RXNE | RX_ERRORS),
            SR_RXNE | SR_FE
        );
        assert_eq!(uart.read(DR, access(finish)), Ok(0xa3));
        assert_eq!(uart.peek(SR, access(finish)).unwrap() & RX_ERRORS, SR_FE);
        assert!(!uart.irq_level(), "FE alone has no enabled EIE route");
        uart.read(SR, access(finish)).unwrap();
        uart.read(DR, access(finish)).unwrap();
        assert_eq!(uart.peek(SR, access(finish)).unwrap() & RX_ERRORS, 0);
    }

    #[test]
    fn disabling_directions_aborts_frames_and_disabled_tdr_is_dropped() {
        let mut uart = configured(160, 2);
        uart.write(CR1, UE | RE, access(0)).unwrap();
        uart.read(SR, access(1)).unwrap();
        uart.write(DR, 0x55, access(1)).unwrap();
        assert_eq!(uart.next_deadline(), None);
        assert_eq!(uart.tx_drive(), Drive::HighZ);
        assert_eq!(uart.peek(SR, access(1)), Ok(SR_TXE));
        uart.write(CR1, UE | RE | TE, access(10)).unwrap();
        let start = 10 + 320 / 9 + 11 * 320;
        assert_eq!(uart.next_deadline(), Some(start));
        // Busy BRR writes are legal. The preamble keeps its chosen deadline,
        // while the next data frame latches the new period.
        uart.write(BRR, 320, access(13)).unwrap();
        assert_eq!(uart.peek(BRR, access(13)), Ok(320));
        assert_eq!(uart.next_deadline(), Some(start));
        through(&mut uart, start, true);
        assert_eq!(uart.tx_drive(), Drive::High, "disabled DR was not staged");
        assert_eq!(uart.next_deadline(), None);
        uart.write(DR, 0xa3, access(start)).unwrap();
        assert_eq!(uart.next_deadline(), Some(start + 640));
        through(&mut uart, start + 640, true);
        assert_eq!(uart.tx_drive(), Drive::Low);
        assert_eq!(uart.next_deadline(), Some(start + 1280));
        uart.write(CR1, UE | RE, access(start + 641)).unwrap();
        assert_eq!(uart.tx_drive(), Drive::HighZ);
        assert_eq!(uart.next_deadline(), None);
        assert_eq!(uart.peek(SR, access(start + 641)), Ok(SR_TXE));

        uart.rx_level(5000, Level::High);
        uart.rx_level(5010, Level::Low);
        let rx_due = 5010 + 640 * 15 / 32 + 1;
        assert_eq!(uart.next_deadline(), Some(rx_due));
        uart.write(BRR, 160, access(5011)).unwrap();
        assert_eq!(uart.peek(BRR, access(5011)), Ok(160));
        assert_eq!(
            uart.next_deadline(),
            Some(rx_due),
            "current RX rate is latched too"
        );
        uart.write(CR1, UE, access(5020)).unwrap();
        assert_eq!(uart.next_deadline(), None);
        assert_eq!(uart.tx_drive(), Drive::HighZ);
        let finish = waveform(&mut uart, 6000, 320, 0x55, Level::High);
        through(&mut uart, finish, true);
        assert_eq!(uart.peek(SR, access(finish)), Ok(SR_TXE));
        assert_eq!(uart.next_deadline(), None);
        uart.reset(finish);
        for offset in [DR, BRR, CR1, CR2, CR3, GTPR] {
            assert_eq!(uart.peek(offset, access(finish)), Ok(0));
        }
        assert_eq!(uart.peek(SR, access(finish)), Ok(SR_TXE | SR_TC));
        assert_eq!(uart.tx_drive(), Drive::HighZ);
    }

    #[test]
    fn unknown_levels_and_false_starts_never_create_a_byte() {
        for unknown in [Level::Floating, Level::Conflict] {
            let mut uart = configured(160, 1);
            // This is an RX-only test: no unrelated TX preamble deadline.
            uart.write(CR1, UE | RE | RXNEIE, access(0)).unwrap();
            uart.rx_level(0, unknown);
            uart.rx_level(1, Level::Low); // Unknown -> low is not a start edge.
            assert_eq!(uart.next_deadline(), None);
            uart.rx_level(10, Level::High);
            uart.rx_level(100, Level::Low);
            assert_eq!(uart.next_deadline(), Some(176));
            through(&mut uart, 180, true);
            uart.rx_level(180, unknown); // Even between samples, invalidate frame.
            uart.rx_level(181, Level::Low);
            assert_eq!(uart.next_deadline(), None);
            through(&mut uart, 1700, true);
            assert_eq!(
                uart.peek(SR, access(1700)).unwrap() & (RX_ERRORS | SR_RXNE),
                0
            );
            uart.rx_level(2000, Level::High);
            uart.rx_level(2100, Level::Low);
            uart.rx_level(2110, Level::High); // A short, false start.
            through(&mut uart, 4000, true);
            assert_eq!(uart.next_deadline(), None);
            assert!(!uart.irq_level());
            assert_eq!(
                uart.peek(SR, access(4000)).unwrap() & (RX_ERRORS | SR_RXNE),
                0
            );
        }
    }

    #[test]
    fn three_oversample_votes_keep_majority_data_and_raise_noise_flag() {
        let mut uart = configured(160, 1);
        uart.rx_level(0, Level::High);
        uart.rx_level(100, Level::Low);
        through(&mut uart, 260, false);
        uart.rx_level(260, Level::High); // All eight data bits and stop are high.
        through(&mut uart, 335, false);
        uart.rx_level(335, Level::Low); // First sample of data0, exactly 15/32.
        through(&mut uart, 335, true);
        uart.rx_level(336, Level::High); // Other two votes are high.
        through(&mut uart, 1700, true);
        assert_eq!(uart.peek(DR, access(1700)), Ok(0xff));
        assert_eq!(
            uart.peek(SR, access(1700)).unwrap() & (RX_ERRORS | SR_RXNE),
            SR_NF | SR_RXNE
        );
        uart.read(DR, access(1700)).unwrap();
        assert_eq!(uart.peek(SR, access(1700)).unwrap() & RX_ERRORS, SR_NF);
        uart.read(SR, access(1700)).unwrap();
        uart.read(DR, access(1700)).unwrap();
        assert_eq!(uart.peek(SR, access(1700)).unwrap() & RX_ERRORS, 0);
    }

    #[test]
    fn peek_neither_arms_nor_consumes_the_status_to_dr_write_tc_sequence() {
        let mut uart = configured(16, 1);
        uart.peek(SR, access(1)).unwrap();
        uart.write(DR, 0x55, access(1)).unwrap();
        assert_eq!(uart.peek(SR, access(1)).unwrap() & SR_TC, SR_TC);
        let first_start = 16 / 9 + 11 * 16;
        through(&mut uart, first_start, true);
        assert_eq!(uart.tx_drive(), Drive::Low);
        assert_eq!(uart.peek(SR, access(first_start)), Ok(SR_TXE | SR_TC));
        through(&mut uart, first_start + 160, true);
        assert_eq!(uart.next_deadline(), None);
        uart.read(SR, access(400)).unwrap();
        uart.peek(DR, access(400)).unwrap();
        uart.write(DR, 0xa3, access(400)).unwrap();
        assert_eq!(uart.peek(SR, access(400)).unwrap() & SR_TC, 0);
        assert_eq!(
            uart.next_deadline(),
            Some(433),
            "18-position lead rounded to the idle baud boundary"
        );
        through(&mut uart, 593, false);
        assert_eq!(uart.peek(SR, access(592)).unwrap() & SR_TC, 0);
        through(&mut uart, 593, true);
        assert_eq!(uart.peek(SR, access(593)).unwrap() & SR_TC, SR_TC);
    }

    #[test]
    fn rx_dr_read_does_not_consume_the_independent_tc_write_clear_sequence() {
        let mut uart = configured(160, 1);
        uart.rx_level(0, Level::High);
        let finish = waveform(&mut uart, 100, 160, 0xa3, Level::High);
        through(&mut uart, finish, true);
        // The real echo ISR performs this exact SR / DR-read / DR-write sequence.
        uart.read(SR, access(finish)).unwrap();
        let byte = uart.read(DR, access(finish)).unwrap();
        uart.write(DR, byte, access(finish)).unwrap();
        assert_eq!(uart.peek(SR, access(finish)).unwrap() & SR_TC, 0);
        let start = 160 / 9 + 11 * 160;
        assert_eq!(uart.next_deadline(), Some(start));
        through(&mut uart, start + 1600, false);
        assert_eq!(uart.peek(SR, access(start + 1599)).unwrap() & SR_TC, 0);
        through(&mut uart, start + 1600, true);
        assert_eq!(uart.peek(SR, access(start + 1600)).unwrap() & SR_TC, SR_TC);
    }

    #[test]
    fn tx_dr_write_does_not_consume_the_independent_rx_error_clear_sequence() {
        let mut uart = configured(160, 1);
        uart.rx_level(0, Level::High);
        let finish = waveform(&mut uart, 100, 160, 0xa3, Level::Low);
        through(&mut uart, finish, true);
        assert_eq!(uart.read(SR, access(finish)).unwrap() & RX_ERRORS, SR_FE);
        uart.write(DR, 0x55, access(finish)).unwrap();
        assert_eq!(uart.read(DR, access(finish)), Ok(0xa3));
        assert_eq!(uart.peek(SR, access(finish)).unwrap() & RX_ERRORS, 0);
    }

    #[test]
    fn tx_bit_deadlines_at_position_limit_complete_only_a_full_frame() {
        for (brr, clock_divider) in [(160, 1), (0xffff, u32::MAX)] {
            let period = u64::from(brr) * u64::from(clock_divider);
            let initial_delay = period / 9 + 11 * period;
            let remaining = (0..=10).flat_map(|bit| {
                let offset = initial_delay + period * bit;
                [offset - 1, offset, offset + 1]
            });
            for remaining in remaining {
                let mut uart = Usart::new(UsartParams { clock_divider });
                let now = u64::MAX - remaining;
                uart.write(BRR, brr, access(now)).unwrap();
                uart.write(CR1, UE | TE | TCIE, access(now)).unwrap();
                uart.read(SR, access(now)).unwrap();
                uart.write(DR, 0xa5, access(now)).unwrap();
                assert_eq!(uart.next_deadline(), now.checked_add(initial_delay));
                assert!(!uart.irq_level());
                through(&mut uart, u64::MAX, true);
                assert_eq!(uart.next_deadline(), None);
                let started = remaining >= initial_delay;
                let complete = remaining >= initial_delay + period * 10;
                let status = if started { SR_TXE } else { 0 } | if complete { SR_TC } else { 0 };
                assert_eq!(uart.peek(SR, access(u64::MAX)), Ok(status));
                assert_eq!(uart.irq_level(), complete);
                let high = if !started {
                    true
                } else {
                    match (remaining - initial_delay) / period {
                        0 => false,
                        bit @ 1..=8 => 0xa5 & (1 << (bit - 1)) != 0,
                        _ => true,
                    }
                };
                let drive = if high { Drive::High } else { Drive::Low };
                assert_eq!(uart.tx_drive(), drive);
                uart.on_deadline();
                assert_eq!(uart.next_deadline(), None, "no repeated MAX deadline");
                assert_eq!(uart.peek(SR, access(u64::MAX)), Ok(status));
                assert_eq!(uart.tx_drive(), drive);
            }
        }
    }

    #[test]
    fn tx_out_of_domain_bit_cannot_be_rescheduled_by_mmio_writes() {
        for control_write in [false, true] {
            let mut uart = Usart::new(UsartParams { clock_divider: 1 });
            let enable = u64::MAX - 261 - (160 / 9 + 11 * 160);
            uart.write(BRR, 160, access(enable)).unwrap();
            uart.write(CR1, UE | TE, access(enable)).unwrap();
            uart.read(SR, access(enable)).unwrap();
            uart.write(DR, 0xff, access(enable)).unwrap();
            through(&mut uart, u64::MAX - 261, true); // Start bit.
            assert_eq!(uart.tx_drive(), Drive::Low);
            if control_write {
                uart.write(DR, 0xa5, access(u64::MAX - 260)).unwrap();
            }
            through(&mut uart, u64::MAX - 101, true); // First data bit.
            assert_eq!(uart.tx_drive(), Drive::High);
            assert_eq!(uart.next_deadline(), None);
            if control_write {
                uart.write(CR1, UE | TE | TCIE, access(u64::MAX - 100))
                    .unwrap();
            } else {
                uart.write(DR, 0xa5, access(u64::MAX - 100)).unwrap();
            }
            assert_eq!(uart.next_deadline(), None, "None is not an idle shifter");
            uart.write(BRR, 16, access(u64::MAX - 99)).unwrap();
            assert_eq!(uart.peek(BRR, access(u64::MAX)), Ok(16));
            uart.on_deadline();
            assert_eq!(
                uart.next_deadline(),
                None,
                "BRR must not revive the frozen old-rate bit"
            );
            assert_eq!(uart.tx_drive(), Drive::High);
            assert_eq!(uart.peek(SR, access(u64::MAX)), Ok(0));
            assert!(!uart.irq_level());
        }
    }

    #[test]
    fn tx_first_deadline_at_position_limit_is_checked_on_write_and_enable() {
        let period = 320u64;
        let preamble = period / 9 + 11 * period;
        for enabling in [false, true] {
            // Anchor, preamble sum, and tdr_at + 18 can each cross MAX.
            for remaining in [
                0,
                17,
                18,
                19,
                period / 9 - 1,
                period / 9,
                preamble - 1,
                preamble,
                preamble + 1,
            ] {
                let mut uart = Usart::new(UsartParams { clock_divider: 2 });
                let now = u64::MAX - remaining;
                uart.write(BRR, 160, access(0)).unwrap();
                if !enabling {
                    uart.write(CR1, UE | TE, access(0)).unwrap();
                    through(&mut uart, preamble, true);
                    assert_eq!(uart.next_deadline(), None);
                } else {
                    uart.write(CR1, UE | TE, access(now)).unwrap();
                }
                uart.read(SR, access(now)).unwrap();
                uart.write(DR, 0xa5, access(now)).unwrap();
                // Independent widened arithmetic oracle, never wrap/saturate a deadline.
                let expected = if enabling {
                    u128::from(now) + u128::from(preamble)
                } else {
                    let anchor = u128::from(preamble);
                    let span = u128::from(now) + 18 - anchor;
                    anchor
                        + ((span + u128::from(period) - 1) / u128::from(period))
                            * u128::from(period)
                };
                assert_eq!(uart.next_deadline(), u64::try_from(expected).ok());
                assert_eq!(uart.tx_drive(), Drive::High);
                if let Ok(due) = u64::try_from(expected) {
                    through(&mut uart, due, false);
                    assert_eq!(uart.peek(SR, access(due)), Ok(0));
                    uart.on_deadline();
                    assert_eq!(uart.tx_drive(), Drive::Low);
                    assert_eq!(uart.peek(SR, access(due)), Ok(SR_TXE));
                }
                through(&mut uart, u64::MAX, true);
                assert_eq!(uart.next_deadline(), None);
                let status = uart.peek(SR, access(u64::MAX)).unwrap();
                let drive = uart.tx_drive();
                uart.on_deadline();
                assert_eq!(uart.next_deadline(), None, "no repeated MAX deadline");
                assert_eq!(uart.peek(SR, access(u64::MAX)), Ok(status));
                assert_eq!(uart.tx_drive(), drive);
            }
        }
    }

    #[test]
    fn tx_enable_at_zero_and_across_signed_boundary_has_identical_relative_timing() {
        for (brr, clock_divider) in [(16, 1), (161, 3), (0xffff, u32::MAX)] {
            let period = u64::from(brr) * u64::from(clock_divider);
            for enable in [0, i64::MAX as u64 - 100, i64::MAX as u64 + 1] {
                let mut uart = Usart::new(UsartParams { clock_divider });
                uart.write(BRR, brr, access(enable)).unwrap();
                uart.write(CR1, UE | TE | TCIE, access(enable)).unwrap();
                uart.read(SR, access(enable)).unwrap();
                uart.write(DR, 0xa3, access(enable)).unwrap();
                let start = enable + period / 9 + 11 * period;
                assert_eq!(uart.next_deadline(), Some(start));
                for bit in 0..=10 {
                    let due = start + bit * period;
                    through(&mut uart, due, false);
                    assert_eq!(uart.next_deadline(), Some(due));
                    assert!(!uart.irq_level());
                    uart.on_deadline();
                    let high = match bit {
                        0 => false,
                        1..=8 => 0xa3 & (1 << (bit - 1)) != 0,
                        _ => true,
                    };
                    assert_eq!(uart.tx_drive(), if high { Drive::High } else { Drive::Low });
                    assert_eq!(
                        uart.peek(SR, access(due)),
                        Ok(SR_TXE | if bit == 10 { SR_TC } else { 0 })
                    );
                }
                assert!(uart.irq_level());
                assert_eq!(uart.next_deadline(), None);
            }
        }
    }

    #[test]
    fn tx_pending_rounding_checks_lead_multiply_and_anchor_add_in_u64_domain() {
        for clock_divider in [1, u32::MAX] {
            let preamble = u64::from(clock_divider) * 16 / 9 + 11 * 16 * u64::from(clock_divider);
            // 202 exercises rounding multiplication overflow; large BRR exercises
            // an overflowing (delta + period - 1), even though div_ceil is safe.
            for brr in [16, 160, 202, 0xfffe, 0xffff] {
                let period = u64::from(brr) * u64::from(clock_divider);
                for remaining in [0, 17, 18, 19, 100, period - 1, period, period + 1] {
                    let mut uart = configured(16, clock_divider);
                    through(&mut uart, preamble, true);
                    assert_eq!(uart.next_deadline(), None);
                    let now = u64::MAX - remaining;
                    uart.write(BRR, brr, access(now)).unwrap();
                    uart.read(SR, access(now)).unwrap();
                    uart.write(DR, 0xff, access(now)).unwrap();
                    let anchor = u128::from(preamble);
                    let span = u128::from(now) + 18 - anchor;
                    let period128 = u128::from(period);
                    let expected =
                        u64::try_from(anchor + span.div_ceil(period128) * period128).ok();
                    assert_eq!(
                        uart.next_deadline(),
                        expected,
                        "div={clock_divider} BRR={brr} remaining={remaining}"
                    );
                    if expected.is_none() {
                        // A pending start outside the time domain is busy, not idle.
                        // A smaller BRR must not turn it into a schedulable new frame.
                        uart.write(BRR, 16, access(now)).unwrap();
                        uart.write(DR, 0xa5, access(now)).unwrap();
                        uart.write(CR1, UE | TE | TCIE, access(now)).unwrap();
                        assert_eq!(uart.next_deadline(), None);
                        assert_eq!(uart.tx_drive(), Drive::High);
                        assert_eq!(uart.peek(SR, access(now)), Ok(0));
                    }
                    through(&mut uart, u64::MAX, true);
                    assert_eq!(uart.next_deadline(), None);
                    assert_eq!(uart.peek(SR, access(u64::MAX)).unwrap() & SR_TC, 0);
                    let drive = uart.tx_drive();
                    uart.on_deadline();
                    assert_eq!(uart.tx_drive(), drive);
                    assert_eq!(uart.next_deadline(), None);
                }
            }
        }
    }

    #[test]
    fn tx_unrepresentable_preamble_is_busy_after_brr_dr_and_warm_enable() {
        // Separately cover overflow of the anchor and of anchor + preamble.
        for remaining in [0, 16, 17, 1000] {
            let now = u64::MAX - remaining;
            let mut uart = Usart::new(UsartParams { clock_divider: 1 });
            uart.write(BRR, 160, access(now)).unwrap();
            uart.write(CR1, UE | TE, access(now)).unwrap();
            uart.read(SR, access(now)).unwrap();
            uart.write(DR, 0x55, access(now)).unwrap();
            assert_eq!(uart.next_deadline(), None);
            uart.write(BRR, 16, access(now)).unwrap();
            uart.write(DR, 0xa3, access(now)).unwrap();
            uart.write(CR1, 0, access(now)).unwrap();
            assert_eq!(uart.tx_drive(), Drive::HighZ);
            uart.write(CR1, UE | TE | TCIE, access(now)).unwrap();
            assert_eq!(
                uart.next_deadline(),
                None,
                "warm enable cannot replace the busy preamble"
            );
            assert_eq!(uart.peek(SR, access(now)), Ok(0));
            assert_eq!(uart.tx_drive(), Drive::High);
            assert!(!uart.irq_level());
            uart.on_deadline();
            assert_eq!(uart.next_deadline(), None);
            uart.write(CR1, UE | TXEIE, access(now)).unwrap();
            assert_eq!(uart.tx_drive(), Drive::HighZ);
            assert_eq!(uart.peek(SR, access(now)), Ok(SR_TXE));
            assert!(
                uart.irq_level(),
                "TE abort releases the unrepresentable work"
            );
        }
    }

    #[test]
    fn legacy_pending_overwrite_preserves_boundary_and_ue_off_still_drains() {
        // Real old-IP differential trace: a selected idle-load boundary is not
        // reselected by a later TDR overwrite, even one position before loading.
        for off in [UE, 0, TE, UE | TE] {
            let mut uart = configured(160, 1);
            through(&mut uart, 1800, true);
            uart.write(CR1, UE | TE | TXEIE, access(1800)).unwrap();
            uart.read(SR, access(1800)).unwrap();
            uart.write(DR, 0xff, access(1800)).unwrap();
            assert_eq!(uart.next_deadline(), Some(1937));
            uart.write(DR, 0xa5, access(1936)).unwrap();
            uart.write(CR1, off | TXEIE, access(1936)).unwrap();
            assert_eq!(
                uart.tx_drive(),
                if off == UE | TE {
                    Drive::High
                } else {
                    Drive::HighZ
                }
            );
            if off == UE {
                assert_eq!(uart.next_deadline(), None);
                assert_eq!(uart.peek(SR, access(1936)), Ok(SR_TXE));
            } else {
                assert_eq!(uart.next_deadline(), Some(1937));
                assert!(!uart.irq_level());
                through(&mut uart, 1937, true);
                assert_eq!(uart.tx_drive(), Drive::Low);
                assert!(uart.irq_level(), "TXE is not gated by UE");
                for bit in 1..=8 {
                    through(&mut uart, 1937 + bit * 160, true);
                    assert_eq!(
                        uart.tx_drive(),
                        if 0xa5 & (1 << (bit - 1)) != 0 {
                            Drive::High
                        } else {
                            Drive::Low
                        }
                    );
                }
                through(&mut uart, 3537, false);
                assert_eq!(uart.tx_drive(), Drive::High);
                assert_eq!(uart.peek(SR, access(3536)), Ok(SR_TXE));
                through(&mut uart, 3537, true);
                assert_eq!(
                    uart.peek(SR, access(3537)),
                    Ok(SR_TXE | if off == UE | TE { SR_TC } else { 0 })
                );
                assert_eq!(
                    uart.tx_drive(),
                    if off == UE | TE {
                        Drive::High
                    } else {
                        Drive::HighZ
                    }
                );
            }
            assert_eq!(uart.next_deadline(), None);
            assert!(uart.irq_level());
        }
    }

    #[test]
    fn legacy_pending_ue_off_zero_brr_drains_at_one_pclk_per_bit() {
        // The real old-IP trace retains the selected Pending load boundary and
        // drains 0xa3 at BRR=0 with a one-PCLK floor, not a zero-position frame.
        for clock_divider in [1, 3] {
            let pclk = u64::from(clock_divider);
            let original_period = 160 * pclk;
            for enable_at in [20, 21] {
                for interrupt in [TXEIE, TCIE] {
                    let mut uart = Usart::new(UsartParams { clock_divider });
                    uart.write(BRR, 160, access(0)).unwrap();
                    uart.write(CR1, UE | TE | interrupt, access(enable_at))
                        .unwrap();
                    let preamble = enable_at + original_period / 9 + 11 * original_period;
                    assert_eq!(uart.next_deadline(), Some(preamble));
                    through(&mut uart, preamble, true);
                    uart.read(SR, access(preamble + 1)).unwrap();
                    uart.write(DR, 0xa3, access(preamble + 1)).unwrap();
                    let load = preamble + original_period;
                    assert_eq!(uart.next_deadline(), Some(load));
                    assert_eq!(uart.peek(SR, access(preamble + 1)), Ok(0));
                    uart.write(CR1, TE | interrupt, access(preamble + 2))
                        .unwrap();
                    uart.write(BRR, 0, access(preamble + 3)).unwrap();
                    assert_eq!(uart.peek(BRR, access(preamble + 3)), Ok(0));
                    assert_eq!(uart.next_deadline(), Some(load));
                    assert_eq!(uart.tx_drive(), Drive::HighZ);
                    assert!(!uart.irq_level());
                    through(&mut uart, load, false);
                    assert_eq!(uart.tx_drive(), Drive::HighZ);
                    uart.on_deadline();

                    // Start, eight LSB-first data bits, and a full stop bit.
                    let pattern = [
                        Drive::Low,
                        Drive::High,
                        Drive::High,
                        Drive::Low,
                        Drive::Low,
                        Drive::Low,
                        Drive::High,
                        Drive::Low,
                        Drive::High,
                        Drive::High,
                    ];
                    for (bit, expected) in pattern.into_iter().enumerate() {
                        let now = load + bit as u64 * pclk;
                        let next = now + pclk;
                        assert_eq!(
                            uart.next_deadline(),
                            Some(next),
                            "one PCLK per bit: divider={clock_divider}, bit={bit}"
                        );
                        assert_eq!(uart.tx_drive(), expected);
                        assert_eq!(uart.peek(SR, access(now)), Ok(SR_TXE));
                        assert_eq!(uart.irq_level(), interrupt == TXEIE);
                        through(&mut uart, next, false);
                        assert_eq!(uart.tx_drive(), expected);
                        through(&mut uart, next, true);
                    }
                    let finish = load + 10 * pclk;
                    assert_eq!(uart.next_deadline(), None);
                    assert_eq!(uart.tx_drive(), Drive::HighZ);
                    assert_eq!(uart.peek(SR, access(finish)), Ok(SR_TXE));
                    assert_eq!(uart.irq_level(), interrupt == TXEIE);

                    // RWU (bit 1) is stored and observed; SBK (bit 0) stays stored while UE=0.
                    // Keep UE off so this access cannot reopen the transmitter.
                    let value = TE | interrupt | 2 | SBK;
                    uart.write(CR1, value, access(finish)).unwrap();
                    assert_eq!(uart.peek(CR1, access(finish)), Ok(value));
                    assert_eq!(
                        uart.access_limitation(CR1, Some(value), access(finish)),
                        Some(AccessLimitation::BitsNotModeled { bits: 2 })
                    );
                    assert_eq!(uart.next_deadline(), None);
                    assert_eq!(uart.tx_drive(), Drive::HighZ);
                    assert_eq!(uart.peek(SR, access(finish)), Ok(SR_TXE));
                    uart.write(BRR, 160, access(finish + 1)).unwrap();
                    uart.write(CR1, UE | TE | interrupt, access(finish + 1))
                        .unwrap();
                    let reopened = finish + 1 + original_period / 9 + 11 * original_period;
                    assert_eq!(uart.next_deadline(), Some(reopened));
                    through(&mut uart, reopened, true);
                    assert_eq!(uart.next_deadline(), None);
                    assert_eq!(uart.tx_drive(), Drive::High);
                    assert_eq!(uart.peek(SR, access(reopened)), Ok(SR_TXE));
                }
            }
        }
    }

    #[test]
    fn tx_warm_preamble_at_position_limit_is_checked_and_consumed_once() {
        for (brr, clock_divider) in [(160, 1), (0xffff, u32::MAX)] {
            let period = u64::from(brr) * u64::from(clock_divider);
            let span = 11 * period;
            for remaining in [span - 1, span, span + 1] {
                let end = u64::MAX - remaining;
                let enable = end - 10 * period - span - period / 9;
                let start = end - 10 * period;
                let mut uart = Usart::new(UsartParams { clock_divider });
                uart.write(BRR, brr, access(enable)).unwrap();
                uart.write(CR1, UE | TE, access(enable)).unwrap();
                uart.read(SR, access(enable)).unwrap();
                uart.write(DR, 0xa5, access(enable)).unwrap();
                through(&mut uart, start + period, true);
                uart.write(DR, 0x55, access(start + period)).unwrap();
                uart.write(CR1, 0, access(start + period)).unwrap();
                uart.write(CR1, UE | TE, access(start + period)).unwrap();
                through(&mut uart, end, true);
                assert_eq!(uart.tx_drive(), Drive::High);
                assert_eq!(uart.peek(SR, access(end)), Ok(0));
                assert_eq!(uart.next_deadline(), end.checked_add(span));
                through(&mut uart, u64::MAX, true);
                let started = remaining >= span;
                assert_eq!(
                    uart.tx_drive(),
                    if started { Drive::Low } else { Drive::High }
                );
                assert_eq!(
                    uart.peek(SR, access(u64::MAX)),
                    Ok(if started { SR_TXE } else { 0 })
                );
                assert_eq!(uart.next_deadline(), None);
                uart.on_deadline();
                assert_eq!(
                    uart.tx_drive(),
                    if started { Drive::Low } else { Drive::High }
                );
                assert_eq!(uart.next_deadline(), None);
            }
        }
    }

    #[test]
    fn tx_preamble_at_max_cannot_load_tdr_whose_lead_is_out_of_domain() {
        let enable = u64::MAX - (160 / 9 + 11 * 160);
        let mut uart = Usart::new(UsartParams { clock_divider: 1 });
        uart.write(BRR, 160, access(enable)).unwrap();
        uart.write(CR1, UE | TE, access(enable)).unwrap();
        uart.read(SR, access(u64::MAX - 17)).unwrap();
        uart.write(DR, 0x55, access(u64::MAX - 17)).unwrap();
        assert_eq!(uart.next_deadline(), Some(u64::MAX));
        through(&mut uart, u64::MAX, false);
        uart.on_deadline();
        assert_eq!(uart.next_deadline(), None);
        assert_eq!(uart.tx_drive(), Drive::High);
        assert_eq!(uart.peek(SR, access(u64::MAX)), Ok(0));
        uart.write(BRR, 16, access(u64::MAX)).unwrap();
        uart.write(DR, 0xa3, access(u64::MAX)).unwrap();
        uart.write(CR1, UE | TE | TCIE, access(u64::MAX)).unwrap();
        uart.on_deadline();
        assert_eq!(uart.next_deadline(), None);
        assert_eq!(uart.tx_drive(), Drive::High);
        assert_eq!(uart.peek(SR, access(u64::MAX)), Ok(0));
        assert!(!uart.irq_level());
    }

    #[test]
    fn legacy_tx_control_at_final_stop_boundary_preserves_exact_tc_and_irq() {
        for off in [UE, TE, 0] {
            for interrupt in [TXEIE, TCIE] {
                for after_completion in [false, true] {
                    let mut uart = configured(160, 1);
                    uart.write(CR1, UE | TE | interrupt, access(0)).unwrap();
                    uart.read(SR, access(0)).unwrap();
                    uart.write(DR, 0x55, access(0)).unwrap();
                    let end = 160 / 9 + 21 * 160;
                    // Test both orders of a CR1 write at the final stop boundary.
                    through(&mut uart, end, after_completion);
                    uart.write(CR1, off | interrupt, access(end)).unwrap();
                    through(&mut uart, end, true);
                    let status = SR_TXE | if after_completion { SR_TC } else { 0 };
                    assert_eq!(uart.peek(SR, access(end)), Ok(status));
                    assert_eq!(uart.irq_level(), interrupt == TXEIE || after_completion);
                    assert_eq!(uart.tx_drive(), Drive::HighZ);
                    assert_eq!(uart.next_deadline(), None);
                    uart.write(CR1, off, access(end)).unwrap();
                    assert!(!uart.irq_level());
                    assert_eq!(uart.peek(SR, access(end)), Ok(status));
                }
            }
        }
    }

    #[test]
    fn legacy_pending_ue_off_brr_zero_drains_at_one_pclk_without_repeated_deadline() {
        for clock_divider in [1, 2, u32::MAX] {
            let period = 160 * u64::from(clock_divider);
            let preamble = period / 9 + 11 * period;
            let start = preamble + period;
            let mut uart = configured(160, clock_divider);
            through(&mut uart, preamble + 1, true);
            uart.read(SR, access(preamble + 1)).unwrap();
            uart.write(DR, 0x55, access(preamble + 1)).unwrap();
            assert_eq!(uart.next_deadline(), Some(start));
            // Legacy accepts zero even while enabled, without moving pending TX.
            uart.write(BRR, 0, access(preamble + 2)).unwrap();
            assert_eq!(uart.peek(BRR, access(preamble + 2)), Ok(0));
            assert_eq!(uart.next_deadline(), Some(start));
            uart.write(CR1, TE | TXEIE, access(preamble + 2)).unwrap();
            uart.write(BRR, 0, access(preamble + 2)).unwrap();
            assert_eq!(uart.peek(BRR, access(preamble + 2)), Ok(0));
            assert_eq!(uart.next_deadline(), Some(start));
            assert_eq!(uart.tx_drive(), Drive::HighZ);
            uart.on_deadline();
            assert_eq!(uart.tx_drive(), Drive::Low);
            assert_eq!(uart.peek(SR, access(start)), Ok(SR_TXE));
            assert!(uart.irq_level());
            // Real old bit_pclk clamps disabled BRR=0 to one PCLK. It cannot
            // generate a zero-length frame or repeatedly schedule `start`.
            for bit in 1..=10 {
                let due = start + bit * u64::from(clock_divider);
                assert_eq!(uart.next_deadline(), Some(due));
                uart.on_deadline();
                let drive = match bit {
                    10 => Drive::HighZ,
                    9 => Drive::High,
                    _ if 0x55 & (1 << (bit - 1)) != 0 => Drive::High,
                    _ => Drive::Low,
                };
                assert_eq!(uart.tx_drive(), drive);
                assert_eq!(uart.peek(SR, access(due)), Ok(SR_TXE));
            }
            assert_eq!(uart.next_deadline(), None);
        }
    }

    #[test]
    fn legacy_tx_start_does_not_clear_tc_without_sr_dr_sequence() {
        let mut uart = configured(160, 2);
        uart.write(CR1, UE | TE | TCIE, access(20)).unwrap();
        uart.peek(SR, access(20)).unwrap();
        uart.write(DR, 0xa5, access(20)).unwrap();
        let start = 320 / 9 + 11 * 320;
        through(&mut uart, start, true);
        assert_eq!(uart.tx_drive(), Drive::Low);
        assert_eq!(uart.peek(SR, access(start)), Ok(SR_TXE | SR_TC));
        assert!(uart.irq_level(), "legacy shift load does not clear TC");
        uart.write(SR, SR_TXE, access(start)).unwrap();
        assert!(!uart.irq_level(), "SR rc_w0 clears TC");
        uart.write(DR, 0x3c, access(start + 1)).unwrap();
        through(&mut uart, start + 3200, true);
        assert_eq!(uart.tx_drive(), Drive::Low);
        assert!(!uart.irq_level(), "queued data suppresses completion TC");
        through(&mut uart, start + 6400, false);
        assert!(!uart.irq_level(), "last stop still active");
        through(&mut uart, start + 6400, true);
        assert!(uart.irq_level());
        assert_eq!(uart.peek(SR, access(start + 6400)), Ok(SR_TXE | SR_TC));
        assert_eq!(uart.next_deadline(), None);
    }

    #[test]
    fn tx_shifts_real_8n1_bits_with_one_tdr_and_tc_after_last_stop() {
        let mut uart = configured(160, 2);
        let start = 320 / 9 + 11 * 320;
        assert_eq!(uart.read(SR, access(20)), Ok(SR_TXE | SR_TC));
        uart.write(DR, 0xa5, access(20)).unwrap();
        assert_eq!(uart.peek(SR, access(20)), Ok(0));
        assert_eq!(uart.tx_drive(), Drive::High);
        assert_eq!(uart.next_deadline(), Some(start));
        // Observation at a future position must neither start TX nor arm SR clearing.
        assert_eq!(uart.peek(SR, access(100_000)), Ok(0));
        assert_eq!(uart.next_deadline(), Some(start));
        uart.on_deadline();
        assert_eq!(uart.tx_drive(), Drive::Low);
        assert_eq!(uart.peek(SR, access(start)), Ok(SR_TXE));
        uart.write(DR, 0x3c, access(start + 1)).unwrap();
        assert_eq!(uart.peek(SR, access(start + 1)), Ok(0));
        for (frame, byte) in [0xa5u8, 0x3c].into_iter().enumerate() {
            assert_eq!(uart.tx_drive(), Drive::Low);
            for bit in 0..8 {
                let due = start + (frame as u64 * 10 + bit + 1) * 320;
                assert_eq!(uart.next_deadline(), Some(due));
                uart.on_deadline();
                assert_eq!(
                    uart.tx_drive(),
                    if byte & (1 << bit) != 0 {
                        Drive::High
                    } else {
                        Drive::Low
                    }
                );
                assert_eq!(uart.peek(SR, access(due)).unwrap() & SR_TC, 0);
            }
            uart.on_deadline(); // Stop bit begins, but is not yet complete.
            assert_eq!(uart.tx_drive(), Drive::High);
            assert_eq!(uart.peek(SR, access(0)).unwrap() & SR_TC, 0);
            assert_eq!(
                uart.next_deadline(),
                Some(start + (frame as u64 + 1) * 3200)
            );
            uart.on_deadline(); // Either next start or final completion, bounded.
            if frame == 0 {
                assert_eq!(uart.peek(SR, access(0)), Ok(SR_TXE));
            }
        }
        assert_eq!(uart.tx_drive(), Drive::High);
        assert_eq!(uart.peek(SR, access(0)), Ok(SR_TXE | SR_TC));
        assert_eq!(uart.next_deadline(), None);
        uart.on_deadline(); // Idle transition is harmless.
        assert_eq!(uart.next_deadline(), None);
    }
    #[test]
    fn reset_is_txe_tc_and_unconfigured_high_impedance() {
        let mut uart = Usart::new(UsartParams { clock_divider: 1 });
        assert_eq!(uart.peek(SR, access(0)), Ok(0xc0));
        assert_eq!(uart.tx_drive(), Drive::HighZ);
        assert_eq!(uart.next_deadline(), None);
        assert!(!uart.irq_level());
        uart.reset(22);
        assert_eq!(uart.read(SR, access(22)), Ok(0xc0));
    }

    #[test]
    fn registers_store_unmodeled_modes_and_route_only_implemented_irq() {
        let mut uart = Usart::new(UsartParams { clock_divider: 2 });
        for offset in [DR, BRR, CR1, CR2, CR3, GTPR] {
            assert_eq!(uart.peek(offset, access(0)), Ok(0));
        }
        for offset in [CR2, CR3, GTPR] {
            uart.write(offset, 0, access(0)).unwrap();
            let value = if offset == CR3 { 2 } else { 1 };
            uart.write(offset, value, access(0)).unwrap();
            assert_eq!(uart.peek(offset, access(0)), Ok(value));
            assert!(!uart.irq_level());
        }
        for brr in [0, 1, 15, 0x10000, u32::MAX] {
            uart.write(BRR, brr, access(0)).unwrap();
            assert_eq!(uart.peek(BRR, access(0)), Ok(brr & 0xffff));
        }
        uart.write(CR1, UE | TE | 1, access(0)).unwrap();
        assert_eq!(uart.peek(CR1, access(0)), Ok(UE | TE | 1));
        uart.write(BRR, 161, access(0)).unwrap();
        let enabled = (1 << 13) | (1 << 3) | (1 << 2);
        uart.write(CR1, enabled, access(0)).unwrap();
        assert_eq!(uart.tx_drive(), Drive::High);
        assert!(!uart.irq_level());
        // M was formerly rejected; e_nine_bit_* replaces that simplified contract.
        for unsupported in [0, 1, 11] {
            uart.write(CR1, enabled | (1 << unsupported), access(0))
                .unwrap();
            assert_eq!(uart.peek(CR1, access(0)), Ok(enabled | (1 << unsupported)));
            assert!(!uart.irq_level());
        }
        uart.write(CR1, enabled | (1 << 7), access(0)).unwrap();
        assert!(uart.irq_level());
        uart.write(CR1, enabled | (1 << 6), access(0)).unwrap();
        assert!(uart.irq_level());
        uart.write(SR, 0, access(0)).unwrap();
        assert_eq!(uart.peek(SR, access(0)), Ok(0x80));
        assert!(!uart.irq_level());
        uart.write(CR1, 0, access(1)).unwrap();
        assert_eq!(uart.tx_drive(), Drive::HighZ);
        assert_eq!(uart.peek(SR + 1, access(0)), Err(AccessError::Unaligned));
        assert_eq!(uart.read(0x1c, access(0)), Ok(0));
        let byte_access = Access {
            position: 0,
            width: Width::Byte,
        };
        assert_eq!(uart.read(DR, byte_access), Ok(0));
        assert_eq!(uart.write(CR1, 0, byte_access), Ok(Effects::default()));
        assert_eq!(uart.peek(SR, byte_access), Ok(SR_TXE));
    }

    #[test]
    fn e_sbk_transmits_break_loopback_sets_lbd_and_self_clears() {
        for (m_bit, cr2_bits, expected_bits, expect_lbd) in [
            (0u32, 0u32, 10u64, true),         // M=0, LBDL=0 -> 10-bit break detected
            (0u32, LBDL, 10u64, false),        // M=0, LBDL=1 -> 10-bit break below 11-bit threshold
            (M, LBDL, 11u64, true),            // M=1, LBDL=1 -> 11-bit break detected
            (0u32, LINEN | LBDL, 13u64, true), // LINEN=1 -> 13-bit break detected
        ] {
            let mut uart = Usart::new(UsartParams { clock_divider: 1 });
            uart.write(BRR, 16, access(0)).unwrap();
            uart.write(CR2, cr2_bits, access(0)).unwrap();
            uart.write(CR1, UE | TE | RE | m_bit, access(0)).unwrap();
            // Drain TE enable preamble and establish idle high line on RX.
            let pre_end = uart.next_deadline().unwrap();
            through(&mut uart, pre_end, true);
            assert_eq!(uart.tx_drive(), Drive::High);
            uart.rx_level(pre_end, Level::High);

            let t0 = pre_end + 10;
            uart.write(CR1, UE | TE | RE | m_bit | SBK, access(t0))
                .unwrap();
            assert_eq!(uart.tx_drive(), Drive::Low);
            assert_ne!(uart.peek(CR1, access(t0)).unwrap() & SBK, 0);
            uart.rx_level(t0, Level::Low);

            let rise_at = t0 + expected_bits * 16;
            through(&mut uart, rise_at, false);
            assert_eq!(uart.tx_drive(), Drive::Low);
            through(&mut uart, rise_at, true);
            assert_eq!(uart.tx_drive(), Drive::High);
            assert_eq!(uart.peek(CR1, access(rise_at)).unwrap() & SBK, 0);
            uart.rx_level(rise_at, Level::High);

            let lbd = (uart.peek(SR, access(rise_at)).unwrap() & SR_LBD) != 0;
            assert_eq!(
                lbd, expect_lbd,
                "m={m_bit:#x} cr2={cr2_bits:#x} bits={expected_bits}"
            );

            // Delimiter stop bit completes 1 bit later and returns to Idle.
            let done_at = rise_at + 16;
            through(&mut uart, done_at, true);
            assert_eq!(uart.tx_drive(), Drive::High);
            assert_eq!(uart.tx_due, None);
        }

        // SBK written during an active frame is queued until that frame finishes.
        let mut uart = Usart::new(UsartParams { clock_divider: 1 });
        uart.write(BRR, 16, access(0)).unwrap();
        uart.write(CR1, UE | TE | RE, access(0)).unwrap();
        let pre_end = uart.next_deadline().unwrap();
        through(&mut uart, pre_end, true);
        uart.rx_level(pre_end, Level::High);
        uart.write(DR, 0x55, access(pre_end + 1)).unwrap();
        // Queue SBK before/during the data frame.
        uart.write(CR1, UE | TE | RE | SBK, access(pre_end + 2))
            .unwrap();
        assert_ne!(uart.peek(CR1, access(pre_end + 2)).unwrap() & SBK, 0);
        let mut last = Drive::High;
        let mut t = pre_end + 2;
        while let Some(next) = uart.next_deadline() {
            assert!(next >= t);
            t = next;
            uart.on_deadline();
            let d = uart.tx_drive();
            if d != last {
                last = d;
                uart.rx_level(
                    t,
                    match d {
                        Drive::High => Level::High,
                        Drive::Low => Level::Low,
                        Drive::HighZ => Level::Floating,
                    },
                );
            }
            if t > pre_end + 10_000 {
                break;
            }
        }
        assert_eq!(uart.peek(CR1, access(t)).unwrap() & SBK, 0);
        assert_ne!(uart.peek(SR, access(t)).unwrap() & SR_LBD, 0);
    }
}
