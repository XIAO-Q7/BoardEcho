use super::{dma::Bus, host::Phase, UsbOtg, FRAME};
use crate::chip::esp32s3::memprot::Pms;
use icicle_vm::cpu::mem::Mmu;
impl UsbOtg {
    pub(super) fn desired_host(&self) -> bool {
        match self.usb >> 29 & 3 {
            1 => true,
            0 => self.owner && self.signals & 1 == 0,
            _ => false,
        }
    }
    pub(super) fn phy(&self) -> bool {
        self.owner
            && self.usb & 64 != 0
            && self.usb >> 29 & 3 != 3
            && self.wrap & (1 << 18 | 4) == 1 << 18
            && self.wrap & 96 != 96
            && self.test & 1 == 0
    }
    pub(super) fn session(&self, host: bool) -> bool {
        let level = |bit: u32, s: u32| {
            if self.gotg & (1 << bit) != 0 {
                self.gotg & (2 << bit) != 0
            } else {
                self.signals & (1 << s) != 0
            }
        };
        level(2, 3)
            && if host { level(4, 1) } else { level(6, 2) }
            && if self.wrap & 1 == 0 {
                self.signals & 16 == 0
            } else {
                self.wrap & 2 == 0
            }
    }
    pub(super) fn connected(&self) -> bool {
        self.cable() && self.pll
    }
    pub(super) fn cable(&self) -> bool {
        self.host
            && self.peer.present
            && self.phy()
            && self.session(true)
            && self.port & 4096 != 0
            && (self.wrap & (1 << 12) == 0 || self.wrap & 0x1e000 == 0x14000)
    }
    pub fn environment(&mut self, owner: bool, pll: bool, signals: u8) {
        let changed = self.owner != owner;
        self.owner = owner;
        self.pll = pll;
        self.signals = signals;
        if changed {
            self.invalidate()
        }
        self.lines()
    }
    pub fn environment_matches(&self, owner: bool, pll: bool, signals: u8) -> bool {
        self.owner == owner && self.pll == pll && self.signals == signals
    }
    pub(super) fn invalidate(&mut self) {
        self.generation += 1;
        self.worker = None;
        self.work_due = None;
        for c in &mut self.ch {
            if c.ctl >> 31 != 0 {
                c.phase = Phase::Park
            }
        }
        self.dev.cancel()
    }
    fn disconnect(&mut self) {
        self.invalidate();
        self.raw |= 1 << 29;
        self.otgint |= 4;
        self.port = (self.port & !5) | 2 | ((self.port & 4) << 1);
        self.enable_due = None;
        self.peer.clear()
    }
    pub(super) fn lines(&mut self) {
        if self.host != self.desired_host() && (self.session_started || self.owner) {
            self.role_due.get_or_insert(12000000);
        } else {
            self.role_due = None
        }
        let want = self.cable();
        if self.dev.busy() && !self.device_link() && !self.dev.contact_token() {
            self.dev.cancel()
        }
        if !want && self.port & 1 != 0 {
            if self.port & 256 == 0 {
                self.disconnect()
            } else {
                self.enable_due = None
            }
            self.line_due = None
        } else if want && self.port & 1 == 0 {
            if self.wrap & 16 != 0 {
                self.port |= 3;
                self.line_due = None
            } else {
                self.line_due.get_or_insert(10);
            }
        } else {
            self.line_due = None
        }
        if self.port & 0x1185 == 0x1005 && self.cable() {
            self.sof.get_or_insert(self.frame_len());
        } else {
            self.sof = None;
            self.sof_guard = None
        }
    }
    fn frame_len(&self) -> u64 {
        let n = self.hfir & 65535;
        if n == 0 {
            FRAME
        } else {
            u64::from(n) * 10
        }
    }
    pub(super) fn hprt(&mut self, v: u32) {
        let old = self.port;
        self.port = (old & !(0x1f1c0 | (v & 0x2a))) | (v & 0x1f1c0);
        if old & 128 != 0 && v & 128 == 0 && (old & 64 == 0 || self.resume_age < 9600000) {
            self.port |= 128
        }
        if (old ^ v) & 64 != 0 {
            self.resume_age = 0
        }
        if v & 4 != 0 && old & 4 != 0 {
            self.port = self.port & !4 | 8;
            self.invalidate()
        }
        if (v ^ old) & 256 != 0 {
            if v & 256 != 0 {
                if self.port & 4 != 0 {
                    self.port = self.port & !4 | 8
                }
                self.invalidate();
                self.reset_age = 0;
                self.enable_due = None
            } else {
                if self.connected() && self.reset_age >= 4800000 {
                    self.peer.clear();
                    self.peer.resets += 1;
                    self.enable_due = Some(10)
                }
                self.reset_age = 0
            }
        }
        if v & 4096 == 0 {
            self.enable_due = None
        }
        self.lines()
    }
    pub(super) fn work_running(&self) -> bool {
        self.worker
            .is_some_and(|i| self.ch[i as usize].phase == Phase::Halt)
            || self.wire_running() && self.port & 128 == 0 && self.wrap & 0x400008 != 8
    }
    fn wire_running(&self) -> bool {
        self.pll && self.pcgc & 3 == 0
    }
    pub fn distance(&self) -> Option<u64> {
        let wire = self.wire_running();
        [
            self.rst_due,
            self.role_due,
            wire.then_some(self.line_due).flatten(),
            wire.then_some(self.enable_due).flatten(),
            wire.then_some(self.sof).flatten(),
            wire.then_some(self.sof_guard).flatten(),
            self.work_running().then_some(self.work_due).flatten(),
            wire.then_some(self.dev.due).flatten(),
            (wire && self.port & 256 != 0 && self.reset_age < 4800000)
                .then(|| 4800000 - self.reset_age),
            (wire && self.port & 64 != 0 && self.resume_age < 9600000)
                .then(|| 9600000 - self.resume_age),
        ]
        .into_iter()
        .flatten()
        .min()
    }
    pub fn arbitrate(&mut self, competing: bool) -> bool {
        if !competing {
            return true;
        }
        let win = self.priority;
        self.priority = !win;
        win
    }
    pub fn advance(&mut self, q: u64, apb: u64, mem: Option<&mut Mmu>, pms: &mut Pms, defer: bool) {
        fn elapsed(d: &mut Option<u64>, q: u64) -> bool {
            if let Some(n) = d {
                if *n <= q {
                    *d = None;
                    return true;
                }
                *n -= q
            }
            false
        }
        let rst = elapsed(&mut self.rst_due, q);
        let role = elapsed(&mut self.role_due, q);
        let wire = self.wire_running();
        let running = self.work_running();
        let line = wire && elapsed(&mut self.line_due, q);
        let en = wire && elapsed(&mut self.enable_due, q);
        let frame = wire && elapsed(&mut self.sof, q);
        let work = running && elapsed(&mut self.work_due, q);
        let dev = wire && elapsed(&mut self.dev.due, q);
        if wire {
            elapsed(&mut self.sof_guard, q);
            if self.port & 64 != 0 {
                self.resume_age = (self.resume_age + q).min(9600000)
            }
        }
        if wire && self.port & 256 != 0 {
            self.reset_age = (self.reset_age + q).min(4800000)
        }
        if rst {
            if self.reset & 1 != 0 {
                self.core_reset();
                self.lines();
                return;
            }
            if self.reset & 16 != 0 {
                self.rx.clear();
                self.status.clear()
            }
            if self.reset & 32 != 0 {
                let f = (self.reset >> 6 & 31) as usize;
                if f == 16 {
                    self.tx.iter_mut().for_each(|q| q.clear())
                } else if self.host {
                    for (i, c) in self.ch.iter().enumerate() {
                        if usize::from(c.ctl >> 18 & 3 == 3) == f {
                            self.tx[i].clear()
                        }
                    }
                } else if f < 5 {
                    self.tx[f].clear()
                }
            }
            if self.reset & 4 != 0 {
                self.frame = 0x3fff
            }
            self.reset &= !0x35
        }
        if role {
            self.host = self.desired_host();
            self.invalidate();
            self.raw |= 1 << 28;
            self.lines()
        }
        if line && self.connected() {
            self.port |= 3;
            self.otgint |= 1 << 19
        }
        if en && self.connected() && self.port & 256 == 0 {
            self.port |= 12;
            self.lines()
        }
        if frame {
            #[cfg(test)]
            crate::chip::esp32s3::p8_idle_controls::work(67);
            self.frame = (self.frame + 1) & 0x3fff;
            self.raw |= 8;
            self.sof = Some(self.frame_len());
            self.sof_guard = Some(1400.min(self.frame_len()))
        }
        let mut bus = Bus { mem, pms };
        if work && self.worker.is_some() {
            if defer {
                self.work_due = Some(apb)
            } else {
                self.host_edge(&mut bus, apb)
            }
        }
        if dev && self.dev.busy() {
            if defer {
                self.dev.due = Some(apb)
            } else {
                self.device_edge(&mut bus, apb)
            }
        }
        self.schedule(apb)
    }
}
