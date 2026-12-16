//! External W25Q power domain. Durations are deterministic board parameters
//! (480 MHz quanta), independent of controller clocks and polling frequency.
use std::{collections::BTreeMap, ops::Range, rc::Rc};

pub(in crate::chip::esp32s3) const SECTOR: usize = 4096;
pub(crate) fn valid_nor_size(len: usize) -> bool {
    matches!(len, 0x20_0000 | 0x40_0000 | 0x80_0000 | 0x100_0000)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NorProfile {
    Ro,
    Rw,
}
impl NorProfile {
    pub fn parse(s: &str) -> Option<Self> {
        [Self::Ro, Self::Rw].into_iter().find(|p| p.name() == s)
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Ro => "dev-nor-ro",
            Self::Rw => "dev-nor-rw",
        }
    }
}

#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) enum Operation {
    Program { addr: usize, data: Vec<u8> },
    Erase { start: usize, size: usize },
}
impl Operation {
    fn duration(&self) -> u64 {
        match self {
            Self::Program { .. } => 336_000,
            Self::Erase { size: SECTOR, .. } => 21_600_000,
            Self::Erase { size: 32768, .. } => 57_600_000,
            Self::Erase { size: 65536, .. } => 72_000_000,
            Self::Erase { .. } => 480_000_000,
        }
    }
    fn valid(&self, len: usize) -> bool {
        match self {
            Self::Program { addr, data } => *addr < len && (1..=64).contains(&data.len()),
            Self::Erase { start, size } => {
                (matches!(size, 4096 | 32768 | 65536) || *size == len && len != 0)
                    && start.is_multiple_of(*size)
                    && start.checked_add(*size).is_some_and(|end| end <= len)
            }
        }
    }
    fn sectors(&self) -> Range<usize> {
        match self {
            Self::Program { addr, .. } => addr / SECTOR..addr / SECTOR + 1,
            Self::Erase { start, size } => start / SECTOR..(start + size) / SECTOR,
        }
    }
}

impl crate::chip::esp32s3::RamMachine {
    /// Immutable boot image and committed (not cached or pending) physical bytes.
    pub fn nor_media(&self) -> Result<(Rc<[u8]>, Vec<u8>), String> {
        let devices = self.devices.borrow();
        let nor = &devices.flash.as_ref().ok_or("No SPI NOR attached")?.nor;
        if nor.state.pending.is_some() {
            return Err("Flash busy: let the command finish".into());
        }
        let mut bytes = nor.base.to_vec();
        for (&id, page) in &nor.state.pages {
            bytes[id * SECTOR..(id + 1) * SECTOR].copy_from_slice(&page[..]);
        }
        Ok((nor.base.clone(), bytes))
    }

    /// Reinstall only physical bytes into an unstarted machine, retaining its
    /// immutable ROM/NOR identities and normal cache and protection semantics.
    pub fn seed_nor(&mut self, bytes: &[u8]) -> Result<(), String> {
        if self.cursor().cycle != 0 {
            return Err("NOR restore requires fresh boot".into());
        }
        let mut devices = self.devices.borrow_mut();
        let nor = &mut devices.flash.as_mut().ok_or("No SPI NOR attached")?.nor;
        if bytes.len() != nor.base.len() || nor.state != Payload::default() {
            return Err("Incompatible NOR".into());
        }
        if nor.profile != NorProfile::Rw && bytes != &nor.base[..] {
            return Err("Read-only NOR".into());
        }
        for (id, page) in bytes.chunks_exact(SECTOR).enumerate() {
            if page != nor.page(id) {
                nor.state
                    .pages
                    .insert(id, Rc::new(page.try_into().unwrap()));
            }
        }
        nor.state.generation = u64::from(!nor.state.pages.is_empty());
        Ok(())
    }

