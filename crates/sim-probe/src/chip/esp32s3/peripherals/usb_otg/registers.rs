use super::{UsbOtg, BASE, ENABLE, W1C, WRAP};
impl UsbOtg {
    pub(super) fn layout(&self, host: bool) -> bool {
        if self.rx_size == 0 || self.rx_size > 256 {
            return false;
        }
        let mut used = vec![(0, self.rx_size)];
        let parts = if host {
            &[0, 1][..]
        } else {
            &[0, 2, 3, 4, 5][..]
        };
        for &i in parts {
            let v = self.tx_size[i];
            if !host
                && i > 0
                && !self.ep[0]
                    .iter()
                    .any(|e| e.ctl & ENABLE != 0 && (e.ctl >> 22 & 15) as usize == i - 1)
            {
                continue;
            }
            let start = v & 65535;
            let end = start + (v >> 16);
            if start == end || end > 256 || used.iter().any(|&(a, b)| a < end && start < b) {
                return false;
            }
            used.push((start, end))
        }
        true
    }
    fn haint(&self) -> u32 {
        let ddma = self.ahb & 32 != 0 && self.hcfg & (1 << 23) != 0;
        self.ch.iter().enumerate().fold(0, |m, (i, c)| {
            let mask = if ddma {
                c.mask & 0x2803 | 1 << 12
            } else {
                c.mask
            };
            m | u32::from(c.int & mask != 0) << i
        })
    }
    fn epint(&self, d: usize, n: usize) -> u32 {
        let e = &self.ep[d][n];
        e.int
            | if d == 0 && e.ctl & ENABLE != 0 && self.free_device((e.ctl as usize >> 22) & 15) > 0
            {
                128
            } else {
                0
            }
    }
    fn daint(&self) -> u32 {
        let mut v = 0;
        for d in 0..2 {
            for n in 0..7 {
                let mask = self.ep_masks[d]
                    | if d == 0 && self.emp_mask & (1 << n) != 0 {
                        128
                    } else {
                        0
                    };
                if self.epint(d, n) & mask != 0 {
                    v |= 1 << (16 * d + n)
                }
            }
        }
        v
    }
    fn free_device(&self, f: usize) -> u32 {
        if f >= 5 {
            return 0;
        }
        (self.tx_size[if f == 0 { 0 } else { f + 1 }] >> 16)
            .min(256)
            .saturating_sub(self.tx[f].len() as u32)
    }
    fn free_host(&self, p: usize) -> u32 {
        let used: u32 = self
            .ch
            .iter()
            .zip(&self.tx)
            .filter(|(c, _)| usize::from(c.ctl >> 18 & 3 == 3) == p)
            .map(|(_, q)| q.len() as u32)
            .sum();
        (self.tx_size[p] >> 16).min(256).saturating_sub(used)
    }
    fn gint(&self) -> u32 {
        let da = self.daint() & self.da_mask;
        self.raw
            | u32::from(self.host)
            | u32::from(self.otgint != 0) << 2
            | u32::from(!self.status.is_empty()) << 4
            | if self.host {
                u32::from(self.free_host(0) > 0) << 5
                    | u32::from(self.port & 0x2a != 0) << 24
                    | u32::from(self.haint() & self.ha_mask != 0) << 25
                    | u32::from(self.free_host(1) > 0) << 26
            } else {
                (self.dctl & 12) << 4
                    | u32::from(da & 65535 != 0) << 18
                    | u32::from(da >> 16 != 0) << 19
            }
    }
    pub fn irq(&self) -> bool {
        self.ahb & 1 != 0 && self.gint() & self.mask != 0
    }
    pub fn peek(&self, a: u64) -> Option<u32> {
        if a & 3 != 0 {
            return None;
        }
        if a >> 12 == WRAP >> 12 {
            return Some(match a - WRAP {
                0 => self.wrap,
                4 => {
                    self.test
                        | if self.connected() || self.device_link() {
                            0x30
                        } else {
                            0
                        }
                }
                1020 => self.date,
                _ => return None,
            });
        }
        let o = a.checked_sub(BASE)? as u32;
        Some(match o {
            0 => {
                self.gotg
                    | u32::from(self.signals & 1 != 0) << 16
                    | u32::from(self.session(true)) << 18
                    | u32::from(self.session(false)) << 19
                    | u32::from(self.host) << 21
            }
            4 => self.otgint,
            8 => self.ahb,
            12 => self.usb,
            16 => {
                self.reset
                    | if self.worker.is_some() {
                        1 << 30
                    } else if self.rst_due.is_none() {
                        1 << 31
                    } else {
                        0
                    }
            }
            20 => self.gint(),
            24 => self.mask,
            28 | 32 => self.status.front().copied().unwrap_or(0),
            36 => self.rx_size,
            40 => self.tx_size[0],
            44 => self.free_host(0) | 4 << 16,
            64 => 0x4f54400a,
            68 => 0,
            72 => 0x224dd930,
            76 => 0x010004b5,
            80 => 0xd3f0a030,
            92 => self.dfifo,
            0x100..=0x110 => self.tx_size[1 + (o as usize - 256) / 4],
            0x400 => self.hcfg,
            0x404 => self.hfir,
            0x408 => u32::from(self.frame) | ((self.sof.unwrap_or(0) / 10) as u32) << 16,
            0x410 => self.free_host(1) | 8 << 16,
            0x414 => self.haint(),
            0x418 => self.ha_mask,
            0x41c => self.flb,
            0x440 => {
                self.port
                    | if self.port & 1 != 0 {
                        1 << 17 | u32::from(self.port & 256 == 0) << 10
                    } else {
                        0
                    }
            }
            0x500..=0x5ff => {
                let c = &self.ch[((o - 0x500) / 32) as usize];
                match o & 31 {
                    0 => c.ctl,
                    8 => c.int,
                    12 => c.mask,
                    16 => c.size,
                    20 => c.dma,
                    28 => c.cursor,
                    _ => return None,
                }
            }
            0x800 => self.dcfg,
            0x804 => self.dctl,
            0x808 => self.dsts,
            0x810 => self.ep_masks[0],
            0x814 => self.ep_masks[1],
            0x818 => self.daint(),
            0x81c => self.da_mask,
            0x828..=0x830 => self.daux[((o - 0x828) / 4) as usize],
            0x834 => self.emp_mask,
            0x900..=0x9df | 0xb00..=0xbdf => {
                let d = usize::from(o >= 0xb00);
                let n = ((o & 255) / 32) as usize;
                let e = &self.ep[d][n];
                match o & 31 {
                    0 => e.ctl | if n == 0 { 1 << 15 } else { 0 },
                    8 => self.epint(d, n),
                    16 => e.size,
                    20 | 28 => e.dma,
                    24 if d == 0 => self.free_device((e.ctl >> 22 & 15) as usize),
                    _ => return None,
                }
            }
            0xe00 => self.pcgc,
            0x1000..=0x1fff if self.wrap & 0x400008 != 8 => self.rx.front().copied().unwrap_or(0),
            _ => return None,
        })
    }
    pub fn read(&mut self, a: u64) -> Option<u32> {
        let v = self.peek(a)?;
        if a == BASE + 32 {
            self.status.pop_front();
        } else if (BASE + 0x1000..BASE + 0x2000).contains(&a) {
            self.rx.pop_front();
        }
        Some(v)
    }
    pub fn write(&mut self, a: u64, v: u32, apb: u64) -> bool {
        if a & 3 != 0 {
            return false;
        }
        if a >> 12 == WRAP >> 12 {
            match a - WRAP {
                0 => self.wrap = v & 0x807fffff,
                4 => self.test = v & 15,
                1020 => self.date = v,
                _ => return false,
            }
            self.lines();
            return true;
        }
        let o = (a - BASE) as u32;
        match o {
            0 => self.gotg = v & 0xc0cfe,
            4 => self.otgint &= !(v & 0xe0304),
            8 => self.ahb = v & 0x1bf,
            12 => {
                if v >> 29 & 3 == 3 {
                    return false;
                }
                self.usb = v & 0x60003f47;
                self.session_started = true
            }
            16 => {
                self.reset = (self.reset & 0x35) | (v & 0x7f5);
                if v & 0x35 != 0 {
                    self.rst_due = Some(apb * if v & 1 != 0 { 8 } else { 2 });
                    if v & 1 != 0 {
                        self.invalidate()
                    }
                }
            }
            20 => self.raw &= !(v & W1C),
            24 => self.mask = v & 0xf7fefcfe,
            36 => self.rx_size = v & 65535,
            40 => self.tx_size[0] = v,
            92 => self.dfifo = v,
            0x100..=0x110 => self.tx_size[1 + (o as usize - 256) / 4] = v,
            0x400 => self.hcfg = v & 0x07800007,
            0x404 => {
                if v & 65535 == 0 && self.sof.is_some() {
                    return false;
                }
                self.hfir = v & 0x1ffff
            }
            0x418 => self.ha_mask = v & 255,
            0x41c => self.flb = v,
            0x440 => self.hprt(v),
            0x500..=0x5ff => {
                let i = ((o - 0x500) / 32) as usize;
                let c = &mut self.ch[i];
                match o & 31 {
                    0 => self.channel_control(i, v),
                    8 => c.int &= !(v & 0x3fff),
                    12 => c.mask = v & 0x3fff,
                    16 => c.size = v & 0xe3f8ffff,
                    20 => c.dma = v,
                    28 => {}
                    _ => return false,
                }
            }
            0x800 => self.set_dcfg(v),
            0x804 => {
                self.dctl = (self.dctl & 12) | v & 0x73;
                if v & 128 != 0 {
                    self.dctl |= 4
                }
                if v & 256 != 0 {
                    self.dctl &= !4
                }
                if v & 512 != 0 {
                    self.dctl |= 8
                }
                if v & 1024 != 0 {
                    self.dctl &= !8
                }
                if v & 2 != 0 {
                    self.dev.cancel()
                }
            }
            0x810 => self.ep_masks[0] = v & 0x237f,
            0x814 => self.ep_masks[1] = v & 0xf37f,
            0x81c => self.da_mask = v & 0x007f007f,
            0x828..=0x830 => {
                self.daux[((o - 0x828) / 4) as usize] = v & match o {
                    0x828 => 65535,
                    0x82c => 4095,
                    _ => 0x07ff0fff,
                }
            }
            0x834 => self.emp_mask = v & 127,
            0x900..=0x9df | 0xb00..=0xbdf => {
                if !self.write_ep(
                    usize::from(o >= 0xb00),
                    ((o & 255) / 32) as usize,
                    o & 31,
                    v,
                ) {
                    return false;
                }
            }
            0xe00 => self.pcgc = v & 0x10f,
            0x1000..=0xffff => {
                let i = (o as usize >> 12) - 1;
                if self.wrap & 0x400008 == 8
                    || !self.layout(self.host)
                    || i >= if self.host { 8 } else { 5 }
                {
                    return false;
                }
                let free = if self.host {
                    self.free_host(usize::from(self.ch[i].ctl >> 18 & 3 == 3))
                } else {
                    self.free_device(i)
                };
                if free == 0 {
                    return false;
                }
                self.tx[i].push_back(v)
            }
            28 | 32 | 44 | 64..=80 | 0x408 | 0x410 | 0x414 | 0x808 | 0x818 => {}
            _ => return false,
        }
        self.lines();
        self.schedule(apb);
        true
    }
}
