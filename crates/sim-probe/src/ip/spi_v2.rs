//! STM32 SPI v2 (ST IP "spi2s3", RM0456 ch. 69; also H7/H5/U5), register level, connected to the
//! outside only through its pin signals NSS / SCK / MISO / MOSI:
//! slave and master, 4..32-bit frames, CPOL/CPHA, LSBFIRST, hardware/software NSS, TX/RX FIFO
//! (`features.fifo_bytes`), TSIZE/EOT, TXP/RXP/DXP/UDR/OVR/EOT/TXTF flags and interrupt, MISO
//! tri-state when not selected (AFCNTR=0) -- checked on hardware (HW-COMPARE-04).
//! Master: SCK generated from MBR (no MIDI/MSSI gaps); edge steps may be batched by the bus
//! (`Device::batchable`). Master frames complete only with SCK routed to the instance's SCK pin
//! (feedback path, measured on U585 Rev U, HW-COMPARE-06). DMA requests (RM0456 68.4.14): TX
//! while TXDMAEN and TXP (SPE=1, TSIZE frames not all written yet), RX while RXDMAEN and RXP.
//! Mode fault (software NSS): MASTER with the internal SS active sets MODF, clears SPE and MASTER,
//! SPE cannot be set until MODFC (measured, HW-COMPARE-08). Not modelled: MODF from the NSS pin
//! (hardware NSS), CRC, TI mode, DMA data packing (one frame per data register access),
//! master-receiver auto-suspend, CTSIZE values while a stalled pipeline settles.
use super::spi_v1::SpiSignal;
use crate::component::*;
use std::collections::VecDeque;
#[derive(Clone, Debug, Default)]
pub struct Spi {
    pub(crate) time: super::serial_time::SerialTime,
    inputs: [Option<bool>; 4],
    /// bus clock enabled (RCC) and core cycles per kernel clock (set by the chip layer)
    clk_on: bool,
    pclk_div: u64,
    /// kernel clock other than the bus clock: core cycles per kernel cycle (M2-RCC-SPEC 4)
    kernel_div: Option<f64>,
    koff_reported: bool,
    pub cr1: u32,
    pub cr2: u32,
    pub cfg1: u32,
    pub cfg2: u32,
    pub ier: u32,
    pub sr: u32,
    pub fifo_bytes: usize,
    pub tx: VecDeque<u32>,
    pub rx: VecDeque<u32>,
    /// Shift register state (slave): bits received, frame in progress, output bit.
    shift_in: u32,
    shift_out: u32,
    nbits: u32,
    out_bit: bool,
    active_frame: bool,
    /// Frames transferred in the current transaction (TSIZE accounting).
    ctsize_done: u32,
    /// SR.CTSIZE: loaded with TSIZE when CSTART starts a session, counts completed frames down;
    /// kept across SPE=0 (read on hardware after disable, HW-COMPARE-06).
    ctsize: u32,
    /// TXDR writes since SPE was set: TXTF when TSIZE of them are in the TxFIFO (RM0456 SPI_SR).
    submitted: u32,
    /// Master: SCK is routed to this instance's own SCK pin (AF). The master serial domain samples
    /// and confirms frames through that path: without it (pin analog / input / GPIO / other AF)
    /// the TxFIFO still drains, but nothing is received and the last frame never completes (no
    /// EOT, CSTART stays set); re-routing SCK later does not revive the stalled transfer.
    m_fb: bool,
    /// Last sampled line levels.
    sck: bool,
    nss_active: bool,
    /// Master: next clock edge time and the edge index inside the frame.
    m_next: Option<u64>,
    m_edge: u32,
    m_sck: bool,
    pub frames: u64,
    /// Injected condition (`inject_fault` ovr): the next frame received into the RxFIFO is
    /// discarded with OVR as if the RxFIFO were full (`finish_frame`). SPE=0 clears it.
    ovr_armed: bool,
}

const SPI_SR_RXP: u32 = 1 << 0;
const SPI_SR_TXP: u32 = 1 << 1;
const SPI_SR_DXP: u32 = 1 << 2;
const SPI_SR_EOT: u32 = 1 << 3;
const SPI_SR_TXTF: u32 = 1 << 4;
const SPI_SR_UDR: u32 = 1 << 5;
const SPI_SR_OVR: u32 = 1 << 6;
const SPI_SR_MODF: u32 = 1 << 9;
const SPI_SR_SUSP: u32 = 1 << 11;
const SPI_SR_TXC: u32 = 1 << 12;

