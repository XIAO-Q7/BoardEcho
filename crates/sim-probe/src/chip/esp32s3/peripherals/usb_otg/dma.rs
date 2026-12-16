//! Physical, little-endian internal SRAM grants. Tail beats never touch padding.
use crate::chip::esp32s3::{memprot::Pms, within, D1, END_D};
use icicle_vm::cpu::mem::{perm, Mmu};
pub(super) fn span(a: u32, n: u32) -> bool {
    n == 0 || within(a, n, D1, END_D)
}
pub(super) struct Bus<'a> {
    pub mem: Option<&'a mut Mmu>,
    pub pms: &'a mut Pms,
}
impl Bus<'_> {
    pub fn beat(&mut self, a: u32, b: &mut [u8], write: bool) -> Result<(), ()> {
        #[cfg(test)]
        crate::chip::esp32s3::p8_idle_controls::work(66);
        if b.is_empty() || b.len() > 4 || !span(a, b.len() as u32) {
            return Err(());
        }
        if !self.pms.usb_permits(a, write) {
            self.pms.dma_denied(a, write, b.len());
            return Err(());
        }
        let m = self.mem.as_deref_mut().ok_or(())?;
        let need = if write { perm::WRITE } else { perm::READ };
        if (0..b.len()).any(|i| m.get_perm(u64::from(a) + i as u64) & need == 0) {
            return Err(());
        }
        if write {
            m.write_bytes(a.into(), b, perm::WRITE)
        } else {
            m.read_bytes(a.into(), b, perm::READ)
        }
        .map_err(|_| ())
    }
    pub fn word(&mut self, a: u32, w: Option<u32>) -> Result<u32, ()> {
        if a & 3 != 0 {
            return Err(());
        }
        let mut b = w.unwrap_or(0).to_le_bytes();
        self.beat(a, &mut b, w.is_some())?;
        Ok(u32::from_le_bytes(b))
    }
}
