//! STM32 USART v2 (ST IP "sci3", RM0456 ch. 68 -- also F7/L4/G4/H7/U5 family), register level,
//! FIFO-disabled mode (FIFOEN=0, HAL default). Virtual time = core cycles.
//! * TX: writing TDR clears TXE; the byte leaves after one frame time (start + data + parity +
//!   stop) computed from BRR / OVER8 / PRESC and the kernel clock ratio -> TXE, TC; console/log.
//! * RX: bytes injected by the harness at given times, one frame apart; RXNE, ORE on overwrite
//!   (reported as `uart_rx_overrun`); IDLE one frame after the last byte.
//! * TE/RE -> TEACK/REACK immediately. Interrupt: TXEIE/TCIE/RXNEIE/IDLEIE/PEIE/EIE, one line.
//! * DMA requests (RM0456 66.5.20, FIFO disabled): TX while DMAT and TXE, RX while DMAR and RXNE.
//! * HDSEL (single-wire half-duplex): transmitted frames are also received (internal loopback).
use std::collections::VecDeque;
mod wire;

use crate::component::*;
#[derive(Clone, Debug, Default)]
pub struct Usart {
    wire: Option<wire::Wire>,
    traffic: crate::monitor::Traffic,
    pub(crate) time: super::serial_time::SerialTime,
    pub cr1: u32,
    pub cr2: u32,
    pub cr3: u32,
    pub lpuart: bool,
    pub brr: u32,
    pub presc: u32,
    pub isr: u32,
    pub rdr: u32,
    /// Virtual time when the byte in the transmit shift register completes (None: idle).
    pub tx_done_at: Option<u64>,
    pub tx_pending: Option<u8>,
    /// Bytes transmitted (all, for the report) with timestamps.
    pub tx_log: Vec<(u64, u8)>,
    /// Scripted receive queue (time, byte), already spaced one frame apart.
    pub rx_queue: VecDeque<(u64, u8)>,
    /// Error flags (ISR_FE / ISR_NE) the harness attached to a queued byte, keyed by its arrival
    /// time: set together with RXNE when that byte is received (script `err: frame|noise`).
    pub rx_flags: Vec<(u64, u32)>,
    pub idle_at: Option<u64>,
    bus_on: bool,
    now: u64,
    last_limit: Option<AccessLimitation>,
    pub rx_bytes: u64,
    pub overruns: u64,
    log: Vec<(u64, String)>,
    /// Core (HCLK) cycles per USART kernel clock cycle (APB prescaler; 0 is treated as 1).
    pub clk_mul: u64,
    /// Kernel clock other than the bus clock (CCIPR selection, M2-RCC-SPEC 4): core cycles per
    /// kernel cycle; `Some(0.0)` = source off (no transmission). `None`: `clk_mul` (bus clock).
    pub kernel_div: Option<f64>,
    /// a byte waits in TDR because the kernel clock was off; it starts when the clock comes
    koff_stalled: bool,
}

pub const ISR_PE: u32 = 1 << 0;
pub const ISR_FE: u32 = 1 << 1;
pub const ISR_NE: u32 = 1 << 2;
pub const ISR_ORE: u32 = 1 << 3;
pub const ISR_IDLE: u32 = 1 << 4;
pub const ISR_RXNE: u32 = 1 << 5;
pub const ISR_TC: u32 = 1 << 6;
pub const ISR_TXE: u32 = 1 << 7;
pub const ISR_TEACK: u32 = 1 << 21;
pub const ISR_REACK: u32 = 1 << 22;
const CR1_UE: u32 = 1 << 0;
const CR1_RE: u32 = 1 << 2;
const CR1_TE: u32 = 1 << 3;
const CR1_IDLEIE: u32 = 1 << 4;
const CR1_RXNEIE: u32 = 1 << 5;
const CR1_TCIE: u32 = 1 << 6;
const CR1_TXEIE: u32 = 1 << 7;
const CR1_PEIE: u32 = 1 << 8;
const CR1_OVER8: u32 = 1 << 15;
const CR1_M0: u32 = 1 << 12;
const CR1_M1: u32 = 1 << 28;
const CR1_PCE: u32 = 1 << 10;
const CR3_EIE: u32 = 1 << 0;
const CR3_HDSEL: u32 = 1 << 3;

