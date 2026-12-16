//! Shared ESP32-S3 ULP monitor. Both execution engines use the RTC clocks and
//! the scheduler supplies the single shared MMU at a bus edge.
pub(in crate::chip::esp32s3) mod riscv;
use super::rtc_cntl::Rtc;
use icicle_vm::cpu::mem::{perm, Mmu};
type Error = &'static str;
const COCPU_SEL: u32 = 1 << 23;
const DONE_FORCE: u32 = 1 << 24;
const DONE: u32 = 1 << 25;
const SHUT_RESET: u32 = 1 << 22;
// Bit 26 is a write-only strobe. CLKGATE_EN (bit 27) is readable.
const COCPU_RW: u32 = 0x0fff_ffff & !(1 << 26);
const WINDOW: u32 = 512 << 11 | 512;
const SCALE: u64 = 192 * 840; // divisible by every RC_FAST divider, 1..8
#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    Idle,
    Period,
    Startup,
    Fetch,
    Execute(u32),
    Riscv,
}
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct Ulp {
    pub(in crate::chip::esp32s3) rv: riscv::Riscv,
    timer: u32,
    ctrl: u32,
    cocpu: u32,
    sw_irq: bool,
    sw_irq_enabled: bool,
    period: u32,
    phase: Phase,
    left: u64,
    fraction: u64,
    pub(in crate::chip::esp32s3) pc: u16,
    pub(in crate::chip::esp32s3) r: [u16; 4],
    zero: bool,
    overflow: bool,
    stage: u8,
    offset: i16,
    high: bool,
    pub(in crate::chip::esp32s3) sample: Option<u16>,
}
impl Default for Ulp {
    fn default() -> Self {
        Self {
            rv: Default::default(),
            timer: 0,
            ctrl: WINDOW,
            cocpu: 1 << 23 | 40 << 14 | 16 << 7 | 8 << 1,
            sw_irq: false,
            sw_irq_enabled: false,
            period: 200 << 8,
            phase: Phase::Idle,
            left: 0,
            fraction: 0,
            pc: 0,
            r: [0; 4],
            zero: false,
            overflow: false,
            stage: 0,
            offset: 0,
            high: false,
            sample: None,
        }
    }
}
pub(in crate::chip::esp32s3) enum Edge {
    None,
    Fetch(u64),
    Execute(u32),
    Riscv,
}
pub(in crate::chip::esp32s3) enum Effect {
    None,
    Read(u64, u32, u32),
    Write(u64, u32, u32),
    Wake,
}
impl Ulp {
    pub(in crate::chip::esp32s3) fn active(&self) -> bool {
        self.phase != Phase::Idle
    }
    pub(in crate::chip::esp32s3) fn status(&self) -> u32 {
        match self.phase {
            Phase::Idle => 1 << 16,
            Phase::Period => 1 << 15,
            Phase::Startup => 1 << 14,
            _ => 1 << 13,
        }
    }
    pub(in crate::chip::esp32s3) fn read(&self, off: u64) -> Option<u32> {
        Some(match off {
            0xfc => self.timer,
            0x100 => self.ctrl,
            0x104 => self.cocpu,
            0x134 => self.period,
            0x8e4 => 0,
            0x8e8 => u32::from(self.sw_irq) << 7,
            0x8ec => u32::from(self.sw_irq_enabled) << 7,
            0x8f0 => u32::from(self.sw_irq && self.sw_irq_enabled) << 7,
            0x8f4 | 0x90c | 0x910 => 0,
            0x8f8 if self.cocpu & COCPU_SEL == 0 => self.rv.pc & 0x1fff,
            0x8f8 => u32::from(self.pc),
            _ => return None,
        })
    }
    fn reload(&mut self) {
        if self.timer >> 31 != 0 && self.ctrl & (3 << 29) == 0 {
            self.phase = Phase::Period;
            self.left = u64::from(self.period >> 8).max(1);
        } else {
            self.phase = Phase::Idle;
            self.left = 0;
        }
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, off: u64, v: u32) -> Result<(), Error> {
        match off {
            0xfc => {
                let rise = self.timer >> 31 == 0 && v >> 31 != 0;
                let cancel_start = self.cocpu & COCPU_SEL == 0
                    && self.phase == Phase::Startup
                    && self.timer >> 31 != 0
                    && v >> 31 == 0
                    && self.ctrl & (1 << 30) == 0;
                self.timer = v & 0xa00007ff;
                if matches!(self.phase, Phase::Idle | Phase::Period) && (rise || v >> 31 == 0)
                    || cancel_start
                {
                    self.reload()
                }
            }
            0x100 => {
                if v & 0x3fffff != WINDOW {
                    return Err("unsupported ULP auxiliary memory window");
                }
                let force = v >> 30 == 3 && self.ctrl >> 31 == 0;
                self.ctrl = v & 0xf03fffff;
                if v & (1 << 22) != 0 {
                    self.offset = 0;
                    self.high = false;
                }
                if v & (1 << 29) != 0 {
                    self.phase = Phase::Idle;
                    self.left = 0;
                    self.rv = Default::default();
                    self.pc = 0;
                    self.r = [0; 4];
                    self.stage = 0;
                    self.high = false;
                    self.offset = 0;
                    self.zero = false;
                    self.overflow = false;
                    self.fraction = 0;
                    self.sample = None;
                } else if force && matches!(self.phase, Phase::Idle | Phase::Period) {
                    self.phase = Phase::Startup;
                    self.left = 1;
                } else if self.phase == Phase::Period && v & (1 << 30) != 0 {
                    self.reload();
                }
            }
            0x104 => {
                let switched = (v ^ self.cocpu) & COCPU_SEL != 0;
                self.sw_irq |= v & (1 << 26) != 0;
                self.cocpu = v & COCPU_RW;
                if self.phase == Phase::Riscv
                    && self.cocpu & (COCPU_SEL | DONE_FORCE | DONE) == DONE_FORCE | DONE
                {
                    if v & SHUT_RESET != 0 {
                        self.rv = Default::default();
                    }
                    self.reload();
                } else if switched
                    && matches!(self.phase, Phase::Fetch | Phase::Execute(_) | Phase::Riscv)
                {
                    self.sample = None;
                    self.phase = Phase::Startup;
                    self.left = 1;
                }
                // During Period/Startup the monitor samples SEL only at launch (IDF-4510).
            }
            0x134 => self.period = v & 0xffffff00,
            0x8ec if v & !(1 << 7) == 0 => self.sw_irq_enabled = v != 0,
            0x90c => self.sw_irq_enabled |= v & (1 << 7) != 0,
            0x910 => self.sw_irq_enabled &= v & (1 << 7) == 0,
            0x8f4 => self.sw_irq &= v & (1 << 7) == 0,
            0x8e4 if v & !(1 << 25) == 0 => (),
            _ => return Err("unsupported ULP control register"),
        }
        Ok(())
    }
    fn rate(clk: u32) -> u64 {
        if clk & (1 << 29) == 0 {
            8 * 840
        } else if clk & (1 << 25 | 1 << 6) != 0 {
            0
        } else {
            7 * 840 / (1 + u64::from(clk >> 12 & 7))
        }
    }
    pub(in crate::chip::esp32s3) fn distance(&self, rtc: &Rtc) -> Option<u64> {
        match self.phase {
            Phase::Idle => None,
            Phase::Period | Phase::Startup => Some(rtc.slow_quanta(self.left)),
            _ => {
                let rate = Self::rate(rtc.ulp_clk());
                (rate != 0).then(|| (self.left * SCALE - self.fraction).div_ceil(rate))
            }
        }
    }
    pub(in crate::chip::esp32s3) fn advance(
        &mut self,
        q: u64,
        edges: u64,
        clk: u32,
        wait: u32,
    ) -> Edge {
        match self.phase {
            Phase::Idle => return Edge::None,
            Phase::Period | Phase::Startup => {
                self.left -= edges;
                if self.left == 0 {
                    if self.phase == Phase::Period && wait != 0 {
                        self.phase = Phase::Startup;
                        self.left = u64::from(wait);
                    } else if self.cocpu & COCPU_SEL == 0 {
                        if self.cocpu & SHUT_RESET != 0 {
                            self.rv = Default::default();
                        }
                        self.rv.pc = 0;
                        self.fraction = 0;
                        self.phase = Phase::Riscv;
                        self.left = 1;
                    } else {
                        self.pc = (self.timer & 2047) as u16;
                        self.r = [0; 4];
                        self.zero = false;
                        self.overflow = false;
                        self.stage = 0;
                        self.fraction = 0;
                        self.phase = Phase::Fetch;
                        self.left = 4;
                    }
                }
            }
            p => {
                let elapsed = self.fraction + q * Self::rate(clk);
                self.left -= elapsed / SCALE;
                self.fraction = elapsed % SCALE;
                if self.left == 0 {
                    return match p {
                        Phase::Riscv => {
                            self.left = 1;
                            Edge::Riscv
                        }
                        Phase::Fetch => Edge::Fetch(addr(self.pc)),
                        Phase::Execute(w) => Edge::Execute(w),
                        _ => unreachable!(),
                    };
                }
            }
        }
        Edge::None
    }
    pub(in crate::chip::esp32s3) fn trap(&mut self) {
        self.reload();
    }
    fn encoding(w: u32) -> bool {
        let sub = w >> 26 & 3;
        let sel = w >> 21 & 15;
        match w >> 28 {
            1 | 2 => w >> 8 & 3 < 3 && w >> 18 & 31 <= w >> 23 & 31,
            4 => w & 0x0fff0000 == 0,
            5 => w & 0x0fffff80 == 0 && (1..=10).contains(&(w >> 2 & 15)),
            6 => matches!(w >> 25 & 7, 1 | 3 | 4) && w & 0x01e00200 == 0 && w >> 7 & 3 != 2,
            7 => {
                w & (1 << 25) == 0
                    && match sub {
                        0 => sel <= 6 && w & 0x001fffc0 == 0,
                        1 => sel <= 6 && w & (1 << 20) == 0,
                        2 => sel <= 2 && w & 0x001ff00f == 0,
                        _ => false,
                    }
            }
            8 => match sub {
                0 => w >> 16 & 3 < 3,
                1 => w >> 22 & 7 < 3,
                2 => true,
                _ => false,
            },
            9 => w == 0x90000001,
            10 => w & 0x0fff0000 == 0,
            11 => w == 0xb0000000,
            13 => w & 0x07e003f0 == 0,
            _ => false,
        }
    }
    pub(in crate::chip::esp32s3) fn fetched(
        &mut self,
        w: u32,
        conversion: Option<(u64, u16)>,
    ) -> Result<(), Error> {
        if !Self::encoding(w) {
            return Err("illegal S3 ULP instruction encoding");
        }
        self.left = match w >> 28 {
            1 => 8,
            2 | 6 | 13 => 4,
            7..=9 | 11 => 2,
            4 => 2 + u64::from(w & 65535),
            5 | 10 => {
                let (cycles, v) = conversion.ok_or("unavailable ULP conversion")?;
                self.sample = Some(v);
                cycles
            }
            _ => return Err("illegal S3 ULP opcode"),
        };
        self.phase = Phase::Execute(w);
        Ok(())
    }
    pub(in crate::chip::esp32s3) fn execute(
        &mut self,
        w: u32,
        m: &mut Mmu,
    ) -> Result<Effect, Error> {
        if !Self::encoding(w) {
            return Err("illegal S3 ULP instruction encoding");
        }
        let pc = self.pc;
        let mut next = pc.wrapping_add(1) & 2047;
        let op = w >> 28;
        let d = (w & 3) as usize;
        let a = self.r[(w >> 2 & 3) as usize];
        let imm = (w >> 4) as u16;
        let sub = w >> 26 & 3;
        let sel = w >> 21 & 15;
        let off = ((w << 11) as i32 >> 21) as i16;
        let mut effect = Effect::None;
        match op {
            1 | 2 => {
                let lo = w >> 18 & 31;
                let hi = w >> 23 & 31;
                if hi < lo || w >> 8 & 3 == 3 {
                    return Err("invalid ULP peripheral field");
                }
                let base = 0x60008000 + 4 * u64::from(w & 1023);
                let mask = (u32::MAX >> (31 - (hi - lo))) << lo;
                effect = if op == 1 {
                    Effect::Write(base, mask, ((w >> 10 & 255) << lo) & mask)
                } else {
                    Effect::Read(base, mask, lo)
                };
            }
            4 => (),
            5 | 10 => self.r[d] = self.sample.take().ok_or("missing ULP conversion")?,
            6 | 13 => {
                let store = w >> 25 & 7;
                if op == 6 && store == 3 {
                    self.offset = off;
                    self.high = false;
                } else {
                    let auto = op == 6 && store == 1;
                    let p = i32::from(a) + i32::from(if auto { self.offset } else { off });
                    if !(0..2048).contains(&p) {
                        return Err("ULP data address outside RTC_SLOW_MEM");
                    }
                    let base = addr(p as u16);
                    if op == 13 {
                        self.r[d] = m
                            .read_u16(base + u64::from(w >> 27 & 1) * 2, perm::READ)
                            .map_err(|_| "ULP load fault")?
                    } else {
                        if !matches!(store, 1 | 4) {
                            return Err("invalid ULP store subopcode");
                        }
                        let way = w >> 7 & 3;
                        let label = w >> 4 & 3;
                        let high = if auto { self.high } else { w & 64 != 0 };
                        match way {
                            0 => m.write_u32(
                                base,
                                u32::from(pc) << 21 | label << 16 | u32::from(self.r[d]),
                                perm::WRITE,
                            ),
                            1 | 3 => m.write_u16(
                                base + 2 * u64::from(high),
                                if way == 3 {
                                    self.r[d]
                                } else {
                                    (label as u16) << 14 | self.r[d] & 0x3fff
                                },
                                perm::WRITE,
                            ),
                            _ => return Err("invalid ULP store way"),
                        }
                        .map_err(|_| "ULP store fault")?;
                        if auto {
                            if way == 0 || high {
                                self.offset += 1;
                            }
                            self.high = way != 0 && !high;
                        }
                    }
                }
            }
            7 if sub < 2 => {
                let b = if sub == 1 {
                    imm
                } else {
                    self.r[(w >> 4 & 3) as usize]
                };
                let result = match sel {
                    0 => {
                        let (n, c) = a.overflowing_add(b);
                        self.overflow = c;
                        n
                    }
                    1 => {
                        let (n, c) = a.overflowing_sub(b);
                        self.overflow = c;
                        n
                    }
                    2 => a & b,
                    3 => a | b,
                    4 => {
                        if sub == 1 {
                            b
                        } else {
                            a
                        }
                    }
                    5 if b < 16 => a << b,
                    6 if b < 16 => a >> b,
                    _ => return Err("invalid ULP ALU operation"),
                };
                self.r[d] = result;
                self.zero = result == 0;
            }
            7 if sub == 2 => {
                self.stage = match sel {
                    0 => self.stage.wrapping_add(imm as u8),
                    1 => self.stage.wrapping_sub(imm as u8),
                    2 => 0,
                    _ => return Err("invalid ULP stage operation"),
                }
            }
            8 if sub == 1 => {
                let take = match w >> 22 & 7 {
                    0 => true,
                    1 => self.zero,
                    2 => self.overflow,
                    _ => return Err("invalid ULP jump condition"),
                };
                if take {
                    let target = if w & (1 << 21) != 0 {
                        self.r[d]
                    } else {
                        (w >> 2 & 2047) as u16
                    };
                    if target >= 2048 {
                        return Err("ULP jump outside RTC_SLOW_MEM");
                    }
                    next = target;
                }
            }
            8 if matches!(sub, 0 | 2) => {
                let lhs = if sub == 0 {
                    self.r[0]
                } else {
                    u16::from(self.stage)
                };
                let rhs = w as u16;
                let take = match (sub, w >> 16 & 3) {
                    (_, 0) => lhs < rhs,
                    (0, 1) => lhs > rhs,
                    (0, 2) => lhs == rhs,
                    (2, 1) => lhs >= rhs,
                    (2, 2 | 3) => lhs <= rhs,
                    _ => return Err("invalid ULP relative condition"),
                };
                if take {
                    let delta = (w >> 18 & 127) as i32;
                    let dst = i32::from(pc) + if w & (1 << 25) != 0 { -delta } else { delta };
                    if !(0..2048).contains(&dst) {
                        return Err("ULP branch outside RTC_SLOW_MEM");
                    }
                    next = dst as u16;
                }
            }
            9 if w == 0x90000001 => effect = Effect::Wake,
            11 if w == 0xb0000000 => {
                self.reload();
                return Ok(effect);
            }
            _ => return Err("illegal S3 ULP instruction"),
        }
        self.pc = next;
        self.phase = Phase::Fetch;
        self.left = if op == 8 { 2 } else { 4 };
        Ok(effect)
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt(&mut self, n: usize) {
        match n {
            0 => self.fraction = SCALE,
            1 => self.pc = 2048,
            2 => self.ctrl = 0,
            3 => self.left = 1,
            4 => self.timer = 1 << 30,
            5 => self.period = 1,
            6 => self.sample = Some(0),
            7 => self.cocpu |= 1 << 26,
            10 | 11 => self.rv.corrupt(n == 10),
            8 => self.phase = Phase::Execute(0xf0000000),
            _ => unreachable!(),
        }
    }
    pub(in crate::chip::esp32s3) fn valid(&self) -> bool {
        self.ctrl & 0x3fffff == WINDOW
            && self.ctrl & !0xf03fffff == 0
            && self.timer & !0xa00007ff == 0
            && self.period & 255 == 0
            && self.cocpu & !COCPU_RW == 0
            && self.rv.valid()
            && self.pc < 2048
            && self.fraction < SCALE
            && (!self.active() || self.ctrl & (1 << 29) == 0)
            && self.sample.is_some()
                == matches!(self.phase,Phase::Execute(w) if matches!(w>>28,5|10))
            && match self.phase {
                Phase::Idle => self.left == 0,
                Phase::Period => self.timer >> 31 != 0 && (1..=0xffffff).contains(&self.left),
                Phase::Startup => (1..=511).contains(&self.left),
                Phase::Riscv => self.left == 1 && self.cocpu & COCPU_SEL == 0,
                Phase::Fetch => self.cocpu & COCPU_SEL != 0 && (1..=4).contains(&self.left),
                Phase::Execute(w) => {
                    self.cocpu & COCPU_SEL != 0
                        && Self::encoding(w)
                        && self.left > 0
                        && self.left
                            <= match w >> 28 {
                                1 => 8,
                                2 | 6 | 13 => 4,
                                7..=9 | 11 => 2,
                                4 => 2 + u64::from(w & 65535),
                                5 => 196652,
                                10 => 17200,
                                _ => 0,
                            }
                }
            }
    }
}
fn addr(n: u16) -> u64 {
    u64::from(crate::chip::esp32s3::RTC_SLOW) + 4 * u64::from(n)
}
