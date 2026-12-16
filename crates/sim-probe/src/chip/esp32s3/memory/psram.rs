//! CS1 volatile storage. Only committed bytes enter the sparse physical pool.
//! The functional D-cache uses physical tags and deterministic direct placement;
//! its replacement order does not model silicon timing.
use std::{collections::BTreeMap, rc::Rc};

const PAGE: usize = 4096;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PsramProfile {
    #[default]
    None,
    Qspi2m,
    Opi8m,
    Qspi4m,
    Qspi8m,
    Opi4m,
    Opi16m,
}
impl PsramProfile {
    pub const ALL: [Self; 7] = [
        Self::None,
        Self::Qspi2m,
        Self::Qspi4m,
        Self::Qspi8m,
        Self::Opi4m,
        Self::Opi8m,
        Self::Opi16m,
    ];
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == s)
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Qspi2m => "qspi-2m",
            Self::Qspi4m => "qspi-4m",
            Self::Qspi8m => "qspi-8m",
            Self::Opi4m => "opi-4m",
            Self::Opi8m => "opi-8m",
            Self::Opi16m => "opi-16m",
        }
    }
    pub fn is_octal(self) -> bool {
        matches!(self, Self::Opi4m | Self::Opi8m | Self::Opi16m)
    }
    pub fn capacity(self) -> usize {
        match self {
            Self::None => 0,
            Self::Qspi2m => 2 << 20,
            Self::Qspi4m | Self::Opi4m => 4 << 20,
            Self::Qspi8m | Self::Opi8m => 8 << 20,
            Self::Opi16m => 16 << 20,
        }
    }
    // ESP-IDF esp_psram_impl_quad.c: EID[7:5] = 0/1/2 for 16/32/64 Mbit.
    pub(super) fn quad_rdid(self) -> u32 {
        let eid = match self {
            Self::Qspi4m => 0x20,
            Self::Qspi8m => 0x40,
            _ => 0,
        };
        eid << 16 | 0x5d0d
    }
}
// Shared logical address space: ECC overhead reduces capacity without putting
// parity bytes in the sparse store or changing cache tags.
#[derive(Clone, Copy)]
pub(in crate::chip::esp32s3) struct Bounds {
    physical: usize,
    ecc: usize,
}
impl Bounds {
    pub fn new(physical: usize, smem_ac: u32, ecc_ctrl: u32) -> Self {
        let unit = if smem_ac & (1 << 16) != 0 { 18 } else { 17 };
        let page = 256 << ((ecc_ctrl >> 20) & 3);
        let blocks = if smem_ac & (1 << 15) != 0 {
            (physical / page) * (page / unit)
        } else {
            physical / unit
        };
        Self {
            physical,
            ecc: blocks * 16,
        }
    }
    pub fn region(self, ace: &super::flash_ace::Ace) -> Region<'_> {
        Region { bounds: self, ace }
    }
}
#[derive(Clone, Copy)]
pub(in crate::chip::esp32s3) struct Region<'a> {
    bounds: Bounds,
    pub ace: &'a super::flash_ace::Ace,
}
impl Region<'_> {
    fn limit(self, pa: usize) -> usize {
        if self.ace.ecc_enabled(pa as u64) {
            self.bounds.ecc
        } else {
            self.bounds.physical
        }
    }
    // Callers issue natural bursts within a single (64 KiB aligned) ACE region.
    pub fn contains(self, pa: usize, len: usize) -> bool {
        pa.checked_add(len).is_some_and(|end| end <= self.limit(pa))
    }
    pub fn writable(self, tag: usize) -> bool {
        self.contains(tag, 1) && self.ace.allows(tag as u64, 2)
    }
}
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct Line {
    pub tag: usize,
    pub dirty: bool,
    pub data: Box<[u8]>,
}
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct Psram {
    pub profile: PsramProfile,
    // Writable bytes only: MR0, MR4, MR8. Identification is factory programmed.
    mode: [u8; 3],
    pub qpi: bool,
    pub reset_enabled: bool,
    pub pages: BTreeMap<usize, Rc<[u8; PAGE]>>,
    pub lines: BTreeMap<usize, Line>,
}
#[derive(Clone, Copy)]
pub(in crate::chip::esp32s3) struct Geometry {
    pub width: usize,
    capacity: usize,
}
impl Geometry {
    pub fn from_ctrl(ctrl: u32) -> Option<Self> {
        let shift = (ctrl >> 3) & 3;
        (shift < 3).then_some(Self {
            width: 16 << shift,
            capacity: 32768 << ((ctrl >> 2) & 1),
        })
    }
    fn slot(self, addr: usize) -> usize {
        (addr % self.capacity) / self.width
    }
}
impl Psram {
    pub fn new(profile: PsramProfile) -> Self {
        Self {
            profile,
            mode: if profile.is_octal() {
                // APS6408L-3OBMx tables 4–18: variable LC5, WL5, hybrid wrap 32.
                [0x09, 0x40, 0x05]
            } else {
                [0; 3]
            },
            qpi: false,
            reset_enabled: false,
            pages: Default::default(),
            lines: Default::default(),
        }
    }
    pub fn mr(&self, addr: usize) -> u8 {
        match addr {
            0 => self.mode[0],
            1 => 0x0d,
            // MR2: known good die plus ESP-IDF octal density (32/64/128 Mbit).
            2 => match self.profile {
                PsramProfile::Opi4m => 0x81,
                PsramProfile::Opi16m => 0x85,
                _ => 0x83,
            },
            // 3.3 V, no row crossing, fast refresh unless slow refresh is enabled.
            3 => 0x40 | if self.mode[1] & 8 == 0 { 0x20 } else { 0 },
            4 => self.mode[1],
            8 => self.mode[2],
            _ => 0,
        }
    }
    pub fn write_mr(&mut self, addr: usize, value: u8) {
        match addr {
            0 => self.mode[0] = value & 0x3f,
            4 => self.mode[1] = value & 0xef,
            8 => self.mode[2] = value & 7,
            _ => (),
        }
    }
    /// USER1 and CACHE_SCTRL count DTR dummy edges minus one. Register
    /// reads always use LC; fixed-latency array reads use twice LC (table 6).
    pub fn dummy_field(&self, read: bool, register: bool) -> Option<u32> {
        let cycles = if read {
            let code = u32::from(self.mode[0] >> 2 & 7);
            if code > 2 {
                return None;
            }
            (3 + code)
                * if !register && self.mode[0] & 0x20 != 0 {
                    2
                } else {
                    1
                }
        } else {
            match self.mode[1] >> 5 {
                0 => 3,
                4 => 4,
                2 => 5,
                _ => return None,
            }
        };
        Some(2 * (cycles - 1) - 1)
    }
    /// Address seen by the chip on byte i of a CS assertion (table 18).
    pub fn burst_addr(&self, start: usize, i: usize) -> usize {
        if !self.profile.is_octal() {
            return start + i;
        }
        let len = [16, 32, 64, 1024][usize::from(self.mode[2] & 3)];
        if self.mode[2] & 4 == 0 || i < len {
            (start & !(len - 1)) | ((start + i) & (len - 1))
        } else {
            (start & !1023) | (((start & !(len - 1)) + i) & 1023)
        }
    }
    fn linear_burst(&self, start: usize, n: usize) -> bool {
        let wrap = [16, 32, 64, 1024][usize::from(self.mode[2] & 3)];
        !self.profile.is_octal() || start % wrap + n <= wrap
    }
    pub fn read_burst(&self, start: usize, dst: &mut [u8]) {
        let off = start % PAGE;
        if off + dst.len() <= PAGE && self.linear_burst(start, dst.len()) {
            if let Some(page) = self.pages.get(&(start / PAGE)) {
                dst.copy_from_slice(&page[off..off + dst.len()]);
            } else {
                dst.fill(0);
            }
        } else {
            for (i, b) in dst.iter_mut().enumerate() {
                *b = self.byte(self.burst_addr(start, i));
            }
        }
    }
    pub fn store_burst(&mut self, start: usize, bytes: &[u8]) {
        if self.linear_burst(start, bytes.len()) {
            self.store(start, bytes);
            return;
        }
        let mut i = 0;
        while i < bytes.len() {
            let addr = self.burst_addr(start, i);
            let mut end = i + 1;
            while end < bytes.len() && self.burst_addr(start, end) == addr + (end - i) {
                end += 1;
            }
            self.store(addr, &bytes[i..end]);
            i = end;
        }
    }
    // Enabling ECC can hide bytes and cache lines written with ECC off.
    // These are still valid checkpoint state; bounds apply on access.
    pub fn valid(&self, g: Option<Geometry>) -> bool {
        self.profile != PsramProfile::None
            && if self.profile.is_octal() {
                !self.qpi
                    && !self.reset_enabled
                    && self.mode[0] & !0x3f == 0
                    && self.mode[1] & !0xef == 0
                    && self.mode[2] & !7 == 0
            } else {
                !(self.qpi && self.reset_enabled) && self.mode == [0; 3]
            }
            && self
                .pages
                .iter()
                .all(|(p, b)| *p < self.profile.capacity() / PAGE && b.iter().any(|&v| v != 0))
            && self.lines.iter().all(|(&slot, l)| {
                g.is_some_and(|g| {
                    l.tag < self.profile.capacity()
                        && l.tag.is_multiple_of(g.width)
                        && g.slot(l.tag) == slot
                        && l.data.len() == g.width
                })
            })
    }
    pub fn byte(&self, pa: usize) -> u8 {
        self.pages.get(&(pa / PAGE)).map_or(0, |p| p[pa % PAGE])
    }
    pub fn store(&mut self, pa: usize, mut bytes: &[u8]) {
        debug_assert!(pa + bytes.len() <= self.profile.capacity());
        let mut addr = pa;
        while !bytes.is_empty() {
            let off = addr % PAGE;
            let (src, rest) = bytes.split_at(bytes.len().min(PAGE - off));
            let id = addr / PAGE;
            if src.iter().any(|&x| x != 0) || self.pages.contains_key(&id) {
                let p = Rc::make_mut(self.pages.entry(id).or_insert_with(|| Rc::new([0; PAGE])));
                p[off..off + src.len()].copy_from_slice(src);
                if src.iter().all(|&b| b == 0) && p.iter().all(|&b| b == 0) {
                    self.pages.remove(&id);
                }
            }
            addr += src.len();
            bytes = rest;
        }
    }
    fn writeback(&mut self, l: &Line, region: Region) {
        // With continuous ECC packing the final cache line can be partial.
        let n = l.data.len().min(region.limit(l.tag).saturating_sub(l.tag));
        self.store_burst(l.tag, &l.data[..n]);
    }
    fn can_fill(&self, slot: usize, ready: [bool; 2], region: Region) -> bool {
        ready[0]
            && self
                .lines
                .get(&slot)
                .is_none_or(|l| !l.dirty || ready[1] && region.writable(l.tag))
    }
    pub fn peek(&self, g: Geometry, pa: usize, ready: [bool; 2], region: Region) -> Option<u8> {
        if !region.contains(pa, 1) {
            return None;
        }
        let tag = pa & !(g.width - 1);
        if let Some(l) = self.lines.get(&g.slot(pa)).filter(|l| l.tag == tag) {
            Some(l.data[pa - tag])
        } else {
            self.can_fill(g.slot(pa), ready, region)
                .then(|| self.byte(self.burst_addr(tag, pa - tag)))
        }
    }
    fn permits(g: Geometry, pa: usize, n: usize, write: bool, region: Region) -> bool {
        region.contains(pa, n)
            && (pa & (g.width - 1)) + n <= g.width
            && region.ace.allows(pa as u64, if write { 2 } else { 1 })
    }
    pub fn resident(&self, g: Geometry, pa: usize, n: usize, write: bool, region: Region) -> bool {
        Self::permits(g, pa, n, write, region)
            && self
                .lines
                .get(&g.slot(pa))
                .is_some_and(|l| l.tag == pa & !(g.width - 1))
    }