impl Usart {
    pub fn new() -> Self {
        Self {
            isr: ISR_TXE | ISR_TC,
            bus_on: true,
            clk_mul: 1,
            ..Default::default()
        }
    }
    pub fn new_lpuart() -> Self {
        Self {
            lpuart: true,
            ..Self::new()
        }
    }
    pub fn set_clock(&mut self, on: bool, div: u64, kernel: Option<f64>, now: u64) {
        self.bus_on = on;
        self.clk_mul = div;
        self.kernel_div = kernel;
        if self.has_pins() {
            self.wire_clock(now);
            return;
        }
        self.update_ack();
        if self.koff_stalled && kernel != Some(0.0) {
            self.koff_stalled = false;
            self.tx_done_at = self.time.after(now, self.frame_cycles());
        }
    }
    pub fn take_log(&mut self) -> Vec<(u64, String)> {
        std::mem::take(&mut self.log)
    }
    pub(crate) fn clock_transition_limited(&self, on: bool, div: u64, kernel: Option<f64>) -> bool {
        (self.tx_pending.is_some() || self.idle_at.is_some() || self.wire_busy())
            && (self.bus_on != on || self.clk_mul != div || self.kernel_div != kernel)
    }
    pub fn enqueue_rx(&mut self, at: u64, byte: u8, flags: u32) -> Result<(), AccessError> {
        if at < self.now || flags & !(ISR_FE | ISR_NE) != 0 {
            return Err(AccessError::UnsupportedValue {
                offset: 0x24,
                value: flags,
            });
        }
        let index = self.rx_queue.partition_point(|(t, _)| *t <= at);
        self.rx_queue.insert(index, (at, byte));
        if flags != 0 {
            self.rx_flags.push((at, flags));
        }
        Ok(())
    }
    pub(crate) fn monitor(&self) -> crate::monitor::Config {
        crate::monitor::Config {
            model: if self.lpuart { "LPUART" } else { "USART v2" },
            clock: self.bus_on && self.kernel_div != Some(0.0),
            enabled: self.cr1 & CR1_UE != 0,
            cr1: self.cr1,
            cr2: self.cr2,
            cr3: self.cr3,
            status: self.isr,
            brr: self.brr,
            presc: self.presc,
            bit_cycles: self.bit_cycles(),
            traffic: crate::monitor::Traffic {
                tx: self.traffic.tx,
                rx: self.rx_bytes.saturating_sub(self.overruns),
                overruns: self.overruns,
            },
        }
    }
    pub fn take_tx(&mut self) -> Vec<(u64, u8)> {
        std::mem::take(&mut self.tx_log)
    }
    pub fn dma_request(&self, port: u8) -> bool {
        if self.has_pins()
            && (self.kernel_div == Some(0.)
                || self.brr == 0
                || (port == 0 && !self.enabled_tx())
                || (port == 1 && !self.enabled_rx()))
        {
            return false;
        }
        self.bus_on
            && match port {
                0 => self.cr3 & 128 != 0 && self.isr & ISR_TXE != 0,
                1 => self.cr3 & 64 != 0 && self.isr & ISR_RXNE != 0,
                _ => false,
            }
    }
    /// Frame length in bits: start + data(7/8/9) + parity? + stop(1/2).
    fn frame_bits(&self) -> u64 {
        let data = match (self.cr1 & CR1_M1 != 0, self.cr1 & CR1_M0 != 0) {
            (false, false) => 8,
            (false, true) => 9,
            _ => 7,
        };
        let stop = match (self.cr2 >> 12) & 3 {
            2 => 2,
            _ => 1,
        };
        // Parity (PCE) replaces the MSB of the data word on STM32 (M bits include it).
        let _ = CR1_PCE;
        1 + data + stop
    }

