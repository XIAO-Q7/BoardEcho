//! UART0 in the RAM profile. Frames are sampled/shifted on pad level, not injected bytes.
//! Supports 8N1 and APB/XTAL clock. Unsupported clock/format writes cannot start a frame.
use std::collections::VecDeque;
const TX_EMPTY: u32 = 1 << 1;
const RX_TOUT: u32 = 1 << 8;
const TX_DONE: u32 = 1 << 14;
const FRAME_ERR: u32 = 1 << 3;
const OVERFLOW: u32 = 1 << 4;
const CAP: usize = 128;
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
struct Shift {
    byte: u8,
    slot: u8,
    remaining: i64,
    bit: i64,
}
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
pub(in crate::chip::esp32s3) struct Uart {
    tx: VecDeque<u8>,
    rx: VecDeque<u8>,
    active: Option<Shift>,
    receiving: Option<Shift>,
    rx_tout: Option<i64>,
    last_rx: Option<bool>,
    raw: u32,
    enable: u32,
    div: u32,
    conf0: u32,
    conf1: u32,
    clk: u32,
    brk_num: u8,
    brk_pending: bool,
    idle_conf: u32,
    at_cmd_char: u32,
    mem_conf: u32,
    id_reg: u32,
    swfc: [u32; 2],
    flow_conf: u32,
    active_div: u32,
    active_clk: u32,
    active_format: u32,
}
impl Default for Uart {
    fn default() -> Self {
        let clk = 0x03701000;
        Self {
            tx: VecDeque::new(),
            rx: VecDeque::new(),
            active: None,
            receiving: None,
            rx_tout: None,
            last_rx: None,
            raw: TX_EMPTY,
            enable: 0,
            div: 694,
            conf0: 28,
            conf1: (96 << 10) | 96,
            clk,
            active_clk: clk,
            brk_num: 10,
            brk_pending: false,
            idle_conf: 0x40100,
            at_cmd_char: 0x032b,
            mem_conf: 0x140012,
            id_reg: (1 << 30) | 1280,
            flow_conf: 0,
            swfc: [0x4ce0, 0x4400],
            active_div: 694,
            active_format: 28,
        }
    }
}
impl Uart {
    // A pin already idle at power-on is not a transition on cycle one.
    pub(in crate::chip::esp32s3) fn initial_rx(&mut self, pad: Option<bool>) {
        self.last_rx = self.rx_level(pad);
    }
    fn tx_paused(&self) -> bool {
        self.flow_conf & 9 == 9
    }
    fn can_start(&self) -> bool {
        !self.tx_paused() && (!self.tx.is_empty() || self.brk_pending)
    }
    pub fn tx_space(&self) -> bool {
        self.tx.len() < CAP && self.bit(false).is_some()
    }
    pub fn dma_pop(&mut self) -> Option<u8> {
        let b = self.rx.pop_front();
        if self.rx.is_empty() {
            self.rx_tout = None;
        }
        b
    }
    fn rx_tout_period(&self) -> Option<i64> {
        if self.conf1 & (1 << 23) == 0 {
            return None;
        }
        let thrhd = i64::from((self.mem_conf >> 17) & 0x3ff);
        if thrhd == 0 {
            return None;
        }
        self.bit(true).map(|bit| bit.saturating_mul(thrhd))
    }
    pub fn rx_len(&self) -> usize {
        self.rx.len()
    }
    pub fn receiving(&self) -> bool {
        self.receiving.is_some()
    }
    pub fn break_interval(&self) -> Option<i64> {
        self.bit(true).map(|b| 10 * b)
    }
    pub fn rx_low(&self) -> bool {
        self.last_rx == Some(false)
    }
    pub fn break_detected(&mut self) {
        self.raw |= 1 << 7
    }
    pub fn rx_high(&self) -> bool {
        self.last_rx == Some(true)
    }
    pub fn idle_interval(&self) -> i64 {
        // Start at the stop sample, account for the remaining half stop bit.
        self.bit(true).map_or(0, |bit| {
            bit / 2 + bit * i64::from(self.idle_conf & 1023) + 1
        })
    }
    pub fn clock_step(&self, t: super::clocks::Tick) -> i64 {
        if self.active_clk >> 20 & 3 == 1 {
            t.apb48
        } else {
            t.xtal48
        }
    }
    pub fn valid_setup(&self) -> bool {
        self.flow_conf & !0xd == 0
            && self.idle_conf <= 0xfffff
            && self.mem_conf & !0x7ff_fffe == 0
            && self.mem_conf & 0x7e == 0x12
            && self.swfc.iter().all(|v| *v <= 0x3ffff)
    }
    // Phase unit is 1/48 of a UART source clock, independent of CPU frequency.
    fn bit(&self, rx: bool) -> Option<i64> {
        if self.active_format & 0x3e != 0x1c
            || self.active_clk & ((1 << 22) | (1 << if rx { 25 } else { 24 }))
                != ((1 << 22) | (1 << if rx { 25 } else { 24 }))
        {
            return None;
        }
        if !matches!((self.active_clk >> 20) & 3, 1 | 3) {
            return None;
        }
        let frac = (self.active_div >> 20) & 15;
        let baud16 = (self.active_div & 4095) * 16 + frac;
        if baud16 < 16 || self.active_clk & 0xfff != 0 {
            return None;
        }
        Some(i64::from(
            3 * (1 + ((self.active_clk >> 12) & 255)) * baud16,
        ))
    }
    pub(in crate::chip::esp32s3) fn tx_level(&self) -> bool {
        let high = match &self.active {
            None => true,
            Some(s) => match s.slot {
                0 | 10 => false,
                1..=8 => s.byte & (1 << (s.slot - 1)) != 0,
                _ => true,
            },
        };
        high ^ (self.active_format & (1 << 22) != 0)
    }
    // TRM 26.4.9: the internal mux connects txd_out to rxd_in.
    // Sample the serial line so framing, interrupts and UHCI use normal RX.
    fn rx_level(&self, pad: Option<bool>) -> Option<bool> {
        let wire = if self.active_format & (1 << 14) != 0 {
            Some(self.tx_level())
        } else {
            pad
        };
        wire.map(|x| x ^ (self.active_format & (1 << 19) != 0))
    }
    pub(in crate::chip::esp32s3) fn irq(&self) -> bool {
        self.raw & self.enable != 0
    }
    pub(in crate::chip::esp32s3) fn idle_at(&self, pin: Option<bool>) -> bool {
        self.active.is_none()
            && self.receiving.is_none()
            && self.rx_tout.is_none()
            && !self.can_start()
            && self.last_rx == self.rx_level(pin)
    }
    #[inline]
    pub(in crate::chip::esp32s3) fn tick(
        &mut self,
        rx_pin: Option<bool>,
        elapsed: super::clocks::Tick,
    ) {
        let step = if (self.active_clk >> 20) & 3 == 1 {
            elapsed.apb48
        } else {
            elapsed.xtal48
        };
        let rx_pin = self.rx_level(rx_pin);
        // Status polling often settles the bus between two serial edges.
        // No framing or divider work is needed inside the current TX bit
        // while RX is stable and has no sample or RX timeout in flight.
        if self.receiving.is_none() && self.rx_tout.is_none() && self.last_rx == rx_pin {
            if let Some(s) = &mut self.active {
                if s.remaining > step {
                    s.remaining -= step;
                    return;
                }
            }
        }
        self.tick_frame(rx_pin, step);
    }

