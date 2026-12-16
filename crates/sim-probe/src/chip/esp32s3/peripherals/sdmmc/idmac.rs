//! One checked internal SRAM transaction per grant. External memory is never translated.
use crate::chip::esp32s3::{memprot::Pms, within, D1, END_D};
use icicle_vm::cpu::mem::{perm, Mmu};

#[derive(Clone, PartialEq, Default)]
pub(super) struct Idmac {
    pub state: u8,
    pub error_close: Option<bool>,
    pub direction: bool,
    pub desc: u32,
    pub buf: u32,
    pub words: [u32; 4],
    pub fetch: u8,
    pub offset: u32,
    pub left: u32,
    pub status: u32,
    pub code: u32,
    pub due: Option<u64>,
}
impl Idmac {
    pub fn close_error(&mut self, mem: &mut Mmu, pms: &mut Pms) {
        let write = self.error_close.take().unwrap();
        if word(
            mem,
            pms,
            self.desc,
            Some(self.words[0] & !(1 << 31) | 1 << 30),
        )
        .is_err()
        {
            self.status |= 4;
            self.code = if write { 1 } else { 2 };
        }
        self.due = None;
        self.state = 0
    }
    pub fn poll(&mut self, apb: u64) {
        if self.state == 1 {
            self.start(self.desc, apb)
        }
    }
    pub fn start(&mut self, addr: u32, apb: u64) {
        self.desc = addr;
        self.state = 2;
        self.fetch = 0;
        self.offset = 0;
        self.left = 0;
        self.due = Some(apb)
    }
    pub fn summary(&mut self, en: u32) {
        if self.status & en & 3 != 0 {
            self.status |= 256
        }
        if self.status & en & 0x14 != 0 {
            self.status |= 512
        }
    }
    pub fn grant(
        &mut self,
        bus: (&mut Mmu, &mut Pms),
        fifo: &mut std::collections::VecDeque<(u32, u8)>,
        host: &mut u32,
        limit: u32,
        write: bool,
        apb: u64,
    ) -> Result<(), ()> {
        let (mem, pms) = bus;
        self.direction = write;
        self.due = None;
        match self.state {
            2 => {
                let a = self.desc.checked_add(u32::from(self.fetch) * 4).ok_or(())?;
                self.words[self.fetch as usize] = word(mem, pms, a, None)?;
                if self.fetch == 0 && self.words[0] >> 31 == 0 {
                    self.state = 1;
                    self.status |= 16;
                    return Ok(());
                }
                self.fetch += 1;
                if self.fetch == 4 {
                    self.state = 3
                }
            }
            3 => {
                let [ctl, len, buf, next] = self.words;
                let available = limit.checked_sub(*host).ok_or(())?;
                if ctl & !0xc000003e != 0
                    || ctl & 16 == 0
                    || (*host == 0 && ctl & 8 == 0)
                    || len == 0
                    || len > 8188
                    || (len | buf) & 3 != 0
                    || limit != u32::MAX
                        && ((ctl & 4 != 0) != (len >= available)
                            || len > available.saturating_add(3))
                    || (ctl & 4 == 0
                        && ctl & 32 == 0
                        && (next & 3 != 0 || !within(next, 16, D1, END_D)))
                {
                    return Err(());
                }
                self.buf = buf;
                self.left = len.min(available);
                self.state = if write { 4 } else { 5 };
            }
            4..=7 => {
                let n = self.left.min(4) as u8;
                if write {
                    if fifo.len() == 32 {
                        self.state = 4;
                        return Ok(());
                    }
                    fifo.push_back((word(mem, pms, self.buf, None)?, n));
                } else {
                    let Some(&(w, valid)) = fifo.front() else {
                        self.state = 5;
                        return Ok(());
                    };
                    if valid != n {
                        return Err(());
                    }
                    word(mem, pms, self.buf, Some(w))?;
                    fifo.pop_front();
                }
                *host = host.checked_add(u32::from(n)).ok_or(())?;
                self.offset += u32::from(n);
                self.left -= u32::from(n);
                if self.left == 0 {
                    self.state = 8
                } else {
                    self.buf = self.buf.checked_add(4).ok_or(())?;
                    self.state = if write { 6 } else { 7 }
                }
            }
            8 => {
                let ctl = self.words[0];
                word(mem, pms, self.desc, Some(ctl & 0x3fffffff))?;
                if ctl & 2 == 0 {
                    self.status |= if write { 1 } else { 2 }
                }
                if ctl & 4 != 0 {
                    self.state = 0;
                    return Ok(());
                }
                self.state = 2;
                self.fetch = 0;
                self.offset = 0;
                // ER redirects to the programmed base in the host, after this grant.
                self.desc = self.words[3];
            }
            _ => return Err(()),
        }
        self.due = Some(apb);
        Ok(())
    }
}
fn word(mem: &mut Mmu, pms: &mut Pms, a: u32, w: Option<u32>) -> Result<u32, ()> {
    #[cfg(test)]
    crate::chip::esp32s3::p8_idle_controls::work(59);
    if a & 3 != 0 || !within(a, 4, D1, END_D) {
        return Err(());
    }
    if !pms.sdio_permits(a, w.is_some()) {
        pms.dma_denied(a, w.is_some(), 4);
        return Err(());
    }
    if let Some(v) = w {
        mem.write(a.into(), v.to_le_bytes(), perm::WRITE)
            .map_err(|_| ())?;
        Ok(v)
    } else {
        mem.read(a.into(), perm::READ)
            .map(u32::from_le_bytes)
            .map_err(|_| ())
    }
}
