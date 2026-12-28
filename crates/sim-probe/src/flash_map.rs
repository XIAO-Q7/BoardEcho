//! Read-only, on-demand flash observation. Offsets are relative to `base`.
//! `changed` compares committed bytes against the loaded image, not a write log.
use crate::core::{BootImageView, ImagePlacement};
use crate::ip::component::Component;
use crate::session::Session;
mod partitions;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Program,
    Erase,
    Both,
    Staging,
}

#[derive(Debug)]
pub struct Unit {
    pub bank: Option<u32>,
    pub number: u32,
    pub offset: u32,
    pub size: u32,
    pub protected: bool,
    pub activity: Option<Activity>,
    pub blank: bool,
    pub changed: bool,
}

#[derive(Debug)]
pub struct FlashMap {
    pub model: &'static str,
    pub base: u32,
    pub capacity: u32,
    pub locked: bool,
    pub units: Vec<Unit>,
    pub partitions: Option<PartitionTable>,
}

#[derive(Debug)]
pub struct PartitionTable {
    pub offset: u32,
    pub status: &'static str,
    pub entries: Vec<Partition>,
}

#[derive(Debug)]
pub struct Partition {
    pub label: String,
    pub kind: u8,
    pub subtype: u8,
    pub offset: u32,
    pub size: u32,
    pub flags: u32,
}

impl Session {
    /// Compare with the loader's physical segments, not ELF section/file offsets.
    pub fn flash_map(&self) -> Result<FlashMap, String> {
        let original = self.program_flash(None)?;
        let rt = self.runtime().ok_or("Load firmware first")?;
        let capacity = original.len() as u32;
        let base = rt.memory_layout().flash_base as u32;
        self.compare_flash(base, capacity, &original)
    }

    pub fn committed_flash(&self) -> Result<Vec<u8>, String> {
        self.runtime()
            .ok_or("Load firmware first")?
            .committed_flash()?
            .ok_or_else(|| "No programmable Flash".into())
    }

    /// An external programmer overlays only the physical image spans. Without
    /// existing media this reconstructs the original factory contents.
    pub fn program_flash(&self, existing: Option<Vec<u8>>) -> Result<Vec<u8>, String> {
        let rt = self.runtime().ok_or("Load firmware first")?;
        let cfg = self.load_config().ok_or("No loaded image")?;
        let mem = rt.memory_layout();
        let base = u32::try_from(mem.flash_base).map_err(|_| "Invalid Flash base")?;
        let capacity = u32::try_from(mem.flash_size).map_err(|_| "Invalid Flash size")?;
        if capacity == 0 || capacity > 0x200000 || base.checked_add(capacity).is_none() {
            return Err("Unsupported STM32 Flash geometry".into());
        }
        let image = BootImageView::parse_at(
            &cfg.image,
            mem,
            rt.extra_ram_range().map(|(lo, hi)| (lo, hi - lo)),
            ImagePlacement {
                load_addr: cfg.load_addr,
                boot_vtor: cfg.boot_vtor,
            },
        )
        .map_err(|e| format!("Cannot reconstruct Flash layout: {e:?}"))?;
        let mut original = existing.unwrap_or_else(|| vec![0xff; capacity as usize]);
        if original.len() != capacity as usize {
            return Err("Flash capacity mismatch".into());
        }
        for (addr, data) in image.segments {
            if let Some(off) = addr
                .checked_sub(mem.flash_base)
                .filter(|&o| o < mem.flash_size)
            {
                let start = off as usize;
                original
                    .get_mut(start..start + data.len())
                    .ok_or("Segment exceeds Flash")?
                    .copy_from_slice(&data);
            }
        }
        Ok(original)
    }
    fn compare_flash(&self, base: u32, capacity: u32, original: &[u8]) -> Result<FlashMap, String> {
        let rt = self.runtime().ok_or("Load firmware first")?;
        let (model, locked, mut units) = rt.flash_geometry()?;
        let live = rt.flash_bytes()?;
        let mut covered = 0;
        for unit in &mut units {
            if unit.offset != covered || unit.offset + unit.size > capacity {
                return Err("Incomplete Flash sector".into());
            }
            covered += unit.size;
            let range = unit.offset as usize..covered as usize;
            unit.blank = live[range.clone()].iter().all(|&b| b == 255);
            unit.changed = live[range.clone()] != original[range];
        }
        if covered != capacity {
            return Err("Unsupported Flash geometry".into());
        }
        Ok(FlashMap {
            model,
            base,
            capacity,
            locked,
            units,
            partitions: None,
        })
    }
}

impl crate::Machine {
    pub(crate) fn flash_geometry(
        &self,
        base: u64,
        capacity: u64,
    ) -> Result<(&'static str, bool, Vec<Unit>), String> {
        for c in self.components.iter() {
            match c {
                Component::FlashF4(f) if u64::from(f.base) == base => {
                    return Ok(("f4", f.locked(), f.units(capacity)))
                }
                Component::FlashH5(f) if u64::from(f.base) == base => {
                    return Ok(("h5", f.locked(), f.units(capacity)))
                }
                Component::FlashU5(f) if u64::from(f.base) == base => {
                    return Ok(("u5", f.locked(), f.units(capacity)))
                }
                _ => (),
            }
        }
        Err("No supported Flash controller on this board".into())
    }
}