    #[inline(never)]
    fn tick_frame(&mut self, rx_pin: Option<bool>, step: i64) {
        if let Some(bit) = self.bit(true) {
            if let Some(mut s) = self.receiving.take() {
                s.remaining -= step;
                if s.remaining <= 0 {
                    match (s.slot, rx_pin) {
                        (0, Some(false)) => {}
                        (1..=8, Some(v)) => s.byte |= u8::from(v) << (s.slot - 1),
                        (9, Some(true)) => {
                            self.receive(s.byte);
                        }
                        (9, Some(false)) => {
                            self.raw |= FRAME_ERR;
                            if self.active_format & (1 << 26) == 0 {
                                self.receive(s.byte)
                            }
                        }
                        _ => s.slot = 10,
                    }
                    s.slot += 1;
                    s.remaining += s.bit;
                }
                if s.slot <= 9 {
                    self.receiving = Some(s)
                }
            } else if self.last_rx == Some(true) && rx_pin == Some(false) {
                self.rx_tout = None;
                self.receiving = Some(Shift {
                    byte: 0,
                    slot: 0,
                    remaining: bit / 2,
                    bit,
                })
            } else if let Some(rem) = self.rx_tout {
                if rem <= step {
                    self.rx_tout = None;
                    self.raw |= RX_TOUT;
                } else {
                    self.rx_tout = Some(rem - step);
                }
            }
        }
        self.last_rx = rx_pin;
        if let Some(s) = self.active.as_mut() {
            s.remaining -= step;
            if s.remaining <= 0 {
                if s.slot == 10 {
                    self.raw |= 1 << 12;
                }
                s.slot += 1;
                s.remaining += s.bit;
                if s.slot >= 10 {
                    self.active = None;
                    if self.tx.is_empty() {
                        self.raw |= TX_DONE
                    }
                }
            }
        }
        if self.active.is_none() && !self.tx_paused() && self.tx.is_empty() && self.brk_pending {
            if let Some(bit) = self.bit(false) {
                self.brk_pending = false;
                self.active = Some(Shift {
                    byte: 0,
                    slot: 10,
                    remaining: bit * i64::from(self.brk_num.max(1)),
                    bit,
                });
            }
        }
        if self.active.is_none() && !self.tx_paused() && !self.tx.is_empty() {
            if let Some(bit) = self.bit(false) {
                if let Some(byte) = self.tx.pop_front() {
                    self.active = Some(Shift {
                        byte,
                        slot: 0,
                        remaining: bit,
                        bit,
                    });
                    if self.tx.len() <= ((self.conf1 >> 10) & 1023) as usize {
                        self.raw |= TX_EMPTY
                    }
                }
            }
        }
    }