    /// Observe committed physical media without accessing the cache or finishing a command.
    pub fn flash_map(&self, table_offset: u32) -> Result<crate::flash_map::FlashMap, String> {
        use crate::flash_map::{Activity, FlashMap, PartitionTable, Unit};
        let devices = self.devices.borrow();
        let flash = devices.flash.as_ref().ok_or("No SPI NOR attached")?;
        let nor = &flash.nor;
        let capacity = nor.base.len();
        let table = table_offset as usize;
        if table >= capacity || !table.is_multiple_of(SECTOR) {
            return Err("Partition table must start on a physical sector boundary".into());
        }
        let pending = nor.state.pending.as_ref().map(|(_, op)| {
            (
                op.sectors(),
                match op {
                    Operation::Program { .. } => Activity::Program,
                    Operation::Erase { .. } => Activity::Erase,
                },
            )
        });
        let units = (0..capacity / SECTOR)
            .map(|id| Unit {
                bank: None,
                number: id as u32,
                offset: (id * SECTOR) as u32,
                size: SECTOR as u32,
                protected: nor.write_protected(id, &flash.ace),
                activity: pending
                    .as_ref()
                    .filter(|(range, _)| range.contains(&id))
                    .map(|(_, a)| *a),
                blank: nor.page(id).iter().all(|&b| b == 255),
                changed: nor.state.pages.contains_key(&id),
            })
            .collect();
        Ok(FlashMap {
            model: "nor",
            base: 0,
            capacity: capacity as u32,
            locked: nor.profile == NorProfile::Ro,
            units,
            partitions: Some(PartitionTable::parse(
                nor.page(table / SECTOR),
                table_offset,
                capacity as u32,
            )),
        })
    }
}

// Fixed-size page values and ordered, unique keys are enforced by the types.
// No baseline bytes in the mutable payload.
#[derive(Clone, Default, PartialEq)]
pub(in crate::chip::esp32s3) struct Payload {
    pub(in crate::chip::esp32s3) pages: BTreeMap<usize, Rc<[u8; SECTOR]>>,
    pub(in crate::chip::esp32s3) generation: u64,
    pub(in crate::chip::esp32s3) sr: u16,
    pub(in crate::chip::esp32s3) asleep: bool,
    pub(in crate::chip::esp32s3) interrupted: bool,
    /// W25Q 77h: zero for sequential EBh reads, otherwise 8/16/32/64 bytes.
    pub(in crate::chip::esp32s3) wrap_len: u8,
    pending: Option<(u64, Operation)>,
}

