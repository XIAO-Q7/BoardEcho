//! STM32 I2C v2 (ST IP "i2c2", RM0456 ch. 65; same on F0/F3/F7/L4/G4/H7/U5), register level,
//! connected only through the open-drain pin signals SCL / SDA (pull-ups give the high level).
//! Target (slave): 7-bit OA1/OA2/general call, START / repeated START / STOP detection from the
//! line levels, address ACK, receiver/transmitter, clock stretching on ADDR / RXNE / TXIS, NACKF,
//! STOPF, BUSY, DIR, ADDCODE, event and error interrupts (HW-COMPARE-04).
//! Controller (master), 7-bit (M3-I2C-MASTER-SPEC.md): START / repeated START, address, write
//! (TXIS, TXDR double buffered) and read (RXNE, NACK on the last byte), NBYTES / RELOAD (TCR) /
//! AUTOEND (STOP) / TC, CR2.STOP, NACKF + automatic STOP, SCL from TIMINGR (PRESC / SCLL / SCLH /
//! SDADEL) with clock synchronisation: the high period counts from the moment SCL is seen high,
//! so a target stretching SCL delays it; arbitration loss (ARLO); DMA requests (TXIS / RXNE).
//! Also supports ten-bit OA1: write header + low byte, repeated START + read header.
//! Not modelled: SMBus, noise filters, tSYNC and rise times (the period is a few kernel
//! clocks shorter than on hardware).
use crate::component::*;
/// Explicit external conditions, consumed by the controller's existing bit sampler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum I2cFault {
    Nack,
    ArbitrationLost,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum I2cSt {
    #[default]
    Idle,
    /// receiving address byte (bits counted on SCL rising edges)
    Addr,
    AddrLow,
    /// receiving data byte (slave receiver)
    Rx,
    /// transmitting data byte (slave transmitter)
    Tx,
    /// 9th clock: slave drives ACK (after Addr/Rx) or samples master ACK (after Tx)
    Ack,
    /// not addressed, or transmitter after master NACK: wait for STOP / START
    Wait,
}