    pub(in crate::chip::esp32s3) fn next(
        &self,
        rx_pin: Option<bool>,
        t: super::clocks::Tick,
    ) -> Option<u64> {
        let pin = self.rx_level(rx_pin);
        if self.last_rx != pin || (self.active.is_none() && self.can_start()) {
            return Some(1);
        }
        let step = if self.active_clk >> 20 & 3 == 1 {
            t.apb48
        } else {
            t.xtal48
        } as u64;
        [&self.receiving, &self.active]
            .into_iter()
            .flatten()
            .map(|s| (s.remaining.max(1) as u64).div_ceil(step))
            .chain(self.rx_tout.map(|rem| (rem.max(1) as u64).div_ceil(step)))
            .min()
    }
    pub(in crate::chip::esp32s3) fn receive(&mut self, b: u8) {
        if self.rx.len() == CAP {
            self.raw |= OVERFLOW
        } else {
            self.rx.push_back(b);
            if self.rx.len() >= (self.conf1 & 1023) as usize {
                self.raw |= 1
            }
            self.rx_tout = self.rx_tout_period();
        }
    }
    pub(in crate::chip::esp32s3) fn read(&mut self, off: u32) -> Option<u32> {
        if off == 0 {
            let b = self.rx.pop_front().unwrap_or(0);
            if self.rx.is_empty() {
                self.rx_tout = None;
            }
            return Some(b.into());
        }
        self.peek(off)
    }
    pub(in crate::chip::esp32s3) fn fifo_counts(&self) -> u32 {
        ((self.tx.len() as u32) << 16) | self.rx.len() as u32
    }
    pub(in crate::chip::esp32s3) fn peek(&self, off: u32) -> Option<u32> {
        Some(match off {
            0 => u32::from(self.rx.front().copied().unwrap_or(0)),
            4 => self.raw,
            8 => self.raw & self.enable,
            12 => self.enable,
            16 => 0,
            20 => self.div,
            28 => self.fifo_counts(),
            32 => self.conf0,
            36 => self.conf1,
            0x34 => self.flow_conf,
            0x4c => 0,
            0x3c | 0x40 => self.swfc[((off - 0x3c) / 4) as usize],
            0x44 => self.brk_num.into(),
            0x48 => self.idle_conf,
            0x5c => self.at_cmd_char,
            0x60 => self.mem_conf,
            0x6c => (u32::from(self.active.is_some()) << 4) | u32::from(self.receiving.is_some()),
            0x78 => self.clk,
            0x80 => self.id_reg,
            _ => return None,
        })
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, off: u32, v: u32) -> bool {
        match off {
            0 => {
                if self.tx.len() == CAP || self.bit(false).is_none() {
                    return false;
                }
                self.tx.push_back(v as u8)
            }
            12 => self.enable = v,
            16 => {
                self.raw &= !v;
                if self.tx.len() <= ((self.conf1 >> 10) & 1023) as usize {
                    self.raw |= TX_EMPTY;
                }
            }
            20 => {
                self.div = v & 0x00f00fff;
                if self.id_reg & (1 << 30) != 0 {
                    self.active_div = self.div;
                }
            }
            32 => {
                if (self.conf0 ^ v) & 256 != 0 {
                    self.brk_pending = v & 256 != 0;
                }
                self.conf0 = v;
                if self.id_reg & (1 << 30) != 0 {
                    self.active_format = self.conf0;
                }
                if v & (1 << 17) != 0 {
                    self.rx.clear();
                    self.receiving = None;
                    self.rx_tout = None
                }
                if v & (1 << 18) != 0 {
                    self.tx.clear();
                    self.active = None
                }
            }
            36 => {
                self.conf1 = v;
                if v & (1 << 23) == 0 {
                    self.rx_tout = None;
                }
                if self.tx.len() <= ((self.conf1 >> 10) & 1023) as usize {
                    self.raw |= TX_EMPTY;
                }
            }
            0x4c if v == 0 => (),
            0x34 if v & 0x32 == 0 => self.flow_conf = v & 0xd,
            0x3c | 0x40 => self.swfc[((off - 0x3c) / 4) as usize] = v & 0x3ffff,
            0x44 => self.brk_num = v as u8,
            0x48 => self.idle_conf = v & 0xfffff,
            0x5c => self.at_cmd_char = v & 0xffff,
            0x60 if v & 0x7e == 0x12 && v >> 27 == 0 => self.mem_conf = v & 0x7ff_fffe,
            0x78 => {
                self.clk = v;
                if self.id_reg & (1 << 30) != 0 {
                    self.active_clk = self.clk;
                }
            }
            0x80 => {
                self.id_reg = v & 0x7fff_ffff;
                if v & ((1 << 31) | (1 << 30)) != 0 {
                    self.active_clk = self.clk;
                    self.active_div = self.div;
                    self.active_format = self.conf0
                }
            }
            _ => return false,
        };
        true
    }
}
