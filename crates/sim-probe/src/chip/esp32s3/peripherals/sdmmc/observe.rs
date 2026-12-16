use super::*;
use crate::adapters::json::{obj, JsonValue as V};
impl Sdmmc {
    pub fn state(&self, s: usize, sector: Option<u32>, irq: bool) -> Result<V, String> {
        let c = self.cards.get(s).ok_or("invalid slot")?.as_deref();
        let sector = sector
            .map(|lba| c.and_then(|c| c.sector(lba)).ok_or("unavailable SD sector"))
            .transpose()?;
        let mut v = obj([
            ("slot", V::Uint(s as u64)),
            ("present", V::Bool(c.is_some())),
            (
                "profile",
                c.map_or(V::Null, |c| {
                    V::String(
                        match c.profile {
                            Profile::Sdhc => "sdhc",
                            Profile::Sdsc => "sdsc",
                        }
                        .into(),
                    )
                }),
            ),
            (
                "capacity_mib",
                c.map_or(V::Null, |c| V::Uint(u64::from(c.sectors / 2048))),
            ),
            ("sectors", V::Uint(c.map_or(0, |c| c.sectors.into()))),
            ("pages", V::Uint(c.map_or(0, |c| c.pages.len() as u64))),
            ("write_protected", c.map_or(V::Null, |c| V::Bool(c.wp))),
            ("media_sha256", c.map_or(V::Null, |c| V::String(c.digest()))),
            ("card_state", c.map_or(V::Null, |c| V::Uint(c.state.into()))),
            ("bus_width", c.map_or(V::Null, |c| V::Uint(c.width.into()))),
            ("high_speed", c.map_or(V::Null, |c| V::Bool(c.hs))),
            ("epoch", V::Uint(self.epoch[s])),
            ("cd_n", V::Bool(self.cd & (1 << s) != 0)),
            ("wp", V::Bool(self.wp & (1 << s) != 0)),
            ("cmd_index", V::Uint((self.reg(0x2c) & 63).into())),
            ("idmac_fsm", V::Uint(self.id.state.into())),
            ("desc_addr", V::Uint(self.id.desc.into())),
            ("buf_addr", V::Uint(self.id.buf.into())),
            ("host_bytes", V::Uint(self.host.into())),
            ("card_bytes", V::Uint(self.wire.into())),
            ("raw", V::Uint(self.raw.into())),
            ("masked", V::Uint((self.raw & self.reg(0x24)).into())),
            ("idsts", V::Uint(self.peek(0x8c).unwrap().into())),
            ("irq", V::Bool(irq)),
        ]);
        if let (Some(b), V::Object(fields)) = (sector, &mut v) {
            fields.insert(
                "bytes".into(),
                V::Array(b.into_iter().map(|b| V::Uint(b.into())).collect()),
            );
        }
        Ok(v)
    }
    pub fn valid(&self) -> bool {
        let reg_ok = (0..self.regs.len()).all(|i| {
            let o = if i == 69 { 0x800 } else { i as u32 * 4 };
            self.regs[i] & !latch(o).map_or(0, |v| v.0) == 0
        });
        let cmd_ok = self.cmd.as_ref().is_none_or(|c| {
            c.phase <= 2
                && c.time > 0
                && (1..=97920).contains(&c.k)
                && (c.k..=255 * c.k).contains(&c.timeout)
                && c.time
                    <= match c.phase {
                        0 => c.k,
                        1 => c.k * if c.cmd & (1 << 15) != 0 { 128 } else { 48 },
                        _ if c.reply.is_none() => c.timeout,
                        _ => c.k * if c.cmd & 128 != 0 { 138 } else { 50 },
                    }
                && c.reply.as_ref().is_none_or(|r| {
                    let Some(card) = self.cards.get(c.slot).and_then(Option::as_ref) else {
                        return false;
                    };
                    c.epoch == self.epoch[c.slot]
                        && r.data.is_none_or(|(p, len, write, multi)| match p {
                            Payload::Sector(lba) => {
                                lba < card.sectors
                                    && len == 512
                                    && matches!(c.cmd & 63, 17 | 18 | 24 | 25)
                                    && write == (c.cmd & 63 >= 24)
                                    && multi == matches!(c.cmd & 63, 18 | 25)
                            }
                            Payload::Scr => {
                                (c.cmd & 63, len, write, multi) == (51, 8, false, false)
                            }
                            Payload::Written => {
                                (c.cmd & 63, len, write, multi) == (22, 4, false, false)
                            }
                            Payload::Status => {
                                (c.cmd & 63, len, write, multi) == (13, 64, false, false)
                            }
                            Payload::Switch(sel, _) => {
                                matches!(sel, 0 | 1 | 15)
                                    && (c.cmd & 63, len, write, multi) == (6, 64, false, false)
                            }
                        })
                })
                && c.slot <= 31
                && c.slot == ((c.cmd >> 16) & 31) as usize
                && c.epoch <= *self.epoch.get(c.slot).unwrap_or(&0)
                && (c.phase == 2 || c.reply.is_none())
        });
        let data_ok = self.data.as_ref().is_none_or(|d| {
            d.slot < 2
                && self.cards[d.slot].is_some()
                && self.epoch[d.slot] == d.epoch
                && matches!(d.block, 4 | 8 | 64 | 512)
                && matches!(d.width, 1 | 4)
                && d.k > 0
                && d.k <= 97920
                && d.phase <= 5
                && (d.phase == 3) == d.time.is_none()
                && d.limit > 0
                && (d.limit == d.block || d.multi && (d.limit == u32::MAX || d.limit.is_multiple_of(d.block)))
                && (self.wire == 0 || !matches!(d.payload, Payload::Sector(lba)
                    if u64::from(lba)+u64::from((self.wire-1)/512) >= u64::from(self.cards[d.slot].as_ref().unwrap().sectors)))
                && self.host.is_multiple_of(4)
                && self.wire.is_multiple_of(4)
                && match d.payload {
                    Payload::Sector(lba) => {
                        self.cards[d.slot].as_ref().is_some_and(|c| lba < c.sectors)
                            && d.block == 512
                    }
                    Payload::Scr => d.block == 8 && !d.write,
                    Payload::Written => d.block == 4 && !d.write,
                    Payload::Status | Payload::Switch(_, _) => d.block == 64 && !d.write,
                }
                && (d.phase < 3 || self.wire == d.limit || d.phase == 5)
                && d.time
                    .is_none_or(|t| t > 0 && t <= (if d.phase == 5 { 0xffffff } else { 98 }) * d.k)
                && (d.phase != 4 || d.multi && d.auto)
                && self.host <= d.limit
                && self.wire <= d.limit
        });
        reg_ok
            && cmd_ok
            && data_ok
            && self.sockets < 4
            && self.cd < 4
            && self.wp < 4
            && self.stable < 4
            && self.debounce != Some(0)
            && self.debounce.is_some() == (self.stable != self.cd)
            && self.live[1] <= 15
            && self.live[2] & !0x30003 == 0
            && self.raw <= 0x3ffff
            && self.response_idx < 64
            && self.id.status & !0x337 == 0
            && self.id.code <= 2
            && self.id.state <= 8
            && self.id.fetch <= 4
            && (self.id.state != 2 || self.id.fetch < 4)
            && (self.id.state <= 2 || self.id.fetch == 4)
            && (!matches!(self.id.state, 0 | 1) || self.id.due.is_none())
            && (!matches!(self.id.state, 2 | 3 | 6 | 7 | 8) || self.id.due.is_some())
            && (self.id.error_close.is_none() || self.id.state == 8)
            && self.apb > 0
            && self.apb <= 12288
            && self.id.due.is_none_or(|t| t <= 12288)
            && self.reset.iter().enumerate().all(|(i, &t)| {
                t <= 24960
                    && if i == 3 {
                        (t != 0) == (self.reg(128) & 1 != 0)
                    } else {
                        (t != 0) == (self.reg(0) & (1 << i) != 0)
                    }
            })
            && self.debounce.is_none_or(|t| t <= 0xffffff_u64 * 192)
            && self.id.due != Some(0)
            && (self.id.state == 0
                || self.id.error_close.is_some()
                || self.data.as_ref().is_some_and(|d| d.dma))
            && (self.id.state <= 3
                || self.id.desc & 3 == 0
                    && self.id.buf & 3 == 0
                    && self.id.words[0] >> 31 == 1
                    && self.id.words[0] & 16 != 0
                    && self.id.words[1] <= 8188
                    && self.id.words[1] != 0
                    && self.id.words[1].is_multiple_of(4)
                    && self.id.offset.is_multiple_of(4)
                    && self.id.left.checked_add(self.id.offset) == Some(self.id.words[1])
                    && (self.id.state != 8 || self.id.left == 0 || self.id.error_close.is_some())
                    && (!matches!(self.id.state, 4..=7) || self.id.left != 0)
                    && self.id.words[2].checked_add(
                        self.id
                            .offset
                            .saturating_sub(if self.id.left == 0 { 4 } else { 0 }),
                    ) == Some(self.id.buf))
            && (self.cmd.as_ref().is_some_and(|c| c.phase == 0)) == (self.reg(0x2c) >> 31 != 0)
            && self.fifo.len() <= 32
            && self.fifo.iter().all(|(_, n)| (1..=4).contains(n))
            && self.cards.iter().enumerate().all(|(s, c)| {
                self.epoch[s] < (1 << 53)
                    && c.as_ref().is_none_or(|c| {
                        self.sockets & (1 << s) != 0 && self.epoch[s] > 0 && c.valid()
                    })
            })
    }
}
#[cfg(test)]
impl Sdmmc {
    pub fn corrupt(&mut self, i: usize) {
        match i {
            3 => self.cards[1].as_mut().unwrap().sectors += 1,
            4 => self.cards[1].as_mut().unwrap().width = 3,
            5 => self.cards[1]
                .as_mut()
                .unwrap()
                .pages
                .insert(u32::MAX, std::rc::Rc::new([1; 4096]))
                .map_or((), |_| ()),
            6 => self.cards[1]
                .as_mut()
                .unwrap()
                .pages
                .insert(0, std::rc::Rc::new([0; 4096]))
                .map_or((), |_| ()),
            7 => self.epoch[1] = 0,
            8 => self.fifo.push_back((1, 5)),
            9 => self.id.fetch = 5,
            _ => self.debounce = Some(0),
        }
    }
}
