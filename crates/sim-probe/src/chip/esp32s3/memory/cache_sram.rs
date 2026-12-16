//! Shared SRAM/cache allocation (TRM 15.3-3, 15.3-4 and 15.3-9).
//! Bank assignment, not a replacement for world-specific PMS permissions.
use icicle_vm::cpu::mem::{perm, Mmu};

pub(in crate::chip::esp32s3) const BASE: u64 = 0x600c_1000;
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
pub(in crate::chip::esp32s3) struct Allocation {
    connect: u8,
    usage: u16,
    applied: u16,
    connect_lock: bool,
    usage_lock: bool,
}
impl Default for Allocation {
    fn default() -> Self {
        Self {
            connect: 0xff,
            usage: 0x7ff,
            applied: 0x7ff,
            connect_lock: false,
            usage_lock: false,
        }
    }
}
impl Allocation {
    pub(in crate::chip::esp32s3) fn reset(&mut self) {
        *self = Self {
            applied: self.applied,
            ..Self::default()
        };
    }
    pub(in crate::chip::esp32s3) fn read(&self, off: u64) -> Option<u32> {
        Some(match off {
            0 => self.connect_lock.into(),
            4 => self.connect.into(),
            0x10 => self.usage_lock.into(),
            0x14 => self.usage.into(),
            _ => return None,
        })
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, off: u64, value: u32) -> bool {
        match off {
            0 => self.connect_lock |= value & 1 != 0,
            4 if !self.connect_lock => self.connect = value as u8,
            0x10 => self.usage_lock |= value & 1 != 0,
            0x14 if !self.usage_lock => self.usage = value as u16 & 0x7ff,
            4 | 0x14 => (), // a locked configuration ignores subsequent writes
            _ => return false,
        }
        true
    }
    /// One shared MMU follows the active core. Changing ownership revokes
    /// access at the instruction boundary without destroying the underlying pages.
    pub(in crate::chip::esp32s3) fn stable(&self) -> bool {
        self.usage == self.applied
    }
    pub(in crate::chip::esp32s3) fn sync(&mut self, m: &mut Mmu) -> Result<bool, String> {
        let changed = self.usage ^ self.applied;
        if changed == 0 {
            return Ok(false);
        }
        for bit in 0..11 {
            if changed & (1 << bit) == 0 {
                continue;
            }
            let (base, size, exec) = match bit {
                0 => (0x4037_0000, 0x4000, true),
                1 => (0x4037_4000, 0x4000, true),
                // IDF S3 memory_layout.c exposes the low 32 KiB as heap when
                // ROM assigns only DBANK1 to D-cache (usage bits [3:2] = 01).
                2 => (0x3fcf_0000, 0x8000, false),
                3 => (0x3fcf_8000, 0x8000, false),
                4 => (0x4037_8000, 0x8000, true),
                _ => (0x4038_0000 + u64::from(bit - 5u32) * 0x10000, 0x10000, true),
            };
            // SRAM1 instruction/data aliases share physical permissions.
            let p = if self.usage & (1 << bit) == 0 {
                perm::NONE
            } else {
                perm::INIT | perm::READ | perm::WRITE | if exec { perm::EXEC } else { 0 }
            };
            m.update_perm(base, size, p)
                .map_err(|e| format!("SRAM ownership at {base:#x}: {e:?}"))?;
        }
        self.applied = self.usage;
        m.clear_tlb();
        Ok(true)
    }
    /// Each two-bit selector is a bank mask, per ROM Cache_Occupy_*Cache_MEMORY.
    pub(in crate::chip::esp32s3) fn supplies(&self, bus: usize) -> bool {
        let shift = if bus == 0 { 4 } else { 0 };
        let selectors = self.connect >> shift;
        let named = (selectors | (selectors >> 2)) & 3;
        let cpu = (self.usage >> if bus == 0 { 2 } else { 0 }) as u8;
        named & !cpu & 3 != 0
    }
}