    /// LX7 aligned accesses fit in a single line. Check both fill and eviction
    /// before touching the victim (failed transactions commit no bytes).
    pub fn access(
        &mut self,
        g: Geometry,
        pa: usize,
        buf: &mut [u8],
        write: bool,
        ready: impl FnOnce(&Self) -> [bool; 2],
        region: Region,
    ) -> bool {
        let tag = pa & !(g.width - 1);
        let off = pa - tag;
        if !Self::permits(g, pa, buf.len(), write, region) {
            return false;
        }
        let slot = g.slot(pa);
        let line = if let Some(hit) = self.lines.get_mut(&slot).filter(|l| l.tag == tag) {
            hit
        } else {
            if !self.can_fill(slot, ready(self), region) {
                return false;
            }
            let mut data = if let Some(victim) = self.lines.remove(&slot) {
                if victim.dirty {
                    self.writeback(&victim, region);
                }
                victim.data
            } else {
                vec![0; g.width].into_boxed_slice()
            };
            let usable = (region.limit(tag) - tag).min(g.width);
            self.read_burst(tag, &mut data[..usable]);
            data[usable..].fill(0);
            self.lines.entry(slot).or_insert(Line {
                tag,
                data,
                dirty: false,
            })
        };
        if write {
            line.data[off..off + buf.len()].copy_from_slice(buf);
            line.dirty = true;
        } else {
            buf.copy_from_slice(&line.data[off..off + buf.len()]);
        }
        true
    }
    pub fn maintain(
        &mut self,
        cmd: u32,
        selected: impl Fn(usize) -> bool,
        ready: bool,
        region: Region,
    ) -> bool {
        if cmd == 2
            && self
                .lines
                .values()
                .any(|l| l.dirty && selected(l.tag) && (!ready || !region.writable(l.tag)))
        {
            return false;
        }
        let slots: Vec<_> = self
            .lines
            .iter()
            .filter(|(_, l)| selected(l.tag))
            .map(|(&s, _)| s)
            .collect();
        for s in slots {
            let mut l = self.lines.remove(&s).unwrap();
            if cmd == 1 {
                continue;
            }
            if l.dirty && cmd == 2 {
                self.writeback(&l, region);
            }
            l.dirty = false;
            self.lines.insert(s, l);
        }
        true
    }
}