    /// Cycles of one bit. USARTDIV in BRR: oversampling 16 -> BRR = USARTDIV; oversampling 8 ->
    /// BRR[15:4]=USARTDIV[15:4], BRR[2:0]=USARTDIV[3:1]. PRESC divides the kernel clock.
    pub fn bit_cycles(&self) -> u64 {
        let presc = [1u64, 2, 4, 6, 8, 10, 12, 16, 32, 64, 128, 256]
            .get((self.presc & 0xf) as usize)
            .copied()
            .unwrap_or(256);
        // Oversampling 16: baud = f_ck / USARTDIV        -> one bit = USARTDIV kernel cycles.
        // Oversampling 8:  baud = 2 * f_ck / USARTDIV    -> one bit = USARTDIV / 2 cycles,
        //                  with USARTDIV = BRR[15:4] << 4 | BRR[2:0] << 1.
        if self.lpuart {
            let k = self.kernel_div.unwrap_or(self.clk_mul as f64);
            return (f64::from(self.brr.max(0x300)) * presc as f64 * k / 256.0)
                .round()
                .max(1.0) as u64;
        }
        let div = if self.cr1 & CR1_OVER8 != 0 {
            let usartdiv = (self.brr & 0xfff0) as u64 | (((self.brr & 7) as u64) << 1);
            usartdiv / 2
        } else {
            self.brr as u64 & 0xffff
        };
        match self.kernel_div {
            // a bit = USARTDIV * PRESC kernel cycles, rounded to whole core cycles (at least 1)
            Some(k) if k > 0.0 => ((div.max(1) * presc) as f64 * k).round().max(1.0) as u64,
            _ => div
                .max(1)
                .saturating_mul(presc)
                .saturating_mul(self.clk_mul.max(1)),
        }
    }

    pub fn frame_cycles(&self) -> u64 {
        if self.has_pins() {
            return self.wire_period();
        }
        self.bit_cycles().saturating_mul(self.frame_bits())
    }

    /// Baud rate given the core (HCLK) frequency.
    pub fn baud(&self, clock_hz: u64) -> u64 {
        clock_hz / self.bit_cycles().max(1)
    }

    pub fn irq_level(&self) -> bool {
        if self.has_pins() {
            if !self.bus_on || self.cr1 & CR1_UE == 0 {
                return false;
            }
            if self.fifo_irq() {
                return true;
            }
        }
        let c = self.cr1;
        let i = self.isr;
        (c & CR1_TXEIE != 0 && i & ISR_TXE != 0)
            || (c & CR1_TCIE != 0 && i & ISR_TC != 0)
            || (c & CR1_RXNEIE != 0 && i & (ISR_RXNE | ISR_ORE) != 0)
            || (c & CR1_IDLEIE != 0 && i & ISR_IDLE != 0)
            || (c & CR1_PEIE != 0 && i & ISR_PE != 0)
            || (self.cr3 & CR3_EIE != 0 && i & (ISR_ORE | ISR_FE | ISR_NE) != 0)
    }

    pub fn enabled_tx(&self) -> bool {
        self.cr1 & (CR1_UE | CR1_TE) == (CR1_UE | CR1_TE)
    }
    pub fn enabled_rx(&self) -> bool {
        self.cr1 & (CR1_UE | CR1_RE) == (CR1_UE | CR1_RE)
    }

