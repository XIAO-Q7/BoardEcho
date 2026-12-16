//! A full-speed token responder. Nothing in this module can access guest memory.
use crate::adapters::json::{sha256_compress, SHA256_IV};
use std::collections::VecDeque;

const DEVICE: &[u8] = &[
    18, 1, 0, 2, 0, 0, 0, 64, 0xfe, 0xca, 0x18, 0x40, 0, 1, 1, 2, 3, 1,
];
const CONFIG: &[u8] = &[
    9, 2, 39, 0, 1, 1, 0, 128, 50, 9, 4, 0, 0, 3, 255, 0, 0, 0, 7, 5, 1, 2, 64, 0, 0, 7, 5, 129, 2,
    64, 0, 0, 7, 5, 130, 3, 16, 0, 4,
];
pub(super) const EPS: [u8; 3] = [1, 129, 130];
const SAFE: u64 = (1 << 53) - 1;
#[derive(Clone, PartialEq)]
pub(super) struct Digest {
    state: [u32; 8],
    tail: [u8; 64],
    size: u64,
}
impl Default for Digest {
    fn default() -> Self {
        Self {
            state: SHA256_IV,
            tail: [0; 64],
            size: 0,
        }
    }
}
impl Digest {
    fn append(&mut self, mut b: &[u8]) {
        while !b.is_empty() {
            let i = (self.size % 64) as usize;
            let n = (64 - i).min(b.len());
            self.tail[i..i + n].copy_from_slice(&b[..n]);
            self.size += n as u64;
            b = &b[n..];
            if i + n == 64 {
                sha256_compress(&mut self.state, &self.tail);
                self.tail = [0; 64];
            }
        }
    }
    pub fn hex(&self) -> String {
        let mut d = self.clone();
        let n = d.size;
        d.append(&[128]);
        d.append(&[0; 64][..((119 - n % 64) % 64) as usize]);
        d.append(&(n * 8).to_be_bytes());
        d.state.iter().map(|w| format!("{w:08x}")).collect()
    }
}
#[derive(Clone, PartialEq, Debug)]
enum Effect {
    None,
    Address(u8),
    Config(u8),
    Halt(usize, bool),
    Mail,
}
#[derive(Default, Clone, PartialEq, Debug)]
enum Control {
    #[default]
    Idle,
    Stall,
    Data {
        input: bool,
        pid: u8,
        limit: usize,
        buf: Vec<u8>,
        pos: usize,
        effect: Effect,
    },
    Status {
        input: bool,
        effect: Effect,
        data: Vec<u8>,
    },
}
#[derive(Clone, PartialEq, Debug)]
pub(super) enum Reply {
    Ack(Vec<u8>),
    Nak,
    Stall,
    Toggle,
}
#[derive(Clone, PartialEq, Default)]
pub(super) struct Peer {
    pub present: bool,
    pub epoch: u64,
    pub address: u8,
    pub config: u8,
    pub halted: [bool; 3],
    toggle: [u8; 3],
    pub bulk: VecDeque<Vec<u8>>,
    pub reports: VecDeque<Vec<u8>>,
    mail: Vec<u8>,
    ctrl: Control,
    by_endpoint: std::collections::BTreeMap<(u8, u8, u8), (u64, u64)>,
    pub digest: Digest,
    pub packets: u64,
    pub bytes: u64,
    pub naks: u64,
    pub stalls: u64,
    pub resets: u64,
    pub setups: u64,
    pub completed: u64,
    pub detaches: u64,
}
impl Peer {
    pub fn counts(&self) -> crate::adapters::json::JsonValue {
        use crate::adapters::json::{obj, JsonValue as V};
        V::Array(
            self.by_endpoint
                .iter()
                .map(|(&(a, e, t), &(p, b))| {
                    obj([
                        ("address", V::Uint(a.into())),
                        ("endpoint", V::Uint(e.into())),
                        ("token", V::Uint(t.into())),
                        ("packets", V::Uint(p)),
                        ("bytes", V::Uint(b)),
                    ])
                })
                .collect(),
        )
    }
    pub fn stage(&self) -> &'static str {
        match self.ctrl {
            Control::Idle => "idle",
            Control::Stall => "stall",
            Control::Data { input: true, .. } => "data_in",
            Control::Data { .. } => "data_out",
            Control::Status { input: true, .. } => "status_in",
            Control::Status { .. } => "status_out",
        }
    }
    pub fn clear(&mut self) {
        self.address = 0;
        self.configure(0);
        self.ctrl = Control::Idle;
        self.mail.clear()
    }
    fn configure(&mut self, c: u8) {
        self.config = c;
        self.halted = [false; 3];
        self.toggle = [0; 3];
        self.bulk.clear();
        self.reports.clear()
    }
    pub fn valid(&self) -> bool {
        let effect_ok = |e: &Effect| match e {
            Effect::Address(a) => *a < 128,
            Effect::Config(c) => *c < 2,
            Effect::Halt(i, _) => *i < 3,
            _ => true,
        };
        self.address < 128
            && self.config <= 1
            && (self.config == 0 || self.address != 0)
            && self.epoch <= SAFE
            && self.epoch.checked_sub(self.detaches) == Some(u64::from(self.present))
            && self.toggle.iter().all(|v| matches!(v, 0 | 2))
            && self.bulk.len() <= 64
            && self.bulk.iter().all(|b| b.len() <= 64)
            && self.reports.len() <= 16
            && self.reports.iter().all(|b| (1..=16).contains(&b.len()))
            && (self.present
                || self.config == 0 && self.address == 0 && matches!(self.ctrl, Control::Idle))
            && (self.config != 0
                || self.bulk.is_empty()
                    && self.reports.is_empty()
                    && self.halted == [false; 3]
                    && self.toggle == [0; 3])
            && self.by_endpoint.len() <= 128 * 6
            && self.by_endpoint.iter().all(|(&(a, e, t), &(p, b))| {
                a < 128
                    && matches!((e, t), (0, 0..=2) | (1, 1 | 2) | (2, 2))
                    && p <= self.packets
                    && b <= self.bytes
            })
            && self
                .by_endpoint
                .values()
                .try_fold((0u64, 0u64), |(p, b), (q, c)| {
                    Some((p.checked_add(*q)?, b.checked_add(*c)?))
                })
                == Some((self.packets, self.bytes))
            && self.mail.len() <= 256
            && self.digest.size <= SAFE
            && self.digest.size
                == self
                    .packets
                    .checked_mul(14)
                    .and_then(|v| v.checked_add(self.bytes))
                    .unwrap_or(u64::MAX)
            && self.digest.tail[(self.digest.size % 64) as usize..]
                .iter()
                .all(|v| *v == 0)
            && self.completed <= self.setups
            && self.setups <= self.packets
            && match &self.ctrl {
                Control::Data {
                    pos,
                    buf,
                    limit,
                    pid,
                    effect,
                    ..
                } => {
                    effect_ok(effect)
                        && *pos <= buf.len()
                        && buf.len() <= 256
                        && *limit <= 65535
                        && matches!(pid, 0 | 2)
                }
                Control::Status { data, effect, .. } => effect_ok(effect) && data.len() <= 256,
                _ => true,
            }
    }
    fn descriptor(v: u16, i: u16) -> Option<Vec<u8>> {
        Some(match (v, i) {
            (0x100, 0) => DEVICE.to_vec(),
            (0x200, 0) => CONFIG.to_vec(),
            (0x300, 0) => vec![4, 3, 9, 4],
            (0x301..=0x303, 0x409) => {
                let s = ["BoardEcho", "P18 FS Loopback", "P18-0001"][usize::from(v - 0x301)];
                let mut b = vec![(2 + 2 * s.len()) as u8, 3];
                b.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
                b
            }
            _ => return None,
        })
    }
    fn setup(&self, b: &[u8]) -> Option<Control> {
        let val = u16::from_le_bytes([b[2], b[3]]);
        let idx = u16::from_le_bytes([b[4], b[5]]);
        let len = u16::from_le_bytes([b[6], b[7]]) as usize;
        let input = b[0] & 128 != 0;
        let endpoint = EPS.iter().position(|e| u16::from(*e) == idx);
        let mut eff = Effect::None;
        let mut data = match (b[0], b[1], val, idx, len) {
            (128, 6, _, _, _) => Self::descriptor(val, idx)?,
            (0, 5, 0..=127, 0, 0) if self.config == 0 => {
                eff = Effect::Address(val as u8);
                vec![]
            }
            (0, 9, 0..=1, 0, 0) if self.address != 0 => {
                eff = Effect::Config(val as u8);
                vec![]
            }
            (128, 8, 0, 0, 1) if self.address != 0 => vec![self.config],
            (128, 0, 0, 0, 2) => vec![0, 0],
            (129, 0, 0, 0, 2) if self.config != 0 => vec![0, 0],
            (130, 0, 0, 0 | 128, 2) if self.address != 0 => vec![0, 0],
            (130, 0, 0, _, 2) if self.config != 0 => vec![self.halted[endpoint?] as u8, 0],
            (2, 1 | 3, 0, _, 0) if self.config != 0 => {
                eff = Effect::Halt(endpoint?, b[1] == 3);
                vec![]
            }
            (129, 10, 0, 0, 1) if self.config != 0 => vec![0],
            (1, 11, 0, 0, 0) if self.config != 0 => vec![],
            (0x40, 0x51, 0, 0, 0..=256) if self.config != 0 => {
                eff = Effect::Mail;
                vec![]
            }
            (0xc0, 0x52, 0, 0, _) if self.config != 0 => self.mail.clone(),
            _ => return None,
        };
        data.truncate(len);
        Some(if len == 0 {
            Control::Status {
                input: true,
                effect: eff,
                data,
            }
        } else {
            Control::Data {
                input,
                pid: 2,
                limit: len,
                buf: data,
                pos: 0,
                effect: eff,
            }
        })
    }
    fn control(&mut self, input: bool, pid: u8, buf: &[u8], cap: usize) -> Reply {
        match &mut self.ctrl {
            Control::Data {
                input: d,
                pid: p,
                limit,
                buf: b,
                pos,
                effect,
            } if input == *d && pid == *p => {
                let out = if input {
                    b[*pos..]
                        .iter()
                        .take(cap.min(64))
                        .copied()
                        .collect::<Vec<_>>()
                } else {
                    if *pos + buf.len() > *limit {
                        return Reply::Stall;
                    }
                    b.extend(buf);
                    vec![]
                };
                let n = if input { out.len() } else { buf.len() };
                *pos += n;
                *p ^= 2;
                if *pos == *limit || n < 64 {
                    self.ctrl = Control::Status {
                        input: !input,
                        effect: effect.clone(),
                        data: std::mem::take(b),
                    }
                }
                Reply::Ack(out)
            }
            Control::Status {
                input: d,
                effect,
                data,
            } if *d == input && pid == 2 && (input || buf.is_empty()) => {
                match effect.clone() {
                    Effect::None => {}
                    Effect::Address(a) => self.address = a,
                    Effect::Config(c) => self.configure(c),
                    Effect::Halt(e, h) => {
                        self.halted[e] = h;
                        if !h {
                            self.toggle[e] = 0
                        }
                    }
                    Effect::Mail => self.mail = std::mem::take(data),
                }
                self.ctrl = Control::Idle;
                self.completed += 1;
                Reply::Ack(vec![])
            }
            _ => Reply::Stall,
        }
    }
    /// Called only at the irreversible handshake edge. NAK/STALL never retire a payload.
    pub fn packet(&mut self, token: u8, addr: u8, ep: u8, pid: u8, b: &[u8], cap: usize) -> Reply {
        let mut duplicate = false;
        let r = if !self.present || addr != self.address {
            Reply::Nak
        } else if token == 0 && ep == 0 && pid == 0 && b.len() == 8 {
            self.ctrl = self.setup(b).unwrap_or(Control::Stall);
            self.setups += 1;
            Reply::Ack(vec![])
        } else if ep == 0 {
            self.control(token == 2, pid, b, cap)
        } else if let Some(i) = EPS
            .iter()
            .position(|v| *v == ep | if token == 2 { 128 } else { 0 })
        {
            if self.config == 0 || self.halted[i] {
                Reply::Stall
            } else if pid != self.toggle[i] {
                if token == 1 {
                    duplicate = true;
                    Reply::Ack(vec![])
                } else {
                    Reply::Toggle
                }
            } else if token == 1 {
                if b.len() > 64 {
                    Reply::Stall
                } else if self.bulk.len() == 64 {
                    Reply::Nak
                } else {
                    self.bulk.push_back(b.to_vec());
                    Reply::Ack(vec![])
                }
            } else {
                let q = if i == 1 {
                    &mut self.bulk
                } else {
                    &mut self.reports
                };
                match q.front() {
                    Some(p) if p.len() <= cap => Reply::Ack(q.pop_front().unwrap()),
                    Some(_) => Reply::Toggle,
                    None => Reply::Nak,
                }
            }
        } else {
            Reply::Stall
        };
        match &r {
            Reply::Ack(data) if !duplicate => {
                if let Some(i) = EPS
                    .iter()
                    .position(|v| *v == ep | if token == 2 { 128 } else { 0 })
                {
                    self.toggle[i] ^= 2
                }
                let payload = if token == 2 { data.as_slice() } else { b };
                let c = self.by_endpoint.entry((addr, ep, token)).or_default();
                c.0 += 1;
                c.1 += payload.len() as u64;
                self.packets += 1;
                self.bytes += payload.len() as u64;
                #[cfg(test)]
                crate::chip::esp32s3::p8_idle_controls::work(69);
                self.digest.append(&self.epoch.to_le_bytes());
                self.digest.append(&[token, addr, ep, pid]);
                self.digest.append(&(payload.len() as u16).to_le_bytes());
                self.digest.append(payload)
            }
            Reply::Nak => self.naks += 1,
            Reply::Stall => self.stalls += 1,
            _ => {}
        }
        r
    }
}
impl Peer {
    pub fn preview(&self, addr: u8, ep: u8, cap: usize) -> (bool, usize) {
        if !self.present || addr != self.address {
            return (false, 0);
        }
        if ep == 0 {
            return match &self.ctrl {
                Control::Data {
                    input: true,
                    buf,
                    pos,
                    ..
                } => (true, (buf.len() - pos).min(cap)),
                Control::Status { input: true, .. } => (true, 0),
                _ => (false, 0),
            };
        }
        let Some(i) = EPS.iter().position(|v| *v == (ep | 128)) else {
            return (false, 0);
        };
        if self.config == 0 || self.halted[i] {
            return (false, 0);
        }
        let q = if i == 1 { &self.bulk } else { &self.reports };
        q.front().map_or((false, 0), |p| (true, p.len()))
    }
}

#[cfg(test)]
impl Peer {
    pub fn corrupt_tail(&mut self) {
        self.digest.tail[63] = 255
    }
}
