//! S3 external flash MMU, distinct from LX7 region protection. The register
//! file and page table are shared, bus shut bits are selected per core.
use icicle_vm::cpu::mem::{perm, physical::Index, Mmu};

pub(in crate::chip::esp32s3) const CTRL: u64 = 0x600c4000;
pub(in crate::chip::esp32s3) const TABLE: u64 = 0x600c5000;
pub(in crate::chip::esp32s3) const I: u64 = 0x42000000;
pub(in crate::chip::esp32s3) const D: u64 = 0x3c000000;
const N: usize = 512;
const PAGE: u64 = 65536;
const INVALID: u16 = 1 << 14;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::chip::esp32s3) enum Target {
    Flash,
    Psram,
}
fn decode(entry: u16) -> Option<(Target, usize)> {
    (entry & INVALID == 0).then_some((
        if entry & 0x8000 == 0 {
            Target::Flash
        } else {
            Target::Psram
        },
        usize::from(entry & 0x3fff) * PAGE as usize,
    ))
}
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
struct Maintenance {
    addr: u32,
    lines: u32,
    command: u32,
}
impl Default for Maintenance {
    fn default() -> Self {
        Self {
            addr: 0,
            lines: 0,
            command: 1,
        }
    }
}
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
pub(in crate::chip::esp32s3) struct Cache {
    // SYSTEM_CACHE_CONTROL: I-clock/I-reset at bits 0/1, D-clock/D-reset at 2/3.
    system: u32,
    power: [u32; 3],
    irq_enable: [u32; 3],
    fault_status: [u32; 3],
    mmu_detail: [u32; 2],
    // The boot ROM assigns all MMU resources together. Partial assignments
    // are not specified by this board profile; do not guess a bank layout.
    owners: u32,
    pub(in crate::chip::esp32s3) ace: super::flash_ace::Ace,
    // Functional boot profile: ROM/IRAM executes during freeze. Do not serve
    // a NOR read from a frozen bus without a model of resident cache lines.
    freeze: [u8; 2],
    maintenance: [Maintenance; 2],
    // bus 0: data; bus 1: instruction
    ctrl: [u32; 2],
    shut: [u8; 2],
    entries: [u16; N],
    valid: [u64; N / 64],
    installed: [[u64; N / 64]; 2],
    dirty: [u64; N / 64],
    active: [bool; 2],
    // Which CPU views agree with the installed MMU for each possible pair
    // of transport-ready signals. Bit 2 includes maintenance and dirty pages.
    stable: [u8; 4],
    mapped: [[Option<u16>; N]; 2],
    backing: Vec<Index>,
    backing_end: usize,
    pub(in crate::chip::esp32s3) psram_capacity: usize,
}
impl Default for Cache {
    fn default() -> Self {
        Self {
            system: 5,
            power: [5; 3],
            irq_enable: [0; 3],
            fault_status: [0; 3],
            mmu_detail: [0; 2],
            owners: 0,
            ace: Default::default(),
            freeze: [4; 2],
            maintenance: Default::default(),
            ctrl: [0; 2],
            shut: [3; 2],
            entries: [INVALID; N],
            valid: [0; N / 64],
            installed: [[0; N / 64]; 2],
            dirty: [0; N / 64],
            active: [false; 2],
            stable: [0; 4],
            mapped: [[None; N]; 2],
            backing: vec![],
            backing_end: 0,
            psram_capacity: 0,
        }
    }
}
impl Cache {
    pub(in crate::chip::esp32s3) fn reset(&mut self) {
        // Keep host page identities until sync has unmapped the old windows.
        *self = Self {
            backing_end: self.backing_end,
            psram_capacity: self.psram_capacity,
            backing: std::mem::take(&mut self.backing),
            mapped: self.mapped,
            active: self.active,
            installed: self.installed,
            dirty: std::array::from_fn(|w| self.installed[0][w] | self.installed[1][w]),
            ..Self::default()
        };
        self.refresh_views();
    }
    pub(in crate::chip::esp32s3) fn sources(&self) -> u128 {
        [56, 94, 95]
            .into_iter()
            .enumerate()
            .fold(0, |mask, (i, source)| {
                mask | (u128::from(self.fault_status[i] & self.irq_enable[i] != 0) << source)
            })
    }
    pub(in crate::chip::esp32s3) fn mmu_powered(&self) -> bool {
        self.power[2] & 2 == 0
    }
    fn latch_mmu(&mut self, va: u32, entry: u16, code: u32) {
        if self.fault_status[0] & 32 == 0 {
            self.mmu_detail = [(code << 16) | u32::from(entry), va];
            self.fault_status[0] |= 32;
        }
    }
    pub(in crate::chip::esp32s3) fn dma_fault(&mut self, va: u32, write: bool) {
        let e = self.entries[((u64::from(va) - D) / PAGE) as usize];
        self.latch_mmu(va, e, 6 + u32::from(write));
    }
    // Called only for a failed CPU bus transaction, never for a debugger peek.
    pub(in crate::chip::esp32s3) fn access_fault(
        &mut self,
        core: usize,
        addr: u64,
        write: bool,
        region: Option<super::psram::Region>,
    ) -> bool {
        if self.psram_capacity != 0 && addr == CTRL + 0x28 && write {
            self.fault_status[1 + core] |= 16;
            return true;
        }
        let (bus, page) = if (D..D + PAGE * N as u64).contains(&addr) {
            (0, (addr - D) / PAGE)
        } else if (I..I + PAGE * N as u64).contains(&addr) {
            (1, (addr - I) / PAGE)
        } else {
            return false;
        };
        let entry = self.entries[page as usize];
        if let Some((Target::Psram, pa)) = decode(entry) {
            if !self.enabled(core, bus, true) {
                self.fault_status[1 + core] |= if bus == 0 { 8 } else { 1 };
            } else if bus == 1 {
                self.fault_status[1 + core] |= 4;
            } else if !region.is_some_and(|r| r.contains(pa + (addr % PAGE) as usize, 1)) {
                self.latch_mmu(addr as u32, entry, 1);
            } else {
                self.fault_status[1 + core] |= 16;
            }
            return true;
        }
        if !self.active[bus] {
            self.fault_status[1 + core] |= if bus == 0 { 8 } else { 1 }
        } else if decode(entry).is_none()
            || !self.ace.allows(u64::from(entry) * PAGE, 1 - bus as u32)
        {
            if decode(entry).is_none() {
                self.latch_mmu(addr as u32, entry, 1)
            } else {
                self.fault_status[1 + core] |= if bus == 0 { 16 } else { 4 }
            }
        } else if self.mapped[bus][page as usize].is_none() {
            self.latch_mmu(addr as u32, entry, 1)
        } else if write {
            if bus == 0 {
                self.fault_status[0] |= 16
            } else {
                self.fault_status[1 + core] |= 2
            }
        } else {
            return false;
        }
        true
    }
    pub(in crate::chip::esp32s3) fn write_ace(&mut self, off: u64, v: u32) -> bool {
        if !self.ace.write(off, v) {
            return false;
        }
        for (dirty, valid) in self.dirty.iter_mut().zip(self.valid) {
            *dirty |= valid;
        }
        self.refresh_views();
        true
    }
    pub(in crate::chip::esp32s3) fn system_control(&self) -> u32 {
        self.system
    }
    fn reset_bit(bus: usize) -> u32 {
        [8, 2][bus]
    }
    pub(in crate::chip::esp32s3) fn set_system_control(&mut self, value: u32) {
        for bus in 0..2 {
            if value & Self::reset_bit(bus) != 0 {
                self.ctrl[bus] = 0;
                self.shut[bus] = 3;
                self.freeze[bus] = 4;
                self.maintenance[bus] = Maintenance::default();
            }
        }
        self.system = value & 15;
        self.refresh_views();
    }
    pub(in crate::chip::esp32s3) fn attach(
        &mut self,
        mem: &mut Mmu,
        flash: &[u8],
    ) -> Result<(), String> {
        let sz = mem.page_size() as usize;
        if sz != super::nor::SECTOR || !flash.len().is_multiple_of(sz) || !self.backing.is_empty() {
            return Err("invalid or already attached flash".into());
        }
        self.backing = mem
            .alloc_physical(flash.len() / sz)
            .map_err(|e| format!("flash backing: {e:?}"))?;
        self.backing_end = mem.total_pages();
        for (&id, bytes) in self.backing.iter().zip(flash.chunks_exact(sz)) {
            let page = mem.get_physical_mut(id).data_mut();
            page.data.copy_from_slice(bytes);
            page.perm
                .fill(perm::MAP | perm::INIT | perm::READ | perm::EXEC);
        }
        Ok(())
    }
    pub(in crate::chip::esp32s3) fn valid_backing(
        &self,
        local: &Self,
        physical: &icicle_vm::cpu::mem::physical::PhysicalMemory,
        base: &[u8],
        state: &super::nor::Payload,
    ) -> bool {
        // Indices were allocated contiguously by attach, before guest execution.
        self.backing == local.backing
            && self.backing_end == local.backing_end
            && physical.allocated_pages() >= local.backing_end
            && self.backing.len() == base.len() / super::nor::SECTOR
            && self
                .backing
                .iter()
                .zip(base.as_chunks::<{ super::nor::SECTOR }>().0)
                .enumerate()
                .all(|(id, (&index, b))| {
                    physical.get(index).data().data
                        == *state.pages.get(&id).map_or(b, std::rc::Rc::as_ref)
                })
    }
    pub(in crate::chip::esp32s3) fn publish(
        &self,
        mem: &mut Mmu,
        nor: &super::nor::Nor,
        ids: std::ops::Range<usize>,
    ) {
        mem.clear_tlb(); // A COW replacement can free a page referenced by either virtual alias.
        for id in ids {
            if mem.get_physical(self.backing[id]).data().data == *nor.page(id) {
                continue;
            }
            mem.get_physical_mut(self.backing[id])
                .data_mut()
                .data
                .copy_from_slice(nor.page(id));
        }
    }
    pub(in crate::chip::esp32s3) fn read(&self, addr: u64) -> Option<u32> {
        if (TABLE..TABLE + 4 * N as u64).contains(&addr) {
            return Some(self.entries[((addr - TABLE) / 4) as usize].into());
        }
        match addr.checked_sub(CTRL)? {
            0 => Some(self.ctrl[0]),
            4 => Some(self.shut[0].into()),
            0x60 => Some(self.ctrl[1]),
            0x64 => Some(self.shut[1].into()),
            // Autoload is off in this profile. No speculative fills in flight.
            0x4c | 0xa0 => Some(8),
            // Lock, occupy and preload have not been requested: no operation
            // is in flight. Starting any of these operations still fails.
            0x1c | 0x7c => Some(4),
            0x34 | 0x40 | 0x94 => Some(2),
            off @ (0x28 | 0x2c | 0x30 | 0x88 | 0x8c | 0x90) => {
                let bus = usize::from(off >= 0x88);
                let s = &self.maintenance[bus];
                Some(match off {
                    0x28 | 0x88 if s.command == 0 => [8, 2][bus],
                    0x28 | 0x88 => s.command,
                    0x2c | 0x8c => s.addr,
                    _ => s.lines,
                })
            }
            // Cold profile: no asynchronous illegal-access interrupt sources
            // enabled. An unsupported access still stops at its actual PC.
            0xdc | 0xe8 | 0xf4 => Some(self.irq_enable[((addr - CTRL - 0xdc) / 12) as usize]),
            0xe0 | 0xec | 0xf8 => Some(0), // clear strobes never latch
            off @ (0xe4 | 0xf0 | 0xfc) => Some(self.fault_status[((off - 0xe4) / 12) as usize]),
            0x120 => Some(self.mmu_detail[0]),
            0x124 => Some(self.mmu_detail[1]),
            0x128 => Some(0),
            8 | 0x68 | 0x12c => Some(
                self.power[match addr - CTRL {
                    8 => 0,
                    0x68 => 1,
                    _ => 2,
                }],
            ),
            0x130 => Some((0..2).fold(0, |m, b| {
                let rst = Self::reset_bit(b);
                m | (u32::from(
                    self.system & (rst | rst >> 1) == rst >> 1 && self.maintenance[b].command == 0,
                ) << (12 * (1 - b)))
            })),
            0x148 => Some(self.owners),
            0x150 | 0x154 => Some(self.freeze[usize::from(addr == CTRL + 0x154)].into()),
            _ => None,
        }
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, addr: u64, v: u32) -> bool {
        if (TABLE..TABLE + 4 * N as u64).contains(&addr) {
            let n = ((addr - TABLE) / 4) as usize;
            let val = v as u16;
            if val != self.entries[n] {
                self.entries[n] = val;
                let bit = 1u64 << (n % 64);
                self.dirty[n / 64] |= bit;
                self.stable = [0; 4];
                if decode(val).is_some() {
                    self.valid[n / 64] |= bit;
                } else {
                    self.valid[n / 64] &= !bit;
                }
            }
            return true;
        }
        let Some(off) = addr.checked_sub(CTRL) else {
            return false;
        };
        match off {
            0 | 4 if self.system & Self::reset_bit(0) != 0 => return false,
            0x60 | 0x64 if self.system & Self::reset_bit(1) != 0 => return false,
            0 if v & 0x18 != 0x18 => self.ctrl[0] = v & 0x1d,
            4 => self.shut[0] = (v & 3) as u8,
            0x60 => self.ctrl[1] = v & 15,
            0x64 => self.shut[1] = (v & 3) as u8,
            // Acknowledge only an idle, unchanged configuration; DONE is RO.
            0x4c | 0xa0 if v & 0x3f7 == 0 => (),
            off @ (0x28 | 0x2c | 0x30 | 0x88 | 0x8c | 0x90) => {
                let bus = usize::from(off >= 0x88);
                if self.system & Self::reset_bit(bus) != 0 {
                    return false;
                }
                let s = &mut self.maintenance[bus];
                match off {
                    0x2c | 0x8c => s.addr = v,
                    0x30 | 0x90 => s.lines = v & 0x7fffff,
                    _ => {
                        let cmd = v & [7, 1][bus];
                        if cmd.count_ones() > 1 {
                            return false;
                        }
                        if cmd != 0 {
                            s.command = cmd;
                        }
                    }
                }
            }
            // W1C with no pending interrupts is idempotent. Wrap mode is not
            // supported by the linear read-only NOR transport.
            0xdc | 0xe8 | 0xf4 => {
                self.irq_enable[((off - 0xdc) / 12) as usize] =
                    v & if off == 0xdc { 511 } else { 31 }
            }
            0xe0 | 0xec | 0xf8 => self.fault_status[((off - 0xe0) / 12) as usize] &= !v,
            8 | 0x68 | 0x12c => {
                self.power[match off {
                    8 => 0,
                    0x68 => 1,
                    _ => 2,
                }] = v & 7
            }
            0x128 if v & 3 == 0 => (),
            0x148 if matches!(v & 0xff_ffff, 0 | 0xff_ffff) => self.owners = v & 0xff_ffff,
            0x150 | 0x154 => {
                let b = usize::from(off == 0x154);
                if self.system & Self::reset_bit(b) != 0 {
                    return false;
                }
                self.freeze[b] = (v as u8 & 3) | (self.freeze[b] & 4);
            }
            _ => return false,
        };
        self.refresh_views();
        true
    }
    pub(in crate::chip::esp32s3) fn handles(addr: u64) -> bool {
        (CTRL..CTRL + 4096).contains(&addr) || (TABLE..TABLE + 4 * N as u64).contains(&addr)
    }
    fn enabled(&self, core: usize, b: usize, ready: bool) -> bool {
        self.power[b] & 2 == 0
            && self.power[2] & 2 == 0
            && ready
            && self.freeze[b] & 1 == 0
            && self.owners != 0
            && self.system & Self::reset_bit(b) == 0
            && self.system & (Self::reset_bit(b) >> 1) != 0
            && self.ctrl[b] & 1 != 0
            && (self.shut[b] & (1 << core)) == 0
    }
    fn stable_masks(&self) -> [u8; 4] {
        if self.dirty != [0; N / 64]
            || (0..2).any(|b| {
                let rst = Self::reset_bit(b);
                self.system & (rst | rst >> 1) == rst >> 1
                    && (self.maintenance[b].command != 0
                        || self.freeze[b] >> 2 != self.freeze[b] & 1)
            })
        {
            return [0; 4];
        }
        std::array::from_fn(|r| {
            (0..2).fold(4, |mask, i| {
                mask | (u8::from(
                    (0..2).all(|b| self.enabled(i, b, r & (1 << b) != 0) == self.active[b]),
                ) << i)
            })
        })
    }
    fn refresh_views(&mut self) {
        self.stable = self.stable_masks();
    }
    pub(in crate::chip::esp32s3) fn valid_views(&self) -> bool {
        self.stable == self.stable_masks()
    }
    pub(in crate::chip::esp32s3) fn stable_view(&self, cores: [bool; 2], ready: [bool; 2]) -> bool {
        let needed = 4 | u8::from(cores[0]) | (u8::from(cores[1]) << 1);
        self.stable[usize::from(ready[0]) | (usize::from(ready[1]) << 1)] & needed == needed
    }
    fn physical(&self, bus: usize, page: usize) -> Option<usize> {
        let (target, offset) = decode(self.entries[page])?;
        (target == Target::Flash && self.ace.allows(offset as u64, 1 - bus as u32))
            .then_some(offset)
    }
    pub(in crate::chip::esp32s3) fn translate(&self, offset: usize) -> Option<(Target, usize)> {
        let (t, base) = decode(*self.entries.get(offset / PAGE as usize)?)?;
        Some((t, base + offset % PAGE as usize))
    }
    pub(in crate::chip::esp32s3) fn available(&self, core: usize, bus: usize, ready: bool) -> bool {
        self.enabled(core, bus, ready)
    }
    pub(in crate::chip::esp32s3) fn geometry(&self) -> Option<super::psram::Geometry> {
        super::psram::Geometry::from_ctrl(self.ctrl[0])
    }
    pub(in crate::chip::esp32s3) fn maintain_ram(
        &mut self,
        p: &mut super::psram::Psram,
        ready: bool,
        region: super::psram::Region,
    ) -> Result<(), String> {
        let s = &self.maintenance[0];
        if s.command == 0 || self.system & 12 != 4 || p.lines.is_empty() {
            return Ok(());
        }
        p.maintain(s.command, self.maintenance_range(), ready, region)
            .then_some(())
            .ok_or_else(|| "PSRAM cache writeback denied".to_string())
    }
    pub(in crate::chip::esp32s3) fn maintenance_range(&self) -> impl Fn(usize) -> bool + use<> {
        let s = &self.maintenance[0];
        let width = self.geometry().expect("valid DCACHE_CTRL").width as u64;
        let lo = u64::from(s.addr) & !(width - 1);
        let hi = lo + u64::from(s.lines) * width;
        let mut ranges = Vec::new();
        for (i, &e) in self.entries.iter().enumerate() {
            if let Some((Target::Psram, pa)) = decode(e) {
                let va = D + i as u64 * PAGE;
                let start = lo.max(va);
                let end = hi.min(va + PAGE);
                if start < end {
                    ranges.push((pa + (start - va) as usize)..(pa + (end - va) as usize));
                }
            }
        }
        let all = s.addr == 0 && s.lines == 0;
        move |tag| all || ranges.iter().any(|r| r.contains(&tag))
    }
    pub(in crate::chip::esp32s3) fn valid_aliases(
        &self,
        m: &icicle_vm::cpu::mem::VirtualMemoryMap,
    ) -> bool {
        for bus in 0..2 {
            for (i, &e) in self.mapped[bus].iter().enumerate() {
                let va = [D, I][bus] + i as u64 * PAGE;
                let entry = self.entries[i];
                let bit = 1u64 << (i % 64);
                if (self.valid[i / 64] & bit != 0) != decode(entry).is_some()
                    || (self.installed[bus][i / 64] & bit != 0) != e.is_some()
                    || self.dirty[i / 64] & bit == 0 && e.is_some_and(|v| v != entry)
                {
                    return false;
                }
                for j in 0..16 {
                    let actual = m.get(va + j * 4096);
                    let ok = match e.and_then(decode) {
                        None => actual.is_none(),
                        Some((Target::Psram, pa)) => {
                            bus == 0 && pa < self.psram_capacity && actual == m.get(0x60000000)
                        }
                        Some((Target::Flash, pa)) => {
                            matches!(actual,Some(icicle_vm::cpu::mem::MemoryMapping::Physical(p))
                            if Some(&p.index)==self.backing.get(pa/4096+j as usize))
                        }
                    };
                    if !ok {
                        return false;
                    }
                }
            }
        }
        self.maintenance.iter().enumerate().all(|(bus, s)| {
            s.command & ![7, 1][bus] == 0 && s.command.count_ones() <= 1 && s.lines <= 0x7fffff
        })
    }
    /// At a stable boundary before fetch, replace only mappings whose identity or
    /// availability changed. No second guest RAM or stale per-core flash copies.
    pub(in crate::chip::esp32s3) fn sync(
        &mut self,
        m: &mut Mmu,
        core: usize,
        transport_ready: [bool; 2],
    ) -> Result<bool, String> {
        if self.stable_view([core == 0, core == 1], transport_ready) {
            return Ok(false);
        }
        let enable: [bool; 2] = std::array::from_fn(|b| {
            let reset = Self::reset_bit(b);
            if self.system & reset == 0 && self.system & (reset >> 1) != 0 {
                self.freeze[b] = (self.freeze[b] & 3) | ((self.freeze[b] & 1) << 2);
            }
            self.enabled(core, b, transport_ready[b])
        });
        // PSRAM maintenance has already updated the selected physical lines.
        // Conservatively evict host code translations, also for a range.
        // Caller flushes BOTH cores before another guest instruction can run.
        let mut evict = false;
        for (b, s) in self.maintenance.iter_mut().enumerate() {
            let reset = Self::reset_bit(b);
            if s.command != 0 && self.system & reset == 0 && self.system & (reset >> 1) != 0 {
                evict = true;
                s.command = 0;
            }
        }
        if self.active == enable && self.dirty == [0; N / 64] {
            self.refresh_views();
            return Ok(evict);
        }
        let count = PAGE as usize / m.page_size() as usize;
        let mut changed = evict;
        for (bus, &on) in enable.iter().enumerate() {
            for w in 0..N / 64 {
                let mut changed_pages = if self.active[bus] == on {
                    self.dirty[w]
                } else if on {
                    self.valid[w] | self.installed[bus][w]
                } else {
                    self.installed[bus][w] | self.dirty[w]
                };
                while changed_pages != 0 {
                    let shift = changed_pages.trailing_zeros();
                    changed_pages &= changed_pages - 1;
                    let n = w * 64 + shift as usize;
                    let e = self.entries[n];
                    let phys = usize::from(e & 0x3fff);
                    let ram = bus == 0
                        && matches!(decode(e),Some((Target::Psram,pa)) if pa<self.psram_capacity);
                    let wanted = (ram
                        || on
                            && self.physical(bus, n).is_some()
                            && phys < self.backing.len() / count)
                        .then_some(e);
                    if self.mapped[bus][n] == wanted {
                        continue;
                    }
                    let base = [D, I][bus] + (n as u64) * PAGE;
                    if self.mapped[bus][n].is_some() && !m.unmap_memory_len(base, PAGE) {
                        return Err(format!("inconsistent flash map {base:#x}"));
                    }
                    if ram {
                        let port = m
                            .get_mapping()
                            .get(0x60000000)
                            .ok_or("missing PSRAM port")?
                            .clone();
                        if !m.map_memory_len(base, PAGE, port) {
                            return Err("PSRAM mapping overlaps".into());
                        }
                    } else if wanted.is_some() {
                        for j in 0..count {
                            if !m.map_physical(
                                base + j as u64 * m.page_size(),
                                self.backing[phys * count + j],
                            ) {
                                return Err(format!("flash alias overlap {base:#x}"));
                            }
                        }
                    }
                    self.mapped[bus][n] = wanted;
                    if wanted.is_some() {
                        self.installed[bus][w] |= 1 << shift;
                    } else {
                        self.installed[bus][w] &= !(1 << shift);
                    }
                    changed = true;
                }
            }
        }
        self.active = enable;
        self.dirty.fill(0);
        self.refresh_views();
        Ok(changed)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rom_freeze_brackets_mmu_setup_without_serving_uncached_flash() {
        let mut c = Cache::default();
        let mut m = Mmu::new();
        c.attach(&mut m, &vec![0x5a; PAGE as usize]).unwrap();
        assert_eq!(c.read(CTRL + 0x150), Some(4));
        assert!(c.write(CTRL + 0x150, 1));
        assert!(c.write(CTRL + 0x148, 0xffffff));
        assert!(c.write(TABLE, 0));
        assert!(c.write(CTRL, 1));
        assert!(c.write(CTRL + 4, 0));
        c.sync(&mut m, 0, [true; 2]).unwrap();
        assert_eq!(c.read(CTRL + 0x150), Some(5));
        let mut byte = [0];
        assert!(m.read_bytes(D, &mut byte, perm::READ).is_err());
        assert!(c.write(CTRL + 0x150, 0));
        c.sync(&mut m, 0, [true; 2]).unwrap();
        assert_eq!(c.read(CTRL + 0x150), Some(0));
        m.read_bytes(D, &mut byte, perm::READ).unwrap();
        assert_eq!(byte, [0x5a]);
    }

    #[test]
    fn invalidate_finishes_at_a_boundary_and_keeps_page_table_entries() {
        let mut c = Cache::default();
        let mut m = Mmu::new();
        // Let reset-time invalidations finish before issuing a new command.
        c.sync(&mut m, 0, [false; 2]).unwrap();
        assert!(c.write(TABLE + 4, 2));
        for (reg, done) in [(CTRL + 0x28, 8), (CTRL + 0x88, 2)] {
            assert!(c.write(reg + 4, 0));
            assert!(c.write(reg + 8, 0));
            assert!(c.write(reg, 1));
            assert_eq!(c.read(reg), Some(1));
            assert!(c.sync(&mut m, 0, [false; 2]).unwrap());
            assert_eq!(c.read(reg), Some(done));
            assert!(!c.sync(&mut m, 0, [false; 2]).unwrap());
            assert_eq!(c.read(TABLE + 4), Some(2));
        }
    }

    #[test]
    fn cold_cache_ack_does_not_create_interrupts_or_enable_wrapped_flash() {
        let mut c = Cache::default();
        assert!(c.write(CTRL + 0xe0, u32::MAX));
        assert_eq!(c.read(CTRL + 0xe4), Some(0));
        assert_eq!(c.read(CTRL + 0x128), Some(0));
        assert!(c.write(CTRL + 0x128, 0));
        assert!(!c.write(CTRL + 0x128, 1));
        assert_eq!(c.read(CTRL + 0x128), Some(0));
    }
    #[test]
    fn sparse_dirty_and_owner_changes_remove_old_high_pages() {
        let mut c = Cache::default();
        let mut m = Mmu::new();
        let mut bytes = vec![0x11; 2 * PAGE as usize];
        bytes[PAGE as usize..].fill(0x22);
        c.attach(&mut m, &bytes).unwrap();
        for (off, v) in [(0x148, 0xffffff), (0, 1), (4, 2), (0x60, 1), (0x64, 0)] {
            assert!(c.write(CTRL + off, v));
        }
        for n in [0, 63, 64, 511] {
            assert!(c.write(TABLE + 4 * n, n as u32 % 2));
        }
        assert!(c.sync(&mut m, 0, [true; 2]).unwrap());
        for n in [0, 63, 64, 511] {
            for base in [D, I] {
                assert_eq!(
                    m.read_u8(base + PAGE * n, perm::READ).unwrap(),
                    if n % 2 == 0 { 0x11 } else { 0x22 }
                );
            }
        }
        // Invalidate one entry, change another, shut D but keep I installed.
        assert!(c.write(TABLE + 4 * 63, INVALID.into()));
        assert!(c.write(TABLE + 4 * 511, 0));
        assert!(c.sync(&mut m, 1, [true; 2]).unwrap());
        assert!(m.read_u8(D + PAGE * 511, perm::READ).is_err());
        assert!(m.read_u8(I + PAGE * 63, perm::READ).is_err());
        assert_eq!(m.read_u8(I + PAGE * 511, perm::READ).unwrap(), 0x11);
        assert!(c.sync(&mut m, 0, [true; 2]).unwrap());
        assert!(!c.sync(&mut m, 0, [true; 2]).unwrap());
        c.reset();
        assert!(c.sync(&mut m, 0, [true; 2]).unwrap());
        for base in [D, I] {
            for n in [0, 63, 64, 511] {
                assert!(m.read_u8(base + PAGE * n, perm::READ).is_err());
            }
        }
    }
    #[test]
    fn buses_and_register_banks_are_independent() {
        let mut c = Cache::default();
        assert_eq!(c.read(CTRL + 0x64), Some(3));
        assert_eq!(c.read(TABLE), Some(0x4000));
        assert!(c.write(CTRL + 4, 2));
        assert_eq!(c.read(CTRL + 4), Some(2));
        assert_eq!(c.read(CTRL + 0x64), Some(3));
        assert!(c.write(TABLE + 2044, 12));
        assert_eq!(c.read(TABLE + 2044), Some(12));
        assert!(!c.write(TABLE + 2048, 1));
    }
}
