//! One arbiter grant. Only internal DMA transactions ever enter the VM MMU.
use crate::chip::esp32s3::{
    extmem::{self, Cache, Target},
    memprot::Pms,
    psram::{Psram, Region},
    within, D1, END_D,
};
use icicle_vm::cpu::mem::{perm, Mmu};

pub(in crate::chip::esp32s3) struct Memory<'a> {
    pub mem: &'a mut Mmu,
    pub pms: &'a mut Pms,
    pub cache: &'a mut Cache,
    pub chip: Option<(&'a mut Psram, Region<'a>)>,
    pub ready: [bool; 2],
    pub now: u64,
}
#[derive(Clone, Debug, PartialEq)]
pub(in crate::chip::esp32s3) enum Transport {
    MmuPoweredDown,
    Missing,
    OutsideChip,
    NotReady,
}
#[derive(Clone, Debug, PartialEq)]
pub(in crate::chip::esp32s3) struct Diagnostic {
    reason: Transport,
    channel: u8,
    write: bool,
    request: u8,
    va: u32,
    pa: Option<usize>,
    quantum: u64,
}
impl Diagnostic {
    pub fn valid(&self, now: u64) -> bool {
        self.channel < 5
            && super::gdma::endpoint(self.request.into())
            && (self.request != 7 || !self.write)
            && self.quantum <= now
            && (extmem::D..extmem::D + 0x2000000).contains(&u64::from(self.va))
            && match self.reason {
                Transport::MmuPoweredDown => self.pa.is_none(),
                _ => self.pa.is_some(),
            }
    }
}
#[derive(Clone, Default, PartialEq)]
pub(in crate::chip::esp32s3) struct Reject {
    pub addr: u32,
    pub status: u32,
    pub raw: bool,
    pub ena: bool,
}
pub(in crate::chip::esp32s3) enum Fault {
    Descriptor,
    Translation,
    Transport(Diagnostic),
}
pub(in crate::chip::esp32s3) struct Bus<'a, 'b> {
    pub memory: &'a mut Memory<'b>,
    pub reject: &'a mut Reject,
    pub channel: u8,
    pub request: u8,
}
impl Bus<'_, '_> {
    pub fn check(&mut self, a: u32, n: usize, write: bool) -> Result<(), Fault> {
        if !super::gdma::endpoint(self.request.into()) || !within(a, n as u32, D1, END_D) {
            return Err(Fault::Descriptor);
        }
        let required = if write { perm::WRITE } else { perm::READ };
        for offset in 0..n {
            let addr = a + offset as u32;
            if !self.memory.pms.dma_permits(self.request, addr, write)
                || self.memory.mem.get_perm(addr.into()) & required == 0
            {
                self.memory.pms.dma_denied(addr, write, n - offset);
                return Err(Fault::Descriptor);
            }
        }
        Ok(())
    }
    pub fn word(&mut self, a: u32) -> Result<u32, Fault> {
        self.memory
            .mem
            .read(a.into(), perm::READ)
            .map(u32::from_le_bytes)
            .map_err(|_| Fault::Descriptor)
    }
    // A natural burst cannot straddle a permission split, MMU page or physical chip end.
    pub fn block(&mut self, va: u32, bytes: &mut [u8], write: bool) -> Result<(), Fault> {
        if !self.memory.pms.edma.permits(self.request, va, write) {
            if !self.reject.raw {
                self.reject.raw = true;
                self.reject.addr = va;
                self.reject.status = (1 << u32::from(write))
                    | u32::from(self.channel) << 2
                    | u32::from(self.request) << 6;
            }
            if !write {
                for (i, b) in bytes.iter_mut().enumerate() {
                    *b = 0xdeadbeaf_u32.to_le_bytes()[(va as usize + i) & 3]
                }
            }
            return Ok(());
        }
        let diag = |reason, pa| {
            Fault::Transport(Diagnostic {
                reason,
                pa,
                channel: self.channel,
                request: self.request,
                va,
                write,
                quantum: self.memory.now,
            })
        };
        if !self.memory.cache.mmu_powered() {
            return Err(diag(Transport::MmuPoweredDown, None));
        }
        let Some((Target::Psram, pa)) = self
            .memory
            .cache
            .translate((u64::from(va) - extmem::D) as usize)
        else {
            self.memory.cache.dma_fault(va, write);
            return Err(Fault::Translation);
        };
        let (chip, region) = self
            .memory
            .chip
            .as_mut()
            .ok_or_else(|| diag(Transport::Missing, Some(pa)))?;
        if !region.contains(pa, bytes.len()) {
            return Err(diag(Transport::OutsideChip, Some(pa)));
        }
        if !self.memory.ready[usize::from(write)] {
            return Err(diag(Transport::NotReady, Some(pa)));
        }
        if write {
            chip.store_burst(pa, bytes)
        } else {
            chip.read_burst(pa, bytes);
        }
        Ok(())
    }
}