impl Spi {
    /// `features.fifo_bytes`: FIFO depth (STM32U5: 16 on SPI1/2, 8 on SPI3).
    pub fn new(fifo_bytes: usize) -> Self {
        Self {
            cfg1: 0x00070007,
            sr: 0x1002,
            fifo_bytes,
            pclk_div: 1,
            ..Default::default()
        }
    }
    pub fn set_clock(&mut self, on: bool, div: u64, kernel: Option<f64>, now: u64) {
        let was_off = self.kernel_div == Some(0.0);
        self.clk_on = on;
        self.pclk_div = div.max(1);
        self.kernel_div = kernel;
        if was_off
            && kernel != Some(0.0)
            && self.master()
            && self.spe()
            && self.cr1 & (1 << 9) != 0
            && self.m_next.is_none()
        {
            self.m_start(now);
        }
    }
    fn spe(&self) -> bool {
        self.cr1 & 1 != 0
    }
    pub(crate) fn clock_transition_limited(&self, on: bool, div: u64, kernel: Option<f64>) -> bool {
        (self.m_next.is_some() || self.spe() && self.nss_active)
            && (self.clk_on != on || self.pclk_div != div.max(1) || self.kernel_div != kernel)
    }
    pub(crate) fn consumes_input(&self, signal: SpiSignal) -> bool {
        if !self.clk_on || !self.spe() {
            return false;
        }
        let active = if self.master() {
            self.m_next.is_some()
        } else {
            self.selected(self.inputs[SpiSignal::Nss.index()])
        };
        match signal {
            SpiSignal::Nss => !self.ssm() && !self.master(),
            SpiSignal::Sck => active,
            SpiSignal::Miso => self.master() && active && (self.cfg2 >> 17) & 3 != 1,
            SpiSignal::Mosi => !self.master() && active && (self.cfg2 >> 17) & 3 != 1,
        }
    }
    pub fn inject_fault(&mut self, fault: super::spi_v1::SpiFault) -> Result<(), &'static str> {
        match fault {
            super::spi_v1::SpiFault::ModeFault => {
                if !self.master() {
                    return Err("SPI v2 mode fault requires master mode");
                }
                self.mode_fault(true);
                self.flags();
            }
            super::spi_v1::SpiFault::Overrun => {
                if !self.spe() {
                    return Err("SPI overrun requires SPE=1");
                }
                self.ovr_armed = true;
            }
        }
        Ok(())
    }
    fn master(&self) -> bool {
        self.cfg2 & (1 << 22) != 0
    }
    fn dsize(&self) -> u32 {
        (self.cfg1 & 0x1f) + 1
    }
    fn frame_bytes(&self) -> usize {
        self.dsize().div_ceil(8) as usize
    }
    fn fthlv(&self) -> u32 {
        ((self.cfg1 >> 5) & 0xf) + 1
    }
    fn cpol(&self) -> bool {
        self.cfg2 & (1 << 25) != 0
    }
    fn cpha(&self) -> bool {
        self.cfg2 & (1 << 24) != 0
    }
    fn lsb(&self) -> bool {
        self.cfg2 & (1 << 23) != 0
    }
    fn ssm(&self) -> bool {
        self.cfg2 & (1 << 26) != 0
    }
    fn ssiop(&self) -> bool {
        self.cfg2 & (1 << 28) != 0
    }
    fn afcntr(&self) -> bool {
        self.cfg2 & (1u32 << 31) != 0
    }
    fn tsize(&self) -> u32 {
        self.cr2 & 0xffff
    }
    fn cap(&self) -> usize {
        (self.fifo_bytes / self.frame_bytes()).max(1)
    }
    fn tx_room(&self) -> usize {
        // CPHA=0 presents the FIFO head early. Until it is clocked in,
        // that preview is still part of the slave's FIFO credit. Otherwise
        // software can prefill one more frame than the receive FIFO holds.
        let preview = !self.master() && !self.cpha() && self.active_frame && self.nbits == 0;
        self.cap()
            .saturating_sub(self.tx.len() + usize::from(preview))
    }
    fn mask(&self) -> u32 {
        if self.dsize() >= 32 {
            u32::MAX
        } else {
            (1 << self.dsize()) - 1
        }
    }

    /// Recompute TXP/RXP/DXP/TXC from FIFO levels (RM0456 SPI v2 flag semantics, simplified:
    /// packet = FTHLV frames).
    fn flags(&mut self) {
        let fth = self.fthlv() as usize;
        let tx_room = self.tx_room();
        let mut sr =
            self.sr & !(SPI_SR_RXP | SPI_SR_TXP | SPI_SR_DXP | SPI_SR_TXC | (3 << 13) | (1 << 15));
        // TXP follows FIFO room only: it stays set after the last TSIZE frame (hardware), the
        // end of the data phase is signalled by TXTF, which also clears TXPIE.
        let txp = tx_room >= fth;
        let rxp = self.rx.len() >= fth;
        if txp {
            sr |= SPI_SR_TXP;
        }
        if rxp {
            sr |= SPI_SR_RXP;
        }
        if txp && rxp {
            sr |= SPI_SR_DXP;
        }
        // TXC: with TSIZE != 0 a copy of EOT (including its clearing by EOTC); with TSIZE = 0
        // TxFIFO empty and no frame on the bus (RM0456 SPI_SR.TXC).
        let txc = if self.tsize() != 0 {
            sr & SPI_SR_EOT != 0
        } else {
            self.tx.is_empty() && !self.active_frame
        };
        if txc {
            sr |= SPI_SR_TXC;
        }
        let lvl = self.rx.len().min(3) as u32;
        sr |= lvl << 13;
        self.sr = sr;
    }
    pub fn irq_level(&self) -> bool {
        let ie = self.ier;
        let sr = self.sr;
        (ie & 1 != 0 && sr & SPI_SR_RXP != 0)
            || (ie & 2 != 0 && sr & SPI_SR_TXP != 0)
            || (ie & 4 != 0 && sr & SPI_SR_DXP != 0)
            || (ie & 8 != 0 && sr & (SPI_SR_EOT | SPI_SR_TXC | SPI_SR_SUSP) != 0)
            || (ie & 0x10 != 0 && sr & SPI_SR_TXTF != 0)
            || (ie & 0x20 != 0 && sr & SPI_SR_UDR != 0)
            || (ie & 0x40 != 0 && sr & SPI_SR_OVR != 0)
            || (ie & (1 << 9) != 0 && sr & (1 << 9) != 0)
    }
    fn read_reg(&mut self, off: u32) -> u32 {
        match off {
            0x00 => self.cr1,
            0x04 => self.cr2,
            0x08 => self.cfg1,
            0x0c => self.cfg2,
            0x10 => self.ier,
            0x14 => self.sr | (self.ctsize << 16),
            0x30 => {
                let v = self.rx.pop_front().unwrap_or(0);
                self.flags();
                v
            }
            0x40 => 0x107,
            _ => 0,
        }
    }
    fn write_reg(&mut self, off: u32, v: u32, now: u64) {
        match off {
            0x00 => {
                let was = self.spe();
                let was_cstart = self.cr1 & (1 << 9) != 0;
                // CSTART (bit 9) self-clears when the transfer ends; SUSP via CSUSP not modelled.
                // SPE cannot be set while MODF is pending.
                let v = if self.sr & SPI_SR_MODF != 0 {
                    v & !1
                } else {
                    v
                };
                self.cr1 = v & !(1 << 10);
                if was && !self.spe() {
                    // SPE=0: FIFOs flushed, state machine reset
                    self.tx.clear();
                    self.rx.clear();
                    self.active_frame = false;
                    self.nbits = 0;
                    self.ctsize_done = 0;
                    self.m_next = None;
                    self.cr1 &= !(1 << 9);
                    self.ovr_armed = false;
                }
                if !was && self.spe() {
                    // TXTF is cleared only through IFCR.TXTFC (RM0456)
                    self.ctsize_done = 0;
                    self.submitted = 0;
                    self.sr &= !SPI_SR_EOT;
                }
                if self.spe() && !was_cstart && self.cr1 & (1 << 9) != 0 {
                    self.ctsize = self.tsize();
                }
                if self.master() && self.spe() && v & (1 << 9) != 0 && self.m_next.is_none() {
                    self.m_start(now);
                }
            }
            0x04 => self.cr2 = v,
            0x08 => self.cfg1 = v,
            0x0c => self.cfg2 = v,
            0x10 => self.ier = v,
            0x18 => {
                // IFCR: EOTC TXTFC UDRC OVRC CRCEC TIFREC MODFC SUSPC
                self.sr &= !(v & 0x0ff8);
                if v & (1 << 11) != 0 {
                    self.sr &= !SPI_SR_SUSP;
                }
            }
            0x20 => {
                // writes beyond TSIZE are discarded (RM0456 data packing / TSIZE)
                let over = self.tsize() != 0 && self.submitted >= self.tsize();
                if self.tx_room() != 0 && !over {
                    self.tx.push_back(v & self.mask());
                    self.submitted += 1;
                    if self.tsize() != 0 && self.submitted == self.tsize() {
                        self.sr |= SPI_SR_TXTF;
                        self.ier &= !((1 << 1) | (1 << 2)); // TXTF clears TXPIE and DXPIE
                    }
                }
                // Slave already selected but idle between frames (CPHA=0): the new frame's first
                // bit goes onto MISO at once.
                if !self.master()
                    && self.spe()
                    && self.nss_active
                    && !self.active_frame
                    && !self.cpha()
                    && self.nbits == 0
                {
                    self.load_out();
                }
                if self.master() && self.spe() && self.cr1 & (1 << 9) != 0 && self.m_next.is_none()
                {
                    self.m_start(now);
                }
            }
            _ => {}
        }
        if matches!(off, 0x00 | 0x0c) {
            self.mode_fault(false);
        }
        self.flags();
    }

    /// Master with software NSS and the internal SS (CR1.SSI) at its active level: mode fault.
    /// `forced` (`inject_fault` modf): the same transition for a master whatever the SS level,
    /// i.e. as if the SS input had gone active (another master on a hardware-NSS bus).
    fn mode_fault(&mut self, forced: bool) {
        if !(self.master() && (forced || self.ssm() && (self.cr1 & (1 << 12) != 0) == self.ssiop()))
        {
            return;
        }
        self.sr |= SPI_SR_MODF;
        self.cfg2 &= !(1 << 22);
        if self.spe() {
            self.tx.clear();
            self.rx.clear();
            self.active_frame = false;
            self.nbits = 0;
            self.ctsize_done = 0;
            self.m_next = None;
        }
        self.cr1 &= !(1 | (1 << 9));
    }

    // ----- slave side: driven by SCK / NSS / MOSI pin levels -----

    fn selected(&self, nss_pin: Option<bool>) -> bool {
        if self.ssm() {
            // software NSS: SSI bit gives the internal NSS level
            let ssi = self.cr1 & (1 << 12) != 0;
            ssi == self.ssiop()
        } else {
            match nss_pin {
                Some(l) => l == self.ssiop(),
                None => false,
            }
        }
    }
    /// TSIZE frames done: no further frame belongs to this transfer.
    fn transfer_complete(&self) -> bool {
        self.tsize() != 0 && self.ctsize_done >= self.tsize()
    }
    fn load_out(&mut self) {
        // Next frame to shift out: TX FIFO head, else underrun pattern (UDRDR = 0) and UDR.
        // After the last frame of a TSIZE transfer nothing is loaded (no underrun: checked on
        // hardware, HAL restarts the next transfer from the TxRxCplt callback).
        if self.transfer_complete() {
            self.active_frame = false;
            return;
        }
        let w = match self.tx.pop_front() {
            Some(w) => w,
            None => {
                if self.spe() {
                    self.sr |= SPI_SR_UDR;
                }
                0
            }
        };
        self.shift_out = w;
        self.nbits = 0;
        self.active_frame = true;
        self.out_bit = self.bit_out(0);
    }
    fn bit_out(&self, i: u32) -> bool {
        let n = self.dsize();
        let b = if self.lsb() { i } else { n - 1 - i };
        (self.shift_out >> b) & 1 != 0
    }
    fn finish_frame(&mut self) {
        // Master without SCK feedback (HW-COMPARE-06): nothing is sampled into the RxFIFO, frames
        // still advance CTSIZE as they leave the shifter, but the last frame of a TSIZE session is
        // never confirmed -- CTSIZE stays at 1, no EOT, CSTART stays set.
        let fb = !self.master() || self.m_fb;
        if !fb && self.tsize() != 0 && self.ctsize_done + 1 >= self.tsize() {
            self.shift_in = 0;
            self.active_frame = false;
            return;
        }
        let n = self.dsize();
        let mut v = self.shift_in & self.mask();
        if self.lsb() {
            v = v.reverse_bits() >> (32 - n);
        }
        // COMM=01 is simplex transmitter: received bits are not entered into RX FIFO.
        if (self.cfg2 >> 17) & 3 != 1 && fb {
            if self.rx.len() < self.cap() && !self.ovr_armed {
                self.rx.push_back(v);
            } else {
                self.ovr_armed = false;
                self.sr |= SPI_SR_OVR;
            }
        }
        self.frames += 1;
        self.ctsize_done += 1;
        self.ctsize = self.ctsize.saturating_sub(1);
        self.shift_in = 0;
        self.active_frame = false;
        if self.tsize() != 0 && self.ctsize_done >= self.tsize() {
            self.sr |= SPI_SR_EOT;
            self.cr1 &= !(1 << 9);
        }
    }
    /// Sample/shift on an SCK edge (slave). `leading`: first edge of the bit cell.
    fn slave_edge(&mut self, leading: bool, mosi: bool) {
        // The final CPHA=0 trailing edge has no next TSIZE frame to shift.
        if self.transfer_complete() {
            return;
        }
        // CPHA=0: sample on leading edge, shift out on trailing edge.
        // CPHA=1: shift out on leading edge, sample on trailing edge.
        let sample = leading != self.cpha();
        if sample {
            if !self.active_frame {
                // Only a real sampling edge can underrun an empty CPHA=0 FIFO.
                self.load_out();
            }
            self.shift_in = (self.shift_in << 1) | mosi as u32;
            self.nbits += 1;
            if self.nbits == self.dsize() {
                self.finish_frame();
            }
        } else {
            if !self.active_frame {
                if !self.cpha() && self.tx.is_empty() {
                    return;
                }
                self.load_out();
                if self.cpha() {
                    return; // CPHA=1: the first bit is presented on this (leading) edge
                }
            }
            self.out_bit = self.bit_out(self.nbits);
        }
    }

    // ----- master side: SCK generator -----

    fn half_period(&self, kernel_cycles_per_core: u64) -> u64 {
        let mbr = (self.cfg1 >> 28) & 7;
        match self.kernel_div {
            // SCK half period = 2^MBR kernel cycles, rounded to whole core cycles (at least 1)
            Some(k) if k > 0.0 => ((1u64 << mbr) as f64 * k).round().max(1.0) as u64,
            _ => (1u64 << mbr).saturating_mul(kernel_cycles_per_core.max(1)),
        }
    }
    fn m_start(&mut self, now: u64) {
        if self.tx.is_empty() {
            return;
        }
        if self.kernel_div == Some(0.0) {
            // no kernel clock: the master never generates SCK (data stays in the TX FIFO)
            if !self.koff_reported {
                self.koff_reported = true;
            }
            return;
        }
        self.load_out();
        self.m_edge = 0;
        self.m_sck = self.cpol();
        // first bit on MOSI half an SCK period before the first edge (data set-up, CPHA=0), so
        // every bit cell is one full period (seen with WS2812 bit stuffing: the first high pulse
        // was 0.5 bit too short)
        self.m_next = self.time.after(now, self.half_period(self.pclk_div).max(2));
    }
}

