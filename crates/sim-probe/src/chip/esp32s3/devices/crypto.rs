//! Crypto bus integration. Only these gates and cache bits are consulted
//! outside the box when no extended transaction is running.
use super::{
    super::{aes, ds, hmac, rsa},
    sha, Devices, CRYPTO_TIMED,
};
#[derive(Clone, PartialEq, Default)]
pub(super) struct Crypto {
    pub(super) aes: aes::Aes,
    pub(super) sha: sha::Sha,
    pub(super) rsa: rsa::Rsa,
}
impl Devices {
    pub(super) fn crypto_on(&self, bit: u32, deps: u32) -> bool {
        self.system.clk[1] & bit != 0 && self.system.rst[1] & (bit | deps) == 0
    }
    fn rsa_power(&self) -> bool {
        let v = self.system.rsa_pd;
        v & 4 == 0 && (v & 2 != 0 || v & 1 == 0)
    }
    pub(super) fn crypto_read(&self, addr: u64) -> Option<u32> {
        let off = addr & 4095;
        match addr & !4095 {
            hmac::BASE if off == 0x6c || self.crypto_on(32, 0) => {
                hmac::Hmac::read(self.hmac.as_deref(), off)
            }
            ds::BASE if off == 0xe0c || self.crypto_on(16, 0) => ds::Ds::read(
                self.ds.as_deref(),
                off,
                self.hmac.as_ref().is_some_and(|h| h.active()),
            ),
            aes::BASE if self.crypto_on(2, 16) => self.crypto.aes.read(off),
            sha::BASE if self.sha_clocked() => self.crypto.sha.read(off, self.crypto_on(4, 48)),
            rsa::BASE if self.crypto_on(8, 16) => self.crypto.rsa.read(off, self.rsa_power()),
            _ => None,
        }
    }
    pub(super) fn crypto_write(&mut self, addr: u64, v: u32) -> bool {
        let off = addr & 4095;
        let page = addr & !4095;
        if page == hmac::BASE || page == ds::BASE {
            return self.hmac_ds_write(page, off, v);
        }
        if (self.hmac.is_some() || self.ds.is_some())
            && v & 1 != 0
            && match (page, off) {
                (sha::BASE, 0x10 | 0x14 | 0x1c | 0x20) => self.hmac_busy() || self.ds_computing(),
                (rsa::BASE, 0x80c | 0x810 | 0x814) | (aes::BASE, 0x48) => self.ds_computing(),
                _ => false,
            }
        {
            return false;
        }
        let ok = match page {
            aes::BASE if self.crypto_on(2, 16) => self.crypto.aes.write(off, v),
            sha::BASE if self.sha_clocked() => self.crypto.sha.write(off, v, self.crypto_on(4, 48)),
            rsa::BASE if self.crypto_on(8, 16) => self.crypto.rsa.write(off, v, self.rsa_power()),
            _ => false,
        };
        if ok {
            // Key, message and context staging writes do not change a deadline.
            match (addr & !4095, off) {
                (sha::BASE, 0x10 | 0x14) if self.crypto.sha.legacy() => self.legacy_sha_due = true,
                (sha::BASE, 0x10..=0x28)
                | (aes::BASE, 0x48 | 0xac | 0xb0 | 0xb8)
                | (rsa::BASE, 0x80c..=0x81c | 0x82c) => self.crypto_update(),
                _ => (),
            }
        }
        ok
    }
    pub(super) fn crypto_reset(&mut self, old: u32, new: u32) {
        let asserted = new & !old;
        if asserted & 32 != 0
            || asserted & 20 != 0 && self.hmac.as_ref().is_some_and(|h| h.active())
        {
            self.hmac = None;
        }
        if asserted & 16 != 0 || asserted & 4 != 0 && self.ds_computing() {
            self.ds = None;
        }
        if asserted & 2 != 0 || old & 18 == 0 && new & 18 != 0 {
            if self.crypto.aes.transferring() {
                self.gdma.reset_spi(6);
            }
            self.crypto.aes = Default::default();
        }
        if asserted & 4 != 0 || old & 52 == 0 && new & 52 != 0 {
            if self.crypto.sha.transferring() {
                self.gdma.reset_spi(7);
            }
            if asserted & 4 != 0 {
                self.crypto.sha = Default::default();
            } else {
                self.crypto.sha.dependency_reset();
            }
        }
        if asserted & 8 != 0 || old & 24 == 0 && new & 24 != 0 {
            self.crypto.rsa = Default::default();
        }
        if asserted & 64 != 0 {
            self.crypto.sha.abort();
            self.crypto.aes.abort();
        }
    }
    fn hmac_busy(&self) -> bool {
        self.hmac.as_ref().is_some_and(|h| h.remaining != 0)
    }
    fn ds_computing(&self) -> bool {
        self.ds.as_ref().is_some_and(|d| d.computing())
    }
    fn sha_owned(&self) -> bool {
        self.crypto.sha.legacy()
            || self.crypto.sha.distance().is_some()
            || self.crypto.sha.transferring()
    }
    fn mpi_or_aes_owned(&self) -> bool {
        self.crypto.rsa.computing()
            || self.crypto.aes.distance().is_some()
            || self.crypto.aes.transferring()
    }
    fn hmac_clock(&self) -> bool {
        self.crypto_on(32, 20) && self.system.clk[1] & 4 != 0
    }
    fn ds_clock(&self) -> bool {
        self.crypto_on(16, 0) && (!self.ds_computing() || self.crypto_on(4, 16))
    }
    pub(super) fn hmac_ds_deadline(&self) -> Option<u64> {
        let h = self
            .hmac
            .as_ref()
            .filter(|h| h.remaining != 0 && self.hmac_clock())
            .map(|h| h.remaining);
        let d = self
            .ds
            .as_ref()
            .filter(|d| d.remaining != 0 && self.ds_clock())
            .map(|d| d.remaining);
        h.into_iter().chain(d).min()
    }
    pub(super) fn hmac_ds_update(&mut self) {
        if self.crypto_on(16, 0) {
            if let (Some(d), Some(g)) =
                (&mut self.ds, self.hmac.as_ref().and_then(|h| h.ds.as_ref()))
            {
                d.handoff(g);
            }
        }
        let bit = if self.hmac_ds_deadline().is_some() {
            super::HMAC_DS_TIMED
        } else {
            0
        };
        self.clock_ports = (self.clock_ports & !super::HMAC_DS_TIMED) | bit;
    }
    fn hmac_ds_write(&mut self, page: u64, off: u64, v: u32) -> bool {
        let ok = if page == hmac::BASE {
            if !self.crypto_on(32, 0)
                || v & 1 != 0
                    && matches!(off, 0x40 | 0x4c | 0x50 | 0x58 | 0xf4)
                    && (self.sha_owned() || self.ds_computing() || self.system.rst[1] & 20 != 0)
            {
                return false;
            }
            let h = self.hmac.get_or_insert_with(|| {
                #[cfg(test)]
                super::super::p8_idle_controls::work(73);
                Box::default()
            });
            h.write(off, v, self.keys.as_deref())
        } else {
            if !self.crypto_on(16, 0)
                || off == 0xe04
                    && v & 1 != 0
                    && (self.sha_owned()
                        || self.hmac_busy()
                        || self.mpi_or_aes_owned()
                        || self.system.rst[1] & 4 != 0)
            {
                return false;
            }
            let d = self.ds.get_or_insert_with(|| {
                #[cfg(test)]
                super::super::p8_idle_controls::work(73);
                Box::default()
            });
            d.write(off, v)
        };
        if ok
            && (page == ds::BASE && matches!(off, 0xe00 | 0xe04 | 0xe08)
                || page == hmac::BASE
                    && matches!(off, 0x40 | 0x4c | 0x50 | 0x58 | 0x5c | 0x64 | 0xf4))
        {
            self.hmac_ds_update();
        }
        ok
    }
    #[inline]
    pub(super) fn hmac_ds_distance(&self) -> Option<u64> {
        if self.clock_ports & super::HMAC_DS_TIMED == 0 {
            return None;
        }
        #[cfg(test)]
        super::super::p8_idle_controls::work(70);
        self.hmac_ds_deadline()
    }
    pub(super) fn hmac_ds_advance(&mut self, q: u64) {
        #[cfg(test)]
        super::super::p8_idle_controls::work(71);
        let mut edge = false;
        if self.hmac_clock() {
            if let Some(h) = &mut self.hmac {
                edge |= h.remaining == q;
                h.advance(q, self.keys.as_deref());
            }
        }
        if self.ds_clock() {
            if let Some(d) = &mut self.ds {
                edge |= d.remaining == q;
                d.advance(q);
            }
        }
        if edge {
            self.hmac_ds_update();
        }
    }
    pub(super) fn valid_hmac_ds_owners(&self) -> bool {
        !(self.hmac_busy() && (self.ds_computing() || self.sha_owned())
            || self.ds_computing() && (self.sha_owned() || self.mpi_or_aes_owned()))
    }
    fn extended_deadline(&self) -> Option<u64> {
        [
            (self.crypto_on(8, 16) && self.rsa_power()).then(|| self.crypto.rsa.distance()),
            self.crypto_on(2, 16).then(|| self.crypto.aes.distance()),
            self.crypto_on(4, 48).then(|| self.crypto.sha.distance()),
        ]
        .into_iter()
        .flatten()
        .flatten()
        .min()
    }
    pub(super) fn crypto_distance(&self) -> Option<u64> {
        if self.clock_ports & CRYPTO_TIMED == 0 {
            None
        } else {
            #[cfg(test)]
            super::super::p8_idle_controls::work(46);
            self.extended_deadline()
        }
    }
    pub(super) fn crypto_flags(&self) -> (bool, u8, bool, bool) {
        let a = self.crypto_on(2, 16);
        let s = self.crypto_on(4, 48);
        let r = self.crypto_on(8, 16) && self.rsa_power();
        (
            self.sha_clocked() && self.crypto.sha.legacy(),
            u8::from(r && self.crypto.rsa.irq())
                | (u8::from(a && self.crypto.aes.irq()) << 1)
                | (u8::from(s && self.crypto.sha.irq()) << 2),
            self.system.gdma_clocked()
                && (a && self.crypto.aes.transferring() || s && self.crypto.sha.transferring()),
            self.extended_deadline().is_some(),
        )
    }
    pub(super) fn crypto_update(&mut self) {
        if self.system.gdma_clocked() {
            if self.crypto_on(2, 16) && self.crypto.aes.transferring() {
                #[cfg(test)]
                super::super::p8_idle_controls::work(48);
                self.crypto.aes.pump(&mut self.gdma);
            }
            if self.crypto_on(4, 48) && self.crypto.sha.transferring() {
                #[cfg(test)]
                super::super::p8_idle_controls::work(49);
                self.crypto.sha.pump(&mut self.gdma);
            }
        }
        let timed;
        (
            self.legacy_sha_due,
            self.crypto_irq,
            self.crypto_stream,
            timed,
        ) = self.crypto_flags();
        self.clock_ports = (self.clock_ports & !CRYPTO_TIMED) | (u32::from(timed) << 15);
    }
    pub(super) fn crypto_advance(&mut self, q: u64) {
        #[cfg(test)]
        super::super::p8_idle_controls::work(47);
        if self.crypto_on(8, 16) && self.rsa_power() {
            self.crypto.rsa.elapse(q);
        }
        if self.crypto_on(2, 16) {
            self.crypto.aes.elapse(q);
        }
        if self.crypto_on(4, 48) {
            self.crypto.sha.elapse(q);
        }
        self.crypto_update();
        self.clock_ports = self.configured_ports();
    }
}