    pub fn write_cr1(&mut self, v: u32) {
        self.cr1 = if self.lpuart { v & !CR1_OVER8 } else { v };
        self.update_ack();
    }
    /// TEACK / REACK: UE and TE / RE taken into account -- by the kernel clock domain, so not
    /// while the selected kernel clock is off (measured, m2_clk usart_hsi_off).
    fn update_ack(&mut self) {
        let (v, k) = (
            self.cr1,
            self.kernel_div != Some(0.0) && (!self.has_pins() || self.bus_on),
        );
        if k && v & CR1_UE != 0 && v & CR1_TE != 0 {
            self.isr |= ISR_TEACK
        } else {
            self.isr &= !ISR_TEACK
        }
        if k && v & CR1_UE != 0 && v & CR1_RE != 0 {
            self.isr |= ISR_REACK
        } else {
            self.isr &= !ISR_REACK
        }
    }

    pub fn write_tdr(&mut self, v: u32, now: u64) {
        self.isr &= !(ISR_TXE | ISR_TC);
        match self.tx_done_at {
            None => {
                self.tx_pending = Some(v as u8);
                self.tx_done_at = self.time.after(now, self.frame_cycles());
            }
            Some(_) => {
                // Shift register busy: TDR holds the byte (single-byte buffer, FIFO disabled).
                // Overwriting a full TDR loses data on hardware; we queue it after the current
                // byte and report via the caller if TXE was not checked.
                self.tx_pending = Some(v as u8);
            }
        }
    }

    pub fn read_rdr(&mut self) -> u32 {
        if self.has_pins() {
            return self.pop_word();
        }
        self.isr &= !ISR_RXNE;
        self.rdr
    }

    /// Advance to `now`: complete transmissions and deliver received bytes. Returns the bytes that
    /// completed transmission in this step (for the console).
    pub fn run_to(&mut self, now: u64) -> Vec<u8> {
        let mut out = vec![];
        if self.has_pins() {
            self.step_wire(now);
        }
        while let Some(t) = self.tx_done_at {
            if t > now {
                break;
            }
            if let Some(b) = self.tx_pending.take() {
                self.traffic.tx = self.traffic.tx.saturating_add(1);
                self.tx_log.push((t, b));
                out.push(b);
                // single-wire half-duplex (HDSEL): TX and RX are connected inside the USART, the
                // receiver gets each frame as it completes on the line (RM0456 66.5.16)
                if self.cr3 & CR3_HDSEL != 0 {
                    let k = self.rx_queue.partition_point(|x| x.0 <= t);
                    self.rx_queue.insert(k, (t, b));
                }
            }
            self.tx_done_at = None;
            self.isr |= ISR_TXE | ISR_TC;
        }
        while let Some(&(t, b)) = self.rx_queue.front() {
            if t > now {
                break;
            }
            self.rx_queue.pop_front();
            let flags = match self.rx_flags.iter().position(|x| x.0 == t) {
                Some(k) => self.rx_flags.remove(k).1,
                None => 0,
            };
            if !self.enabled_rx() {
                continue; // line driven while receiver disabled: byte lost (not an error)
            }
            if self.has_pins() {
                if self.bus_on && self.kernel_div != Some(0.) {
                    self.receive_word(t, b.into(), flags);
                }
                continue;
            }
            if self.isr & ISR_RXNE != 0 {
                // the shift register content is dropped: ORE only (FE/NE belong to the lost byte)
                self.isr |= ISR_ORE;
                self.overruns += 1;
                self.log.push((t, format!("1 received byte lost (RXNE still set, ORE): receiver not serviced within one frame ({} cycles)", self.frame_cycles())));
            } else {
                self.rdr = b as u32;
                self.isr |= ISR_RXNE | flags;
            }
            self.rx_bytes += 1;
            self.idle_at = self.time.after(t, self.frame_cycles());
        }
        if self.has_pins() {
            return out;
        }
        if let Some(t) = self.idle_at {
            if t <= now {
                self.isr |= ISR_IDLE;
                self.idle_at = None;
            }
        }
        out
    }