impl Spi {
    pub fn drive(&self, role: SpiSignal) -> Option<bool> {
        if !self.clk_on {
            return None;
        }
        match (role, self.master()) {
            // hardware: Hi-Z when NSS inactive or SPE=0 with AFCNTR=0 (HW-COMPARE-04)
            (SpiSignal::Miso, false) => {
                if self.spe() && self.selected(self.inputs[SpiSignal::Nss.index()]) || self.afcntr()
                {
                    Some(self.out_bit)
                } else {
                    None
                }
            }
            (SpiSignal::Mosi, true) => {
                if self.spe() || self.afcntr() {
                    Some(self.out_bit)
                } else {
                    None
                }
            }
            (SpiSignal::Sck, true) => {
                if self.spe() || self.afcntr() {
                    Some(if self.m_next.is_some() {
                        self.m_sck
                    } else {
                        self.cpol()
                    })
                } else {
                    None
                }
            }
            (SpiSignal::Nss, true) if self.cfg2 & (1 << 29) != 0 => {
                if self.spe() {
                    Some(self.ssiop())
                } else if self.afcntr() {
                    Some(!self.ssiop())
                } else {
                    None
                }
            }
            _ => None,
        }
    }
    pub fn input(&mut self, role: SpiSignal, value: Option<bool>, _now: u64) -> bool {
        self.inputs[role.index()] = value;
        // Software NSS selection is valid without any physical NSS input.
        let Some(level) = value.or_else(|| (role == SpiSignal::Nss && self.ssm()).then_some(false))
        else {
            return false;
        };
        if !self.clk_on || self.master() || !self.spe() {
            return false;
        }
        let nss = self.inputs[SpiSignal::Nss.index()];
        let mosi = self.inputs[SpiSignal::Mosi.index()].unwrap_or(false);
        match role {
            SpiSignal::Nss => {
                let sel = self.selected(nss);
                if sel && !self.nss_active {
                    self.nss_active = true;
                    self.nbits = 0;
                    self.active_frame = false;
                    self.shift_in = 0;
                    // Software NSS may select a slave before its first TXP
                    // interrupt. Selection alone does not consume a frame.
                    if !self.cpha() && !self.tx.is_empty() {
                        self.load_out();
                    }
                } else if !sel && self.nss_active {
                    self.nss_active = false;
                    // A frame loaded for output but not clocked at all is not consumed: it stays the
                    // next frame (it was only presented on MISO). Seen when HAL restarts a transfer
                    // from the completion callback while NSS is still low.
                    if self.active_frame && self.nbits == 0 {
                        let w = self.shift_out;
                        self.tx.push_front(w);
                    }
                    self.active_frame = false;
                    self.nbits = 0;
                }
                self.flags();
            }
            SpiSignal::Sck => {
                if !self.selected(nss) {
                    self.sck = level;
                    return false;
                }
                if level != self.sck {
                    self.sck = level;
                    let leading = level != self.cpol();
                    self.slave_edge(leading, mosi);
                    self.flags();
                }
            }
            _ => {}
        }
        false
    }
    fn step(&mut self, t: u64) {
        let hp = self.half_period(self.pclk_div);
        let miso = self.inputs[SpiSignal::Miso.index()].unwrap_or(false);
        // the bus lists only roles routed to a pin in AF mode for this instance
        self.m_fb = self.inputs[SpiSignal::Sck.index()].is_some();
        self.m_sck = !self.m_sck;
        let leading = self.m_edge.is_multiple_of(2);
        // Master: the next frame is loaded at the frame boundary below, not by the shift edge
        // that follows the last sample (CPHA=0) -- otherwise one frame per boundary was lost
        // (found with the ST7789 driver: 2 of 4 CASET bytes sent, EOT never came).
        let sample = leading != self.cpha();
        if sample || self.active_frame {
            self.slave_edge(leading, miso);
        }
        self.m_edge += 1;
        if self.m_edge == 2 * self.dsize() {
            self.m_edge = 0;
            if !self.tx.is_empty() && !(self.tsize() != 0 && self.ctsize_done >= self.tsize()) {
                let held = self.out_bit;
                self.load_out();
                // Last CPHA=1 sampling edge must still expose the previous last
                // bit, independently of Fabric pin/net propagation order.
                if self.cpha() {
                    self.out_bit = held;
                }
                self.m_next = self.time.after(t, hp);
            } else {
                self.m_next = None;
                self.active_frame = false;
                if self.tsize() != 0 && self.ctsize_done < self.tsize() {
                    // TX FIFO ran empty inside a TSIZE transfer: the master pauses (SCK idle) with
                    // CSTART still set and resumes when the next frame is written (RM0456 SPI v2:
                    // the master never underruns). Found with the ST7789 driver (HAL refills the
                    // FIFO byte by byte at FTHLV=1).
                } else {
                    self.cr1 &= !(1 << 9);
                    if self.tsize() == 0 {
                        self.sr |= SPI_SR_EOT;
                    }
                }
            }
        } else {
            self.m_next = self.time.after(t, hp);
        }
        self.flags();
    }
    pub fn dma_request(&self, p: u8) -> bool {
        match p {
            0 => {
                self.cfg1 & (1 << 15) != 0
                    && self.spe()
                    && self.sr & SPI_SR_TXP != 0
                    && !(self.tsize() != 0 && self.submitted >= self.tsize())
            }
            1 => self.cfg1 & (1 << 14) != 0 && self.spe() && self.sr & SPI_SR_RXP != 0,
            _ => false,
        }
    }
    pub fn batchable(&self) -> bool {
        self.clk_on && self.master()
    }
    pub fn batch_outputs(&self) -> &'static [SpiSignal] {
        &[SpiSignal::Sck, SpiSignal::Mosi, SpiSignal::Nss]
    }
    /// Safe lower bound on the earliest master SCK step that can change `irq_level()`.
    pub fn step_due_lazy(&self) -> Option<u64> {
        if self.ier & 0x5f == 0 {
            return None;
        }
        let t = self.m_next?;
        let hp = self.half_period(self.pclk_div);
        let last_sample = 2 * self.dsize() - 2;
        let mut skip = u64::from(last_sample.saturating_sub(self.m_edge));
        if self.ier & 0x5f == 1 << 3
            && self.tsize() != 0
            && self.sr & SPI_SR_EOT == 0
            && self.ctsize_done < self.tsize()
        {
            let later = u64::from(self.tsize() - self.ctsize_done - 1);
            skip = skip.saturating_add(later.saturating_mul(2 * u64::from(self.dsize())));
        }
        Some(t.saturating_add(skip.saturating_mul(hp)))
    }
    /// Earliest master SCK step at which a currently-low DMA request may rise.
    pub fn dma_request_due(&self, port: u8) -> Option<u64> {
        let t = self.m_next?;
        let hp = self.half_period(self.pclk_div);
        let at = |edge: u32| {
            (edge >= self.m_edge)
                .then(|| t.saturating_add(u64::from(edge - self.m_edge).saturating_mul(hp)))
        };
        let last = 2 * self.dsize() - 1;
        match port {
            0 if self.cfg1 & (1 << 15) != 0 && !self.dma_request(0) => at(last),
            1 if self.cfg1 & (1 << 14) != 0 && !self.dma_request(1) => {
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
        let frame = 2 * u64::from(self.dsize()) * self.half_period(self.pclk_div);
        let room = self.cap().saturating_sub(self.tx.len()) as u32;
        let left = if self.tsize() != 0 {
            self.tsize().saturating_sub(self.submitted)
        } else {
            u32::MAX
        };
        (frame > 0).then(|| (room.min(left) + 1, frame))
    }
    /// Earliest timestamp when `SR` flags (`TXP`/`RXP`/`EOT`/`TXC`/`OVR`) can change.
    pub(crate) fn sr_change_deadline(&self, fast_tx: bool) -> Option<u64> {
        let t = self.m_next?;
        let hp = self.half_period(self.pclk_div);
        let target_edge = if fast_tx || self.cpha() {
            2 * self.dsize() - 1
        } else {
            2 * self.dsize() - 2
        };
        let skip = u64::from(target_edge.saturating_sub(self.m_edge));
        Some(t.saturating_add(skip.saturating_mul(hp)))
    }
    /// Check whether the current master frame can be delivered as whole MSB-first
    /// byte(s) in one transaction-level step (Mode 0 or Mode 3, 8/16-bit, clean boundary).
    pub(crate) fn fast_tx_ready(&self) -> Option<super::spi_v1::FastSpiFrameInfo> {
        if !self.clk_on
            || !self.master()
            || !self.spe()
            || self.lsb()
            || self.cpol() != self.cpha()
            || self.m_edge != 0
            || !self.active_frame
            || self.inputs[SpiSignal::Sck.index()].is_none()
        {
            return None;
        }
        // In Mode 0 (`!cpha`), RXP/DXP/OVR/EOT IRQs fire on the last sampling edge
        // (`end_t - hp`) rather than the trailing edge (`end_t`). Fall back to per-edge
        // on any frame that could trigger an IRQ at `end_t - hp` to keep exact cycle parity.
        let eot_this_frame = (self.tsize() != 0 && self.ctsize_done + 1 >= self.tsize())
            || (self.tsize() == 0 && self.tx.is_empty());
        if !self.cpha() && (self.ier & (1 | 4 | 0x40) != 0 || (self.ier & 8 != 0 && eot_this_frame))
        {
            return None;
        }
        let t0 = self.m_next?;
        let bits = self.dsize();
        if bits != 8 && bits != 16 {
            return None;
        }
        let hp = self.half_period(self.pclk_div);
        let total_edges = u64::from(2 * bits);
        let end_t = t0.checked_add((total_edges - 1).checked_mul(hp)?)?;
        let first_rise = if self.cpha() { t0.checked_add(hp)? } else { t0 };
        let bit_period = hp.checked_mul(2)?;
        let byte_period = hp.checked_mul(16)?;
        Some(super::spi_v1::FastSpiFrameInfo {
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
    pub(crate) fn fast_step_frame(
        &mut self,
        info: super::spi_v1::FastSpiFrameInfo,
    ) -> ([u8; 2], bool, bool) {
        let bits = self.dsize();
        let word = self.shift_out & self.mask();
        let bytes = if bits == 16 {
            [(word >> 8) as u8, word as u8]
        } else {
            [word as u8, 0]
        };
        let miso = self.inputs[SpiSignal::Miso.index()].unwrap_or(false);
        self.m_fb = true;
        self.m_sck = self.cpol();
        self.shift_in = if miso { self.mask() } else { 0 };
        self.nbits = bits;
        self.finish_frame();
        self.m_edge = 0;
        let held = (word & 1) != 0;
        let hp = self.half_period(self.pclk_div);
        if !self.tx.is_empty() && !(self.tsize() != 0 && self.ctsize_done >= self.tsize()) {
            self.load_out();
            if self.cpha() {
                self.out_bit = held;
            }
            self.m_next = self.time.after(info.end_t, hp);
        } else {
            self.out_bit = held;
            self.m_next = None;
            self.active_frame = false;
            if !(self.tsize() != 0 && self.ctsize_done < self.tsize()) {
                self.cr1 &= !(1 << 9);
                if self.tsize() == 0 {
                    self.sr |= SPI_SR_EOT;
                }
            }
        }
        self.flags();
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
        let mut copy = self.clone();
        let value = copy.read_reg(o & !3);
        Ok(super::access::extract(value, o, a.width))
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
        let v = super::access::payload(v?, o, a.width);
        if self.kernel_div == Some(0.0)
            && self.master()
            && self.spe()
            && self.cr1 & (1 << 9) != 0
            && !self.tx.is_empty()
            && (o & !3 == 0x20 || o & !3 == 0 && v & (1 << 9) != 0)
        {
            return Some(AccessLimitation::KernelClockOff);
        }
        let bits = match o & !3 {
            0 => v & ((1 << 8) | (1 << 11) | (7 << 13) | (1 << 16)),
            8 => v & ((1 << 22) | (1 << 31)),
            12 => {
                v & (0xff
                    | (3 << 13)
                    | (1 << 15)
                    | (7 << 19)
                    | (1 << 30)
                    | if (v >> 17) & 3 == 3 { 3 << 17 } else { 0 })
            }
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
        let (on, div, kernel, inputs) = (self.clk_on, self.pclk_div, self.kernel_div, self.inputs);
        *self = Self::new(self.fifo_bytes);
        self.clk_on = on;
        self.pclk_div = div;
        self.kernel_div = kernel;
        self.inputs = inputs;
    }
}

#[cfg(test)]
mod slave_fifo_tests {
    use super::*;
    #[test]
    fn selection_does_not_create_an_extra_fifo_slot_or_consume_an_empty_frame() {
        for size in [8, 16] {
            let mut s = Spi::new(size);
            s.set_clock(true, 1, None, 0);
            s.write_reg(12, 1 << 26, 0);
            s.write_reg(4, 32, 0);
            s.write_reg(0, 1, 0);
            s.input(SpiSignal::Nss, None, 1);
            assert_eq!(s.sr & SPI_SR_UDR, 0);
            for i in 0..size {
                assert_ne!(s.sr & SPI_SR_TXP, 0);
                s.write_reg(32, i as u32, 1);
            }
            assert_eq!(s.sr & SPI_SR_TXP, 0, "CPHA=0 preview must not free a slot");
            for i in 0..8 {
                s.input(SpiSignal::Sck, Some(true), 2 * i + 2);
                s.input(SpiSignal::Sck, Some(false), 2 * i + 3);
            }
            assert_ne!(s.sr & SPI_SR_TXP, 0);
            assert_ne!(s.sr & SPI_SR_RXP, 0);
        }
    }
}