/// Controller phases (SCL low / high halves of each bit, STOP / repeated START shapes).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum MPhase {
    #[default]
    Idle,
    /// START: SDA low with SCL high; at the end SCL goes low (tHD:STA = SCLH)
    StartHold,
    /// SCL low: put the bit on SDA (after SDADEL)
    SetSda,
    /// SCL low: release SCL at the end of the low period (SCLL)
    LowWait,
    /// SCL released: wait until the line is high (a target may stretch it)
    WaitHigh,
    /// SCL high: at the end of SCLH pull SCL low and go on
    High,
    /// SCL held low until software acts (TXDR empty, RXDR full, TC, TCR)
    Stall,
    /// STOP / repeated START, SCL low: SDA low (STOP) or released (Sr)
    StopSda,
    /// release SCL after the low period
    StopRel,
    /// wait for SCL high
    StopWaitHigh,
    /// SCL high: at the end release SDA (STOP) or pull it low (Sr = START)
    StopHigh,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Stall {
    #[default]
    None,
    /// TXDR empty, TXIS set
    Tx,
    /// received byte waiting for RXDR to be read
    Rx,
    /// RELOAD: TCR set, waiting for a new NBYTES
    Tcr,
    /// AUTOEND = 0: TC set, waiting for START (Sr) or STOP
    Tc,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum AddressPhase {
    #[default]
    Normal,
    Header,
    Low,
    ReadHeader,
}

/// Controller (master) state, stepped through `step_due` / `step` and SCL edges.
#[derive(Clone, Debug, Default)]
pub struct Master {
    /// controller in charge of the bus (between our START and our STOP)
    pub active: bool,
    /// lines the controller drives low
    pub scl_low: bool,
    pub sda_low: bool,
    phase: MPhase,
    stall: Stall,
    /// next timed action (core cycles)
    pub next: Option<u64>,
    /// time SCL was last pulled low (start of the low period)
    t_low0: u64,
    /// bit index in the current byte: 0..7 data, 8 = ACK
    bit: u32,
    /// shifting byte (address / data)
    byte: u32,
    /// current byte is the address
    addr: bool,
    address_phase: AddressPhase,
    /// controller receiver (RD_WRN = 1)
    reading: bool,
    /// data bytes left of NBYTES (including the one shifting)
    left: u32,
    /// ACK bit sampled (true = ACK)
    ack: bool,
    /// the shape after StopSda is a repeated START, not a STOP
    restart: bool,
    /// received byte held while RXDR is full
    pending: Option<u32>,
    pub bytes_tx: u64,
    pub bytes_rx: u64,
}

#[derive(Clone, Debug, Default)]
pub struct I2c {
    pub(crate) time: super::serial_time::SerialTime,
    /// Remaining/elapsed kernel cycles while the run-mode clock is gated.
    paused: Option<(Option<f64>, f64)>,
    deferred_cr2: Option<u32>,
    clk_on: bool,
    pub cr1: u32,
    pub cr2: u32,
    pub oar1: u32,
    pub oar2: u32,
    pub timingr: u32,
    pub isr: u32,
    pub rxdr: u32,
    pub txdr: u32,
    st: I2cSt,
    /// state the 9th clock belongs to
    ack_of: I2cSt,
    nbits: u32,
    shift: u32,
    scl: bool,
    sda: bool,
    /// lines the slave pulls low
    pub sda_low: bool,
    pub scl_low: bool,
    /// slave transmitter: master NACKed last byte
    master_nack: bool,
    /// own address matched since the last START (STOPF only for our transactions)
    addressed: bool,
    ten_matched: bool,
    /// received byte waiting for RXDR to be read (SCL stretched before its ACK)
    rx_hold: Option<u32>,
    pub log: Vec<(u64, String)>,
    /// controller timing: core cycles per kernel cycle (bus clock path / kernel clock ratio)
    clk_mul: u64,
    kernel_div: Option<f64>,
    pub m: Master,
    /// Injected condition (`inject_fault` nack): the next ACK bit the controller samples as
    /// transmitter (address or write data) reads NACK, whatever the line level. Kept outside
    /// `Master` so that a controller reset (arbitration loss) does not drop it; PE=0 clears it.
    nack_armed: bool,
    /// Injected condition (`inject_fault` arlo): the next bit the controller transmits as 1 is
    /// sampled as 0 (another controller won), i.e. the arbitration-loss path. PE=0 clears it.
    arlo_armed: bool,
}

const I2C_TXE: u32 = 1 << 0;
const I2C_TXIS: u32 = 1 << 1;
const I2C_RXNE: u32 = 1 << 2;
const I2C_ADDR: u32 = 1 << 3;
const I2C_NACKF: u32 = 1 << 4;
const I2C_STOPF: u32 = 1 << 5;
const I2C_TC: u32 = 1 << 6;
const I2C_TCR: u32 = 1 << 7;
const I2C_ARLO: u32 = 1 << 9;
const I2C_OVR: u32 = 1 << 10;
const I2C_BUSY: u32 = 1 << 15;
const I2C_DIR: u32 = 1 << 16;

const CR2_START: u32 = 1 << 13;
const CR2_STOP: u32 = 1 << 14;

impl I2c {
    pub fn new() -> Self {
        Self {
            isr: I2C_TXE,
            scl: true,
            sda: true,
            clk_mul: 1,
            ..Default::default()
        }
    }

    fn clock_running(&self) -> bool {
        self.clk_on && self.kernel_div != Some(0.0)
    }
    pub(crate) fn inputs_enabled(&self) -> bool {
        self.pe() && self.clock_running()
    }
    fn clock_ratio(&self) -> f64 {
        self.kernel_div
            .filter(|d| *d > 0.0)
            .unwrap_or(self.clk_mul.max(1) as f64)
    }
    pub fn set_clock_at(&mut self, on: bool, div: u64, kernel: Option<f64>, now: u64) {
        let old_running = self.clock_running();
        let old_ratio = self.clock_ratio();
        let new_ratio = kernel.filter(|d| *d > 0.0).unwrap_or(div.max(1) as f64);
        let new_running = on && kernel != Some(0.0);
        if old_running && (old_running != new_running || old_ratio != new_ratio) {
            self.paused = Some((
                self.m
                    .next
                    .take()
                    .map(|t| t.saturating_sub(now) as f64 / old_ratio),
                now.saturating_sub(self.m.t_low0) as f64 / old_ratio,
            ));
        }
        self.clk_on = on;
        self.clk_mul = div.max(1);
        self.kernel_div = kernel;
        if new_running {
            if let Some((left, elapsed)) = self.paused.take() {
                self.m.t_low0 = now.saturating_sub((elapsed * new_ratio).round() as u64);
                self.m.next =
                    left.and_then(|n| self.time.after(now, (n * new_ratio).ceil() as u64));
            }
            if !old_running {
                if let Some(v) = self.deferred_cr2.take() {
                    self.write_reg(4, v, now);
                }
            }
            if !old_running && self.m.next.is_none() {
                self.release_stretch();
                self.m_resume(now);
                if self.m.active
                    && self.scl
                    && matches!(self.m.phase, MPhase::WaitHigh | MPhase::StopWaitHigh)
                {
                    self.m_scl_high(now);
                } else if !self.m.active && self.cr2 & CR2_START != 0 {
                    self.m_start(now);
                }
            }
        }
    }
    pub fn clock_transition_limited(&self, on: bool, div: u64, kernel: Option<f64>) -> bool {
        (self.m.active || self.addressed)
            && (self.clock_running() != (on && kernel != Some(0.0))
                || self.clock_ratio() != kernel.filter(|d| *d > 0.0).unwrap_or(div.max(1) as f64))
    }
    pub fn drive(&self, port: u8) -> Option<bool> {
        if !self.pe() {
            return None;
        }
        match port {
            0 if self.scl_low || self.m.scl_low => Some(false),
            1 if self.sda_low || self.m.sda_low => Some(false),
            _ => None,
        }
    }
    pub fn dma_request(&self, port: u8) -> bool {
        match port {
            0 => self.cr1 & (1 << 14) != 0 && self.isr & I2C_TXIS != 0,
            1 => self.cr1 & (1 << 15) != 0 && self.isr & I2C_RXNE != 0,
            _ => false,
        }
    }
    pub fn take_log(&mut self) -> Vec<(u64, String)> {
        std::mem::take(&mut self.log)
    }
    pub fn inject_fault(&mut self, fault: I2cFault, now: u64) {
        let what = match fault {
            I2cFault::Nack => {
                self.nack_armed = true;
                "NACK on the next transmitted byte"
            }
            I2cFault::ArbitrationLost => {
                self.arlo_armed = true;
                "arbitration loss at the next transmitted 1 bit"
            }
        };
        let state = if self.m.active {
            "transfer running"
        } else {
            "controller idle: next transfer"
        };
        self.log
            .push((now, format!("controller: injected {what} armed ({state})")));
    }
    fn pe(&self) -> bool {
        self.cr1 & 1 != 0
    }
    fn nostretch(&self) -> bool {
        self.cr1 & (1 << 17) != 0
    }
    fn own(&self, a: u32) -> bool {
        (self.oar1 & (1 << 15) != 0 && self.oar1 & (1 << 10) == 0 && (self.oar1 >> 1) & 0x7f == a)
            || (self.oar2 & (1 << 15) != 0 && {
                let m = (self.oar2 >> 8) & 7; // OA2MSK: number of masked LSBs
                let mask = if m == 7 { 0 } else { 0x7f & !((1u32 << m) - 1) };
                ((self.oar2 >> 1) & 0x7f) & mask == a & mask
            })
            || (self.cr1 & (1 << 19) != 0 && a == 0) // general call
    }
    pub fn irq_ev_level(&self) -> bool {
        let c = self.cr1;
        let i = self.isr;
        (c & 2 != 0 && i & I2C_TXIS != 0)
            || (c & 4 != 0 && i & I2C_RXNE != 0)
            || (c & 8 != 0 && i & I2C_ADDR != 0)
            || (c & 0x10 != 0 && i & I2C_NACKF != 0)
            || (c & 0x20 != 0 && i & I2C_STOPF != 0)
            || (c & 0x40 != 0 && i & (I2C_TC | I2C_TCR) != 0)
    }
    pub fn irq_er_level(&self) -> bool {
        self.cr1 & 0x80 != 0 && self.isr & (0x1f << 8) != 0
    }
    fn read_reg(&mut self, off: u32, now: u64) -> u32 {
        match off {
            0x00 => self.cr1,
            0x04 => self.cr2,
            0x08 => self.oar1,
            0x0c => self.oar2,
            0x10 => self.timingr,
            0x18 => self.isr,
            0x24 => {
                let v = self.rxdr;
                self.isr &= !I2C_RXNE;
                self.release_stretch();
                self.m_resume(now);
                v
            }
            0x28 => self.txdr,
            _ => 0,
        }
    }
    fn write_reg(&mut self, off: u32, v: u32, now: u64) {
        match off {
            0x00 => {
                self.cr1 = v;
                if !self.pe() {
                    // PE=0: software reset (flags, state machines; lines released)
                    self.isr = I2C_TXE;
                    self.st = I2cSt::Idle;
                    self.ten_matched = false;
                    self.addressed = false;
                    self.sda_low = false;
                    self.scl_low = false;
                    self.rx_hold = None;
                    self.m = Master::default();
                    self.paused = None;
                    self.time = Default::default();
                    self.deferred_cr2 = None;
                    self.nack_armed = false;
                    self.arlo_armed = false;
                    self.cr2 &= !(CR2_START | CR2_STOP);
                }
            }
            0x04 => {
                // START / STOP: set by software, cleared by hardware ("writing 0 has no effect");
                // the other fields are plain read / write
                let old = self.cr2;
                self.cr2 = (v & !(CR2_START | CR2_STOP)) | ((old | v) & (CR2_START | CR2_STOP));
                if !self.clock_running() {
                    // START/STOP are latched commands: a later zero does not cancel them.
                    self.deferred_cr2 = Some(self.cr2);
                    return;
                }
                if v & (CR2_START | CR2_STOP) != 0 {
                    self.isr &= !I2C_TC;
                }
                // RELOAD: writing a non-zero NBYTES while TCR is set clears TCR and continues
                // with the next chunk (RM0456 65.9.6 TCR)
                if self.isr & I2C_TCR != 0 && (v >> 16) & 0xff != 0 {
                    self.isr &= !I2C_TCR;
                    if self.m.stall == Stall::Tcr {
                        self.m.left = (v >> 16) & 0xff;
                        self.m.stall = Stall::None;
                        self.m_next_byte(now);
                    }
                }
                if v & CR2_START != 0 {
                    self.m_start(now);
                } else if v & CR2_STOP != 0 && self.m.stall == Stall::Tc {
                    self.m.stall = Stall::None;
                    self.m_stop(now, false);
                }
            }
            0x08 => self.oar1 = v,
            0x0c => self.oar2 = v,
            0x10 => self.timingr = v,
            0x18 => {
                // ISR: TXE can be set by software (flush TXDR); TXIS only with NOSTRETCH
                if v & I2C_TXE != 0 {
                    self.isr |= I2C_TXE;
                }
                if v & I2C_TXIS != 0 && self.nostretch() {
                    self.isr |= I2C_TXIS;
                }
            }
            0x1c => {
                // ICR: ADDRCF NACKCF STOPCF BERRCF ARLOCF OVRCF PECCF TIMOUTCF ALERTCF
                self.isr &= !(v & 0x3f38);
                self.release_stretch();
            }
            0x28 => {
                self.txdr = v & 0xff;
                self.isr &= !(I2C_TXE | I2C_TXIS);
                self.release_stretch();
                self.m_resume(now);
            }
            _ => {}
        }
    }
    /// SCL is stretched while software has to act: ADDR set; slave transmitter with no data
    /// (TXE); slave receiver with RXDR still full when the next byte completed.
    fn release_stretch(&mut self) {
        if !self.clock_running() {
            return;
        }
        if !self.scl_low {
            return;
        }
        if self.isr & I2C_ADDR != 0 {
            return;
        }
        if let Some(b) = self.rx_hold {
            if self.isr & I2C_RXNE != 0 {
                return;
            }
            // deliver the held byte now, then ACK it
            self.rx_hold = None;
            self.rxdr = b;
            self.isr |= I2C_RXNE;
            self.sda_low = self.cr2 & (1 << 15) == 0;
            self.scl_low = false;
            return;
        }
        if self.st == I2cSt::Tx && self.nbits == 0 {
            if self.isr & I2C_TXE != 0 {
                self.isr |= I2C_TXIS;
                return;
            }
            self.load_tx();
        }
        self.scl_low = false;
    }
    fn load_tx(&mut self) {
        self.shift = self.txdr;
        // TXDR moved to the shift register: TXE + TXIS request the next byte
        self.isr |= I2C_TXE | I2C_TXIS;
        self.sda_low = self.shift & 0x80 == 0;
    }

    // ---------------- controller (master) ----------------

    /// Core cycles of `n` prescaled I2C clock periods: n x (PRESC + 1) x t_I2CCLK.
    fn t_presc(&self, n: u64) -> u64 {
        let k = n * (((self.timingr >> 28) & 0xf) as u64 + 1);
        match self.kernel_div {
            Some(d) if d > 0.0 => ((k as f64) * d).round().max(1.0) as u64,
            _ => k.saturating_mul(self.clk_mul.max(1)),
        }
    }
    fn t_low(&self) -> u64 {
        self.t_presc((self.timingr & 0xff) as u64 + 1)
    }
    fn t_high(&self) -> u64 {
        self.t_presc(((self.timingr >> 8) & 0xff) as u64 + 1)
    }
    /// data hold after the SCL falling edge (SDADEL), at least one cycle and inside SCLL
    fn t_sdadel(&self) -> u64 {
        self.t_presc(((self.timingr >> 16) & 0xf) as u64)
            .max(1)
            .min(self.t_low().saturating_sub(1).max(1))
    }
    fn reload(&self) -> bool {
        self.cr2 & (1 << 24) != 0
    }
    fn autoend(&self) -> bool {
        self.cr2 & (1 << 25) != 0
    }

    /// CR2.START written: START on a free bus, or a repeated START at TC.
    fn m_start(&mut self, now: u64) {
        if self.kernel_div == Some(0.0) {
            self.log.push((
                now,
                "controller START with the kernel clock off: nothing happens".into(),
            ));
            return;
        }
        let m = &mut self.m;
        if m.active && m.stall != Stall::Tc {
            return; // transfer running: the START waits until TC (RM: Sr after NBYTES)
        }
        if !m.active && self.isr & I2C_BUSY != 0 {
            return; // bus busy: started when the bus becomes free (`lines`, STOP)
        }
        self.isr &= !(I2C_TC | I2C_NACKF);
        let m = &mut self.m;
        m.reading = self.cr2 & (1 << 10) != 0;
        m.address_phase = if self.cr2 & (1 << 11) == 0 {
            AddressPhase::Normal
        } else if m.reading && self.cr2 & (1 << 12) != 0 {
            AddressPhase::ReadHeader
        } else {
            AddressPhase::Header
        };
        m.left = (self.cr2 >> 16) & 0xff;
        m.stall = Stall::None;
        m.pending = None;
        self.log.push((
            now,
            format!(
                "controller START addr 0x{:02x} {} nbytes {}{}",
                (self.cr2 >> 1) & 0x7f,
                if self.cr2 & (1 << 10) != 0 { "R" } else { "W" },
                (self.cr2 >> 16) & 0xff,
                if self.m.active { " (repeated)" } else { "" }
            ),
        ));
        if self.m.active {
            // repeated START from TC (SCL held low): release SDA, release SCL, SDA low
            self.m_stop(now, true);
        } else {
            self.m.active = true;
            self.m.sda_low = true; // START: SDA falls while SCL is high
            self.m.phase = MPhase::StartHold;
            self.m.next = self.time.after(now, self.t_high());
        }
    }
    /// STOP (or repeated START) shape from SCL low.
    fn m_stop(&mut self, now: u64, restart: bool) {
        self.m.restart = restart;
        self.m.phase = MPhase::StopSda;
        self.m.next = self.time.after(now, self.t_sdadel());
    }
    /// Software acted on a stall (TXDR written, RXDR read).
    fn m_resume(&mut self, now: u64) {
        if !self.clock_running() {
            return;
        }
        match self.m.stall {
            Stall::Tx if self.isr & I2C_TXE == 0 => {
                self.m.stall = Stall::None;
                self.m_next_byte(now);
            }
            Stall::Rx if self.isr & I2C_RXNE == 0 => {
                // the held byte goes to RXDR, then its ACK bit
                if let Some(b) = self.m.pending.take() {
                    self.rxdr = b;
                    self.isr |= I2C_RXNE;
                    self.m.bytes_rx += 1;
                }
                self.m.stall = Stall::None;
                self.m.bit = 8;
                self.m.phase = MPhase::SetSda;
                self.m.next = self.time.after(now, self.t_sdadel());
            }
            _ => {}
        }
    }
    /// SCL is low after an ACK: next data byte (from TXDR / a read byte), or stall.
    fn m_next_byte(&mut self, now: u64) {
        self.m.addr = false;
        self.m.bit = 0;
        if self.m.reading {
            self.m.byte = 0;
        } else {
            if self.isr & I2C_TXE != 0 {
                // TXDR empty: TXIS, SCL stretched until it is written
                self.isr |= I2C_TXIS;
                self.m.stall = Stall::Tx;
                self.m.phase = MPhase::Stall;
                self.m.next = None;
                return;
            }
            self.m.byte = self.txdr;
            self.isr |= I2C_TXE;
        }
        self.m.phase = MPhase::SetSda;
        self.m.next = self.time.after(now, self.t_sdadel());
    }
    /// NBYTES done: RELOAD -> TCR, AUTOEND -> STOP, else TC (SCL held low).
    fn m_end_of_bytes(&mut self, now: u64) {
        self.log.push((
            now,
            format!(
                "controller NBYTES done: {}",
                if self.reload() {
                    "TCR"
                } else if self.autoend() || self.cr2 & CR2_STOP != 0 {
                    "STOP"
                } else {
                    "TC"
                }
            ),
        ));
        if self.reload() {
            self.isr |= I2C_TCR;
            self.m.stall = Stall::Tcr;
            self.m.phase = MPhase::Stall;
            self.m.next = None;
        } else if self.autoend() || self.cr2 & CR2_STOP != 0 {
            self.m_stop(now, false);
        } else {
            self.isr |= I2C_TC;
            self.m.stall = Stall::Tc;
            self.m.phase = MPhase::Stall;
            self.m.next = None;
        }
    }
    /// One timed controller action at `now`.
    fn m_step(&mut self, now: u64) {
        self.m.next = None;
        match self.m.phase {
            MPhase::Idle | MPhase::Stall | MPhase::WaitHigh | MPhase::StopWaitHigh => {}
            MPhase::StartHold => {
                // hold time over: SCL low, address byte
                self.m.scl_low = true;
                self.m.t_low0 = now;
                self.cr2 &= !CR2_START; // START cleared when the address is sent (RM)
                self.m.addr = true;
                self.m.bit = 0;
                self.m.byte = match self.m.address_phase {
                    AddressPhase::Normal => (self.cr2 & 0xfe) | u32::from(self.m.reading),
                    AddressPhase::Header | AddressPhase::ReadHeader => {
                        0xf0 | ((self.cr2 >> 7) & 6)
                            | u32::from(self.m.address_phase == AddressPhase::ReadHeader)
                    }
                    AddressPhase::Low => unreachable!(),
                };
                self.m.phase = MPhase::SetSda;
                self.m.next = self.time.after(now, self.t_sdadel());
            }
            MPhase::SetSda => {
                let b = self.m.bit;
                self.m.sda_low = if b < 8 {
                    let tx = self.m.addr || !self.m.reading;
                    tx && (self.m.byte >> (7 - b)) & 1 == 0
                } else {
                    // ACK bit: a transmitter releases SDA; the receiver ACKs, NACK on the last byte
                    let rx = !self.m.addr && self.m.reading;
                    rx && !(self.m.left <= 1 && !self.reload())
                };
                self.m.phase = MPhase::LowWait;
                self.m.next = self
                    .time
                    .after(self.m.t_low0, self.t_low())
                    .zip(self.time.after(now, 1))
                    .map(|(low, next)| low.max(next));
            }
            MPhase::LowWait => {
                // release SCL: the high period starts when the line is seen high (`m_scl_high`)
                self.m.scl_low = false;
                self.m.phase = MPhase::WaitHigh;
            }
            MPhase::High => {
                self.m.scl_low = true;
                self.m.t_low0 = now;
                self.m_after_bit(now);
            }
            MPhase::StopSda => {
                self.m.sda_low = !self.m.restart;
                self.m.phase = MPhase::StopRel;
                self.m.next = self
                    .time
                    .after(self.m.t_low0, self.t_low())
                    .zip(self.time.after(now, 1))
                    .map(|(low, next)| low.max(next));
            }
            MPhase::StopRel => {
                self.m.scl_low = false;
                self.m.phase = MPhase::StopWaitHigh;
            }
            MPhase::StopHigh => {
                if self.m.restart {
                    // repeated START: SDA falls while SCL is high
                    self.m.sda_low = true;
                    self.m.phase = MPhase::StartHold;
                    self.m.next = self.time.after(now, self.t_high());
                } else {
                    // STOP: SDA rises while SCL is high
                    self.m.sda_low = false;
                    self.m.phase = MPhase::Idle;
                    self.m.active = false;
                    self.cr2 &= !CR2_STOP;
                    self.isr |= I2C_STOPF;
                    self.log.push((now, "controller STOP".into()));
                }
            }
        }
    }
    /// SCL seen high (rising edge on the line) while the controller released it.
    fn m_scl_high(&mut self, now: u64) {
        match self.m.phase {
            MPhase::WaitHigh => {
                // sample on the rising edge (SDA is stable while SCL is high)
                let sda = self.sda;
                let b = self.m.bit;
                if b < 8 {
                    let tx = self.m.addr || !self.m.reading;
                    if tx {
                        // arbitration: we released SDA (1) but the line is 0 (or an injected
                        // arbitration loss takes this 1 bit as 0)
                        if (self.m.byte >> (7 - b)) & 1 != 0 && (!sda || self.arlo_armed) {
                            let injected = self.arlo_armed;
                            self.arlo_armed = false;
                            self.isr |= I2C_ARLO;
                            self.cr2 &= !CR2_START;
                            self.m = Master::default();
                            self.log.push((
                                now,
                                format!(
                                    "controller arbitration lost{}",
                                    if injected { " (injected)" } else { "" }
                                ),
                            ));
                            return;
                        }
                    } else {
                        self.m.byte = (self.m.byte << 1) | sda as u32;
                    }
                } else {
                    self.m.ack = !sda;
                    // injected NACK: taken by the ACK bit of a byte the controller transmits
                    // (address, or data when writing); the NACK path below then runs as usual
                    if self.nack_armed && (self.m.addr || !self.m.reading) {
                        self.nack_armed = false;
                        if self.m.ack {
                            self.m.ack = false;
                            self.log.push((now, "controller: injected NACK".into()));
                        }
                    }
                }
                self.m.phase = MPhase::High;
                self.m.next = self.time.after(now, self.t_high());
            }
            MPhase::StopWaitHigh => {
                self.m.phase = MPhase::StopHigh;
                self.m.next = self.time.after(now, self.t_high());
            }
            _ => {}
        }
    }
    /// SCL just went low at the end of bit `m.bit`: decide what follows.
    fn m_after_bit(&mut self, now: u64) {
        let b = self.m.bit;
        if b < 7 {
            self.m.bit += 1;
            self.m.phase = MPhase::SetSda;
            self.m.next = self.time.after(now, self.t_sdadel());
            return;
        }
        if b == 7 {
            if !self.m.addr && self.m.reading {
                // data byte received (after the 8th clock): RXNE, or hold it while RXDR is full
                let byte = self.m.byte & 0xff;
                if self.isr & I2C_RXNE != 0 {
                    self.m.pending = Some(byte);
                    self.m.stall = Stall::Rx;
                    self.m.phase = MPhase::Stall;
                    return;
                }
                self.rxdr = byte;
                self.isr |= I2C_RXNE;
                self.m.bytes_rx += 1;
            }
            self.m.bit = 8;
            self.m.phase = MPhase::SetSda;
            self.m.next = self.time.after(now, self.t_sdadel());
            return;
        }
        // end of the ACK bit
        if self.m.addr {
            if !self.m.ack {
                self.isr |= I2C_NACKF;
                self.log.push((now, "controller: address NACK".into()));
                self.m_stop(now, false); // NACK: automatic STOP (RM 65.4.9)
                return;
            }
            if self.m.address_phase == AddressPhase::Header {
                self.m.address_phase = AddressPhase::Low;
                self.m.bit = 0;
                self.m.byte = self.cr2 & 255;
                self.m.phase = MPhase::SetSda;
                self.m.next = self.time.after(now, self.t_sdadel());
                return;
            }
            if self.m.address_phase == AddressPhase::Low && self.m.reading {
                self.m.address_phase = AddressPhase::ReadHeader;
                self.m_stop(now, true);
                return;
            }
            if self.m.left == 0 {
                self.m_end_of_bytes(now);
            } else {
                self.m_next_byte(now);
            }
            return;
        }
        if self.m.reading {
            self.m.left = self.m.left.saturating_sub(1);
        } else {
            if !self.m.ack {
                self.isr |= I2C_NACKF;
                self.log.push((now, "controller: data NACK".into()));
                self.m_stop(now, false);
                return;
            }
            self.m.bytes_tx += 1;
            self.m.left = self.m.left.saturating_sub(1);
        }
        if self.m.left == 0 {
            self.m_end_of_bytes(now);
        } else {
            self.m_next_byte(now);
        }
    }

    /// Line change seen by the controller (after resolution of all drivers on the bus).
    pub fn lines(&mut self, scl: bool, sda: bool, now: u64) {
        let (pscl, psda) = (self.scl, self.sda);
        self.scl = scl;
        self.sda = sda;
        if !self.pe() || !self.clock_running() {
            return;
        }
        if self.m.active && !pscl && scl {
            self.m_scl_high(now);
        }
        // START / STOP: SDA edge while SCL stays high
        if pscl && scl && psda != sda {
            if !sda {
                self.isr |= I2C_BUSY;
                self.st = I2cSt::Addr;
                self.nbits = 0;
                self.shift = 0;
                self.sda_low = false;
                self.addressed = false;
                self.log.push((now, "START".into()));
            } else {
                if self.addressed {
                    self.isr |= I2C_STOPF;
                    self.log.push((now, "STOP".into()));
                }
                self.isr &= !I2C_BUSY;
                self.ten_matched = false;
                self.st = I2cSt::Idle;
                self.addressed = false;
                self.sda_low = false;
                self.scl_low = false;
                // a START requested while the bus was busy
                if !self.m.active && self.cr2 & CR2_START != 0 {
                    self.m_start(now);
                }
            }
            return;
        }
        if pscl == scl {
            return;
        }
        if scl {
            // rising SCL: sample
            match self.st {
                I2cSt::Addr | I2cSt::AddrLow | I2cSt::Rx => {
                    self.shift = (self.shift << 1) | sda as u32;
                    self.nbits += 1;
                }
                I2cSt::Tx => self.nbits += 1,
                I2cSt::Ack if self.ack_of == I2cSt::Tx => self.master_nack = sda,
                _ => {}
            }
            return;
        }
        // falling SCL: drive
        match self.st {
            I2cSt::Addr | I2cSt::AddrLow if self.nbits == 8 => {
                let low = self.st == I2cSt::AddrLow;
                let a = if low {
                    0x78 | ((self.oar1 >> 8) & 3)
                } else {
                    (self.shift >> 1) & 127
                };
                let read = !low && self.shift & 1 != 0;
                let ten = self.oar1 & 0x8400 == 0x8400 && !self.m.active;
                let header = ten && a == 0x78 | ((self.oar1 >> 8) & 3);
                let prior = self.ten_matched;
                self.ten_matched = false;
                if header && !low && !read {
                    self.sda_low = true;
                    self.st = I2cSt::Ack;
                    self.ack_of = I2cSt::AddrLow;
                    return;
                }
                let matched = if low {
                    ten && self.shift & 255 == self.oar1 & 255
                } else {
                    self.own(a) || (header && read && prior)
                };
                if !self.m.active && matched {
                    self.ten_matched = low || (header && prior);
                    self.addressed = true;
                    self.sda_low = true; // ACK
                    self.isr |= I2C_ADDR;
                    if read {
                        self.isr |= I2C_DIR
                    } else {
                        self.isr &= !I2C_DIR
                    }
                    self.isr = (self.isr & !(0x7f << 17)) | (a << 17);
                    self.st = I2cSt::Ack;
                    self.ack_of = I2cSt::Addr;
                    self.log.push((
                        now,
                        format!("ADDR 0x{a:02x} {} ACK", if read { "R" } else { "W" }),
                    ));
                } else {
                    self.st = I2cSt::Wait;
                    if !self.m.active {
                        self.log
                            .push((now, format!("addr 0x{a:02x} not ours: NACK")));
                    }
                }
            }
            I2cSt::Rx if self.nbits == 8 => {
                let b = self.shift & 0xff;
                self.st = I2cSt::Ack;
                self.ack_of = I2cSt::Rx;
                if self.isr & I2C_RXNE != 0 {
                    if self.nostretch() {
                        self.isr |= I2C_OVR;
                        self.rxdr = b;
                    } else {
                        self.rx_hold = Some(b);
                        self.scl_low = true;
                        self.log
                            .push((now, format!("RX 0x{b:02x} held: RXDR full, SCL stretched")));
                        return;
                    }
                } else {
                    self.rxdr = b;
                    self.isr |= I2C_RXNE;
                }
                let ack = self.cr2 & (1 << 15) == 0; // CR2.NACK
                self.sda_low = ack;
                self.log.push((
                    now,
                    format!("RX 0x{b:02x} {}", if ack { "ACK" } else { "NACK" }),
                ));
            }
            I2cSt::Tx if self.nbits == 8 => {
                self.sda_low = false; // release for the master's ACK
                self.st = I2cSt::Ack;
                self.ack_of = I2cSt::Tx;
                self.log
                    .push((now, format!("TX 0x{:02x}", self.shift & 0xff)));
            }
            I2cSt::Tx => {
                self.sda_low = (self.shift >> (7 - self.nbits)) & 1 == 0;
            }
            I2cSt::Ack => {
                // end of the 9th clock
                self.sda_low = false;
                match self.ack_of {
                    I2cSt::AddrLow => {
                        self.nbits = 0;
                        self.shift = 0;
                        self.st = I2cSt::AddrLow;
                    }
                    I2cSt::Addr => {
                        self.nbits = 0;
                        self.shift = 0;
                        self.st = if self.isr & I2C_DIR != 0 {
                            I2cSt::Tx
                        } else {
                            I2cSt::Rx
                        };
                        if self.nostretch() {
                            if self.st == I2cSt::Tx {
                                self.load_tx();
                            }
                        } else {
                            self.scl_low = true; // stretch until ADDR is cleared (and data ready)
                            self.release_stretch();
                        }
                    }
                    I2cSt::Rx => {
                        self.st = I2cSt::Rx;
                        self.nbits = 0;
                        self.shift = 0;
                    }
                    I2cSt::Tx => {
                        if self.master_nack {
                            self.isr |= I2C_NACKF;
                            self.st = I2cSt::Wait;
                            self.log.push((now, "master NACK".into()));
                        } else {
                            self.st = I2cSt::Tx;
                            self.nbits = 0;
                            if self.isr & I2C_TXE != 0 && !self.nostretch() {
                                self.scl_low = true;
                                self.isr |= I2C_TXIS;
                            } else {
                                self.load_tx();
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

impl MmioDevice for I2c {
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        Ok(super::access::extract(
            self.read_reg(o & !3, a.position),
            o,
            a.width,
        ))
    }
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        let mut copy = self.clone();
        Ok(super::access::extract(
            copy.read_reg(o & !3, a.position),
            o,
            a.width,
        ))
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
        let bits = match o & !3 {
            0 => v & (15 << 20),
            4 => v & (1 << 26),
            20 => v,
            _ => 0,
        };
        (bits != 0).then_some(AccessLimitation::BitsNotModeled { bits })
    }
}
impl Timed for I2c {
    fn next_deadline(&self) -> Option<u64> {
        if self.clock_running() {
            self.m.next
        } else {
            None
        }
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(t) = self.next_deadline() {
            self.m_step(t);
        }
        Effects::default()
    }
}
impl Resettable for I2c {
    fn reset(&mut self, now: u64) {
        let (on, div, k) = (self.clk_on, self.clk_mul, self.kernel_div);
        *self = Self::new();
        self.set_clock_at(on, div, k, now);
    }
}
