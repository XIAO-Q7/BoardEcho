//! STM32 SPI v1 (ST IP "spi2s1", RM0090 Rev 19 ch. 28 -- F1/F2/F4 family), SPI mode, register
//! level, connected to the outside only through its pin signals NSS / SCK / MISO / MOSI:
//! CR1/CR2/SR/DR/CRCPR/RXCRCR/TXCRCR (28.5.1-28.5.7); I2SCFGR/I2SPR stored only (28.5.8-9).
//! One-frame Tx buffer + shift register + one-frame Rx buffer (no FIFO), 8/16-bit frames (DFF),
//! CPOL/CPHA, LSBFIRST (28.3.1).
//! * Master (28.3.3): SCK generated from BR: half period = 2^BR bus clocks (SCK = fPCLK /
//!   2^(BR+1)), i.e. a frame = 8|16 * 2^(BR+1) * pclk_div core cycles. A DR write moves to the
//!   shift register as soon as it is empty (TXE set again at once, BSY set at once -- the
//!   2-APB-clock BSY delay of 28.3.5 is not modelled); a frame written while one is on the wire
//!   follows back to back (continuous transfer, BSY stays 1). Receive-only (RXONLY) and
//!   bidirectional receive (BIDIMODE=1, BIDIOE=0) clock continuously from SPE=1; clearing SPE
//!   there lets the frame in progress complete (28.3.8). Bidirectional receive keeps BSY low
//!   (28.3.7). Edge steps may be batched by the bus (`Device::batchable`).
//! * Slave (28.3.2): driven by SCK / NSS edges (`pin_input`), hardware NSS or SSM/SSI.
//! * Flags (28.3.7, 28.3.10): TXE, RXNE, BSY; OVR (a frame completing while RXNE or OVR is set is
//!   lost, DR keeps the old frame; cleared by reading DR then SR); MODF (master with the internal
//!   NSS low: SSM=1 and SSI=0, or SSM=0, SSOE=0 and the NSS pin low; SPE and MSTR cleared, cleared
//!   by an SR access with MODF=1 followed by a CR1 write); CRCERR (rc_w0).
//! * CRC (28.3.6): computed per frame on TX and RX with CRCPR (CRC8 / CRC16 by DFF, initial value
//!   0, wire bit order), CRCEN 0->1 clears RXCRCR/TXCRCR, CRCNEXT sends TXCRCR as the frame after
//!   the last data (receive-only: receives the CRC frame) and compares the received CRC with
//!   RXCRCR (CRCERR); the received CRC frame enters DR (RXNE) like data. CRCNEXT is cleared by
//!   hardware after the CRC frame. With TXDMAEN the CRC phase also starts at the end of the TX
//!   DMA transfer (`dma_done`, 28.3.9 "DMA capability with CRC").
//! * Interrupt line = (TXEIE & TXE) | (RXNEIE & RXNE) | (ERRIE & (OVR | MODF | CRCERR)) (28.3.11).
//! * DMA requests (28.3.9): "TX" = TXDMAEN & TXE, "RX" = RXDMAEN & RXNE (level type).
//!
//! Not modelled (reported as `partial_model` where a register field selects it): TI mode (FRF;
//! FRE never set), I2S (I2SCFGR / I2SPR stored only), the 2-APB-clock BSY delay, a slave in
//! receive-only mode completing its frame after SPE=0 (it stops at once), RX-only DMA with CRC
//! (no automatic CRC phase from the RX DMA end), MODF from an NSS pin whose level has not been
//! seen to change since start (no edge delivered yet).
use crate::component::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FastSpiFrameInfo {
    pub end_t: u64,
    pub first_rise: u64,
    pub bit_period: u64,
    pub byte_period: u64,
    pub idle_sck: bool,
    pub n_bytes: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpiFault {
    ModeFault,
    Overrun,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SpiSignal {
    Nss,
    Sck,
    Miso,
    Mosi,
}
impl SpiSignal {
    pub fn index(self) -> usize {
        self as usize
    }
}
// SPI_CR1 (RM0090 28.5.1)
const CR1_CPHA: u32 = 1 << 0;
const CR1_CPOL: u32 = 1 << 1;
const CR1_MSTR: u32 = 1 << 2;
const CR1_SPE: u32 = 1 << 6;
const CR1_LSBFIRST: u32 = 1 << 7;
const CR1_SSI: u32 = 1 << 8;
const CR1_SSM: u32 = 1 << 9;
const CR1_RXONLY: u32 = 1 << 10;
const CR1_DFF: u32 = 1 << 11;
const CR1_CRCNEXT: u32 = 1 << 12;
const CR1_CRCEN: u32 = 1 << 13;
const CR1_BIDIOE: u32 = 1 << 14;
const CR1_BIDIMODE: u32 = 1 << 15;
// SPI_CR2 (28.5.2)
const CR2_RXDMAEN: u32 = 1 << 0;
const CR2_TXDMAEN: u32 = 1 << 1;
const CR2_SSOE: u32 = 1 << 2;
const CR2_ERRIE: u32 = 1 << 5;
const CR2_RXNEIE: u32 = 1 << 6;
const CR2_TXEIE: u32 = 1 << 7;
const CR2_MASK: u32 = 0xf7; // bits 15:8 reserved, bit 3 forced to 0
                            // SPI_SR (28.5.3)
const SR_RXNE: u32 = 1 << 0;
const SR_TXE: u32 = 1 << 1;
const SR_CRCERR: u32 = 1 << 4;
const SR_MODF: u32 = 1 << 5;
const SR_OVR: u32 = 1 << 6;
const SR_BSY: u32 = 1 << 7;

/// Serial CRC over `n` bits of `data` (first bit on the wire = bit n-1), polynomial `poly`
/// without its implicit x^n term, no reflection, no final XOR (RM0090 28.3.6, 28.5.5).
fn crc_frame(crc: u32, data: u32, n: u32, poly: u32) -> u32 {
    let mask = if n >= 32 { u32::MAX } else { (1 << n) - 1 };
    let mut c = crc & mask;
    for i in (0..n).rev() {
        let fb = ((c >> (n - 1)) ^ (data >> i)) & 1;
        c = (c << 1) & mask;
        if fb != 0 {
            c ^= poly & mask;
        }
    }
    c
}

fn reverse(v: u32, n: u32) -> u32 {
    v.reverse_bits() >> (32 - n)
}

#[derive(Clone, Debug, Default)]
pub struct Spi {
    pub(crate) time: super::serial_time::SerialTime,
    inputs: [Option<bool>; 4],
    clk_on: bool,
    /// core (HCLK) cycles per bus clock (APB prescaler), from the chip layer
    pclk_div: u64,
    pub cr1: u32,
    pub cr2: u32,
    pub sr: u32,
    /// Tx buffer (kept after the move to the shift register: a slave clocked with TXE=1 sends it
    /// again) and Rx buffer
    tx_buf: u32,
    rx_buf: u32,
    crcpr: u32,
    rxcrc: u32,
    txcrc: u32,
    i2scfgr: u32,
    i2spr: u32,
    /// Shift register: word being sent, bits received, sampled bit count, frame loaded, bit on
    /// the data output, frame is the CRC phase, frame loaded from an already-sent Tx buffer.
    shift_out: u32,
    shift_in: u32,
    nbits: u32,
    active: bool,
    out_bit: bool,
    crc_phase: bool,
    stale: bool,
    /// Master clock: next SCK edge time, edge index in the frame, SCK level, finish the frame
    /// in progress then stop (receive-only master after SPE=0).
    m_next: Option<u64>,
    m_edge: u32,
    m_sck: bool,
    m_stop: bool,
    /// Slave: last SCK level, selected.
    sck: bool,
    selected: bool,
    /// Last NSS pin level seen (None: no edge delivered yet / not routed).
    nss_pin: Option<bool>,
    /// MODF clear sequence: SR accessed while MODF=1 (then a CR1 write clears it).
    modf_seen: bool,
    /// OVR clear sequence: DR read while OVR=1 (then an SR read clears it).
    ovr_dr_read: bool,
    /// Injected condition (`inject_fault` ovr): the next received frame is lost with OVR.
    ovr_armed: bool,
    /// DR writes with TXE=0 (data overwritten in the Tx buffer, RM0090 28.3.5 note).
    pub overwrites: u64,
    log: Vec<(u64, String)>,
    pub frames: u64,
}

impl Spi {
    pub fn new() -> Self {
        Self {
            sr: SR_TXE,
            crcpr: 7,
            i2spr: 2,
            pclk_div: 1,
            ..Default::default()
        }
    }
    pub fn set_clock(&mut self, on: bool, div: u64) {
        self.clk_on = on;
        self.pclk_div = div.max(1);
    }
    pub(crate) fn clock_transition_limited(&self, on: bool, div: u64) -> bool {
        (self.m_next.is_some() || self.spe() && self.selected)
            && (self.clk_on != on || self.pclk_div != div.max(1))
    }
    pub fn take_log(&mut self) -> Vec<(u64, String)> {
        std::mem::take(&mut self.log)
    }
    pub fn inject_fault(&mut self, fault: SpiFault) -> Result<(), &'static str> {
        match fault {
            SpiFault::ModeFault => {
                if !(self.master() && self.spe()) {
                    return Err("SPI v1 mode fault requires an enabled master");
                }
                self.mode_fault();
            }
            SpiFault::Overrun => {
                if !self.spe() {
                    return Err("SPI overrun requires SPE=1");
                }
                self.ovr_armed = true;
            }
        }
        Ok(())
    }
    fn spe(&self) -> bool {
        self.cr1 & CR1_SPE != 0
    }
    pub(crate) fn consumes_input(&self, signal: SpiSignal) -> bool {
        if !self.clk_on || !self.spe() {
            return false;
        }
        match signal {
            SpiSignal::Nss => !self.ssm() && (!self.master() || !self.ssoe()),
            SpiSignal::Sck => !self.master() && self.selected,
            SpiSignal::Miso | SpiSignal::Mosi => {
                let data = if self.master() == self.bidi() {
                    SpiSignal::Mosi
                } else {
                    SpiSignal::Miso
                };
                self.receiving()
                    && signal == data
                    && if self.master() {
                        self.m_next.is_some()
                    } else {
                        self.selected
                    }
            }
        }
    }
    fn master(&self) -> bool {
        self.cr1 & CR1_MSTR != 0
    }
    fn cpol(&self) -> bool {
        self.cr1 & CR1_CPOL != 0
    }
    fn cpha(&self) -> bool {
        self.cr1 & CR1_CPHA != 0
    }
    fn lsb(&self) -> bool {
        self.cr1 & CR1_LSBFIRST != 0
    }
    fn ssm(&self) -> bool {
        self.cr1 & CR1_SSM != 0
    }
    fn ssoe(&self) -> bool {
        self.cr2 & CR2_SSOE != 0
    }
    fn crcen(&self) -> bool {
        self.cr1 & CR1_CRCEN != 0
    }
    fn bits(&self) -> u32 {
        if self.cr1 & CR1_DFF != 0 {
            16
        } else {
            8
        }
    }
    fn mask(&self) -> u32 {
        (1 << self.bits()) - 1
    }
    fn txe(&self) -> bool {
        self.sr & SR_TXE != 0
    }
    fn bidi(&self) -> bool {
        self.cr1 & CR1_BIDIMODE != 0
    }
    /// BIDIMODE=0, RXONLY=1
    fn rx_only(&self) -> bool {
        !self.bidi() && self.cr1 & CR1_RXONLY != 0
    }
    /// BIDIMODE=1, BIDIOE=0
    fn bidi_rx(&self) -> bool {
        self.bidi() && self.cr1 & CR1_BIDIOE == 0
    }
    /// The transmitter is active (full duplex, transmit-only, bidirectional transmit).
    fn transmitting(&self) -> bool {
        !self.rx_only() && !self.bidi_rx()
    }
    /// The receiver is active (all but bidirectional transmit).
    fn receiving(&self) -> bool {
        !(self.bidi() && self.cr1 & CR1_BIDIOE != 0)
    }
    /// Master clocking without data writes: receive-only / bidirectional receive (28.3.5).
    fn continuous(&self) -> bool {
        self.rx_only() || self.bidi_rx()
    }
    /// SCK half period in core cycles: 2^BR bus clocks (RM0090 28.5.1 BR: fPCLK / 2^(BR+1)).
    fn half_period(&self) -> u64 {
        (1u64 << ((self.cr1 >> 3) & 7)).saturating_mul(self.pclk_div.max(1))
    }
    pub fn frame_cycles(&self) -> u64 {
        (2 * self.bits() as u64).saturating_mul(self.half_period())
    }

    pub fn irq_level(&self) -> bool {
        let (c, s) = (self.cr2, self.sr);
        (c & CR2_TXEIE != 0 && s & SR_TXE != 0)
            || (c & CR2_RXNEIE != 0 && s & SR_RXNE != 0)
            || (c & CR2_ERRIE != 0 && s & (SR_OVR | SR_MODF | SR_CRCERR) != 0)
    }

    /// Register value without side effects.
    fn reg(&self, off: u32) -> u32 {
        match off {
            0x00 => self.cr1,
            0x04 => self.cr2,
            0x08 => self.sr,
            0x0c => self.rx_buf,
            0x10 => self.crcpr,
            0x14 => self.rxcrc,
            0x18 => self.txcrc,
            0x1c => self.i2scfgr,
            0x20 => self.i2spr,
            _ => 0,
        }
    }

    fn bit_out(&self, i: u32) -> bool {
        let n = self.bits();
        let i = i.min(n - 1);
        let b = if self.lsb() { i } else { n - 1 - i };
        (self.shift_out >> b) & 1 != 0
    }

    /// Load the next frame into the shift register: the CRC (CRCNEXT set and no data waiting,
    /// or receive-only), else the Tx buffer (TXE set by the move, RM0090 28.3.5).
    fn load_frame(&mut self) {
        let crc =
            self.crcen() && self.cr1 & CR1_CRCNEXT != 0 && (!self.transmitting() || self.txe());
        self.crc_phase = crc;
        self.stale = false;
        if crc {
            self.shift_out = self.txcrc & self.mask();
        } else if self.transmitting() {
            self.shift_out = self.tx_buf & self.mask();
            if self.txe() {
                self.stale = true; // nothing new written: the buffer content goes out again
            } else {
                self.sr |= SR_TXE;
            }
        } else {
            self.shift_out = 0;
        }
        self.nbits = 0;
        self.shift_in = 0;
        self.active = true;
        self.out_bit = self.bit_out(0);
    }

    /// Last sampling edge of a frame: CRC update / check, Rx buffer, RXNE / OVR (28.3.5, 28.3.6,
    /// 28.3.10).
    fn finish_frame(&mut self) {
        let n = self.bits();
        let wire_in = self.shift_in & self.mask();
        let v = if self.lsb() {
            reverse(wire_in, n)
        } else {
            wire_in
        };
        if self.crcen() {
            if self.crc_phase {
                // CRC calculation frozen during the CRC transfer; the received CRC is checked
                if self.receiving() && v != self.rxcrc & self.mask() {
                    self.sr |= SR_CRCERR;
                }
            } else {
                if self.receiving() {
                    self.rxcrc = crc_frame(self.rxcrc, wire_in, n, self.crcpr);
                }
                if self.transmitting() {
                    let wire_out = if self.lsb() {
                        reverse(self.shift_out, n)
                    } else {
                        self.shift_out
                    };
                    self.txcrc = crc_frame(self.txcrc, wire_out, n, self.crcpr);
                }
            }
        }
        if self.receiving() {
            if self.sr & (SR_RXNE | SR_OVR) != 0 || self.ovr_armed {
                // overrun: the Rx buffer keeps the old frame, this one (and later ones while OVR
                // is set) is lost
                self.ovr_armed = false;
                self.sr |= SR_OVR;
            } else {
                self.rx_buf = v;
                self.sr |= SR_RXNE;
            }
        }
        if self.crc_phase {
            self.cr1 &= !CR1_CRCNEXT; // cleared by hardware after the CRC frame (HAL relies on it)
            self.crc_phase = false;
        }
        self.frames += 1;
        self.shift_in = 0;
        self.active = false;
    }

    /// One SCK edge (master or slave). `leading`: first edge of the bit cell; `din`: level of
    /// the data input (MISO / MOSI by mode). CPHA=0: sample on leading, shift on trailing edges;
    /// CPHA=1: shift on leading, sample on trailing edges.
    fn edge(&mut self, leading: bool, din: bool) {
        let sample = leading != self.cpha();
        if sample {
            if !self.active {
                self.load_frame();
            }
            self.shift_in = (self.shift_in << 1) | din as u32;
            self.nbits += 1;
            if self.nbits == self.bits() {
                self.finish_frame();
            }
        } else {
            if !self.active {
                // slave: next frame presented on this edge (master loads at the frame boundary)
                self.load_frame();
                if self.cpha() {
                    return;
                }
            }
            self.out_bit = self.bit_out(self.nbits);
        }
    }

    fn m_start(&mut self, now: u64) {
        self.load_frame();
        self.m_edge = 0;
        self.m_sck = self.cpol();
        self.m_stop = false;
        if !self.bidi_rx() {
            self.sr |= SR_BSY; // bidirectional receive master: BSY kept low (28.3.7)
        }
        self.m_next = self.time.after(now, self.half_period());
    }

    /// Stop the master clock / slave frame at once (SPE=0, mode fault).
    fn abort(&mut self) {
        self.m_next = None;
        self.m_stop = false;
        self.m_edge = 0;
        self.active = false;
        self.nbits = 0;
        self.shift_in = 0;
        self.crc_phase = false;
        self.selected = false;
        self.sr &= !SR_BSY;
    }

    /// Master with the internal NSS low (RM0090 28.3.10): MODF, SPE and MSTR cleared. Detected
    /// while SPE=1 (HAL writes MSTR with SPE=0 before SSOE in NSS hardware output mode).
    fn check_modf(&mut self) -> bool {
        if !(self.master() && self.spe()) {
            return false;
        }
        let low = if self.ssm() {
            self.cr1 & CR1_SSI == 0
        } else if self.ssoe() {
            false
        } else {
            self.nss_pin == Some(false)
        };
        if low {
            self.mode_fault();
        }
        low
    }
    fn mode_fault(&mut self) {
        self.sr |= SR_MODF;
        self.cr1 &= !(CR1_SPE | CR1_MSTR);
        self.abort();
    }

    /// Slave select state from SSI / the NSS pin; select / deselect transitions.
    fn update_select(&mut self) {
        if self.master() || !self.spe() || !self.clk_on {
            return;
        }
        let sel = if self.ssm() {
            self.cr1 & CR1_SSI == 0
        } else {
            self.nss_pin == Some(false)
        };
        if sel && !self.selected {
            self.selected = true;
            self.nbits = 0;
            self.active = false;
            self.shift_in = 0;
            if !self.cpha() {
                self.load_frame(); // CPHA=0: first bit on MISO before the first edge
            }
        } else if !sel && self.selected {
            // a frame presented but not clocked at all is not consumed
            if self.active
                && self.nbits == 0
                && !self.stale
                && !self.crc_phase
                && self.transmitting()
                && self.txe()
            {
                self.tx_buf = self.shift_out;
                self.sr &= !SR_TXE;
            }
            self.selected = false;
            self.active = false;
            self.nbits = 0;
            self.sr &= !SR_BSY;
        }
    }

    fn write_cr1(&mut self, v: u32, now: u64) {
        let old = self.cr1;
        let mut v = v & 0xffff;
        if self.sr & SR_MODF != 0 {
            // SPE and MSTR cannot be set while MODF is set; the write after an SR access clears
            // MODF (the bits are restored by a following write)
            v &= !(CR1_SPE | CR1_MSTR);
            if self.modf_seen {
                self.sr &= !SR_MODF;
                self.modf_seen = false;
            }
        }
        self.cr1 = v;
        if old & CR1_CRCEN == 0 && v & CR1_CRCEN != 0 {
            self.rxcrc = 0;
            self.txcrc = 0;
        }
        let (was, on) = (old & CR1_SPE != 0, self.spe());
        if was && !on {
            if old & CR1_MSTR != 0
                && self.m_next.is_some()
                && self.m_edge > 0
                && (old & CR1_RXONLY != 0 && old & CR1_BIDIMODE == 0
                    || old & (CR1_BIDIMODE | CR1_BIDIOE) == CR1_BIDIMODE)
            {
                self.m_stop = true; // receive-only master: the frame in progress completes (28.3.8)
            } else {
                self.abort();
            }
        }
        if on && !was {
            self.sck = self.cpol();
            self.selected = false;
        }
        if self.check_modf() {
            return;
        }
        if on
            && self.master()
            && self.m_next.is_none()
            && self.clk_on
            && (self.continuous() || !self.txe() && self.transmitting())
        {
            self.m_start(now);
        }
        self.update_select();
    }

    fn write_dr(&mut self, v: u32, now: u64) {
        if !self.txe() {
            self.overwrites += 1;
            if self.overwrites == 1 {
                self.log.push((now, "DR written while TXE=0: the previous data in the Tx buffer is overwritten (RM0090 28.3.5)".into()));
            }
        }
        self.tx_buf = v & 0xffff;
        self.sr &= !SR_TXE;
        if self.master()
            && self.spe()
            && self.clk_on
            && self.transmitting()
            && self.m_next.is_none()
        {
            self.m_start(now);
        } else if !self.master()
            && self.selected
            && self.active
            && self.nbits == 0
            && self.stale
            && !self.cpha()
        {
            // slave selected, nothing clocked yet, old data presented: take the new data
            self.load_frame();
        }
    }
}

impl Spi {
    fn read_reg(&mut self, off: u32) -> u32 {
        let v = self.reg(off);
        match off {
            0x08 => {
                if self.sr & SR_MODF != 0 {
                    self.modf_seen = true;
                }
                if self.ovr_dr_read && self.sr & SR_OVR != 0 {
                    self.sr &= !SR_OVR;
                }
                self.ovr_dr_read = false;
            }
            0x0c => {
                if self.sr & SR_OVR != 0 {
                    self.ovr_dr_read = true;
                }
                self.sr &= !SR_RXNE;
            }

            _ => {}
        }
        v
    }
    fn write_reg(&mut self, off: u32, v: u32, now: u64) {
        match off {
            0x00 => self.write_cr1(v, now),
            0x04 => {
                self.cr2 = v & CR2_MASK;
                self.check_modf();
            }
            0x08 => {
                if self.sr & SR_MODF != 0 {
                    self.modf_seen = true;
                }
                if v & SR_CRCERR == 0 {
                    self.sr &= !SR_CRCERR; // rc_w0; the other bits are read-only
                }
            }
            0x0c => self.write_dr(v, now),
            0x10 => self.crcpr = v & 0xffff,
            0x14 | 0x18 => {} // read-only
            0x1c => {
                self.i2scfgr = v & 0x0fbf;
            }
            0x20 => {
                self.i2spr = v & 0x03ff;
            }
            _ => {}
        }
    }
    pub fn drive(&self, role: SpiSignal) -> Option<bool> {
        if !self.clk_on {
            return None;
        }
        let run = self.spe() || self.m_next.is_some();
        match role {
            SpiSignal::Sck if self.master() && run => Some(if self.m_next.is_some() {
                self.m_sck
            } else {
                self.cpol()
            }),
            SpiSignal::Mosi if self.master() && run && self.transmitting() => Some(self.out_bit),
            SpiSignal::Miso
                if !self.master() && self.spe() && self.selected && self.transmitting() =>
            {
                Some(self.out_bit)
            }
            SpiSignal::Nss if self.master() && self.spe() && self.ssoe() && !self.ssm() => {
                Some(false)
            }
            _ => None,
        }
    }
    pub fn input(&mut self, role: SpiSignal, value: Option<bool>, _now: u64) -> bool {
        self.inputs[role.index()] = value;
        let Some(level) = value else {
            return false;
        };
        let before = self.irq_level();
        if role == SpiSignal::Nss {
            self.nss_pin = Some(level);
        }
        if !self.clk_on || !self.spe() {
            return false;
        }
        if self.master() {
            if role == SpiSignal::Nss && !self.ssm() && !self.ssoe() {
                self.check_modf();
            }
            return self.irq_level() != before;
        }
        match role {
            SpiSignal::Nss => self.update_select(),
            SpiSignal::Sck if level != self.sck => {
                self.sck = level;
                if self.selected {
                    let din = self.inputs[if self.bidi() {
                        SpiSignal::Miso
                    } else {
                        SpiSignal::Mosi
                    }
                    .index()]
                    .unwrap_or(false);
                    self.edge(level != self.cpol(), din);
                    // busy while a frame is partly received; low between frames (at least one
                    // SCK cycle, RM0090 28.3.7)
                    if self.active && self.nbits > 0 {
                        self.sr |= SR_BSY
                    } else {
                        self.sr &= !SR_BSY
                    }
                }
            }
            _ => {}
        }
        self.irq_level() != before
    }
    fn step(&mut self, t: u64) {
        if !self.ssm() && !self.ssoe() {
            if let Some(l) = self.inputs[SpiSignal::Nss.index()] {
                self.nss_pin = Some(l);
                if self.check_modf() {
                    return;
                }
            }
        }
        let hp = self.half_period();
        let din = self.inputs[if self.bidi() {
            SpiSignal::Mosi
        } else {
            SpiSignal::Miso
        }
        .index()]
        .unwrap_or(false);
        self.m_sck = !self.m_sck;
        let leading = self.m_edge.is_multiple_of(2);
        // the master loads the next frame at the frame boundary below, not on the shift edge
        // after the last sample (CPHA=0)
        if leading != self.cpha() || self.active {
            self.edge(leading, din);
        }
        self.m_edge += 1;
        if self.m_edge < 2 * self.bits() {
            self.m_next = self.time.after(t, hp);
            return;
        }
        self.m_edge = 0;
        let more = !self.m_stop
            && self.spe()
            && self.master()
            && (self.continuous()
                || self.transmitting()
                    && (!self.txe() || self.crcen() && self.cr1 & CR1_CRCNEXT != 0));
        if more {
            let held = self.out_bit;
            self.load_frame();
            // CPHA=1 samples on this trailing edge. Preload state, but do not
            // present the next word until its leading (shift) edge.
            if self.cpha() {
                self.out_bit = held;
            }
            self.m_next = self.time.after(t, hp);
        } else {
            self.m_next = None;
            self.m_stop = false;
            self.active = false;
            self.sr &= !SR_BSY;
        }
    }
    pub fn dma_request(&self, port: u8) -> bool {
        match port {
            0 => self.cr2 & CR2_TXDMAEN != 0 && self.sr & SR_TXE != 0,
            1 => self.cr2 & CR2_RXDMAEN != 0 && self.sr & SR_RXNE != 0,
            _ => false,
        }
    }
    pub fn batchable(&self) -> bool {
        self.clk_on && self.master() && !self.bidi_rx()
    }
    pub fn batch_outputs(&self) -> &'static [SpiSignal] {
        if self.ssoe() {
            &[SpiSignal::Sck, SpiSignal::Mosi, SpiSignal::Nss]
        } else {
            &[SpiSignal::Sck, SpiSignal::Mosi]
        }
    }
    /// Safe lower bound on the earliest master SCK step that can change `irq_level()`.
    pub fn step_due_lazy(&self) -> Option<u64> {
        if self.cr2 & (CR2_TXEIE | CR2_RXNEIE | CR2_ERRIE) == 0 {
            return None;
        }
        let t = self.m_next?;
        let skip = (2 * self.bits() - 2).saturating_sub(self.m_edge) as u64;
        Some(t.saturating_add(skip.saturating_mul(self.half_period())))
    }
    /// Earliest master SCK step at which a currently-low DMA request may rise.
    pub fn dma_request_due(&self, port: u8) -> Option<u64> {
        let t = self.m_next?;
        let hp = self.half_period();
        let at = |edge: u32| {
            (edge >= self.m_edge)
                .then(|| t.saturating_add(u64::from(edge - self.m_edge).saturating_mul(hp)))
        };
        let last = 2 * self.bits() - 1;
        match port {
            0 if self.cr2 & CR2_TXDMAEN != 0 && !self.dma_request(0) => at(last),
            1 if self.cr2 & CR2_RXDMAEN != 0 && !self.dma_request(1) => {
                at(last - 1).or_else(|| at(last))
            }
            _ => None,
        }
    }
    /// Master transmitter pace: `(immediate_slack_writes, cycles_per_frame)`.
    pub fn dma_pace(&self, port: u8) -> Option<(u32, u64)> {
        if port != 0 || !self.master() {
            return None;
        }
        Some((u32::from(self.txe()) + 1, self.frame_cycles().max(1)))
    }
    pub fn dma_done(&mut self, port: u8) {
        if port == 0 && self.crcen() && self.cr2 & CR2_TXDMAEN != 0 {
            self.cr1 |= CR1_CRCNEXT;
        }
    }
    /// True when reading `SR` (offset `0x08`) has zero register side effects.
    pub(crate) fn sr_read_is_pure(&self) -> bool {
        (self.sr & SR_MODF == 0 || self.modf_seen) && !self.ovr_dr_read
    }
    /// Earliest timestamp when `SR` flags (`TXE`/`RXNE`/`BSY`/`OVR`) can change.
    pub(crate) fn sr_change_deadline(&self, fast_tx: bool) -> Option<u64> {
        let t = self.m_next?;
        let hp = self.half_period();
        let target_edge = if fast_tx || self.cpha() {
            2 * self.bits() - 1
        } else {
            2 * self.bits() - 2
        };
        let skip = u64::from(target_edge.saturating_sub(self.m_edge));
        Some(t.saturating_add(skip.saturating_mul(hp)))
    }
    /// Check whether the current master frame can be delivered as whole MSB-first
    /// byte(s) in one transaction-level step (Mode 0 or Mode 3, no CRC, clean byte boundary).
    pub(crate) fn fast_tx_ready(&self) -> Option<FastSpiFrameInfo> {
        if !self.clk_on
            || !self.master()
            || !self.spe()
            || !self.transmitting()
            || self.continuous()
            || self.crcen()
            || self.lsb()
            || self.cpol() != self.cpha()
            || self.m_edge != 0
            || self.m_stop
            || !self.active
            || (!self.cpha() && self.cr2 & (CR2_RXNEIE | CR2_ERRIE) != 0)
        {
            return None;
        }
        if !self.ssm() && !self.ssoe() && self.inputs[SpiSignal::Nss.index()] == Some(false) {
            return None;
        }
        let t0 = self.m_next?;
        let bits = self.bits();
        if bits != 8 && bits != 16 {
            return None;
        }
        let hp = self.half_period();
        let total_edges = u64::from(2 * bits);
        let end_t = t0.checked_add((total_edges - 1).checked_mul(hp)?)?;
        let first_rise = if self.cpha() { t0.checked_add(hp)? } else { t0 };
        let bit_period = hp.checked_mul(2)?;
        let byte_period = hp.checked_mul(16)?;
        Some(FastSpiFrameInfo {
            end_t,
            first_rise,
            bit_period,
            byte_period,
            idle_sck: self.cpol(),
            n_bytes: (bits / 8) as u8,
        })
    }
    /// Execute one complete master frame in O(1) without per-half-bit pin replay.
    /// Caller must verify `fast_tx_ready()` returned `Some(info)`.
    pub(crate) fn fast_step_frame(&mut self, info: FastSpiFrameInfo) -> ([u8; 2], bool, bool) {
        let bits = self.bits();
        let word = self.shift_out & self.mask();
        let bytes = if bits == 16 {
            [(word >> 8) as u8, word as u8]
        } else {
            [word as u8, 0]
        };
        let din = self.inputs[if self.bidi() {
            SpiSignal::Mosi
        } else {
            SpiSignal::Miso
        }
        .index()]
        .unwrap_or(false);
        self.shift_in = if din { self.mask() } else { 0 };
        self.nbits = bits;
        self.finish_frame();
        self.m_sck = self.cpol();
        self.m_edge = 0;
        let held = (word & 1) != 0;
        let hp = self.half_period();
        let more = !self.m_stop
            && self.spe()
            && self.master()
            && (self.continuous() || self.transmitting() && !self.txe());
        if more {
            self.load_frame();
            if self.cpha() {
                self.out_bit = held;
            }
            self.m_next = self.time.after(info.end_t, hp);
        } else {
            self.out_bit = held;
            self.m_next = None;
            self.m_stop = false;
            self.active = false;
            self.sr &= !SR_BSY;
        }
        (bytes, self.m_sck, self.out_bit)
    }
}
impl MmioDevice for Spi {
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        Ok(super::access::extract(self.read_reg(o & !3), o, a.width))
    }
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        Ok(super::access::extract(self.reg(o & !3), o, a.width))
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        super::access::check(o, a, 0x400)?;
        if self.clk_on {
            self.write_reg(o & !3, super::access::payload(v, o, a.width), a.position);
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, o: u32, v: Option<u32>, a: Access) -> Option<AccessLimitation> {
        if v.is_some() && !self.clk_on {
            return Some(AccessLimitation::ClockDisabledWrite);
        }
        if o & !3 > 0x20 {
            return Some(AccessLimitation::RegisterNotModeled);
        }
        let v = super::access::payload(v?, o, a.width);
        let bits = match o & !3 {
            4 => v & 16,
            0x1c => v & 0xfbf,
            0x20 => (v ^ 2) & 0x3ff,
            _ => 0,
        };
        (bits != 0).then_some(AccessLimitation::BitsNotModeled { bits })
    }
}
impl Timed for Spi {
    fn next_deadline(&self) -> Option<u64> {
        self.m_next
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(t) = self.m_next {
            self.step(t);
        }
        Effects::default()
    }
}
impl Resettable for Spi {
    fn reset(&mut self, _: u64) {
        let (on, div, inputs) = (self.clk_on, self.pclk_div, self.inputs);
        *self = Self::new();
        self.clk_on = on;
        self.pclk_div = div;
        self.inputs = inputs;
    }
}
