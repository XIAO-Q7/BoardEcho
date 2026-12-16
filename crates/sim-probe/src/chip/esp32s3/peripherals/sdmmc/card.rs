//! SD memory protocol and sparse zero-based medium. Only complete sectors are published.
use std::{collections::BTreeMap, rc::Rc};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Profile {
    Sdhc,
    Sdsc,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CardAction {
    Attach {
        profile: Profile,
        capacity_mib: u32,
        write_protected: bool,
    },
    Detach,
    SetWriteProtect(bool),
}

#[derive(Clone, PartialEq)]
pub(super) struct Card {
    pub profile: Profile,
    pub sectors: u32,
    pub wp: bool,
    pub pages: BTreeMap<u32, Rc<[u8; 4096]>>,
    pub state: u8,
    pub width: u8,
    pub hs: bool,
    app: bool,
    ready: Option<u64>,
    errors: u32,
    erasing: bool,
    erase: [Option<u32>; 2],
    pub busy: u64,
    written: u32,
}
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Payload {
    Sector(u32),
    Scr,
    Status,
    Switch(u8, bool),
    Written,
}
#[derive(Clone, PartialEq, Default)]
pub(super) struct Reply {
    pub words: [u32; 4],
    pub long: bool,
    pub data: Option<(Payload, u32, bool, bool)>,
}
impl Reply {
    fn short(word: u32) -> Self {
        Self {
            words: [word, 0, 0, 0],
            ..Default::default()
        }
    }
    fn long(words: [u32; 4]) -> Self {
        Self {
            words,
            long: true,
            ..Default::default()
        }
    }
}
impl Card {
    pub fn new(profile: Profile, capacity_mib: u32, wp: bool) -> Self {
        Self {
            profile,
            sectors: capacity_mib * 2048,
            wp,
            pages: Default::default(),
            state: 0,
            width: 1,
            hs: false,
            app: false,
            ready: None,
            errors: 0,
            erasing: false,
            erase: [None; 2],
            busy: 0,
            written: 0,
        }
    }
    pub fn sector(&self, lba: u32) -> Option<[u8; 512]> {
        (lba < self.sectors).then(|| {
            self.pages.get(&(lba / 8)).map_or([0; 512], |p| {
                let off = (lba % 8 * 512) as usize;
                p[off..off + 512].try_into().unwrap()
            })
        })
    }
    pub fn store(&mut self, lba: u32, bytes: &[u8; 512]) -> bool {
        #[cfg(test)]
        crate::chip::esp32s3::p8_idle_controls::work(60);
        if self.wp {
            self.errors |= 1 << 26;
        }
        if self.wp || lba >= self.sectors {
            return false;
        }
        let key = lba / 8;
        let off = (lba % 8 * 512) as usize;
        if bytes.iter().any(|&v| v != 0) || self.pages.contains_key(&key) {
            let page = self.pages.entry(key).or_insert_with(|| Rc::new([0; 4096]));
            Rc::make_mut(page)[off..off + 512].copy_from_slice(bytes);
            if page.iter().all(|&b| b == 0) {
                self.pages.remove(&key);
            }
        }
        self.written = self.written.saturating_add(1);
        true
    }
    pub fn digest(&self) -> String {
        #[cfg(test)]
        crate::chip::esp32s3::p8_idle_controls::work(61);
        use crate::adapters::json::{sha256_compress, SHA256_IV};
        use std::fmt::Write;
        let mut h = SHA256_IV;
        let mut block = [0; 64];
        let mut used = 0;
        let length = self.pages.len() as u64 * 4100;
        let mut feed = |mut bytes: &[u8]| {
            while !bytes.is_empty() {
                let n = bytes.len().min(64 - used);
                block[used..used + n].copy_from_slice(&bytes[..n]);
                used += n;
                bytes = &bytes[n..];
                if used == 64 {
                    sha256_compress(&mut h, &block);
                    used = 0
                }
            }
        };
        for (index, page) in &self.pages {
            feed(&index.to_le_bytes());
            feed(&page[..])
        }
        let mut end = [0; 128];
        end[0] = 0x80;
        let n = 64 - ((length + 8) % 64) as usize;
        end[n..n + 8].copy_from_slice(&(length * 8).to_be_bytes());
        feed(&end[..n + 8]);
        let mut result = String::with_capacity(64);
        for w in h {
            write!(result, "{w:08x}").unwrap()
        }
        result
    }
    pub fn finish_busy(&mut self) {
        if self.erasing {
            let [Some(a), Some(b)] = self.erase else {
                unreachable!()
            };
            if !self.wp {
                self.pages.retain(|&key, p| {
                    let first = key * 8;
                    if first > b || first + 7 < a {
                        return true;
                    }
                    if a <= first && b >= first + 7 {
                        return false;
                    }
                    Rc::make_mut(p)[(a.saturating_sub(first) * 512) as usize
                        ..=((b - first).min(7) * 512 + 511) as usize]
                        .fill(0);
                    p.iter().any(|&v| v != 0)
                });
            } else {
                self.errors |= 1 << 26
            }
        }
        if self.erasing {
            self.erase = [None; 2];
            self.erasing = false;
        }
        self.state = 4;
        self.busy = 0;
    }
    fn status(&self) -> u32 {
        u32::from(self.state) << 9 | u32::from(matches!(self.state, 3 | 4)) << 8 | self.errors
    }
    fn csd(&self) -> [u32; 4] {
        let common = (0x0eu128 << 112)
            | (if self.hs { 0x5a } else { 0x32 }) << 96
            | (0x535 << 84)
            | (9 << 80)
            | (1 << 46)
            | (127 << 39)
            | (2 << 26)
            | (9 << 22);
        let mut reg = common
            | match self.profile {
                Profile::Sdhc => {
                    (1 << 126) | (u128::from(self.sectors / 1024 - 1) << 48) | (1 << 47)
                }
                Profile::Sdsc => (u128::from(self.sectors / 32 - 1) << 62) | (3 << 47),
            };
        let mut crc = 0u8;
        for i in (8..128).rev() {
            let mix = (crc >> 6) ^ (reg >> i) as u8;
            crc = (crc << 1) & 127;
            if mix & 1 != 0 {
                crc ^= 9
            }
        }
        reg |= u128::from(crc * 2 + 1);
        std::array::from_fn(|i| (reg >> (32 * i)) as u32)
    }
    fn address(&self, arg: u32) -> Result<u32, u32> {
        let lba = match self.profile {
            Profile::Sdhc => arg,
            Profile::Sdsc if arg.is_multiple_of(512) => arg / 512,
            _ => return Err(1 << 30),
        };
        (lba < self.sectors).then_some(lba).ok_or(1 << 31)
    }
    fn error(&mut self, e: u32) -> Reply {
        self.errors |= e;
        Reply::short(self.status())
    }
    pub fn command(&mut self, idx: u8, arg: u32, now: u64, k: u64) -> Option<Reply> {
        let app = std::mem::take(&mut self.app);
        let rca = if self.state >= 3 { 1 << 16 } else { 0 };
        let mut reply = Reply::short(self.status());
        let data = match (app, idx, self.state) {
            (_, 0, _) => {
                self.state = 0;
                self.width = 1;
                self.hs = false;
                self.ready = None;
                self.erase = [None; 2];
                self.errors = 0;
                self.erasing = false;
                self.busy = 0;
                return None;
            }
            (_, 1 | 5 | 52, _) => return None,
            (false, 8, 0) if arg & 0xf00 == 0x100 => return Some(Reply::short(arg & 0xfff)),
            (_, 55, _) if arg == rca => {
                self.app = true;
                return Some(Reply::short(self.status() | 32));
            }
            (_, 55, _) => return None,
            (true, 41, 0 | 1) => {
                let compatible =
                    arg & 0xff8000 != 0 && (self.profile == Profile::Sdsc || arg & (1 << 30) != 0);
                if compatible && now >= *self.ready.get_or_insert(now.saturating_add(480000)) {
                    self.state = 1
                }
                return Some(Reply::short(
                    0xff8000
                        | u32::from(self.state == 1) << 31
                        | u32::from(self.state == 1 && self.profile == Profile::Sdhc) << 30,
                ));
            }
            (false, 2, 1) => {
                self.state = 2;
                return Some(Reply::long([
                    0x01019141, 0x10170000, 0x42303137, 0x54544254,
                ]));
            }
            (false, 3, 2) if arg == 0 => {
                self.state = 3;
                return Some(Reply::short(1 << 16 | self.status()));
            }
            (false, 9, 3) if arg == rca => return Some(Reply::long(self.csd())),
            (false, 7, 3 | 4) if arg == rca => {
                self.state = 4;
                return Some(reply);
            }
            (false, 7, _) if arg == 0 => {
                if self.state == 4 {
                    self.state = 3
                }
                return None;
            }
            (false, 13, _) if arg == rca => {
                self.errors = 0;
                return Some(reply);
            }
            (false, 7 | 9 | 13, _) if arg != rca => return None,
            (true, 51, 4) => Some((Payload::Scr, 8, false, false)),
            (true, 13, 4) => Some((Payload::Status, 64, false, false)),
            (true, 22, 4) => Some((Payload::Written, 4, false, false)),
            (true, 6, 4) if matches!(arg, 0 | 2) => {
                self.width = if arg == 0 { 1 } else { 4 };
                None
            }
            (false, 6, 4) => {
                let select = match arg & 15 {
                    0 => 0,
                    1 => 1,
                    15 => self.hs as u8,
                    _ => 15,
                };
                Some((Payload::Switch(select, arg >> 31 != 0), 64, false, false))
            }
            (false, 16, 4) => {
                if arg != 512 {
                    return Some(self.error(1 << 29));
                }
                None
            }
            (false, 17 | 18 | 24 | 25, 4) => {
                let lba = match self.address(arg) {
                    Ok(v) => v,
                    Err(e) => return Some(self.error(e)),
                };
                let write = idx >= 24;
                if write {
                    if self.wp {
                        return Some(self.error(1 << 26));
                    }
                    self.written = 0
                }
                Some((Payload::Sector(lba), 512, write, matches!(idx, 18 | 25)))
            }
            (false, 12, 4..=6) => {
                self.state = 7;
                self.busy = 8 * k;
                None
            }
            (false, 32 | 33, 4) => {
                let lba = match self.address(arg) {
                    Ok(v) => v,
                    Err(e) => return Some(self.error(e)),
                };
                self.erase[(idx - 32) as usize] = Some(lba);
                None
            }
            (false, 38, 4) => {
                let [Some(a), Some(b)] = self.erase else {
                    return Some(self.error(1 << 28));
                };
                if self.wp || a > b || arg != 0 {
                    self.erase = [None; 2];
                    return Some(self.error(if self.wp { 1 << 26 } else { 1 << 27 }));
                }
                self.state = 7;
                self.erasing = true;
                self.busy = (16 + 2 * u64::from(b - a + 1)) * k;
                None
            }
            _ => return Some(self.error(1 << 22)),
        };
        if let Some((_, _, write, _)) = data {
            self.state = if write { 6 } else { 5 }
        }
        reply.data = data;
        Some(reply)
    }
    pub fn block(&self, p: Payload, offset: u32) -> Option<[u8; 512]> {
        let mut b = [0; 512];
        match p {
            Payload::Sector(lba) => return self.sector(lba.checked_add(offset)?),
            Payload::Scr => b[..2].copy_from_slice(&[2, 5]),
            Payload::Status => {
                if self.width == 4 {
                    b[0] = 0x80
                }
                b[10..14].copy_from_slice(&[16, 0, 1, 5])
            }
            Payload::Written => b[..4].copy_from_slice(&self.written.to_be_bytes()),
            Payload::Switch(sel, _) => {
                b[1] = 100;
                for i in [3, 5, 7, 9, 11] {
                    b[i] = 1
                }
                b[13] = 3;
                b[16] = sel;
            }
        }
        Some(b)
    }
    pub fn valid(&self) -> bool {
        matches!(self.sectors, 65536 | 131072)
            && matches!(self.width, 1 | 4)
            && self.state <= 7
            && (self.state == 0 || self.ready.is_some())
            && self.errors & !0xfc400000 == 0
            && self.busy <= (16 + 2 * u64::from(self.sectors)) * 97920
            && (!self.erasing || self.state == 7 && matches!(self.erase,[Some(a),Some(b)] if a<=b))
            && (self.state == 7) == (self.busy != 0)
            && (self.state >= 3 || self.width == 1 && !self.hs)
            && self.erase.iter().flatten().all(|v| *v < self.sectors)
            && self
                .pages
                .iter()
                .all(|(k, p)| *k < self.sectors / 8 && p.iter().any(|&b| b != 0))
    }
}
