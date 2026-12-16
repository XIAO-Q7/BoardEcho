//! External media, kept separate from RAM-ELF initialization. No ROM callbacks or
//! host partition selection. SPI1 register and transaction decoding.
use super::nor::{Nor, NorProfile, Operation};
use super::psram::Bounds;
use icicle_vm::cpu::mem::{perm, Mapping, Mmu};
#[cfg(test)]
use std::rc::Rc;
pub(in crate::chip::esp32s3) const ROM: u32 = 0x40000000;
pub(in crate::chip::esp32s3) const RESET: u32 = ROM + 0x400;
pub(in crate::chip::esp32s3) const ROM_SIZE: usize = 0x60000;
pub(in crate::chip::esp32s3) const SPI1: u64 = 0x60002000;
const QIO_READ: u32 = (1 << 24) | (1 << 13); // FREAD_QIO and FASTRD_MODE
const READ: u32 = 1 << 31;
const RDID: u32 = 1 << 28;
const RDSR: u32 = 1 << 27;
const POWER_DOWN: u32 = 1 << 21;
const RELEASE: u32 = 1 << 20;
const USR: u32 = 1 << 18;
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
pub(in crate::chip::esp32s3) struct FlashPort {
    pub(in crate::chip::esp32s3) nor: Nor,
    pub(in crate::chip::esp32s3) ace: super::flash_ace::Ace,
    pub(in crate::chip::esp32s3) psram: Option<Box<super::psram::Psram>>,
    pub(in crate::chip::esp32s3) sram_ace: super::flash_ace::Ace,
    addr: u32,
    ctrl: [u32; 5],
    misc: u32,
    ddr: u32,
    suspend_delays: u32,
    user1: u32,
    user2: u32,
    dout: u32,
    din: u32,
    words: [u32; 16],
    status: u32,
    force_clock: bool,
    addr_mode: u32,
    wait_cmd: u32,
    suspend_cmd: u32,
    sampling: super::spi0::Sampling,
}
impl FlashPort {
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn new(medium: Rc<[u8]>) -> Self {
        Self::attach(Nor::new(medium, NorProfile::Ro))
    }
    pub(in crate::chip::esp32s3) fn attach(nor: Nor) -> Self {
        Self {
            nor,
            psram: None,
            sram_ace: Default::default(),
            ace: Default::default(),
            addr: 0,
            // SPI1 (not SPI0) POR values: Espressif esp32s3.svd.
            ctrl: [0x002c_a000, 0xffc, 0, 0x0003_0103, 1 << 31],
            misc: 2,
            ddr: 0x20,
            suspend_delays: 0,
            user1: (23 << 26) | 7,
            user2: 7 << 28,
            dout: 0,
            din: 0,
            words: [0; 16],
            status: 0,
            force_clock: true,
            addr_mode: 0,
            wait_cmd: 0x14,
            suspend_cmd: 0xeaf4,
            sampling: Default::default(),
        }
    }
    fn capacity_id(&self) -> u32 {
        match self.nor.base.len() {
            0x40_0000 => 0x16,
            0x80_0000 => 0x17,
            0x100_0000 => 0x18,
            _ => 0x15,
        }
    }
    fn jedec_id(&self) -> u32 {
        self.capacity_id() << 16 | 0x40ef
    }
    fn read_words(&mut self, addr: usize, n: usize) -> bool {
        self.read_burst(addr, n, 0, 0)
    }
    fn read_burst(&mut self, addr: usize, n: usize, wrap: u8, fifo: usize) -> bool {
        let mask = if wrap == 0 {
            usize::MAX
        } else {
            usize::from(wrap) - 1
        };
        let byte_addr = |i: usize| (addr & !mask) | (addr.wrapping_add(i) & mask);
        if n == 0
            || n > 4 * (self.words.len() - fifo)
            || self.nor.deadline().is_some()
            || addr >= self.nor.base.len()
            || !(0..n).all(|i| {
                byte_addr(i) < self.nor.base.len() && self.ace.allows(byte_addr(i) as u64, 6)
            })
        {
            return false;
        }
        for i in 0..n {
            let b = self.nor.byte(byte_addr(i)).unwrap();
            let shift = 8 * (i % 4);
            let w = &mut self.words[fifo + i / 4];
            *w = (*w & !(255 << shift)) | (u32::from(b) << shift)
        }
        true
    }
    pub(in crate::chip::esp32s3) fn reset(&mut self) {
        // A controller reset has no electrical connection to NOR power.
        let empty = Nor::new(std::rc::Rc::from([]), self.nor.profile);
        let nor = std::mem::replace(&mut self.nor, empty);
        let ace = self.ace.clone();
        let mut psram = self.psram.take();
        if let Some(p) = &mut psram {
            p.lines.clear();
        }
        let sram_ace = self.sram_ace.clone();
        *self = Self::attach(nor);
        self.psram = psram;
        self.sram_ace = sram_ace;
        self.ace = ace;
    }
    pub(in crate::chip::esp32s3) fn byte(&self, offset: usize) -> Option<u8> {
        self.nor.byte(offset)
    }
    pub(in crate::chip::esp32s3) fn awake(&self) -> bool {
        !self.nor.state.asleep && self.nor.deadline().is_none()
    }
    fn opcode(&self, v: u32) -> Option<u8> {
        Some(match v {
            0x40000000 => 6,
            0x20000000 => 4,
            RDSR => 5,
            0x02000000 => 2,
            0x01000000 => 0x20,
            0x00800000 => 0x52,
            0x00400000 => 0xc7,
            USR | 0x60000 => self.user2 as u8,
            _ => return None,
        })
    }
    pub(in crate::chip::esp32s3) fn ro_error(&self, v: u32) -> Option<&'static str> {
        if self.misc & 3 != 2 || self.nor.profile != NorProfile::Ro {
            return None;
        }
        Some(match self.opcode(v)? {
            2 => "PP 02: read-only NOR",
            0x20 => "SE 20: read-only NOR",
            0x52 => "BE32 52: read-only NOR",
            0xd8 => "BE64 d8: read-only NOR",
            0xc7 => "CE c7: read-only NOR",
            _ => return None,
        })
    }
    fn cs1(&mut self, v: u32, connected: bool, bounds: Bounds) -> bool {
        if v != USR || self.ctrl[4] >> 31 != 1 || !matches!(self.user2 >> 28, 7 | 15) {
            return false;
        }
        let phases = self.ctrl[4] >> 27 & 15;
        if phases & 2 != 0 && self.din >= 512 || phases & 1 != 0 && self.dout >= 512 {
            return false;
        }
        let op = self.user2 as u8;
        let quad = self.ctrl[0] & (1 << 8) != 0;
        let oct =
            self.user2 >> 28 == 15 && self.ctrl[0] & 0x3f0 == 0x270 && self.ddr & 0x0200_001d == 1;
        let sdr = self.user2 >> 28 == 7 && self.ctrl[0] & 0x2f0 == 0 && self.ddr & 1 == 0;
        if !oct && !sdr {
            return false;
        }
        // With no matching device on CS1 the controller still completes its
        // transaction; undriven input bits read high and writes disappear.
        let Some(p) = self
            .psram
            .as_mut()
            .filter(|p| connected && p.profile.is_octal() == oct)
        else {
            if phases & 2 != 0 {
                for bit in 0..=self.din {
                    self.words[(bit / 32) as usize] |= 1 << (bit % 32);
                }
            }
            return true;
        };

        let addr = self.addr as usize;
        if oct {
            if self.user1 >> 26 != 31 || self.addr_mode & 2 == 0 {
                return false;
            }
            let (read, reg) = match (self.user2 as u16, phases) {
                (0x4040, 14) => (true, true),
                (0xc0c0, 9) => (false, true),
                (0, 14) => (true, false),
                (0x8080, 13) => (false, false),
                _ => return false,
            };
            let bits = 1 + if read { self.din } else { self.dout };
            let n = bits as usize / 8;
            if !bits.is_multiple_of(8) {
                return false;
            }
            if reg {
                // APS6408L figure 12: repeat D0,D1. The next implemented
                // register after MR4 is MR8, and after MR8 it is MR0.
                let next = match addr {
                    0..=3 => addr + 1,
                    4 => 8,
                    8 => 0,
                    _ => return false,
                };
                if read {
                    // APS6408L table 6: registers return data after LC even
                    // in fixed-latency array mode. With VAR_DUMMY the first
                    // DQS edge starts reception within the programmed window.
                    let Some(late) = p
                        .dummy_field(true, true)
                        .and_then(|lc| (self.user1 & 63).checked_sub(lc))
                    else {
                        return false;
                    };
                    let skip = if self.ddr & 2 != 0 { 0 } else { late as usize };
                    for i in 0..n {
                        let shift = 8 * (i % 4);
                        let word = &mut self.words[i / 4];
                        *word = (*word & !(255 << shift))
                            | (u32::from(p.mr(if (i + skip) % 2 == 0 { addr } else { next }))
                                << shift);
                    }
                } else {
                    if n != 2 {
                        return false;
                    }
                    p.write_mr(addr, self.words[0] as u8);
                }
                return true;
            }
            let Some(latency) = p.dummy_field(read, false) else {
                return false;
            };
            let Some(late) = (self.user1 & 63).checked_sub(latency) else {
                return false;
            };
            if addr & 1 != 0 || !read && (n < 2 || late != 0) {
                return false;
            }
            // In fixed sampling mode the ROM also tries extra dummy edges.
            // On a zero-delay bus, sampling late skips one octet per DTR edge.
            return self.cs1_data(addr, n, read, late as usize, bounds);
        }
        match (op, phases) {
            (0xf5, 0) if quad => {
                p.qpi = false;
            }
            (0x66, 0) if !quad && !p.qpi => {
                p.reset_enabled = true;
                return true;
            }
            (0x99, 0) if !quad && !p.qpi && p.reset_enabled => {
                p.qpi = false;
            }
            (0x35, 0) if !quad && !p.qpi => {
                p.qpi = true;
            }
            (0x9f, 10)
                if !quad && !p.qpi && self.user1 >> 26 == 23 && addr == 0 && self.din == 23 =>
            {
                self.words[0] = (self.words[0] & 0xff000000) | p.profile.quad_rdid();
            }
            (0xeb, 14) | (0x38, 9) if quad && p.qpi && self.user1 >> 26 == 23 => {
                let read = op == 0xeb;
                let bits = 1 + if read { self.din } else { self.dout };
                let n = bits as usize / 8;
                if !bits.is_multiple_of(8)
                    || read && (self.user1 & 63 != 5 || self.ctrl[0] & (1 << 24) == 0)
                    || !read && self.ctrl[4] & (1 << 15) == 0
                {
                    return false;
                }
                return self.cs1_data(addr, n, read, 0, bounds);
            }
            _ => return false,
        }
        p.reset_enabled = false;
        true
    }
    fn cs1_data(&mut self, addr: usize, n: usize, read: bool, skip: usize, bounds: Bounds) -> bool {
        let p = self.psram.as_mut().unwrap();
        let region = bounds.region(&self.sram_ace);
        if !(0..n).all(|i| {
            if !addr.checked_add(i).is_some_and(|pa| region.contains(pa, 1)) {
                return false;
            }
            let a = p.burst_addr(addr, i + skip);
            region.contains(a, 1) && region.ace.allows(a as u64, if read { 6 } else { 7 })
        }) {
            return false;
        }
        let mut bytes = [0; 64];
        for (i, b) in bytes[..n].iter_mut().enumerate() {
            let shift = 8 * (i % 4);
            let w = &mut self.words[i / 4];
            if read {
                *w = (*w & !(255 << shift))
                    | (u32::from(p.byte(p.burst_addr(addr, i + skip))) << shift);
            } else {
                *b = (*w >> shift) as u8;
            }
        }
        if !read {
            p.store_burst(addr, &bytes[..n]);
        }
        true
    }
    fn cmd(&mut self, v: u32, now: u64, connected: bool, bounds: Bounds) -> bool {
        match self.misc & 3 {
            1 => return self.cs1(v, connected, bounds),
            2 => (),
            _ => return false,
        }
        let user = matches!(v, USR | 0x60000);
        let phases = self.ctrl[4] >> 27 & 15;
        if self.ddr & 1 != 0
            || self.ro_error(v).is_some()
            || user && (self.ctrl[4] & (1 << 31) == 0 || self.user2 >> 28 != 7)
            || user && self.ctrl[0] & 0x3f0 != 0
            || self.nor.state.asleep && v != RELEASE && !(user && self.user2 as u8 == 0xab)
        {
            return false;
        }
        let busy = self.nor.deadline().is_some();
        if let Some(op) = self.opcode(v) {
            // W25Q128 Set Burst with Wrap (77h): single-lane opcode,
            // 24 don't-care bits and W7..W0 on four lanes. W4 disables
            // wrapping, otherwise W6:5 select the EBh burst length.
            if v == USR
                && op == 0x77
                && phases == 9
                && self.ctrl[4] & 0xf000 == 1 << 15
                && self.user1 >> 26 == 23
                && self.dout == 7
                && !busy
            {
                if self.nor.status() & 0x200 != 0 {
                    let control = self.words[if self.ctrl[4] & (1 << 25) == 0 { 0 } else { 8 }];
                    self.nor.state.wrap_len = if control & 0x10 != 0 {
                        0
                    } else {
                        8 << ((control >> 5) & 3)
                    };
                }
                return true;
            }
            if user && self.ctrl[4] & 0xf000 != 0 && phases & 1 != 0 {
                return false;
            }
            if v == 0x60000 && !matches!(op, 2 | 0x20 | 0x52 | 0xd8 | 0xc7) {
                return false;
            }
            match op {
                0xab if v == USR && !busy => {
                    match phases {
                        0 => (),
                        6 if self.user1 & 63 == 23 && self.din == 7 => {
                            self.words[0] = (self.words[0] & !255) | (self.capacity_id() - 1);
                        }
                        10 if self.user1 >> 26 == 23 && self.din == 7 => {
                            self.words[0] = (self.words[0] & !255) | (self.capacity_id() - 1);
                        }
                        _ => return false,
                    }
                    self.nor.state.asleep = false;
                    return true;
                }
                1 if user && phases == 1 && matches!(self.dout, 7 | 15) => {
                    if !busy && self.nor.state.sr & 2 != 0 {
                        let mask = if self.dout == 7 { 0xfc } else { 0x42fc };
                        self.nor.state.sr =
                            (self.nor.state.sr & !(mask | 2)) | (self.words[0] as u16 & mask)
                    }
                    return true;
                }
                4 | 6 if !user || phases == 0 => {
                    if !busy {
                        self.nor.state.sr = (self.nor.state.sr & !2) | (u16::from(op == 6) * 2);
                    }
                    return true;
                }
                5 | 0x35 if !user || phases == 2 && self.din == 7 => {
                    let byte = u32::from((self.nor.status() >> if op == 5 { 0 } else { 8 }) as u8);
                    if user {
                        self.words[0] = (self.words[0] & !255) | byte;
                    } else {
                        self.status = (self.status & 0xff0000) | byte;
                    }
                    return true;
                }
                2 | 0x20 | 0x52 | 0xd8 | 0xc7 => {
                    let mut addr = self.addr as usize;
                    let mut prefix = 0;
                    if user && op != 0xc7 {
                        // The flash sees one serial stream. Address bytes can
                        // be split between the SPI address and MOSI phases.
                        let bits = if phases & 8 != 0 {
                            1 + (self.user1 >> 26)
                        } else {
                            0
                        };
                        if bits > 24 || bits % 8 != 0 || phases & 6 != 0 {
                            return false;
                        }
                        prefix = (3 - bits / 8) as usize;
                        let bytes = if phases & 1 != 0 && self.dout % 8 == 7 {
                            ((self.dout + 1) / 8) as usize
                        } else {
                            0
                        };
                        if op == 2 && (bytes <= prefix || bytes > 64)
                            || op != 2 && (bytes != prefix || (phases & 1 != 0) != (prefix != 0))
                        {
                            return false;
                        }
                        addr &= (1usize << bits) - 1;
                        for b in self.words[0].to_le_bytes().iter().take(prefix) {
                            addr = (addr << 8) | usize::from(*b);
                        }
                    } else if user && phases != 0 {
                        return false;
                    } else if !user {
                        addr &= 0xffffff;
                    }
                    let operation = if op == 2 {
                        if user && self.dout % 8 != 7 {
                            return false;
                        }
                        let n = if user {
                            (self.dout + 1) / 8
                        } else {
                            self.addr >> 24
                        } as usize;
                        if !(1..=64).contains(&n) {
                            return false;
                        }
                        Operation::Program {
                            addr,
                            data: self
                                .words
                                .iter()
                                .flat_map(|w| w.to_le_bytes())
                                .take(n)
                                .skip(prefix)
                                .collect(),
                        }
                    } else {
                        let size = match op {
                            0x20 => 4096,
                            0x52 => 32768,
                            0xd8 => 65536,
                            _ => self.nor.base.len(),
                        };
                        Operation::Erase {
                            start: if op == 0xc7 { 0 } else { addr & !(size - 1) },
                            size,
                        }
                    };
                    return self.nor.issue(now, operation, &self.ace);
                }
                _ => (),
            }
        }
        if busy {
            return false;
        }
        match v {
            RELEASE => {
                self.nor.state.asleep = false;
                if self.ctrl[0] & (1 << 15) != 0 {
                    self.status = (self.status & 0xff_0000) | (self.capacity_id() - 1);
                }
                true
            }
            POWER_DOWN => {
                self.nor.state.asleep = true;
                true
            }
            _ if self.nor.state.asleep => false,
            RDID => {
                self.words[0] = self.jedec_id();
                true
            }
            READ => {
                let n = (self.addr >> 24) as usize;
                let wrap = if self.ctrl[0] & QIO_READ == QIO_READ {
                    self.nor.state.wrap_len
                } else {
                    0
                };
                self.read_burst((self.addr & 0xffffff) as usize, n, wrap, 0)
            }
            USR if self.ctrl[4] & (1 << 31) != 0 && ((self.user2 >> 28) & 15) == 7 => {
                let op = self.user2 as u8;
                let phases = self.ctrl[4] >> 27 & 15;
                if phases == 0 {
                    return op == 0x7a;
                } // Idle resume, nothing suspended.
                if self.ctrl[4] & (1 << 28) == 0 || self.din % 8 != 7 {
                    return false;
                }
                let n = ((self.din + 1) / 8) as usize;
                match self.user2 & 255 {
                    // Winbond vendor parameter header (JESD216, SFDP byte 0x10).
                    0x5a if phases == 14
                        && self.user1 & 63 == 7
                        && self.user1 >> 26 == 23
                        && self.addr == 0x10
                        && n == 1 =>
                    {
                        self.words[0] = (self.words[0] & !255) | 0xef;
                        true
                    }
                    0x03 | 0x0b
                        if (op == 3 && phases == 10
                            || op == 11 && phases == 14 && self.user1 & 63 == 7)
                            && (self.user1 >> 26) == 23 =>
                    {
                        self.read_words(self.addr as usize, n)
                    }
                    0x9f if phases == 2 && n == 3 => {
                        self.words[0] = (self.words[0] & 0xff000000) | self.jedec_id();
                        true
                    }
                    0x3b if phases == 14
                        && self.user1 >> 26 == 23
                        && self.user1 & 63 == 7
                        && self.ctrl[0] & 0x6000 == 0x6000 =>
                    {
                        self.read_words(self.addr as usize, n)
                    }
                    0xeb if phases == 14
                        && self.user1 >> 26 == 23
                        && self.user1 & 63 == 5
                        && self.ctrl[0] & QIO_READ == QIO_READ
                        && self.nor.status() & 0x200 != 0 =>
                    {
                        let fifo = if self.ctrl[4] & (1 << 24) == 0 { 0 } else { 8 };
                        self.read_burst(self.addr as usize, n, self.nor.state.wrap_len, fifo)
                    }
                    0xbb if phases == 14
                        && self.user1 >> 26 == 23
                        && self.user1 & 63 == 3
                        && self.ctrl[0] & 0x008c0008 == 0x008c0008 =>
                    {
                        self.read_words(self.addr as usize, n)
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }
    pub(in crate::chip::esp32s3) fn read_reg(&self, off: u64) -> Option<u32> {
        Some(match off {
            // Commands complete during the issuing MMIO write; there is no
            // partially transferred byte at a subsequent register read.
            0 | 0x54 => 0,
            4 => self.addr,
            8..=0x18 => self.ctrl[((off - 8) / 4) as usize],
            0x1c => self.user1,
            0x20 => self.user2,
            0x24 => self.dout,
            0x28 => self.din,
            0x2c => self.status,
            0x34 => self.misc,
            0x98 => self.wait_cmd,
            0x9c => 0,
            0xa0 => self.suspend_cmd,
            0x3c => self.addr_mode,
            0xe8 => self.force_clock.into(),
            0xe0 => self.ddr,
            0xa4 => self.suspend_delays, // No automatic suspend in either profile.
            0x58..=0x94 => self.words[((off - 0x58) / 4) as usize],
            _ => return self.sampling.read(off),
        })
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn write_reg(&mut self, off: u64, v: u32) -> bool {
        self.write_at(off, v, 0)
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn write_at(&mut self, off: u64, v: u32, now: u64) -> bool {
        self.write_connected(
            off,
            v,
            now,
            true,
            Bounds::new(
                self.psram.as_ref().map_or(0, |p| p.profile.capacity()),
                0xb084,
                2 << 20,
            ),
        )
    }
    pub(in crate::chip::esp32s3) fn write_connected(
        &mut self,
        off: u64,
        v: u32,
        now: u64,
        connected: bool,
        bounds: Bounds,
    ) -> bool {
        match off {
            0 => {
                let ok = self.cmd(v, now, connected, bounds);
                if !ok {
                    eprintln!("SPI1 unsupported cmd={v:#x} CTRL={:#x} DDR={:#x} USER={:#x} USER1={:#x} USER2={:#x} ADDR={:#x} DIN={} DOUT={} MISC={:#x}",self.ctrl[0],self.ddr,self.ctrl[4],self.user1,self.user2,self.addr,self.din,self.dout,self.misc)
                }
                return ok;
            }
            4 => self.addr = v,
            8..=0x18 => self.ctrl[((off - 8) / 4) as usize] = v,
            0x1c => self.user1 = v,
            0x20 => self.user2 = v,
            0x24 => self.dout = v & 1023,
            0x28 => self.din = v & 1023,
            // The controller's status/result latch is R/W. Setting it does
            // not change the attached NOR; a later RDSR replaces STATUS only.
            0x2c => self.status = v & 0xff_ffff,
            0x34 if v & 0xe00 == 0 => self.misc = v & 3,
            0x98 if v & 1 == 0 => self.wait_cmd = v & 0xfffe,
            0x9c if v == 0 => (),
            0xa0 if v & 1 == 0 => self.suspend_cmd = v & 0x1fffe,
            0x3c if v & !2 == 0 => self.addr_mode = v, // ROM selects four address bytes for OPI
            0xe8 => self.force_clock = v & 1 != 0,
            0xe0 if v & 0x0200_0000 == 0 => self.ddr = v & 0x7f7f_cfff,
            0xa4 if v & 1 == 0 => self.suspend_delays = v & 0x7c,
            0x58..=0x94 => self.words[((off - 0x58) / 4) as usize] = v,
            _ => return self.sampling.write(off, v),
        };
        true
    }
}
pub(in crate::chip::esp32s3) fn install_rom(mem: &mut Mmu, rom: &[u8]) -> Result<(), String> {
    if rom.len() != ROM_SIZE {
        return Err("expected 384 KiB mask ROM".into());
    }
    for (base, bytes, exec) in [
        (u64::from(ROM), rom, perm::EXEC),
        (0x3ff00000, &rom[0x40000..], 0),
    ] {
        if !mem.map_memory_len(
            base,
            bytes.len() as u64,
            Mapping {
                perm: perm::READ | perm::INIT | exec,
                value: 0,
            },
        ) {
            return Err(format!("ROM mapping overlaps {base:#x}"));
        }
        mem.write_bytes(base, bytes, perm::NONE)
            .map_err(|e| format!("ROM initialization: {e:?}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_command_replaces_result_but_preserves_fast_read_mode_byte() {
        let mut p = FlashPort::new(Rc::from(*b"NOR!"));
        assert!(p.write_reg(0x2c, 0xffa5_ffff));
        assert_eq!(p.read_reg(0x2c), Some(0xa5_ffff));
        assert!(p.write_reg(0, RDSR));
        assert_eq!(p.read_reg(0x2c), Some(0xa5_0000));
        assert!(p.write_reg(0, RELEASE));
        assert_eq!(p.read_reg(0x2c), Some(0xa5_0014));
    }

    #[test]
    fn waking_external_nor_restores_reads_after_controller_reset() {
        let mut port = FlashPort::new(Rc::from(*b"NOR!"));
        assert!(port.write_reg(0, 1 << 21)); // deep power-down
        port.reset(); // controller, not the external NOR
        assert!(!port.write_reg(0, READ));
        assert!(port.write_reg(0, 1 << 20)); // release, with device ID
        assert_eq!(port.read_reg(0x2c), Some(0x14));
        assert_eq!(port.read_reg(0), Some(0));
        assert!(port.write_reg(4, 4 << 24));
        assert!(port.write_reg(0, READ));
        assert_eq!(port.read_reg(0x58), Some(u32::from_le_bytes(*b"NOR!")));
    }
}
