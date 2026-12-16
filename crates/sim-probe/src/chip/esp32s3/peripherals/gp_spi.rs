//! ESP32-S3 GP-SPI master, single-lane PIO and GDMA. Time is in 480 MHz quanta.
use super::{
    gdma::{Availability, Gdma},
    pads::Signals,
};
use crate::fabric::digital::Level;

pub(in crate::chip::esp32s3) const BASE: [u64; 2] = [0x60024000, 0x60025000];
pub(in crate::chip::esp32s3) const MISO: [u8; 2] = [102, 67];
const CS: [&[u8]; 2] = [&[110, 111, 112, 113, 114, 115], &[71, 72, 127]];
const DONE: u32 = 1 << 12;
const INT_MASK: u32 = (1 << 21) - 1;
const UPDATE: u32 = 1 << 23;
const USR: u32 = 1 << 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::chip::esp32s3) struct FastGpSpiInfo {
    pub duration: u64,
    pub first_rise: u64,
    pub bit_period: u64,
    pub byte_period: u64,
    pub idle_sck: bool,
    pub byte_count: usize,
    pub is_dma: bool,
}

#[derive(Clone, Copy, PartialEq)]
struct Config {
    addr: u32,
    ctrl: u32,
    clock: u32,
    user: u32,
    user1: u32,
    user2: u32,
    dlen: u32,
    misc: u32,
    din: u32,
    num: u32,
    dout: u32,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            addr: 0,
            ctrl: 0x3c0000,
            clock: 0x80003043,
            user: 0x800000c0,
            user1: 0xb8410007,
            user2: 0x78000000,
            dlen: 0,
            misc: 0x3e,
            din: 0,
            num: 0,
            dout: 0,
        }
    }
}
impl Config {
    fn idle(self) -> bool {
        self.misc & (1 << 29) != 0
    }
    fn late(self) -> bool {
        self.idle() ^ (self.user & (1 << 9) != 0)
    }
    fn wr_lsb(self) -> bool {
        self.ctrl & (1 << 25) != 0
    }
    fn rd_lsb(self) -> bool {
        self.ctrl & (1 << 23) != 0
    }
    fn durations(self, source: u64) -> Option<[u64; 2]> {
        if self.clock >> 31 != 0 {
            return Some([source / 2; 2]);
        }
        let n = 1 + (self.clock >> 12 & 63);
        let h = 1 + (self.clock >> 6 & 63);
        if self.clock & 63 != n - 1 || h >= n {
            return None;
        }
        let tick = source * u64::from(1 + (self.clock >> 18 & 15));
        Some([u64::from(n - h) * tick, u64::from(h) * tick])
    }
    fn count(self, phase: Phase) -> u32 {
        match phase {
            Phase::Command if self.user >> 31 != 0 => 1 + (self.user2 >> 28),
            Phase::Address if self.user & (1 << 30) != 0 => 1 + (self.user1 >> 27),
            Phase::Dummy if self.user & (1 << 29) != 0 => 1 + (self.user1 & 255),
            Phase::DataOut if self.user & (1 << 27) != 0 => 1 + self.dlen,
            Phase::DataIn
                if self.user & (1 << 28) != 0
                    && (self.user & 1 == 0 || self.user & (1 << 27) == 0) =>
            {
                1 + self.dlen
            }
            _ => 0,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    Setup,
    Command,
    Address,
    Dummy,
    DataOut,
    DataIn,
    Hold,
    Idle,
}
impl Phase {
    fn next(self) -> Self {
        match self {
            Self::Setup => Self::Command,
            Self::Command => Self::Address,
            Self::Address => Self::Dummy,
            Self::Dummy => Self::DataOut,
            Self::DataOut => Self::DataIn,
            _ => Self::Hold,
        }
    }
}

// No descriptor or memory access in the shifter. A GDMA endpoint can supply
// the same ordered bit stream, tracking its own capacity and backpressure.
trait DataPort {
    fn begin(&mut self, bits: u32, tx_high: bool, rx_high: bool);
    fn transmit(&self, bit: u32, lsb: bool) -> bool;
    fn receive(&mut self, bit: u32, lsb: bool, value: bool);
    fn capacity(&self, bit: u32) -> u32;
    fn finish(&mut self);
}
#[derive(Clone, PartialEq, Default)]
struct Window {
    words: [u32; 16],
    tx: [u32; 16],
    bits: u32,
    tx_high: bool,
    rx_high: bool,
}
fn position(bit: u32, lsb: bool, high: bool) -> (usize, u32) {
    let word = if high {
        8 + bit / 32 % 8
    } else {
        bit / 32 % 16
    };
    (word as usize, (bit % 32) ^ if lsb { 0 } else { 7 })
}
impl DataPort for Window {
    fn begin(&mut self, bits: u32, tx_high: bool, rx_high: bool) {
        self.tx = self.words;
        self.bits = bits;
        self.tx_high = tx_high;
        self.rx_high = rx_high;
    }
    fn transmit(&self, bit: u32, lsb: bool) -> bool {
        let (w, b) = position(bit, lsb, self.tx_high);
        self.tx[w] & (1 << b) != 0
    }
    fn receive(&mut self, bit: u32, lsb: bool, value: bool) {
        let (w, b) = position(bit, lsb, self.rx_high);
        self.words[w] = (self.words[w] & !(1 << b)) | (u32::from(value) << b);
    }
    fn capacity(&self, bit: u32) -> u32 {
        self.bits.saturating_sub(bit)
    }
    fn finish(&mut self) {
        self.bits = 0;
    }
}

// Host TX uses BUF_AFIFO, host RX uses RX_AFIFO. Each latch belongs to
// this port, never the channel that supplied it. Partial bytes survive pauses.
#[derive(Clone, PartialEq, Default)]
struct DmaPort {
    tx: Option<u8>,
    last: u8,
    rx: u8,
    pending: Option<(u8, bool)>,
    defer_eof: bool,
    blocked: bool,
}
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct GpSpi {
    shadow: Config,
    synced: Config,
    run: Config,
    port: Window,
    dma: u32,
    stream: DmaPort,
    ena: u32,
    raw: u32,
    slave: u32,
    gate: u32,
    date: u32,
    conf_bits: u32,
    phase: Phase,
    bit: u32,
    remain: u64,
    half: [u64; 2],
    active_cs: bool,
    clk: bool,
    mosi: bool,
    launch: bool,
    lead: bool,
    enabled: bool,
    pipeline: [bool; 4],
}
impl Default for GpSpi {
    fn default() -> Self {
        Self {
            shadow: Config::default(),
            synced: Config::default(),
            run: Config::default(),
            port: Window::default(),
            dma: 0,
            stream: Default::default(),
            ena: 0,
            raw: 0,
            slave: 0x02800000,
            gate: 0,
            date: 0x02101190,
            conf_bits: 0,
            phase: Phase::Idle,
            bit: 0,
            remain: 0,
            half: [6; 2],
            active_cs: false,
            clk: false,
            mosi: false,
            launch: false,
            lead: true,
            enabled: false,
            pipeline: [false; 4],
        }
    }
}
impl GpSpi {
    pub fn valid(&self) -> bool {
        self.bit <= 0x40000
            && (!self.stream.defer_eof
                || self.phase != Phase::Idle && self.stream.pending.is_some_and(|(_, last)| last))
    }
    pub fn reset_dma_port(&mut self) {
        self.stream = Default::default();
    }
    pub fn dma_enabled(&self) -> bool {
        self.dma & (3 << 27) != 0 || self.stream.pending.is_some()
    }
    pub fn idle_pio(&self) -> bool {
        self.phase == Phase::Idle && !self.dma_enabled()
    }
    pub fn dma_status(&self, port: usize, g: &Gdma, clock: bool) -> u32 {
        if !clock {
            return 3;
        }
        u32::from(self.stream.tx.is_none() && g.available(port, true) != Availability::Ready)
            | u32::from(g.available(port, false) != Availability::Ready) << 1
    }
    pub fn handshake(&mut self, port: usize, g: &mut Gdma, clock: bool) {
        let s = &mut self.stream;
        s.blocked = false;
        let needs_tx = self.phase == Phase::DataOut && self.dma & (1 << 28) != 0 && s.tx.is_none();
        let data_phase = matches!(self.phase, Phase::DataIn | Phase::DataOut);
        if !clock {
            // Gate the handshake. Command, address and the CS hold timer belong
            // to the SPI host, even if the DMA interface has lost its clock.
            s.blocked = needs_tx || data_phase && s.pending.is_some() && !s.defer_eof;
            return;
        }
        if let Some((data, last)) = s.pending {
            // With RX_EOF_EN clear, the master tags the last byte at transfer
            // completion. Keep it in RX_AFIFO through the CS hold interval.
            if !s.defer_eof {
                match g.available(port, false) {
                    Availability::Ready => {
                        g.receive(port, data, last);
                        s.pending = None;
                    }
                    Availability::Exhausted => {
                        g.missed_rx(port);
                        self.raw |= 1;
                        s.pending = None;
                    }
                    Availability::Waiting => s.blocked = data_phase,
                }
            }
        }
        if needs_tx {
            match g.available(port, true) {
                Availability::Waiting => {
                    s.blocked = true;
                    return;
                }
                Availability::Exhausted => self.raw |= 2,
                Availability::Ready => s.last = g.transmit(port),
            }
            s.tx = Some(s.last);
            if !self.run.late() {
                self.launch_bit();
            }
        }
    }
    pub fn irq(&self) -> bool {
        self.ena & self.raw != 0
    }
    pub fn distance(&self) -> Option<u64> {
        (self.phase != Phase::Idle && self.gate & 2 != 0 && !self.stream.blocked)
            .then_some(self.remain)
    }
    /// Earliest edge that can finish a phase or change the FIFO handshake.
    /// The bus still executes every intervening drive/sample at its own time.
    pub fn tx_shifting(&self) -> bool {
        self.phase == Phase::DataOut
            && self.dma & (3 << 27) == 1 << 28
            && self.stream.tx.is_some()
            && self.stream.pending.is_none()
    }
    pub fn byte_boundary(&self, bytes: u32) -> Option<u64> {
        let first = self.distance()?;
        if !matches!(self.phase, Phase::DataOut | Phase::DataIn) {
            return Some(first);
        }
        let bits = bytes
            .saturating_mul(8)
            .saturating_sub(self.bit % 8)
            .min(self.run.count(self.phase) - self.bit);
        // RX may hand the byte to GDMA on the leading edge of its last bit;
        // stop there even for a transmit-only transfer.
        if bits == 1 {
            return Some(first);
        }
        let pairs = u64::from(bits - 1);
        let period = self.half[0] + self.half[1];
        Some(
            first + pairs * period
                - if self.lead {
                    0
                } else {
                    self.half[usize::from(self.clk)]
                },
        )
    }
    pub fn elapse(&mut self, q: u64) {
        self.remain -= q;
    }
    fn simple_pio_tx(&self) -> bool {
        self.enabled
            && !self.dma_enabled()
            && !self.run.idle()
            && !self.run.late()
            && self.run.user & (1 << 28) == 0
            && self.run.din & 12 == 0
            && self.run.dout & 1 == 0
            && self.run.misc & 64 == 0
    }

    /// Mode 0 PIO: drive toggles only SCK; the trailing sample may launch
    /// MOSI. Keep the phase-changing edge (OE, CS, DONE) on the full bus.
    pub fn private_tx_edge(&self) -> Option<u64> {
        if self.phase != Phase::DataOut
            || !self.simple_pio_tx()
            || (!self.lead && self.bit + 1 == self.run.count(Phase::DataOut))
        {
            return None;
        }
        self.distance()
    }

    pub fn tx_pins(&self) -> (bool, bool) {
        (self.clk, self.mosi)
    }

    /// Only the hold expiry can change USR/DONE for a private PIO display
    /// write. This is a CPU deadline, not a shortcut for delivering data.
    pub fn display_tx_deadline(&self) -> Option<u64> {
        if !matches!(self.phase, Phase::Setup | Phase::DataOut) {
            return None;
        }
        let hold = self.hold_quanta();
        if hold == 0 {
            return None;
        }
        if !self.simple_pio_tx() {
            // Preserve the existing byte-aligned mode 3 case.
            if self.dma_enabled() || self.run.user & (1 << 28) != 0 || self.run.din & 12 != 0 {
                return None;
            }
            return self.fast_tx_ready(u64::MAX)?.duration.checked_add(hold);
        }
        let bits = self.run.count(Phase::DataOut);
        let mut tail = self.distance()?.checked_add(hold)?;
        let whole = if self.phase == Phase::Setup {
            // `bit` is reset only on entry to the next phase. During setup
            // it can still contain the previous transaction's length.
            if bits == 0 || self.run.user >> 29 != 0 {
                return None;
            }
            bits
        } else {
            // `remain` already includes the time to the next edge. If it
            // rises, the current bit also has a full high half left.
            if self.lead {
                tail = tail.checked_add(self.half[1])?;
            }
            bits.checked_sub(self.bit + 1)?
        };
        tail.checked_add(u64::from(whole).checked_mul(self.half[0] + self.half[1])?)
    }
    fn hold_quanta(&self) -> u64 {
        if self.run.user & 64 != 0 {
            (self.half[0] + self.half[1]) * u64::from(self.run.user1 >> 22 & 31)
        } else {
            0
        }
    }
    /// Check whether the current `DataOut` phase can deliver one or more whole MSB-first
    /// bytes within `max_quanta` in a single transaction-level step (Mode 0 or Mode 3,
    /// TX-only, clean byte boundary).
    pub fn fast_tx_ready(&self, max_quanta: u64) -> Option<FastGpSpiInfo> {
        if self.phase != Phase::DataOut
            || self.gate & 2 == 0
            || self.stream.blocked
            || !self.lead
            || !self.bit.is_multiple_of(8)
            || self.run.wr_lsb()
            || self.run.dout & 1 != 0
            || self.run.misc & 64 != 0
            || self.run.idle() != self.run.late()
            || self.run.user & (1 | (1 << 28)) == (1 | (1 << 28))
            || self.dma & (1 << 27) != 0
        {
            return None;
        }
        let total_bits = self.run.count(Phase::DataOut);
        if total_bits == 0 || !total_bits.is_multiple_of(8) || self.bit >= total_bits {
            return None;
        }
        let bit_period = self.half[0].checked_add(self.half[1])?;
        if bit_period == 0 {
            return None;
        }
        let byte_period = bit_period.checked_mul(8)?;
        let h_other = self.half[usize::from(!self.clk)];
        let first_byte_dur = self
            .remain
            .checked_add(h_other)?
            .checked_add(7u64.checked_mul(bit_period)?)?;
        if first_byte_dur > max_quanta {
            return None;
        }
        let is_dma = self.dma & (1 << 28) != 0;
        let byte_count = if is_dma {
            if self.stream.tx.is_none() {
                return None;
            }
            1usize
        } else {
            // Clamp before narrowing: the deadline query is unbounded even
            // on a wasm32 host, whereas DLEN is only 18 bits.
            let rem_bytes = u64::from((total_bits - self.bit) / 8);
            let extra = (max_quanta - first_byte_dur) / byte_period;
            rem_bytes.min(1 + extra) as usize
        };
        let duration =
            first_byte_dur.checked_add(((byte_count - 1) as u64).checked_mul(byte_period)?)?;
        let first_rise = if self.run.late() {
            self.remain.checked_add(h_other)?
        } else {
            self.remain
        };
        Some(FastGpSpiInfo {
            duration,
            first_rise,
            bit_period,
            byte_period,
            idle_sck: self.run.idle(),
            byte_count,
            is_dma,
        })
    }
    /// Advance `DataOut` by `info.byte_count` whole bytes and append them into `out_bytes`.
    /// Returns `(final_sck, final_mosi)`.
    pub fn fast_step_data_out(
        &mut self,
        info: FastGpSpiInfo,
        out_bytes: &mut Vec<u8>,
    ) -> (bool, bool) {
        out_bytes.clear();
        if info.is_dma {
            let b = self.stream.tx.take().expect("dma tx byte");
            out_bytes.push(b);
            self.bit += 8;
        } else {
            let start_byte = (self.bit / 8) as usize;
            let tx_high = self.port.tx_high;
            out_bytes.reserve(info.byte_count);
            for i in 0..info.byte_count {
                let k = start_byte + i;
                let word = if tx_high {
                    8 + (k / 4) % 8
                } else {
                    (k / 4) % 16
                };
                let byte = ((self.port.tx[word] >> ((k % 4) * 8)) & 0xff) as u8;
                out_bytes.push(byte);
            }
            self.bit += (info.byte_count * 8) as u32;
        }
        let last_byte = *out_bytes.last().unwrap_or(&0);
        self.clk = self.run.idle();
        self.lead = true;
        self.launch = (last_byte & 1) != 0;
        self.mosi = self.launch;
        if self.bit == self.run.count(Phase::DataOut) {
            self.next_phase();
        } else {
            if !self.run.late() {
                self.launch_bit();
            }
            self.remain = self.half[usize::from(self.clk)];
        }
        (self.clk, self.mosi)
    }
    pub(in crate::chip::esp32s3) fn drives_matrix(&self) -> bool {
        self.enabled
    }
    pub fn outputs(&self, i: usize, s: &mut Signals) {
        if !self.enabled {
            return;
        }
        let cfg = if self.phase == Phase::Idle {
            self.synced
        } else {
            self.run
        };
        s.set([101, 66][i], self.clk, cfg.misc & 64 == 0);
        s.set(
            [103, 68][i],
            self.mosi,
            matches!(self.phase, Phase::Command | Phase::Address | Phase::DataOut)
                || (self.phase == Phase::Dummy && cfg.ctrl & 8 != 0),
        );
        for (n, &sig) in CS[i].iter().enumerate() {
            let asserted = self.active_cs && cfg.misc & (1 << n) == 0;
            s.set(sig, !asserted ^ (cfg.misc & (128 << n) != 0), true);
        }
    }
    pub fn peek(&self, off: u32) -> Option<u32> {
        let c = self.shadow;
        Some(match off {
            0 => self.conf_bits | if self.phase != Phase::Idle { USR } else { 0 },
            4 => c.addr,
            8 => c.ctrl,
            12 => c.clock,
            16 => c.user,
            20 => c.user1,
            24 => c.user2,
            28 => c.dlen,
            32 => c.misc,
            36 => c.din,
            40 => c.num,
            44 => c.dout,
            48 => self.dma, // Devices adds the live handshake status.
            52 => self.ena,
            56 | 68 => 0,
            60 => self.raw,
            64 => self.ena & self.raw,
            0x98..=0xd4 => self.port.words[((off - 0x98) / 4) as usize],
            0xe0 => self.slave,
            0xe4 => 0,
            0xe8 => self.gate,
            0xf0 => self.date,
            _ => return None,
        })
    }
    pub fn write(&mut self, off: u32, v: u32) -> Result<(), &'static str> {
        let c = &mut self.shadow;
        match off {
            0 => {
                if v & (UPDATE | USR) != 0 && self.phase != Phase::Idle {
                    return Err("GP-SPI busy");
                }
                if v & UPDATE != 0 {
                    self.synced = self.shadow;
                    self.clk = self.synced.idle();
                }
                self.conf_bits = v & 0x3ffff;
                if v & USR != 0 {
                    self.start()?;
                }
            }
            4 => c.addr = v,
            8 => c.ctrl = v & 0x7bdc7e8,
            12 => c.clock = v & 0x803fffff,
            16 => c.user = v & 0xff02f3f9,
            20 => c.user1 = v & 0xffff00ff,
            24 => c.user2 = v & 0xf800ffff,
            28 => c.dlen = v & 0x3ffff,
            32 => c.misc = v & 0xe18f1fff,
            36 => c.din = v & 0x1ffff,
            40 => c.num = v & 0xffff,
            44 => c.dout = v & 511,
            48 => {
                if v & (1 << 29) != 0 {
                    self.stream.rx = 0;
                    self.stream.pending = None;
                    self.stream.defer_eof = false;
                }
                if v & (1 << 30) != 0 {
                    self.stream.tx = None;
                    self.stream.last = 0;
                }
                // DMA_AFIFO_RST is the slave TX path, unused by this master.
                self.dma = v & 0x183c0000;
                self.stream.blocked = false;
            }
            52 => self.ena = v & INT_MASK,
            56 | 60 => self.raw &= !(v & INT_MASK),
            68 => self.raw |= v & INT_MASK,
            0x98..=0xd4 => self.port.words[((off - 0x98) / 4) as usize] = v,
            0xe0 => self.slave = v & 0x1fc00f0f,
            0xe4 => (),
            0xe8 => {
                self.gate = v & 7;
                self.enabled |= v & 2 != 0;
            }
            0xf0 => self.date = v & 0xfffffff,
            _ => return Err("unknown or read-only GP-SPI register"),
        }
        Ok(())
    }
    fn start(&mut self) -> Result<(), &'static str> {
        let c = self.synced;
        if self.dma & (1 << 18) != 0 || c.user & (1 << 15) != 0 || self.slave & (1 << 28) != 0 {
            return Err("unsupported GP-SPI DMA or segmented transaction");
        }
        if c.user & (0x7018 | 1 << 17) != 0
            || c.ctrl & 0x1c7e0 != 0
            || c.misc & (15 << 16) != 0
            || self.slave & (1 << 26) != 0
        {
            return Err("unsupported GP-SPI multi-line, DTR or slave mode");
        }
        if (c.din >> 2) & 3 >= 2 {
            return Err("unsupported GP-SPI clk_hclk input delay");
        }
        if self.gate & 2 == 0 {
            return Err("GP-SPI master clock inactive");
        }
        self.half = c
            .durations(if self.gate & 4 != 0 { 6 } else { 12 })
            .ok_or("invalid GP-SPI clock counts")?;
        self.run = c;
        self.stream.tx = None;
        self.stream.rx = 0;
        self.port
            .begin(c.dlen + 1, c.user & (1 << 25) != 0, c.user & (1 << 24) != 0);
        self.active_cs = true;
        self.clk = c.idle();
        self.phase = Phase::Setup;
        self.pipeline = [false; 4];
        if c.user & 128 != 0 {
            self.remain = (self.half[0] + self.half[1]) * u64::from(1 + (c.user1 >> 17 & 31));
        } else {
            self.next_phase();
        }
        Ok(())
    }
    fn next_phase(&mut self) {
        loop {
            self.phase = self.phase.next();
            if self.phase == Phase::Hold || self.run.count(self.phase) != 0 {
                break;
            }
        }
        self.bit = 0;
        self.lead = true;
        if self.phase == Phase::Hold {
            self.remain = self.hold_quanta();
            if self.remain == 0 {
                self.complete();
            }
        } else {
            if !self.run.late() {
                self.launch_bit();
            }
            self.remain = self.half[usize::from(self.clk)];
        }
    }
    fn complete(&mut self) {
        self.phase = Phase::Idle;
        self.remain = 0;
        self.active_cs = self.run.misc & (1 << 30) != 0;
        self.raw |= DONE;
        self.stream.defer_eof = false;
        self.port.finish();
    }
    fn launch_bit(&mut self) {
        let c = self.run;
        let byte_bit = if c.wr_lsb() { self.bit } else { self.bit ^ 7 };
        self.launch = match self.phase {
            Phase::Command => c.user2 & (1 << byte_bit) != 0,
            Phase::Address => {
                c.addr & (1 << ((31 - self.bit) ^ if c.wr_lsb() { 7 } else { 0 })) != 0
            }
            Phase::DataOut if self.dma & (1 << 28) != 0 => {
                let Some(b) = self.stream.tx else {
                    return;
                };
                b & (1 << (byte_bit % 8)) != 0
            }
            Phase::DataOut => self.port.transmit(self.bit, c.wr_lsb()),
            _ => false,
        };
        if c.dout & 1 == 0 {
            self.mosi = self.launch;
        }
    }
    // All engines drive at a timestamp before any engine samples its input.
    pub fn drive_edge(&mut self) {
        if matches!(self.phase, Phase::Setup | Phase::Hold) {
            return;
        }
        if self.lead && self.run.late() {
            self.launch_bit();
        }
        if self.phase != Phase::Dummy || self.run.user & (1 << 26) == 0 {
            self.clk = !self.clk;
            if !self.clk && self.run.dout & 1 != 0 {
                self.mosi = self.launch;
            }
        }
    }
    pub fn sample_edge(&mut self, miso: Level) {
        match self.phase {
            Phase::Setup => {
                self.next_phase();
                return;
            }
            Phase::Hold => {
                self.complete();
                return;
            }
            _ => (),
        }
        let raw = miso == Level::High;
        let delayed = self.run.din & 12 != 0;
        let input = if delayed {
            self.pipeline[(self.run.num as usize >> 2) & 3]
        } else {
            raw
        };
        if delayed && !self.clk {
            self.pipeline.rotate_right(1);
            self.pipeline[0] = raw;
        }
        if self.lead != self.run.late()
            && (self.phase == Phase::DataIn
                || self.phase == Phase::DataOut
                    && self.run.user & (1 | (1 << 28)) == (1 | (1 << 28)))
        {
            debug_assert!(self.port.capacity(self.bit) > 0);
            if self.dma & (1 << 27) != 0 {
                let mask = 1 << ((self.bit % 8) ^ if self.run.rd_lsb() { 0 } else { 7 });
                self.stream.rx = (self.stream.rx & !mask) | if input { mask } else { 0 };
                let last = self.bit + 1 == self.run.count(self.phase);
                if self.bit % 8 == 7 || last {
                    self.stream.pending = Some((self.stream.rx, last));
                    self.stream.defer_eof = last && self.dma & (1 << 21) == 0;
                    self.stream.rx = 0;
                }
            } else {
                self.port.receive(self.bit, self.run.rd_lsb(), input);
            }
        }
        if !self.lead {
            self.bit += 1;
            if self.bit.is_multiple_of(8) {
                self.stream.tx = None;
            }
            if self.bit == self.run.count(self.phase) {
                self.next_phase();
                return;
            }
            if !self.run.late() {
                self.launch_bit();
            }
        }
        self.lead = !self.lead;
        self.remain = self.half[usize::from(
            if self.phase == Phase::Dummy && self.run.user & (1 << 26) != 0 {
                self.run.idle() ^ !self.lead
            } else {
                self.clk
            },
        )];
    }
}
