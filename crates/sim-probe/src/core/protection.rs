//! Only ordinary mapped memory is projected into Icicle. MMIO has a separate
//! access path, and Flash writes always go through its controller.
use super::{perm, Core, CoreError, CoreSnapshot, Mapping};
use crate::arch::mpu::MpuState;
use icicle_vm::cpu::mem::MemoryMapping;

#[derive(Clone, Default)]
pub(crate) struct AppliedMpu {
    // Disabled contexts all share baseline; HFNMI only matters if it changes
    // effective enable, and privilege only matters for a split map.
    signature: Option<(Option<(u64, bool)>, bool)>,
    sram_wp: u64,
    overrides: Vec<(u64, u64, u8)>,
}

impl AppliedMpu {
    pub(crate) fn remap(&mut self, base: u64, size: u64) {
        self.signature = None;
        self.overrides
            .retain(|&(lo, hi, _)| hi <= base || lo >= base + size);
    }
    pub(super) fn active(&self) -> bool {
        matches!(self.signature, Some((Some(_), _)))
    }
}
impl Core {
    /// Restoring a snapshot can roll back a write to SRAM that happened *before*
    /// it was first translated. Even with identical MPU settings, a translation
    /// is only reusable if the restored COW page still backs that code.
    pub(super) fn ram_code_changed(&self, snap: &CoreSnapshot, map: &AppliedMpu) -> bool {
        if !map.active() && self.ram_code.is_none() {
            return false;
        }
        let mem = &self.vm.cpu.mem;
        let main = (
            self.memory.ram_base,
            self.memory.ram_base + self.memory.ram_size,
        );
        [Some(main), self.extra_ram_range()]
            .into_iter()
            .flatten()
            .any(|(lo, hi)| {
                mem.mapping
                    .overlapping_iter(lo..hi)
                    .any(|(start, _, entry)| {
                        let Some(MemoryMapping::Physical(m)) = entry else {
                            return false;
                        };
                        let page = mem.get_physical(m.index);
                        if !page.executed {
                            return false;
                        }
                        match snap.vm.mem.mapping.get(start) {
                            Some(MemoryMapping::Physical(old)) => !std::ptr::eq(
                                page.data(),
                                snap.vm.mem.physical.get(old.index).data(),
                            ),
                            _ => true,
                        }
                    })
            })
    }

    pub(crate) fn sync_protection(
        &mut self,
        applied: &mut AppliedMpu,
        mpu: &MpuState,
        privileged: bool,
        hfnmi: bool,
        sram_wp: u64,
    ) -> Result<(), CoreError> {
        let active = mpu.effectively_enabled(hfnmi);
        let key = (
            active.then(|| (mpu.revision(), privileged && mpu.has_priv_split())),
            self.boot_alias.is_some(),
        );
        if applied.signature == Some(key) && applied.sram_wp == sram_wp {
            return Ok(());
        }
        if !active && sram_wp == 0 && applied.overrides.is_empty() {
            applied.signature = Some(key);
            return Ok(());
        }
        let mut boundaries = mpu.boundaries();
        if sram_wp != 0 {
            boundaries.extend((0..=64).map(|n| 0x20040000 + 1024u64 * n));
        }
        for &(a, b, _) in &applied.overrides {
            boundaries.extend([a, b]);
        }
        if let Some((a, len)) = self.ram_code {
            boundaries.extend([a, a + len]);
        }
        boundaries.sort_unstable();
        boundaries.dedup();
        let mut banks = vec![
            (
                self.memory.flash_base,
                self.memory.flash_size,
                perm::READ | perm::EXEC,
            ),
            (
                self.memory.ram_base,
                self.memory.ram_size,
                perm::READ | perm::WRITE,
            ),
        ];
        if let Some(alias) = self.boot_alias {
            banks.push((alias, self.memory.flash_size, perm::READ | perm::EXEC));
        }
        if let Some(b) = self.extra_ram {
            banks.push((b.base, b.size, perm::READ | perm::WRITE));
        }
        if let Some((base, bytes)) = &self.xip {
            banks.push((*base, bytes.len() as u64, perm::READ | perm::EXEC));
        }
        banks.extend(self.readonly_data.iter().map(|&(a, n)| (a, n, perm::READ)));
        banks.sort_unstable();
        let mut next: Vec<(u64, u64, u8)> = vec![];
        let mut exec_changed = false;
        for (start, len, physical) in banks {
            let end = start + len;
            let mut a = start;
            for b in boundaries
                .iter()
                .copied()
                .filter(|&b| start < b && b < end)
                .chain([end])
            {
                let baseline = physical
                    | if self
                        .ram_code
                        .is_some_and(|(lo, n)| (lo..lo + n).contains(&a))
                    {
                        perm::EXEC
                    } else {
                        0
                    };
                let desired = if active {
                    mpu.permissions(a, privileged, hfnmi) & (physical | perm::EXEC)
                } else {
                    baseline
                };
                let desired = if (0x20040000..0x20050000).contains(&a)
                    && sram_wp & (1 << ((a - 0x20040000) / 1024)) != 0
                {
                    desired & !perm::WRITE
                } else {
                    desired
                };
                let index = applied.overrides.partition_point(|&(_, hi, _)| hi <= a);
                let old = applied
                    .overrides
                    .get(index)
                    .filter(|&&(lo, _, _)| lo <= a)
                    .map_or(baseline, |x| x.2);
                if old != desired {
                    self.apply_permissions(a, b, desired)?;
                    exec_changed |= (old ^ desired) & perm::EXEC != 0;
                }
                if desired != baseline {
                    match next.last_mut() {
                        Some((_, hi, p)) if *hi == a && *p == desired => *hi = b,
                        _ => next.push((a, b, desired)),
                    }
                }
                a = b;
            }
        }
        if exec_changed {
            self.mark_code_modified();
        }
        applied.sram_wp = sram_wp;
        applied.overrides = next;
        applied.signature = Some(key);
        Ok(())
    }

    fn apply_permissions(
        &mut self,
        mut addr: u64,
        end: u64,
        permissions: u8,
    ) -> Result<(), CoreError> {
        let mem = &mut self.vm.cpu.mem;
        while addr < end {
            let page = mem.page_aligned(addr);
            let limit = end.min(page + mem.page_size());
            let mut preserve = false;
            if let Some(index) = mem.get_physical_index(addr) {
                if index.is_zero_page() {
                    // Never mutate a shared zero page (including its permissions).
                    let mapping = Mapping {
                        perm: mem.get_perm(addr),
                        value: 0,
                    };
                    let size = mem.page_size();
                    assert!(
                        mem.unmap_memory_len(page, size) && mem.map_memory_len(page, size, mapping)
                    );
                } else {
                    preserve = permissions & perm::EXEC != 0 && mem.get_physical(index).executed;
                }
            }
            while addr < limit {
                let mut stop = limit;
                let mut bits = permissions | perm::INIT;
                if preserve {
                    let cached = mem.get_perm(addr) & perm::IN_CODE_CACHE;
                    bits |= cached;
                    stop = addr + 1;
                    while stop < limit && mem.get_perm(stop) & perm::IN_CODE_CACHE == cached {
                        stop += 1;
                    }
                }
                mem.update_perm(addr, stop - addr, bits)
                    .map_err(|error| CoreError::Memory {
                        address: addr,
                        error,
                    })?;
                addr = stop;
            }
        }
        Ok(())
    }
}