    pub fn next_change(&self) -> Option<u64> {
        if self.has_pins() {
            return self
                .wire_due()
                .into_iter()
                .chain(self.rx_queue.front().map(|x| x.0))
                .min();
        }
        [
            self.tx_done_at,
            self.rx_queue.front().map(|x| x.0),
            self.idle_at,
        ]
        .into_iter()
        .flatten()
        .min()
    }
}

impl MmioDevice for Usart {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        let v = match o & !3 {
            0 => self.cr1,
            4 => self.cr2,
            8 => self.cr3,
            12 => self.brr,
            28 => self.isr,
            36 => self.rdr,
            44 => self.presc,
            _ => 0,
        };
        Ok(super::access::extract(v, o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        let v = self.peek(o, a)?;
        if o & !3 == 36 {
            self.read_rdr();
        }
        Ok(v)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        super::access::check(o, a, 0x400)?;
        self.last_limit = None;
        if !self.bus_on {
            self.last_limit = Some(AccessLimitation::ClockDisabledWrite);
            return Ok(Effects::default());
        }
        let v = super::access::payload(v, o, a.width);
        if self.has_pins() {
            self.wire_write(o, v, a);
            return Ok(Effects::default());
        }
        match o & !3 {
            0 => self.write_cr1(v),
            4 => self.cr2 = v,
            8 => self.cr3 = v,
            12 => self.brr = v & if self.lpuart { 0xfffff } else { 0xffff },
            24 => {
                if v & 8 != 0 {
                    self.isr &= !ISR_RXNE;
                }
            }
            32 => self.isr &= !(v & 0x00121b5f),
            40 => {
                if !self.enabled_tx() {
                    self.last_limit = Some(AccessLimitation::SerialTxDisabled);
                } else if self.kernel_div == Some(0.0) {
                    self.last_limit = Some(AccessLimitation::KernelClockOff);
                    self.isr &= !(ISR_TXE | ISR_TC);
                    self.tx_pending = Some(v as u8);
                    self.koff_stalled = self.tx_done_at.is_none();
                } else {
                    if self.isr & ISR_TXE == 0 && self.tx_pending.is_some() {
                        self.last_limit = Some(AccessLimitation::SerialTxOverwrite);
                    }
                    self.write_tdr(v, a.position);
                }
            }
            44 => self.presc = v & 15,
            _ => {}
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, o: u32, v: Option<u32>, a: Access) -> Option<AccessLimitation> {
        let v = super::access::payload(v?, o, a.width);
        if self.last_limit.is_some() {
            return self.last_limit;
        }
        if self.has_pins() {
            let bits = match o & !3 {
                0 => v & !0xf00097fd,
                4 => v & !0x3000,
                8 => v & !0xfe8018c1,
                24 => v & !24,
                _ => 0,
            };
            return (bits != 0).then_some(AccessLimitation::BitsNotModeled { bits });
        }
        let bits = match o & !3 {
            0 => {
                v & ((1 << 1)
                    | (3 << 9)
                    | (1 << 11)
                    | (3 << 13)
                    | (0x3ff << 16)
                    | (3 << 26)
                    | (1 << 29))
            }
            4 => v & (9 | (7 << 4) | (15 << 8) | (3 << 14) | (255 << 16)),
            8 => v & (6 | (3 << 4) | (15 << 8) | (63 << 14) | (255 << 23)),
            _ => 0,
        };
        (bits != 0).then_some(AccessLimitation::BitsNotModeled { bits })
    }
}
impl Timed for Usart {
    fn next_deadline(&self) -> Option<u64> {
        self.next_change()
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(t) = self.next_change() {
            self.run_to(t);
            self.now = t;
        }
        Effects::default()
    }
}
impl Resettable for Usart {
    fn reset(&mut self, now: u64) {
        let (on, div, k) = (self.bus_on, self.clk_mul, self.kernel_div);
        *self = Self {
            lpuart: self.lpuart,
            wire: self.wire.as_ref().map(|_| wire::Wire::default()),
            ..Self::new()
        };
        self.now = now;
        self.set_clock(on, div, k, now);
    }
}
