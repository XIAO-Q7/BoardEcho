//! STM32F4 I2Cv1 (RM0090 ch. 27). Seven-bit controller and target share a
//! data register and shifter. All acknowledgements and clock synchronisation
//! come from the resolved open-drain pads, including on an empty bus. Standard
//! and fast mode timing is digital (no rise time or analog filtering). SMBus,
//! PEC and ten-bit addressing are outside this seven-bit protocol model.
use super::{access, i2c::I2cFault, serial_time::SerialTime};
use crate::component::*;

const PE: u32 = 1;
const ENGC: u32 = 1 << 6;
const NOSTRETCH: u32 = 1 << 7;
const START: u32 = 1 << 8;
const STOP: u32 = 1 << 9;
const ACK: u32 = 1 << 10;
const POS: u32 = 1 << 11;
const SWRST: u32 = 1 << 15;
const SB: u32 = 1;
const ADDR: u32 = 2;
const ADD10: u32 = 8;
const ITERREN: u32 = 1 << 8;
const ITEVTEN: u32 = 1 << 9;
const ITBUFEN: u32 = 1 << 10;
const DMAEN: u32 = 1 << 11;
const LAST: u32 = 1 << 12;
const BTF: u32 = 4;
const STOPF: u32 = 16;
const RXNE: u32 = 64;
const TXE: u32 = 128;
const BERR: u32 = 1 << 8;
const ARLO: u32 = 1 << 9;
const AF: u32 = 1 << 10;
const OVR: u32 = 1 << 11;
const ERRORS: u32 = 0xdf00;
const MSL: u32 = 1;
const BUSY: u32 = 2;
const TRA: u32 = 4;
const GENCALL: u32 = 16;
const DUALF: u32 = 128;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Phase {
    #[default]
    Idle,
    StartHold,
    Stall,
    Setup,
    Release,
    WaitHigh,
    High,
    EndSetup,
    EndRelease,
    EndWaitHigh,
    EndHigh,
    TargetRelease,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Byte {
    #[default]
    Address,
    Tx,
    Rx,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum TargetPhase {
    #[default]
    Idle,
    Bits(Byte),
    NeedTx, // waiting for DR before the first rising edge

    Ack(Byte),
}

#[derive(Clone, Debug, Default)]
struct Bus {
    phase: Phase,
    target: TargetPhase,
    byte: Byte,
    bit: u8,
    shift: u8,
    ack: bool,
    addressed: bool,
    restart: bool,
    // With POS, ACK controls the *next* receive byte.
    pos_ack: bool,
    dma_last: bool,
    scl_low: bool,
    sda_low: bool,
    next: Option<u64>,
    // Remaining HCLK cycles and divisor at the instant the clock stopped.
    paused: Option<(u64, u64)>,
    nack_fault: bool,
    arlo_fault: bool,
}

#[derive(Clone, Debug)]
pub struct I2cV1 {
    cr1: u32,
    cr2: u32,
    oar1: u32,
    oar2: u32,
    sr1: u32,
    sr2: u32,
    ccr: u32,
    trise: u32,
    fltr: u32,
    dr: u8,
    tx: Option<u8>,
    rx_hold: Option<u8>,
    // Flags actually observed by an SR1 read. Debug peeks never arm them.
    seen: u32,
    lines: [bool; 2],
    clock_on: bool,
    div: u64,
    bus: Bus,
    pub(crate) time: SerialTime,
}
impl Default for I2cV1 {
    fn default() -> Self {
        Self {
            cr1: 0,
            cr2: 0,
            oar1: 0,
            oar2: 0,
            sr1: 0,
            sr2: 0,
            ccr: 0,
            trise: 2,
            fltr: 0,
            dr: 0,
            tx: None,
            rx_hold: None,
            seen: 0,
            lines: [false; 2],
            clock_on: true,
            div: 1,
            bus: Bus::default(),
            time: SerialTime::default(),
        }
    }
}
impl I2cV1 {
    pub fn drive(&self, port: u8) -> Option<bool> {
        match port {
            0 if self.bus.scl_low => Some(false),
            1 if self.bus.sda_low => Some(false),
            _ => None,
        }
    }
    pub(crate) fn inputs_enabled(&self) -> bool {
        self.clock_on && self.cr1 & PE != 0
    }
    pub fn set_clock(&mut self, on: bool, pclk_div: u64, now: u64) {
        let div = pclk_div.max(1);
        if self.clock_on == on && self.div == div {
            return;
        }
        if self.clock_on {
            self.bus.paused = self
                .bus
                .next
                .take()
                .map(|t| (t.saturating_sub(now), self.div));
        }
        self.clock_on = on;
        self.div = div;
        if on {
            if let Some((remaining, old_div)) = self.bus.paused.take() {
                let cycles =
                    (u128::from(remaining) * u128::from(div)).div_ceil(u128::from(old_div));
                self.bus.next = self
                    .time
                    .after(now, u64::try_from(cycles).unwrap_or(u64::MAX));
            }
            if self.inputs_enabled() {
                if self.lines[0] {
                    self.scl_high(now);
                }
                self.try_start(now);
            }
        }
    }
    pub fn inject_fault(&mut self, fault: I2cFault) {
        match fault {
            I2cFault::Nack => self.bus.nack_fault = true,
            I2cFault::ArbitrationLost => self.bus.arlo_fault = true,
        }
    }
    pub fn dma_request(&self, port: u8) -> bool {
        self.inputs_enabled()
            && self.cr2 & DMAEN != 0
            && self.sr1
                & match port {
                    0 => RXNE,
                    1 => TXE,
                    _ => 0,
                }
                != 0
    }
    pub(crate) fn dma_done(&mut self, port: u8) {
        if port == 0
            && self.cr2 & (DMAEN | LAST) == DMAEN | LAST
            && self.sr2 & MSL != 0
            && self.bus.byte == Byte::Rx
        {
            self.bus.dma_last = true;
        }
    }
    pub fn irq(&self, port: u8) -> bool {
        self.clock_on
            && match port {
                0 => {
                    self.cr2 & ITEVTEN != 0
                        && (self.sr1 & (SB | ADDR | ADD10 | STOPF | BTF) != 0
                            || self.cr2 & ITBUFEN != 0 && self.sr1 & (TXE | RXNE) != 0)
                }
                1 => self.cr2 & ITERREN != 0 && self.sr1 & ERRORS != 0,
                _ => false,
            }
    }
    fn status2(&self) -> u32 {
        if self.cr1 == SWRST {
            return 0;
        }
        self.sr2 | if self.lines != [true, true] { BUSY } else { 0 }
    }
    fn timing(&self) -> (u64, u64) {
        let c = u64::from(self.ccr & 0xfff);
        let (low, high) = match self.ccr >> 14 {
            2 => (2 * c.max(1), c.max(1)),
            3 => (16 * c.max(1), 9 * c.max(1)),
            _ => (c.max(4), c.max(4)),
        };
        (low.saturating_mul(self.div), high.saturating_mul(self.div))
    }
    fn after(&mut self, phase: Phase, now: u64, duration: u64) {
        self.bus.phase = phase;
        self.bus.next = self.time.after(now, duration);
    }
    fn try_start(&mut self, now: u64) {
        if self.cr1 & (PE | START) == PE | START
            && self.bus.phase == Phase::Idle
            && self.status2() & BUSY == 0
        {
            self.sr2 = MSL | BUSY;
            self.bus.sda_low = true;
            self.after(Phase::StartHold, now, self.timing().1);
        }
    }
    fn end(&mut self, now: u64) {
        self.bus.restart = self.cr1 & STOP == 0;
        self.sr1 &= !(TXE | BTF | ADDR | SB);
        self.seen &= !(ADDR | SB);
        self.tx = None;
        self.after(Phase::EndSetup, now, 1);
    }
    fn begin_byte(&mut self, byte: Byte, value: u8, now: u64) {
        self.bus.byte = byte;
        self.bus.dma_last = false;
        self.bus.bit = 0;
        self.bus.shift = value;
        self.after(Phase::Setup, now, 1);
    }
    fn resume_master(&mut self, now: u64) {
        if self.bus.phase != Phase::Stall {
            return;
        }
        if self.cr1 & (STOP | START) != 0 {
            self.end(now);
            return;
        }
        if self.sr1 & (ADDR | SB | AF) != 0 {
            return;
        }
        if self.sr2 & TRA != 0 {
            if let Some(v) = self.tx.take() {
                self.sr1 = (self.sr1 & !BTF) | TXE;
                self.begin_byte(Byte::Tx, v, now);
            }
        } else if self.bus.byte != Byte::Address && self.rx_hold.is_none() && self.bus.ack {
            self.begin_byte(Byte::Rx, 0, now);
        }
    }
    fn received(&mut self, v: u8) {
        if self.sr1 & RXNE == 0 {
            self.dr = v;
            self.sr1 |= RXNE;
        } else if self.rx_hold.is_none() {
            self.rx_hold = Some(v);
            self.sr1 |= BTF;
        } else {
            self.sr1 |= OVR;
        }
    }
    fn finish_byte(&mut self, now: u64) {
        self.bus.phase = Phase::Stall;
        match self.bus.byte {
            Byte::Address | Byte::Tx if !self.bus.ack => {
                self.sr1 = (self.sr1 & !(TXE | BTF)) | AF;
                self.tx = None;
            }
            Byte::Address => {
                self.sr1 |= ADDR;
                self.sr2 = MSL | BUSY | if self.bus.shift & 1 == 0 { TRA } else { 0 };
            }
            Byte::Tx => {
                if self.tx.is_none() {
                    self.sr1 |= BTF | TXE;
                }
            }
            Byte::Rx => {} // DR was filled before the ACK clock.
        }
        self.resume_master(now);
    }
    fn step(&mut self, now: u64) {
        self.bus.next = None;
        let (low, high) = self.timing();
        match self.bus.phase {
            Phase::StartHold => {
                self.bus.scl_low = true;
                self.cr1 &= !START;
                self.sr2 = MSL | BUSY;
                self.sr1 = (self.sr1 & !(ADDR | BTF | TXE)) | SB;
                self.bus.phase = Phase::Stall;
            }
            Phase::Setup => {
                self.bus.sda_low = if self.bus.bit < 8 {
                    self.bus.byte != Byte::Rx && self.bus.shift & (0x80 >> self.bus.bit) == 0
                } else {
                    let ack = if self.cr1 & POS != 0 {
                        self.bus.pos_ack
                    } else {
                        self.cr1 & ACK != 0
                    };
                    self.bus.pos_ack = self.cr1 & ACK != 0;
                    self.bus.byte == Byte::Rx && ack && !self.bus.dma_last
                };
                self.after(Phase::Release, now, low - 1);
            }
            Phase::Release => {
                self.bus.scl_low = false;
                self.bus.phase = Phase::WaitHigh;
            }
            Phase::High => {
                self.bus.scl_low = true;
                if self.bus.bit == 8 {
                    self.finish_byte(now);
                } else {
                    if self.bus.bit == 7 && self.bus.byte == Byte::Rx {
                        // DMA must see RXNE before the ninth clock: LAST lets
                        // its transfer-complete handshake NACK this byte.
                        self.received(self.bus.shift);
                    }
                    self.bus.bit += 1;
                    self.after(Phase::Setup, now, 1);
                }
            }
            Phase::EndSetup => {
                self.bus.sda_low = !self.bus.restart;
                self.after(Phase::EndRelease, now, low - 1);
            }
            Phase::EndRelease => {
                self.bus.scl_low = false;
                self.bus.phase = Phase::EndWaitHigh;
            }
            Phase::EndHigh => {
                self.bus.sda_low = self.bus.restart;
                if self.bus.restart {
                    self.after(Phase::StartHold, now, high);
                } else {
                    self.cr1 &= !STOP;
                    self.sr2 = 0;
                    self.bus.phase = Phase::Idle;
                }
            }
            Phase::TargetRelease => {
                self.bus.scl_low = false;
                self.bus.phase = Phase::Idle;
            }
            _ => {}
        }
    }
    fn scl_high(&mut self, now: u64) {
        match self.bus.phase {
            Phase::WaitHigh => {
                let sda = self.lines[1];
                if self.bus.bit == 8 {
                    self.bus.ack = !sda;
                    if self.bus.byte != Byte::Rx && std::mem::take(&mut self.bus.nack_fault) {
                        self.bus.ack = false;
                    }
                } else if self.bus.byte == Byte::Rx {
                    self.bus.shift = (self.bus.shift << 1) | u8::from(sda);
                } else if !self.bus.sda_low && (!sda || self.bus.arlo_fault) {
                    self.bus = Bus::default();
                    self.sr2 = BUSY;
                    self.sr1 = (self.sr1 & !(TXE | BTF | ADDR | SB)) | ARLO;
                    self.cr1 &= !(START | STOP);
                    self.tx = None;
                    return;
                }
                self.after(Phase::High, now, self.timing().1);
            }
            Phase::EndWaitHigh => self.after(Phase::EndHigh, now, self.timing().1),
            _ => {}
        }
    }
    fn match_address(&self, byte: u8) -> Option<u32> {
        if self.cr1 & ACK == 0 {
            return None;
        }
        let addr = u32::from(byte) & 0xfe;
        if addr == 0 {
            return (byte == 0 && self.cr1 & ENGC != 0).then_some(GENCALL);
        }
        if self.oar1 & 0x8000 == 0 && self.oar1 & 0xfe == addr {
            return Some(0);
        }
        (self.oar2 & 1 != 0 && self.oar2 & 0xfe == addr).then_some(DUALF)
    }
    // Decide whether to start the next target byte at an SCL-low boundary.
    fn target_ready(&mut self, now: u64) {
        let transmitting = match self.bus.target {
            TargetPhase::NeedTx => true,
            TargetPhase::Bits(Byte::Rx) if self.bus.bit == 0 => false,
            _ => return,
        };
        let stretch = self.cr1 & NOSTRETCH == 0;
        if stretch && (self.sr1 & ADDR != 0 || (!transmitting && self.rx_hold.is_some())) {
            self.bus.scl_low = true;
            return;
        }
        if transmitting {
            if let Some(v) = self.tx.take() {
                self.bus.shift = v;
                self.bus.target = TargetPhase::Bits(Byte::Tx);
                self.sr1 = (self.sr1 & !BTF) | TXE;
                self.bus.sda_low = v & 0x80 == 0;
            } else {
                if self.sr1 & ADDR == 0 {
                    self.sr1 |= TXE;
                }
                self.bus.sda_low = false;
                if stretch {
                    self.bus.scl_low = true;
                    return;
                }
            }
        }
        if self.bus.scl_low {
            // Set up SDA before releasing the stretched clock to the peer.
            self.after(Phase::TargetRelease, now, self.div);
        }
    }
    fn target_edge(&mut self, high: bool, now: u64) {
        match (high, self.bus.target) {
            (true, TargetPhase::NeedTx) => {
                // NOSTRETCH: firmware had until this clock edge to supply DR.
                self.bus.target = TargetPhase::Bits(Byte::Tx);
                self.bus.shift = 0xff;
                self.bus.bit = 1;
                self.sr1 |= OVR;
            }
            (true, TargetPhase::Bits(_)) if self.bus.bit == 8 => {
                // The clock was gated across the falling edge that would
                // have started the ACK cycle. Resynchronise at START/STOP.
                self.sr1 |= BERR;
                self.bus.target = TargetPhase::Idle;
                self.bus.sda_low = false;
            }
            (true, TargetPhase::Bits(byte)) => {
                if byte != Byte::Tx {
                    self.bus.shift = (self.bus.shift << 1) | u8::from(self.lines[1]);
                }
                self.bus.bit += 1;
            }
            (true, TargetPhase::Ack(_)) => self.bus.ack = !self.lines[1],
            (false, TargetPhase::Bits(byte)) if self.bus.bit == 8 => {
                self.bus.target = TargetPhase::Ack(byte);
                self.bus.sda_low = match byte {
                    Byte::Address => {
                        let Some(flags) = self.match_address(self.bus.shift) else {
                            self.bus.target = TargetPhase::Idle;
                            return;
                        };
                        self.bus.addressed = true;
                        self.sr2 = BUSY | flags | if self.bus.shift & 1 != 0 { TRA } else { 0 };
                        true
                    }
                    Byte::Rx => self.cr1 & ACK != 0,
                    Byte::Tx => false,
                };
            }
            (false, TargetPhase::Bits(Byte::Tx)) => {
                self.bus.sda_low = self.bus.shift & (0x80 >> self.bus.bit) == 0
            }
            (false, TargetPhase::Ack(byte)) => {
                self.bus.sda_low = false;
                match byte {
                    Byte::Address => self.sr1 |= ADDR,
                    Byte::Rx => self.received(self.bus.shift),
                    Byte::Tx if !self.bus.ack => {
                        self.sr1 = (self.sr1 & !(TXE | BTF)) | AF;
                        self.tx = None;
                        self.bus.target = TargetPhase::Idle;
                        return;
                    }
                    Byte::Tx => {
                        if self.tx.is_none() {
                            self.sr1 |= BTF;
                        }
                    }
                }
                self.bus.bit = 0;
                self.bus.shift = 0;
                self.bus.target = if self.sr2 & TRA != 0 {
                    TargetPhase::NeedTx
                } else {
                    TargetPhase::Bits(Byte::Rx)
                };
                self.target_ready(now);
            }
            _ => {}
        }
    }
    pub fn input(&mut self, port: u8, level: Option<bool>, now: u64) {
        let Some(line) = self.lines.get_mut(usize::from(port)) else {
            return;
        };
        let level = level.unwrap_or(false);
        if std::mem::replace(line, level) == level || !self.inputs_enabled() {
            return;
        }
        if self.sr2 & MSL != 0 {
            if port == 0 && level {
                self.scl_high(now);
            }
            return;
        }
        if port == 1 && self.lines[0] {
            // After ACK, raising SCL to form STOP/Sr looks like the first
            // data clock. An SDA edge later in the byte is a misplaced
            // bus condition (RM0090, bus error).
            if matches!(self.bus.target, TargetPhase::Bits(_)) && self.bus.bit > 1
                || matches!(self.bus.target, TargetPhase::Ack(_))
            {
                self.sr1 |= BERR;
            }
            if !level {
                self.sr2 = BUSY;
                self.sr1 &= !(TXE | BTF | ADDR);
                self.seen &= !ADDR;
                self.bus.target = TargetPhase::Bits(Byte::Address);
                self.bus.bit = 0;
                self.bus.shift = 0;
                self.bus.addressed = false;
                self.tx = None;
            } else {
                if self.bus.addressed && self.sr2 & TRA == 0 {
                    self.sr1 |= STOPF;
                }
                self.bus.target = TargetPhase::Idle;
                self.bus.addressed = false;
                self.sr2 = 0;
                self.sr1 &= !(TXE | ADDR);
            }
        } else if port == 0 {
            self.target_edge(level, now);
        }
        self.try_start(now);
    }
    fn reg(&self, o: u32) -> u32 {
        match o {
            0 => self.cr1,
            4 => self.cr2,
            8 => self.oar1,
            12 => self.oar2,
            16 => u32::from(self.dr),
            20 => self.sr1,
            24 => self.status2(),
            28 => self.ccr,
            32 => self.trise,
            36 => self.fltr,
            _ => 0,
        }
    }
    fn read_reg(&mut self, o: u32, now: u64) -> u32 {
        let value = self.reg(o);
        match o {
            20 => self.seen = self.sr1 & (ADDR | SB | STOPF),
            24 if self.seen & self.sr1 & ADDR != 0 => {
                self.sr1 &= !ADDR;
                self.seen &= !ADDR;
                if self.sr2 & TRA != 0 {
                    self.sr1 |= TXE;
                }
                if self.sr2 & MSL != 0 {
                    if self.sr2 & TRA == 0 {
                        self.bus.pos_ack = true;
                        self.begin_byte(Byte::Rx, 0, now);
                    } else {
                        self.resume_master(now);
                    }
                } else {
                    self.target_ready(now);
                }
            }
            16 => {
                self.sr1 &= !(RXNE | BTF);
                if let Some(v) = self.rx_hold.take() {
                    self.dr = v;
                    self.sr1 |= RXNE;
                }
                if self.bus.scl_low && self.sr2 & MSL == 0 && self.sr2 & TRA == 0 {
                    self.target_ready(now);
                }
                self.resume_master(now);
            }
            _ => {}
        }
        value
    }
    fn write_reg(&mut self, o: u32, v: u32, now: u64) {
        if self.cr1 == SWRST && o != 0 {
            return;
        }
        match o {
            0 if v & SWRST != 0 => {
                self.reset(now);
                self.cr1 = SWRST;
            }
            0 => {
                if self.seen & STOPF != 0 {
                    self.sr1 &= !STOPF;
                    self.seen &= !STOPF;
                }
                let old = self.cr1;
                self.cr1 = v & 0x3ffb;
                if self.cr1 & PE == 0 {
                    self.bus = Bus::default();
                    self.tx = None;
                    self.rx_hold = None;
                    self.sr1 = 0;
                    self.sr2 = 0;
                    self.seen = 0;
                } else {
                    self.cr1 |= old & (START | STOP);
                    self.try_start(now);
                    self.resume_master(now);
                }
            }
            4 => self.cr2 = v & 0x1f3f,
            8 => self.oar1 = v & 0xc3ff,
            12 => self.oar2 = v & 0xff,
            16 => {
                if self.sr1 & RXNE == 0 {
                    self.dr = v as u8;
                }
                if self.sr1 & SB != 0 {
                    if self.seen & SB != 0 {
                        self.sr1 &= !SB;
                        self.seen &= !SB;
                        self.begin_byte(Byte::Address, v as u8, now);
                    }
                } else if self.sr2 & TRA != 0 {
                    self.tx = Some(v as u8);
                    self.sr1 &= !(TXE | BTF);
                    if self.sr2 & MSL != 0 {
                        self.resume_master(now);
                    } else if self.bus.target == TargetPhase::NeedTx {
                        self.target_ready(now);
                    }
                }
            }
            20 => self.sr1 &= v | !ERRORS,
            28 => self.ccr = v & 0xcfff,
            32 => self.trise = v & 63,
            36 if self.cr1 & PE == 0 => self.fltr = v & 31,
            _ => {}
        }
    }
}
impl MmioDevice for I2cV1 {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x400)?;
        Ok(if self.clock_on {
            access::extract(self.reg(o & !3), o, a.width)
        } else {
            0
        })
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x400)?;
        Ok(if self.clock_on {
            access::extract(self.read_reg(o & !3, a.position), o, a.width)
        } else {
            0
        })
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(o, a, 0x400)?;
        if self.clock_on {
            let aligned = o & !3;
            let mask = access::payload(u32::MAX, o, a.width);
            let value = access::payload(v, o, a.width) | (self.reg(aligned) & !mask);
            self.write_reg(aligned, value, a.position);
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, _: u32, v: Option<u32>, _: Access) -> Option<AccessLimitation> {
        (v.is_some() && !self.clock_on).then_some(AccessLimitation::ClockDisabledWrite)
    }
}
impl Timed for I2cV1 {
    fn next_deadline(&self) -> Option<u64> {
        self.bus.next
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(now) = self.bus.next {
            self.step(now);
        }
        Effects::default()
    }
}
impl Resettable for I2cV1 {
    fn reset(&mut self, _: u64) {
        *self = Self {
            lines: self.lines,
            clock_on: self.clock_on,
            div: self.div,
            ..Self::default()
        };
    }
}

#[cfg(test)]
#[path = "i2c_v1_tests.rs"]
mod tests;