#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct Nor {
    pub(in crate::chip::esp32s3) base: Rc<[u8]>,
    pub(in crate::chip::esp32s3) profile: NorProfile,
    pub(in crate::chip::esp32s3) state: Payload,
}
impl Nor {
    pub(in crate::chip::esp32s3) fn new(base: Rc<[u8]>, profile: NorProfile) -> Self {
        Self {
            base,
            profile,
            state: Payload::default(),
        }
    }
    pub(in crate::chip::esp32s3) fn byte(&self, addr: usize) -> Option<u8> {
        self.state
            .pages
            .get(&(addr / SECTOR))
            .map(|p| p[addr % SECTOR])
            .or_else(|| self.base.get(addr).copied())
    }
    pub(in crate::chip::esp32s3) fn page(&self, id: usize) -> &[u8] {
        self.state
            .pages
            .get(&id)
            .map_or_else(|| &self.base[id * SECTOR..(id + 1) * SECTOR], |p| &p[..])
    }
    pub(in crate::chip::esp32s3) fn deadline(&self) -> Option<u64> {
        self.state.pending.as_ref().map(|(q, _)| *q)
    }
    pub(in crate::chip::esp32s3) fn status(&self) -> u16 {
        self.state.sr | u16::from(self.state.pending.is_some())
    }
    fn protected(&self, addr: usize) -> bool {
        let sr = self.state.sr;
        let bp = (sr >> 2) & 7;
        let len = self.base.len();
        let size = match bp {
            0 => 0,
            7 => len,
            _ if sr & 64 != 0 => SECTOR << (bp.min(4) - 1),
            // BP1 covers 1/64 of the array, with a minimum of one 64 KiB block.
            _ => ((len / 64).max(65536) << (bp - 1)).min(len),
        };
        let within = if sr & 32 != 0 {
            addr < size
        } else {
            addr >= len - size
        };
        within ^ (sr & 0x4000 != 0)
    }
    fn write_protected(&self, id: usize, ace: &super::flash_ace::Ace) -> bool {
        !ace.allows((id * SECTOR) as u64, 7) || self.protected(id * SECTOR)
    }
    pub(in crate::chip::esp32s3) fn issue(
        &mut self,
        now: u64,
        op: Operation,
        ace: &super::flash_ace::Ace,
    ) -> bool {
        if self.profile != NorProfile::Rw || !op.valid(self.base.len()) {
            return false;
        }
        if self.state.pending.is_some() || self.state.sr & 2 == 0 {
            return true;
        }
        // Both ACE and the smallest BP region are sector-aligned. Even a
        // wrapped program is contained in the original sector.
        if op.sectors().any(|id| self.write_protected(id, ace)) {
            return false;
        }
        let Some(end) = now.checked_add(op.duration()) else {
            return false;
        };
        self.state.pending = Some((end, op));
        true
    }
    pub(in crate::chip::esp32s3) fn complete(&mut self, now: u64) -> Option<Range<usize>> {
        if self.deadline()? > now {
            return None;
        }
        let (_, op) = self.state.pending.take().unwrap();
        let ids = op.sectors();
        for id in ids.clone() {
            let mut page = [0xff; SECTOR];
            if let Operation::Program { addr, ref data } = op {
                page.copy_from_slice(self.page(id));
                for (i, b) in data.iter().enumerate() {
                    page[((addr % SECTOR) & !255) | ((addr + i) & 255)] &= b;
                }
            }
            if self.base[id * SECTOR..(id + 1) * SECTOR] == page {
                self.state.pages.remove(&id);
            } else {
                self.state.pages.insert(id, Rc::new(page));
            }
        }
        self.state.sr &= !2;
        self.state.generation += 1;
        Some(ids)
    }
    pub(in crate::chip::esp32s3) fn power_cycle(&mut self) {
        self.state.interrupted = self.state.pending.take().is_some();
        self.state.sr &= !2;
        self.state.asleep = false;
        self.state.wrap_len = 0;
    }
    pub(in crate::chip::esp32s3) fn valid_payload(&self, state: &Payload, now: u64) -> bool {
        (self.profile == NorProfile::Rw
            || (state.pages.is_empty() && state.pending.is_none() && state.generation == 0))
            && (state.pages.is_empty() || state.generation > 0)
            && matches!(state.wrap_len, 0 | 8 | 16 | 32 | 64)
            && state.sr & !0x42fe == 0
            && state.pages.iter().all(|(&id, p)| {
                id < self.base.len() / SECTOR && self.base[id * SECTOR..(id + 1) * SECTOR] != p[..]
            })
            && state.pending.as_ref().is_none_or(|(end, op)| {
                op.valid(self.base.len())
                    && *end > now
                    && end - now <= op.duration()
                    && state.sr & 2 != 0
                    && !state.asleep
            })
    }
}

pub(crate) struct Observation {
    pub(crate) deadline: Option<u64>,
    pub(crate) generation: u64,
    pub(crate) pages: usize,
    pub(crate) digest: String,
    pub(crate) interrupted: bool,
}
impl Nor {
    pub(in crate::chip::esp32s3) fn observe(&self) -> Observation {
        // Canonical sparse digest: ascending little-endian u32 sector number
        // followed by exactly 4096 content bytes. Separate from load identity.
        let mut bytes = Vec::with_capacity(self.state.pages.len() * (SECTOR + 4));
        for (&id, page) in &self.state.pages {
            bytes.extend((id as u32).to_le_bytes());
            bytes.extend_from_slice(&page[..]);
        }
        Observation {
            deadline: self.deadline(),
            generation: self.state.generation,
            pages: self.state.pages.len(),
            digest: crate::adapters::json::sha256_hex(&bytes),
            interrupted: self.state.interrupted,
        }
    }
}
