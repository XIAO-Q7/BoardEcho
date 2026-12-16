//! Unified Cortex-M protection regions. Addresses and exclusive ends use u64
//! so a PMSAv7 region can cover all 4 GiB without wrapping.
use icicle_vm::cpu::mem::perm::{EXEC, READ, WRITE};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MpuArch {
    #[default]
    V7M,
    V8M,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Region {
    base: u32,
    attr: u32,
}

#[derive(Clone, Debug, Default)]
pub struct MpuState {
    arch: MpuArch,
    ctrl: u32,
    rnr: usize,
    regions: [Region; 8],
    mair: [u32; 2],
    revision: u64,
    priv_split: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct MpuFault {
    pub pc: u32,
    pub address: u32,
    pub write: bool,
    pub exec: bool,
}

impl Region {
    fn span(self, arch: MpuArch) -> Option<(u64, u64)> {
        if self.attr & 1 == 0 {
            return None;
        }
        let base = u64::from(self.base & !31);
        match arch {
            MpuArch::V7M => {
                let size = (self.attr >> 1) & 31;
                if size < 4 {
                    return None;
                }
                let len = 1u64 << (size + 1);
                let start = base & !(len - 1);
                Some((start, start + len))
            }
            MpuArch::V8M => {
                let end = u64::from(self.attr | 31) + 1;
                (base < end).then_some((base, end))
            }
        }
    }
    fn permissions(self, arch: MpuArch, privileged: bool) -> u8 {
        let (rw, xn) = match arch {
            MpuArch::V7M => (
                match (self.attr >> 24) & 7 {
                    1 if privileged => READ | WRITE,
                    2 if privileged => READ | WRITE,
                    2 => READ,
                    3 => READ | WRITE,
                    5 if privileged => READ,
                    6 | 7 => READ,
                    _ => 0,
                },
                self.attr & (1 << 28) != 0,
            ),
            MpuArch::V8M => (
                match (self.base >> 1) & 3 {
                    0 if privileged => READ | WRITE,
                    1 => READ | WRITE,
                    2 if privileged => READ,
                    3 => READ,
                    _ => 0,
                },
                self.base & 1 != 0,
            ),
        };
        rw | if !xn && rw & READ != 0 { EXEC } else { 0 }
    }
    fn matches(self, arch: MpuArch, addr: u64) -> bool {
        let Some((lo, hi)) = self.span(arch) else {
            return false;
        };
        if !(lo..hi).contains(&addr) {
            return false;
        }
        arch != MpuArch::V7M
            || hi - lo < 256
            || self.attr & (1 << (8 + (addr - lo) / ((hi - lo) / 8))) == 0
    }
}

impl MpuState {
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn has_priv_split(&self) -> bool {
        self.priv_split
    }
    pub fn effectively_enabled(&self, hfnmi: bool) -> bool {
        self.ctrl & 1 != 0 && (!hfnmi || self.ctrl & 2 != 0)
    }
    pub(super) fn reset(&mut self, arch: MpuArch) {
        *self = Self {
            arch,
            revision: self.revision + 1,
            ..Self::default()
        };
    }
    pub(super) fn select(&mut self, id: u32) {
        let arch = if (id >> 4) & 0xfff == 0xd21 {
            MpuArch::V8M
        } else {
            MpuArch::V7M
        };
        if arch != self.arch {
            self.reset(arch)
        }
    }
    pub(super) fn reset_copy(&self) -> Self {
        let mut state = self.clone();
        state.reset(self.arch);
        state
    }
    fn index(&self, address: u64) -> usize {
        let alias = ((address - 0xe000_ed9c) / 8) as usize;
        if self.arch == MpuArch::V8M && alias != 0 {
            (self.rnr & !3) | alias
        } else {
            self.rnr
        }
    }
    pub(super) fn read(&self, address: u64) -> Option<u32> {
        Some(match address {
            0xe000_ed90 => 8 << 8,
            0xe000_ed94 => self.ctrl,
            0xe000_ed98 => self.rnr as u32,
            0xe000_ed9c..=0xe000_edb8 => {
                let r = self.regions[self.index(address)];
                if address & 4 == 0 {
                    r.attr
                } else if self.arch == MpuArch::V7M {
                    r.base | self.rnr as u32
                } else {
                    r.base
                }
            }
            0xe000_edc0 | 0xe000_edc4 if self.arch == MpuArch::V8M => {
                self.mair[((address >> 2) & 1) as usize]
            }
            _ => return None,
        })
    }
    pub(super) fn write(&mut self, address: u64, v: u32) {
        let old_rnr = self.rnr;
        let (slot, value) = match address {
            0xe000_ed94 => (&mut self.ctrl, v & 7),
            0xe000_ed98 => {
                self.rnr = (v & 7) as usize;
                self.revision += u64::from(self.rnr != old_rnr);
                return;
            }
            0xe000_ed9c..=0xe000_edb8 => {
                let v7 = self.arch == MpuArch::V7M;
                if v7 && address & 4 != 0 && v & 16 != 0 && v & 15 < 8 {
                    self.rnr = (v & 7) as usize
                }
                let i = self.index(address);
                if address & 4 != 0 {
                    (&mut self.regions[i].base, if v7 { v & !31 } else { v })
                } else {
                    (
                        &mut self.regions[i].attr,
                        v & if v7 { 0x173f_ff3f } else { 0xffff_ffef },
                    )
                }
            }
            0xe000_edc0 | 0xe000_edc4 if self.arch == MpuArch::V8M => {
                (&mut self.mair[((address >> 2) & 1) as usize], v)
            }
            _ => return,
        };
        if *slot != value || self.rnr != old_rnr {
            *slot = value;
            self.revision += 1;
            self.priv_split = self.ctrl & 1 != 0
                && (self.ctrl & 4 != 0
                    || self.regions.iter().any(|r| {
                        r.attr & 1 != 0
                            && r.permissions(self.arch, true) != r.permissions(self.arch, false)
                    }));
        }
    }
    pub(crate) fn permissions(&self, addr: u64, privileged: bool, hfnmi: bool) -> u8 {
        if (0xe000_0000..0xe010_0000).contains(&addr) {
            return if privileged { READ | WRITE } else { 0 };
        }
        if self.effectively_enabled(hfnmi) {
            let mut hit = None;
            for r in self.regions.iter().rev() {
                if r.matches(self.arch, addr) {
                    if hit.is_some() {
                        return 0;
                    }
                    hit = Some(r.permissions(self.arch, privileged));
                    if self.arch == MpuArch::V7M {
                        break;
                    }
                }
            }
            if let Some(p) = hit {
                return p;
            }
            if !privileged || self.ctrl & 4 == 0 {
                return 0;
            }
        }
        READ | WRITE
            | if addr < 0x4000_0000 || (0x6000_0000..0xa000_0000).contains(&addr) {
                EXEC
            } else {
                0
            }
    }

    // Every permission boundary is aligned to at least 32 bytes.
    pub(crate) fn allows(
        &self,
        addr: u64,
        len: u64,
        access: u8,
        privileged: bool,
        hfnmi: bool,
    ) -> bool {
        let end = addr.saturating_add(len);
        if end > 1 << 32 {
            return false;
        }
        let mut cursor = addr;
        while cursor < end {
            if self.permissions(cursor, privileged, hfnmi) & access != access {
                return false;
            }
            cursor = (cursor | 31) + 1;
        }
        true
    }
    /// Effective permission interval around a denied access (exclusive end).
    pub(super) fn interval(&self, address: u32) -> (u64, u64) {
        let bounds = self.boundaries();
        let i = bounds.partition_point(|&v| v <= u64::from(address));
        (
            i.checked_sub(1).map_or(0, |j| bounds[j]),
            bounds.get(i).copied().unwrap_or(1 << 32),
        )
    }
    pub(crate) fn boundaries(&self) -> Vec<u64> {
        let mut b = vec![
            0x4000_0000,
            0x6000_0000,
            0xa000_0000,
            0xe000_0000,
            0xe010_0000,
        ];
        for r in self.regions {
            if let Some((lo, hi)) = r.span(self.arch) {
                b.extend([lo, hi]);
                if self.arch == MpuArch::V7M && hi - lo >= 256 && r.attr & 0xff00 != 0 {
                    b.extend((1..8).map(|i| lo + i * ((hi - lo) / 8)));
                }
            }
        }
        b.sort_unstable();
        b.dedup();
        b
    }
}
