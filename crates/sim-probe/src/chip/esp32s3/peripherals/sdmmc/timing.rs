use super::*;
impl Sdmmc {
    fn runnable(&self, c: &Command) -> bool {
        if c.phase == 0 {
            return c.cmd & (1 << 13) == 0 || self.data.is_none() || c.cmd & (1 << 14) != 0;
        }
        self.wire_clock(c.slot.min(1))
    }
    fn wire_clock(&self, s: usize) -> bool {
        let c = self.reg(0x800);
        let l = c >> 13 & 15;
        (self.pll || c & (1 << 23) == 0)
            && self.live[2] & (1 << s) != 0
            && l == c >> 17 & 15
            && c >> 9 & 15 < l
    }
    pub fn distance(&self, on: bool) -> Option<u64> {
        let card = self
            .cards
            .iter()
            .flatten()
            .map(|c| c.busy)
            .filter(|v| *v != 0)
            .min();
        if !on {
            return card;
        }
        self.reset
            .into_iter()
            .filter(|v| *v != 0)
            .chain(card)
            .chain(self.debounce)
            .chain(
                self.cmd
                    .as_ref()
                    .filter(|c| self.runnable(c))
                    .map(|c| c.time),
            )
            .chain(
                self.data
                    .as_ref()
                    .filter(|d| self.wire_clock(d.slot))
                    .and_then(|d| d.time),
            )
            .chain(self.id.due)
            .min()
    }
    pub fn advance(
        &mut self,
        step: u64,
        now: u64,
        on: bool,
        apb: u64,
        bus: (Option<&mut Mmu>, &mut Pms),
        defer: bool,
    ) {
        // Count only pre-existing intents. A newly scheduled grant cannot run at this edge.
        let run = on && self.cmd.as_ref().is_some_and(|c| self.runnable(c));
        for card in self.cards.iter_mut().flatten() {
            if card.busy != 0 {
                card.busy -= step;
                if card.busy == 0 {
                    card.finish_busy()
                }
            }
        }
        if !on {
            return;
        }
        for (i, t) in self.reset.iter_mut().enumerate() {
            if *t != 0 {
                *t -= step;
                if *t == 0 {
                    if i == 3 {
                        self.regs[index(0x80)] &= !1
                    } else {
                        self.regs[0] &= !(1 << i)
                    }
                }
            }
        }
        if let Some(t) = &mut self.debounce {
            *t -= step;
            if *t == 0 {
                self.stable = self.cd;
                self.raw |= 1;
                self.debounce = None
            }
        }
        let command = run && {
            let c = self.cmd.as_mut().unwrap();
            c.time -= step;
            c.time == 0
        };
        let clock = self.data.as_ref().is_some_and(|d| self.wire_clock(d.slot));
        let wire = clock
            && self
                .data
                .as_mut()
                .and_then(|d| d.time.as_mut())
                .is_some_and(|t| {
                    *t -= step;
                    *t == 0
                });
        let grant = self.id.due.as_mut().is_some_and(|t| {
            *t -= step;
            *t == 0
        });
        if command {
            self.command_edge(now, apb)
        }
        if wire && self.data.is_some() {
            self.data_edge(apb)
        }
        if grant && self.id.due == Some(0) {
            if defer {
                self.id.due = Some(apb)
            } else if self.id.error_close.is_some() {
                let (mem, pms) = (bus.0.expect("SD error close requires SRAM"), bus.1);
                self.id.close_error(mem, pms)
            } else if let Some(d) = &self.data {
                let wrap = self.id.state == 8 && self.id.words[0] & 36 == 32;
                if self
                    .id
                    .grant(
                        (bus.0.expect("IDMAC requires owner SRAM"), bus.1),
                        &mut self.fifo,
                        &mut self.host,
                        d.limit,
                        d.write,
                        apb,
                    )
                    .is_err()
                {
                    self.id.status |= 4;
                    self.id.code = if d.write { 1 } else { 2 };
                    self.abort_data(0)
                } else {
                    if wrap {
                        self.id.desc = self.reg(0x88)
                    }
                    self.wake(apb)
                }
            }
        }
        self.id.summary(self.reg(0x90));
        if self
            .data
            .as_ref()
            .is_some_and(|d| d.phase == 3 && (!d.dma || self.id.state == 0))
        {
            self.data_over()
        }
    }
    fn command_edge(&mut self, now: u64, apb: u64) {
        let mut c = self.cmd.take().unwrap();
        let s = c.slot;
        let idx = (c.cmd & 63) as u8;
        let expect = c.cmd & 64 != 0;
        match c.phase {
            0 => {
                self.regs[index(0x2c)] &= 0x7fffffff;
                if c.cmd & (1 << 21) != 0 {
                    self.live = [self.reg(8), self.reg(12), self.reg(16)];
                    return;
                }
                c.phase = 1;
                c.time = c.k * (48 + if c.cmd & (1 << 15) != 0 { 80 } else { 0 });
            }
            1 => {
                if s < 2 && self.routes[s].0 && self.epoch[s] == c.epoch && c.cmd & 0x1fc00800 == 0
                {
                    if let Some(card) = self.cards[s].as_mut() {
                        c.reply = card.command(idx, c.arg, now, c.k)
                    }
                }
                if idx == 12
                    && c.cmd & (1 << 14) != 0
                    && self.data.as_ref().is_some_and(|d| d.slot == s)
                {
                    self.abort_data(0)
                }
                if !expect {
                    self.raw |= DONE;
                    return;
                }
                c.phase = 2;
                c.time = if c.reply.is_none() {
                    c.timeout
                } else {
                    c.k * if c.cmd & 128 != 0 { 138 } else { 50 }
                };
            }
            _ => {
                self.raw |= DONE;
                let Some(reply) = c.reply.filter(|_| {
                    s < 2 && self.epoch[s] == c.epoch && self.routes[s].0 && self.cards[s].is_some()
                }) else {
                    self.raw |= RTO;
                    return;
                };
                self.response_idx = idx;
                self.resp[0] = reply.words[0];
                if reply.long {
                    self.resp = reply.words
                }
                if let Some((payload, len, write, multi)) = reply.data {
                    let card = self.cards[s].as_ref().unwrap();
                    let width = if self.reg(24) & (1 << (s + 16)) != 0 {
                        8
                    } else if self.reg(24) & (1 << s) != 0 {
                        4
                    } else {
                        1
                    };
                    let limit = if multi && c.bytes == 0 {
                        u32::MAX
                    } else {
                        c.bytes
                    };
                    if c.cmd & 512 == 0
                        || (c.cmd & 1024 != 0) != write
                        || c.block != len
                        || (!multi && limit != len)
                        || limit != u32::MAX && (limit == 0 || limit % len != 0)
                        || width != card.width
                        || self.routes[s].1 & ((1 << width) - 1) != ((1 << width) - 1)
                    {
                        self.raw |= 1 << 13;
                        self.cards[s].as_mut().unwrap().state = 4;
                        return;
                    }
                    let stage = card.block(payload, 0).unwrap();
                    let dma = self.reg(0) & 0x02000020 == 0x02000020 && self.reg(0x80) & 128 != 0;
                    self.wire = 0;
                    self.host = if dma {
                        0
                    } else if write {
                        self.fifo.len() as u32 * 4
                    } else {
                        0
                    };
                    self.data = Some(Data {
                        payload,
                        slot: s,
                        epoch: c.epoch,
                        write,
                        multi,
                        auto: c.cmd & 4096 != 0,
                        dma,
                        limit,
                        block: len,
                        width,
                        k: c.k,
                        stage: Box::new(stage),
                        phase: 0,
                        time: Some(c.k * 3),
                    });
                    if dma {
                        self.id.start(self.reg(0x88), apb)
                    } else if write {
                        self.raw |= 16
                    }
                }
                return;
            }
        }
        self.cmd = Some(c)
    }
    fn data_edge(&mut self, apb: u64) {
        let mut d = self.data.take().unwrap();
        let timeout = u64::from((self.reg(20) >> 8).max(1)) * d.k;
        let Some(card) = self.cards[d.slot].as_mut() else {
            self.abort_data(512 | OVER);
            return;
        };
        if self.routes[d.slot].1 & ((1 << d.width) - 1) != (1 << d.width) - 1 {
            card.state = 4;
            self.abort_data(1 << 13);
            return;
        }
        let delay = d.k * 32 / u64::from(d.width);
        match d.phase {
            0 => {
                d.phase = 1;
                d.time = Some(delay)
            }
            1 => {
                let pos = (self.wire % d.block) as usize;
                if d.write {
                    let Some((w, _)) = self.fifo.pop_front() else {
                        d.phase = 5;
                        d.time = Some(timeout);
                        self.data = Some(d);
                        return;
                    };
                    d.stage[pos..pos + 4].copy_from_slice(&w.to_le_bytes());
                    if !d.dma && self.fifo.len() as u32 <= self.reg(0x4c) & 4095 {
                        self.raw |= 16
                    }
                } else {
                    if self.fifo.len() == 32 {
                        d.phase = 5;
                        d.time = Some(timeout);
                        self.data = Some(d);
                        return;
                    }
                    let w = u32::from_le_bytes(d.stage[pos..pos + 4].try_into().unwrap());
                    self.fifo.push_back((w, 4));
                    if !d.dma && self.fifo.len() as u32 > (self.reg(0x4c) >> 16 & 2047) {
                        self.raw |= 32
                    }
                }
                self.wire += 4;
                if matches!(self.id.state, 4 | 5) && self.id.due.is_none() {
                    self.id.due = Some(apb)
                }
                if self.wire.is_multiple_of(d.block) {
                    d.phase = 2;
                    d.time = Some((17 + if d.write { 5 } else { 0 }) * d.k)
                } else {
                    d.time = Some(delay)
                }
            }
            2 => {
                if let Payload::Sector(first) = d.payload {
                    let block = self.wire / d.block;
                    if d.write && !card.store(first + block - 1, &d.stage) {
                        card.state = 4;
                        self.id.status |= 32;
                        self.abort_data(512 | OVER);
                        return;
                    }
                    if self.wire != d.limit {
                        let Some(next) = card.block(d.payload, block) else {
                            card.state = 4;
                            self.abort_data(512 | OVER);
                            return;
                        };
                        *d.stage = next;
                        d.phase = 0;
                        d.time = Some(d.k * (3 + if d.write { 8 } else { 0 }));
                        self.data = Some(d);
                        return;
                    }
                }
                if let Payload::Switch(sel, true) = d.payload {
                    if sel <= 1 {
                        card.hs = sel == 1
                    }
                }
                d.phase = 3;
                d.time = None;
            }
            4 => {
                self.resp[1] = 0x900;
                self.response_idx = 12;
                self.raw |= ACD;
                if d.write {
                    card.state = 7;
                    card.busy = 8 * d.k
                } else {
                    card.state = 4
                }
                return;
            }
            5 => {
                card.state = 4;
                self.abort_data(if d.write { 1024 | OVER } else { 512 | OVER });
                return;
            }
            _ => unreachable!(),
        }
        self.data = Some(d);
    }
    fn data_over(&mut self) {
        let mut d = self.data.take().unwrap();
        self.raw |= OVER;
        if d.multi && d.auto {
            d.phase = 4;
            d.time = Some(d.k * 98);
            self.data = Some(d)
        } else if !d.multi {
            let c = self.cards[d.slot].as_mut().unwrap();
            if d.write {
                c.state = 7;
                c.busy = 8 * d.k
            } else {
                c.state = 4
            }
        }
    }
    pub fn grant_distance(&self) -> Option<u64> {
        self.id.due
    }
}