pub(crate) struct Observation {
    pub(crate) qpi: bool,
    pub(crate) pages: usize,
    pub(crate) physical: String,
    pub(crate) lines: usize,
    pub(crate) dirty: usize,
    pub(crate) cache: String,
}
impl crate::chip::esp32s3::RamMachine {
    pub(crate) fn psram_state(&self) -> Option<Observation> {
        use crate::adapters::json::sha256_hex;
        let d = self.devices.borrow();
        let p = d.flash.as_ref()?.psram.as_ref()?;
        let mut bytes = Vec::with_capacity(p.pages.len() * (PAGE + 4));
        for (&idx, page) in &p.pages {
            bytes.extend((idx as u32).to_le_bytes());
            bytes.extend_from_slice(&page[..]);
        }
        let physical = sha256_hex(&bytes);
        bytes.clear();
        // Ordered by replacement slot. Presence encodes valid, length encodes geometry.
        for (&slot, line) in &p.lines {
            bytes.extend((slot as u32).to_le_bytes());
            bytes.extend((line.tag as u32).to_le_bytes());
            bytes.extend([line.dirty as u8, line.data.len() as u8]);
            bytes.extend_from_slice(&line.data);
        }
        Some(Observation {
            qpi: p.qpi,
            pages: p.pages.len(),
            physical,
            lines: p.lines.len(),
            dirty: p.lines.values().filter(|l| l.dirty).count(),
            cache: sha256_hex(&bytes),
        })
    }
}
