//! U5 GPDMA channel arithmetic adapted from legacy ip/gpdma.rs.
//! Split transactions release all model borrows before any bus access.
use crate::component::*;
use std::collections::VecDeque;
#[cfg(test)]
#[path = "gpdma_tests.rs"]
mod tests;

const F_TC: u32 = 1 << 8;
const F_HT: u32 = 1 << 9;
const F_DTE: u32 = 1 << 10;
const F_ULE: u32 = 1 << 11;
const F_USE: u32 = 1 << 12;
const F_SUSP: u32 = 1 << 13;
const FLAGS: u32 = 0x7f00;
const CR_EN: u32 = 1;

const CR_SUSP: u32 = 1 << 2;
const CR_LSM: u32 = 1 << 16;
/// CR fields read-only while EN = 1 (PRIO, LAP, LSM)
const CR_RO: u32 = 0x00c3_0000;
const CR_MASK: u32 = 0x00c3_7f05;
const TR1_MASK: u32 = 0xcffb_fbfb;
/// TRIGSEL[5:0] on the U585: bit 22 reads 0 (measured, HW-COMPARE-08; RM0456 shows [6:0])
const TR2_MASK: u32 = 0xc33f_ce7f;
const LLR_UT1: u32 = 1 << 31;
const LLR_UT2: u32 = 1 << 30;
const LLR_UB1: u32 = 1 << 29;
const LLR_USA: u32 = 1 << 28;
const LLR_UDA: u32 = 1 << 27;
const LLR_UT3: u32 = 1 << 26;
const LLR_UB2: u32 = 1 << 25;
const LLR_ULL: u32 = 1 << 16;
const PREFETCH: u32 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaRace {
    pub channel: u8,
    pub address: u32,
    pub ahead: u32,
    pub fifo: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineAction {
    ReadFromPrefetch {
        transaction: Transaction,
        value: u32,
    },
    Write {
        transaction: Transaction,
    },
    Boundary {
        transaction: Transaction,
    },
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Next {
    Write,
    Read,
    BlockEnd,
    Wait,
}

#[derive(Clone, Default, Debug)]
struct Ch {
    lbar: u32,
    cr: u32,
    sr: u32,
    tr1: u32,
    tr2: u32,
    br1: u32,
    sar: u32,
    dar: u32,
    tr3: u32,
    br2: u32,
    llr: u32,
    two_d: bool,
    /// BR1 as programmed (software write or LLI load): restored for a block repeat and when a
    /// link transfer does not update BR1 (UB1 = 0)
    br1_prog: u32,
    /// destination items not written yet: (value, source bytes completed by writing it)
    outq: VecDeque<(u32, u32)>,
    /// packing (PAM = 1x, destination wider): accumulated value, source items in it
    pack: (u32, u32),
    /// beats left in the burst granted by the last peripheral request (source / destination)
    sgrant: u32,
    dgrant: u32,
    /// beats done in the current programmed burst (2D address offsets after each burst)
    sbeat: u32,
    dbeat: u32,
    /// HT accounting: block size at block start, source bytes delivered, blocks of this 2D block
    blk_size: u32,
    blk_done: u32,
    rep_done: u32,
    ht: bool,
    /// LLI0 programmed with BNDT = 0 (UB1 = 1): the channel starts with a link transfer
    link_pending: bool,
    // One pending edge plus the unit currently in progress. Requests and
    // triggers are independent: only a committed bus beat consumes an edge.
    hit: bool,
    authorized: bool,
    /// DMA batching: prefetched source bytes from `pre_at` (= SAR when filled).
    pre: VecDeque<u8>,
    pre_at: u32,
    /// SAR at the start of the current block (watched range: `[blk_sar, blk_sar + blk_size)`).
    blk_sar: u32,
    /// Hardware FIFO depth in bytes (8 for ch0..11, 32 for 2D ch12..15).
    fifo: u32,
}

impl Ch {
    fn en(&self) -> bool {
        self.cr & CR_EN != 0
    }
    fn running(&self) -> bool {
        self.en() && self.cr & CR_SUSP == 0
    }
    fn sdw(&self) -> u32 {
        1 << (self.tr1 & 3)
    }
    fn ddw(&self) -> u32 {
        1 << ((self.tr1 >> 16) & 3)
    }
    fn sinc(&self) -> bool {
        self.tr1 & (1 << 3) != 0
    }
    fn dinc(&self) -> bool {
        self.tr1 & (1 << 19) != 0
    }
    fn sbl(&self) -> u32 {
        ((self.tr1 >> 4) & 0x3f) + 1
    }
    fn dbl(&self) -> u32 {
        ((self.tr1 >> 20) & 0x3f) + 1
    }
    fn pam(&self) -> u32 {
        (self.tr1 >> 11) & 3
    }
    fn swreq(&self) -> bool {
        self.tr2 & (1 << 9) != 0
    }
    fn dreq(&self) -> bool {
        self.tr2 & (1 << 10) != 0
    }
    fn breq(&self) -> bool {
        self.tr2 & (1 << 11) != 0
    }
    fn reqsel(&self) -> usize {
        (self.tr2 & 0xff) as usize
    }
    fn trig(&self) -> bool {
        matches!((self.tr2 >> 24) & 3, 1 | 2)
    }
    fn trigger_mode(&self) -> u32 {
        (self.tr2 >> 14) & 3
    }
    fn trigger_source(&self) -> u8 {
        ((self.tr2 >> 16) & 63) as u8
    }
    fn needs_hit(&self, link: bool) -> bool {
        if !self.trig() || self.authorized {
            return false;
        }
        if self.trigger_mode() == 2 {
            return link;
        }
        !link && self.outq.is_empty() && self.bndt() != 0
    }
    fn tcem(&self) -> u32 {
        self.tr2 >> 30
    }
    fn bndt(&self) -> u32 {
        self.br1 & 0xffff
    }
    fn brc(&self) -> u32 {
        if self.two_d {
            (self.br1 >> 16) & 0x7ff
        } else {
            0
        }
    }
    fn src_gated(&self) -> bool {
        !self.swreq() && !self.dreq()
    }
    fn dst_gated(&self) -> bool {
        !self.swreq() && self.dreq()
    }
    fn update_bits(&self) -> u32 {
        LLR_UT1
            | LLR_UT2
            | LLR_UB1
            | LLR_USA
            | LLR_UDA
            | LLR_ULL
            | if self.two_d { LLR_UT3 | LLR_UB2 } else { 0 }
    }
    fn llr_mask(&self) -> u32 {
        if self.two_d {
            0xfe01_fffc
        } else {
            0xf801_fffc
        }
    }
    fn br1_mask(&self) -> u32 {
        if self.two_d {
            0xf7ff_ffff
        } else {
            0xffff
        }
    }
    /// HT/TC unit of the 2D channels with TCEM != 0 is the 2D/repeated block, else the block.
    fn unit_2d(&self) -> bool {
        self.two_d && self.tcem() != 0
    }
    /// TCEM = 11: events only for the last LLI (LLR = 0)
    fn last_lli_ok(&self) -> bool {
        self.tcem() != 3 || self.llr == 0
    }

    /// User setting errors (RM0456 17.4.16). `loaded`: after a link transfer that updated BR1.
    fn user_error(&self, loaded_ub1: bool) -> Option<&'static str> {
        let (sl, dl) = (self.tr1 & 3, (self.tr1 >> 16) & 3);
        if sl == 3 {
            return Some("SDW_LOG2 = 11 (double word)");
        }
        if dl == 3 {
            return Some("DDW_LOG2 = 11 (double word)");
        }
        let (sdw, ddw, bndt) = (self.sdw(), self.ddw(), self.bndt());
        if loaded_ub1 && bndt == 0 {
            return Some("linked-list item with BNDT = 0 (UB1 = 1)");
        }
        if bndt == 0 && self.llr & LLR_UB1 == 0 {
            return Some("BNDT = 0 without a BR1 update from the next LLI (UB1 = 0)");
        }
        if bndt % sdw != 0 {
            return Some("BNDT not a multiple of the source data width");
        }
        if self.pam() & 2 != 0 && sdw != ddw && bndt % ddw != 0 {
            return Some("packing: BNDT not a multiple of the destination data width");
        }
        if !self.sar.is_multiple_of(sdw) {
            return Some("SAR not aligned to the source data width");
        }
        if !self.dar.is_multiple_of(ddw) {
            return Some("DAR not aligned to the destination data width");
        }
        if self.two_d {
            if !(self.tr3 & 0x1fff).is_multiple_of(sdw) {
                return Some("TR3.SAO not aligned to the source data width");
            }
            if !((self.tr3 >> 16) & 0x1fff).is_multiple_of(ddw) {
                return Some("TR3.DAO not aligned to the destination data width");
            }
            if !(self.br2 & 0xffff).is_multiple_of(sdw) {
                return Some("BR2.BRSAO not aligned to the source data width");
            }
            if !(self.br2 >> 16).is_multiple_of(ddw) {
                return Some("BR2.BRDAO not aligned to the destination data width");
            }
        }
        None
    }

    fn start_block(&mut self) {
        if self.trigger_mode() != 1 {
            self.authorized = false;
        }
        self.blk_sar = self.sar;
        self.blk_size = self.bndt();
        self.blk_done = 0;
        self.ht = false;
        self.sbeat = 0;
        self.dbeat = 0;
        self.sgrant = 0;
        self.dgrant = 0;
    }
    fn start_lli(&mut self) {
        self.authorized = false;
        self.start_block();
        self.rep_done = 0;
    }
    fn clear_path(&mut self) {
        self.outq.clear();
        self.pack = (0, 0);
        self.hit = false;
        self.link_pending = false;
        self.pre.clear();
        self.start_lli();
    }
    fn source_range(&self) -> Option<(u32, u32)> {
        (self.en() && !self.swreq() && self.dreq() && self.sinc() && !self.two_d && self.bndt() > 0)
            .then(|| (self.blk_sar, self.blk_sar.wrapping_add(self.blk_size)))
    }
    fn inline_ok(&self) -> bool {
        !self.swreq()
            && self.dreq()
            && !self.two_d
            && self.sinc()
            && self.sdw() == self.ddw()
            && self.sbl() == 1
            && self.dbl() == 1
            && !self.breq()
            && self.tr1 & ((1 << 13) | (3 << 26)) == 0
    }

    /// First blocking point of the data path, given the level of the selected request.
    fn next(&self, req: bool) -> Next {
        if !self.outq.is_empty() {
            return if self.dst_gated() && self.dgrant == 0 && !req {
                Next::Wait
            } else {
                Next::Write
            };
        }
        if self.link_pending || self.bndt() == 0 {
            return Next::BlockEnd;
        }
        if (self.src_gated() && self.sgrant == 0 || self.dst_gated() && self.dgrant == 0) && !req {
            return Next::Wait;
        }
        Next::Read
    }

    /// Source item -> destination items (RM0456 table 141).
    fn handle(&mut self, v: u32) {
        let (sdw, ddw) = (self.sdw(), self.ddw());
        let v = if self.tr1 & (1 << 13) != 0 && sdw == 4 {
            (v & 0xff00_00ff) | ((v >> 8) & 0x0000_ff00) | ((v << 8) & 0x00ff_0000)
        } else {
            v
        };
        let mask = |w: u32| {
            if w >= 4 {
                u32::MAX
            } else {
                (1u32 << (8 * w)) - 1
            }
        };
        if ddw == sdw {
            self.outq.push_back((v, sdw));
        } else if ddw > sdw {
            match self.pam() {
                0 => self.outq.push_back((v, sdw)),
                1 => {
                    let sh = 32 - 8 * sdw;
                    self.outq
                        .push_back(((((v << sh) as i32) >> sh) as u32 & mask(ddw), sdw));
                }
                _ => {
                    self.pack.0 |= v << (8 * sdw * self.pack.1);
                    self.pack.1 += 1;
                    if self.pack.1 * sdw == ddw {
                        self.outq.push_back((self.pack.0, ddw));
                        self.pack = (0, 0);
                    }
                }
            }
        } else {
            match self.pam() {
                0 => self.outq.push_back((v & mask(ddw), sdw)),
                1 => self.outq.push_back((v >> (8 * (sdw - ddw)), sdw)),
                _ => {
                    let n = sdw / ddw;
                    for k in 0..n {
                        self.outq.push_back((
                            (v >> (8 * ddw * k)) & mask(ddw),
                            if k + 1 == n { sdw } else { 0 },
                        ));
                    }
                }
            }
        }
    }
    fn dst_order(&self, v: u32) -> u32 {
        let ddw = self.ddw();
        let mut v = v;
        if self.tr1 & (1 << 26) != 0 && ddw >= 2 {
            v = ((v & 0x00ff_00ff) << 8) | ((v >> 8) & 0x00ff_00ff);
        }
        if self.tr1 & (1 << 27) != 0 && ddw == 4 {
            v = v.rotate_left(16);
        }
        v
    }
    fn offset(addr: u32, off: u32, dec: bool) -> u32 {
        if dec {
            addr.wrapping_sub(off)
        } else {
            addr.wrapping_add(off)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmaOperation {
    Read { address: u32, width: u8 },
    Write { address: u32, width: u8, value: u32 },
    Boundary,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transaction {
    pub channel: usize,
    pub operation: DmaOperation,
    generation: u64,
    link: bool,
}
impl Transaction {
    pub(super) fn data(channel: usize, operation: DmaOperation, generation: u64) -> Self {
        Self {
            channel,
            operation,
            generation,
            link: false,
        }
    }
    pub(super) fn is_current_data(&self, generation: u64) -> bool {
        !self.link && self.generation == generation
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub struct DmaEffects {
    pub ack: Option<u8>,
    pub done: Option<u8>,
}
#[derive(Clone, Debug)]
struct LinkLoad {
    address: u32,
    registers: Vec<u32>,
    index: usize,
    updated_bndt: bool,
}
#[derive(Clone, Debug)]
pub struct Gpdma {
    pub(crate) warning: Option<crate::diagnostics::SoftWarningKind>,
    trigger_mask: u64,
    published_tcf: u16,
    connected: [bool; 256],
    tr2_mask: u32,
    ch: Vec<Ch>,
    clock: bool,
    seccfgr: u32,
    privcfgr: u32,
    rcfglockr: u32,
    // A channel-local reset must not cancel an unrelated in-flight bus grant.
    generation: [u64; 16],
    links: Vec<Option<LinkLoad>>,
    turn: usize,
    credit: u8,
}
impl Gpdma {
    pub fn new(channels: u8, two_d_from: u8) -> Self {
        assert!(channels > 0 && channels <= 16 && two_d_from <= channels);
        Self {
            warning: None,
            trigger_mask: 0,
            published_tcf: 0,
            connected: [false; 256],
            tr2_mask: TR2_MASK,
            turn: 0,
            credit: 0,
            ch: (0..channels)
                .map(|i| Ch {
                    sr: 1,
                    two_d: i >= two_d_from,
                    fifo: if i >= two_d_from { 32 } else { 8 },
                    ..Default::default()
                })
                .collect(),
            clock: true,
            seccfgr: 0,
            privcfgr: 0,
            rcfglockr: 0,
            generation: [0; 16],
            links: (0..channels).map(|_| None).collect(),
        }
    }
    pub fn channels(&self) -> u8 {
        self.ch.len() as u8
    }
    pub(crate) fn active(&self) -> bool {
        self.clock
            && (self.ch.iter().any(|c| c.cr & CR_EN != 0) || self.links.iter().any(Option::is_some))
    }
    pub(crate) fn connect_trigger(&mut self, source: u8) {
        self.trigger_mask |= 1u64 << source;
    }
    pub(crate) fn tcf_transitions(&mut self) -> (u16, u16) {
        let now = self
            .ch
            .iter()
            .enumerate()
            .fold(0u16, |v, (i, c)| v | (u16::from(c.sr & F_TC != 0) << i));
        let changed = now ^ self.published_tcf;
        self.published_tcf = now;
        (changed, now)
    }
    // Timer pulses contain both edges at this resolution. For a latched
    // flag, the asserted and cleared transitions have distinct positions.
    pub(crate) fn trigger_edge(&mut self, source: u8, rising: Option<bool>) {
        if !self.clock || self.trigger_mask & (1u64 << source) == 0 {
            return;
        }
        for c in &mut self.ch {
            if c.en()
                && c.trig()
                && c.trigger_source() == source
                && rising.is_none_or(|high| high == ((c.tr2 >> 24) & 3 == 1))
            {
                if c.hit {
                    c.sr |= 1 << 14;
                } else {
                    c.hit = true;
                }
            }
        }
    }
    pub fn connect_request(&mut self, port: u8) {
        if port >= 128 {
            self.tr2_mask |= 128;
        }
        self.connected[usize::from(port)] = true;
    }
    pub fn irq(&self, channel: u8) -> bool {
        self.ch
            .get(usize::from(channel))
            .is_some_and(|c| c.sr & c.cr & FLAGS != 0)
    }
    pub fn set_clock(&mut self, on: bool) {
        if on != self.clock {
            self.generation = self.generation.map(|g| g.wrapping_add(1));
        }
        self.clock = on;
    }
    fn chan(off: u32) -> Option<(usize, u32)> {
        (off >= 0x50).then(|| (((off - 0x50) / 0x80) as usize, (off - 0x50) % 0x80))
    }
    fn image(&self, o: u32) -> u32 {
        match Self::chan(o) {
            None => match o {
                0 => self.seccfgr,
                4 => self.privcfgr,
                8 => self.rcfglockr,
                12 | 16 => self.ch.iter().enumerate().fold(0, |v, (i, c)| {
                    v | if (self.seccfgr & (1 << i) != 0) == (o == 16) && c.sr & c.cr & FLAGS != 0 {
                        1 << i
                    } else {
                        0
                    }
                }),
                _ => 0,
            },
            Some((i, r)) => {
                let Some(c) = self.ch.get(i) else {
                    return 0;
                };
                match r {
                    0 => c.lbar,
                    0x10 => c.sr,
                    0x14 => c.cr,
                    0x40 => c.tr1,
                    0x44 => c.tr2,
                    0x48 => c.br1,
                    0x4c => c.sar,
                    0x50 => c.dar,
                    0x54 if c.two_d => c.tr3,
                    0x58 if c.two_d => c.br2,
                    0x7c => c.llr,
                    _ => 0,
                }
            }
        }
    }
    fn fail(&mut self, x: usize, flag: u32) {
        let c = &mut self.ch[x];
        if flag == F_USE {
            self.warning =
                Some(crate::diagnostics::SoftWarningKind::DmaUserSetting { channel: x as u8 });
        }
        c.sr |= flag | 1;
        c.cr &= !1;
        c.clear_path();
        self.links[x] = None;
    }
    fn complete(&mut self, x: usize, tc: bool) {
        let c = &mut self.ch[x];
        if tc {
            c.sr |= F_TC;
        }
        c.cr &= !1;
        c.sr |= 1;
        c.clear_path();
        self.links[x] = None;
    }
    fn control(&mut self, x: usize, v: u32) {
        let c = &mut self.ch[x];
        let old = c.cr;
        let steady = old & 1 == 0 || old & 4 != 0 || v & 4 != 0;
        if v & 2 != 0 && steady {
            if old & 1 != 0 && old & 4 == 0 {
                c.sr |= F_SUSP;
            }
            c.cr = v & CR_MASK & !5;
            c.clear_path();
            c.sr |= 1;
            self.links[x] = None;
            return;
        }
        let ro = if old & 1 != 0 { old & CR_RO } else { v & CR_RO };
        c.cr = (v & CR_MASK & !CR_RO & !1) | ro | (old & 1);
        if old & 1 != 0 {
            if v & 4 != 0 && old & 4 == 0 {
                c.sr |= F_SUSP | 1;
            } else if old & 4 != 0 && v & 4 == 0 {
                c.sr &= !1;
            }
        }
        if old & 1 == 0 && v & 1 != 0 {
            c.cr |= 1;
            c.br1_prog = c.br1;
            c.clear_path();
            if v & 4 != 0 {
                c.sr |= F_SUSP;
            }
            if c.user_error(false).is_some() {
                self.fail(x, F_USE);
                return;
            }
            c.sr &= !1;
            c.link_pending = c.bndt() == 0;
        }
    }
    pub(crate) fn word_copy(&self, tx: Transaction) -> Option<(u64, u32)> {
        let c = self.ch.get(tx.channel)?;
        (!tx.link
            && c.swreq()
            && c.sinc()
            && c.dinc()
            && c.sdw() == 4
            && c.ddw() == 4
            && c.sbl() == 1
            && c.dbl() == 1
            && matches!(tx.operation, DmaOperation::Read { .. }))
        .then(|| (u64::from(c.dar), c.blk_size.saturating_sub(c.bndt()) / 4))
    }
    pub fn plan(&self, requests: &[bool]) -> Option<Transaction> {
        if !self.clock {
            return None;
        }
        // High-priority traffic precedes the weighted group. Within a
        // class rotate only after successful grants, never on lookahead.
        let mut low = None;
        for offset in 0..self.ch.len() {
            let x = (self.turn + offset) % self.ch.len();
            let c = &self.ch[x];
            if !c.running() || (c.needs_hit(self.links[x].is_some()) && !c.hit) {
                continue;
            }
            // Link fetches and block-end bookkeeping do not consume a peripheral
            // request. In particular a zero-BNDT entry may load CTR2 itself.
            let request = requests.get(c.reqsel()).copied().unwrap_or(false);
            if self.links[x].is_none()
                && c.bndt() != 0
                && !c.swreq()
                && !self.connected[c.reqsel()]
                && !request
            {
                continue;
            }
            let link = self.links[x].as_ref();
            let operation = if let Some(l) = link {
                DmaOperation::Read {
                    address: l.address,
                    width: 4,
                }
            } else {
                match c.next(c.swreq() || request) {
                    Next::Wait => continue,
                    Next::Read => DmaOperation::Read {
                        address: c.sar,
                        width: c.sdw() as u8,
                    },
                    Next::Write => DmaOperation::Write {
                        address: c.dar,
                        width: c.ddw() as u8,
                        value: c.dst_order(c.outq.front().unwrap().0),
                    },
                    Next::BlockEnd => DmaOperation::Boundary,
                }
            };
            let tx = Transaction {
                channel: x,
                operation,
                generation: self.generation[x],
                link: link.is_some(),
            };
            if (c.cr >> 22) & 3 == 3 {
                return Some(tx);
            }
            low.get_or_insert(tx);
        }
        low
    }
    pub fn commit(&mut self, p: Transaction, result: Result<u32, ()>) -> DmaEffects {
        let mut e = DmaEffects::default();
        if p.channel >= self.ch.len() || p.generation != self.generation[p.channel] || !self.clock {
            return e;
        }
        let x = p.channel;
        if !self.ch[x].running() {
            return e;
        }
        // Approximate low/mid/high weights with 1/2/3 service quanta;
        // charge grants, not the number of times a request was polled.
        if self.ch[x].needs_hit(p.link) {
            self.ch[x].hit = false;
            self.ch[x].authorized = true;
        }
        let prio = (self.ch[x].cr >> 22) & 3;
        let left = if self.turn == x && self.credit > 0 {
            self.credit - 1
        } else if prio == 3 {
            0
        } else {
            prio as u8
        };
        self.credit = left;
        self.turn = if left == 0 {
            (x + 1) % self.ch.len()
        } else {
            x
        };
        self.generation[x] = self.generation[x].wrapping_add(1);
        let c = &self.ch[x];
        if !p.link
            && (matches!(p.operation, DmaOperation::Read { .. }) && c.src_gated() && c.sgrant == 0
                || matches!(p.operation, DmaOperation::Write { .. })
                    && c.dst_gated()
                    && c.dgrant == 0)
        {
            e.ack = Some(c.reqsel() as u8);
        }
        let Ok(v) = result else {
            if let DmaOperation::Read { address, .. } | DmaOperation::Write { address, .. } =
                p.operation
            {
                self.warning = Some(crate::diagnostics::SoftWarningKind::DmaTransferError {
                    channel: x as u8,
                    address,
                });
            }
            self.fail(x, if p.link { F_ULE } else { F_DTE });
            return e;
        };
        if p.link {
            let l = self.links[x].as_mut().expect("planned link");
            let reg = l.registers[l.index];
            l.index += 1;
            l.address = l.address.wrapping_add(4);
            let last = l.index == l.registers.len();
            let ub = l.updated_bndt;
            let c = &mut self.ch[x];
            match reg {
                0x40 => c.tr1 = v & TR1_MASK,
                0x44 => c.tr2 = v & self.tr2_mask,
                0x48 => {
                    c.br1 = v & c.br1_mask();
                    c.br1_prog = c.br1;
                }
                0x4c => c.sar = v,
                0x50 => c.dar = v,
                0x54 => c.tr3 = v & 0x1fff1fff,
                0x58 => c.br2 = v,
                0x7c => c.llr = v & c.llr_mask(),
                _ => unreachable!(),
            }
            if last {
                self.links[x] = None;
                if c.tcem() == 2 {
                    c.sr |= F_TC;
                }
                if c.user_error(ub).is_some() {
                    self.fail(x, F_USE);
                } else {
                    c.start_lli();
                    if c.cr & CR_LSM != 0 {
                        self.complete(x, false);
                    }
                }
            }
            return e;
        }
        let c = &mut self.ch[x];
        match p.operation {
            DmaOperation::Read { width, .. } => {
                if c.src_gated() {
                    if c.sgrant == 0 {
                        c.sgrant = if c.breq() { u32::MAX } else { c.sbl() };
                        e.ack = Some(c.reqsel() as u8);
                    }
                    c.sgrant -= 1;
                }
                let w = u32::from(width);
                let old_sar = c.sar;
                if c.sinc() {
                    c.sar = c.sar.wrapping_add(w);
                }
                if !c.pre.is_empty() {
                    if c.sinc() && c.pre_at == old_sar && c.pre.len() >= w as usize {
                        for _ in 0..w {
                            c.pre.pop_front();
                        }
                        c.pre_at = c.pre_at.wrapping_add(w);
                    } else {
                        c.pre.clear();
                    }
                }
                c.br1 = (c.br1 & !0xffff) | (c.bndt() - w);
                c.sbeat += 1;
                if c.sbeat == c.sbl() {
                    if c.trigger_mode() == 3 && !c.dreq() {
                        c.authorized = false;
                    }
                    c.sbeat = 0;
                    if c.two_d {
                        c.sar = Ch::offset(c.sar, c.tr3 & 0x1fff, c.br1 & (1 << 28) != 0);
                    }
                }
                c.handle(v);
            }
            DmaOperation::Write { width, .. } => {
                if c.dst_gated() {
                    if c.dgrant == 0 {
                        c.dgrant = if c.breq() { u32::MAX } else { c.dbl() };
                        e.ack = Some(c.reqsel() as u8);
                    }
                    c.dgrant -= 1;
                }
                let (_, sb) = c.outq.pop_front().unwrap();
                if c.dinc() {
                    c.dar = c.dar.wrapping_add(u32::from(width));
                }
                c.dbeat += 1;
                if c.dbeat == c.dbl() {
                    if c.trigger_mode() == 3 && c.dreq() {
                        c.authorized = false;
                    }
                    c.dbeat = 0;
                    if c.two_d {
                        c.dar = Ch::offset(c.dar, (c.tr3 >> 16) & 0x1fff, c.br1 & (1 << 29) != 0);
                    }
                }
                c.blk_done += sb;
                if !c.unit_2d()
                    && !c.ht
                    && c.last_lli_ok()
                    && c.blk_size > 0
                    && c.blk_done >= c.blk_size.div_ceil(2)
                {
                    c.ht = true;
                    c.sr |= F_HT;
                }
            }
            DmaOperation::Boundary => {
                let null = c.link_pending;
                c.link_pending = false;
                if !null {
                    if c.tcem() == 0 || c.tcem() == 1 && !c.two_d {
                        c.sr |= F_TC;
                    }
                    if c.two_d {
                        c.rep_done += 1;
                        let reps = ((c.br1_prog >> 16) & 0x7ff) + 1;
                        if c.unit_2d() && !c.ht && c.last_lli_ok() && c.rep_done >= reps.div_ceil(2)
                        {
                            c.ht = true;
                            c.sr |= F_HT;
                        }
                        c.sar = Ch::offset(c.sar, c.br2 & 0xffff, c.br1 & (1 << 30) != 0);
                        c.dar = Ch::offset(c.dar, c.br2 >> 16, c.br1 & (1 << 31) != 0);
                        if c.brc() > 0 {
                            c.br1 = (c.br1 & !0x07ffffff)
                                | ((c.brc() - 1) << 16)
                                | (c.br1_prog & 0xffff);
                            let ht = c.ht;
                            c.start_block();
                            if c.unit_2d() {
                                c.ht = ht;
                            }
                            return e;
                        }
                        if c.tcem() == 1 {
                            c.sr |= F_TC;
                        }
                    }
                }
                if c.llr == 0 {
                    if !c.swreq() {
                        e.done = Some(c.reqsel() as u8);
                    }
                    self.complete(x, true);
                    return e;
                }
                let llr = c.llr;
                if llr & c.update_bits() == 0 {
                    c.br1 = c.br1_prog;
                    if c.tcem() == 2 {
                        c.sr |= F_TC;
                    }
                    if c.user_error(false).is_some() {
                        self.fail(x, F_USE);
                        return e;
                    }
                    c.start_lli();
                    if c.cr & CR_LSM != 0 {
                        self.complete(x, false);
                    }
                    return e;
                }
                let mut registers = vec![];
                for (bit, reg) in [
                    (LLR_UT1, 0x40),
                    (LLR_UT2, 0x44),
                    (LLR_UB1, 0x48),
                    (LLR_USA, 0x4c),
                    (LLR_UDA, 0x50),
                    (LLR_UT3, 0x54),
                    (LLR_UB2, 0x58),
                    (LLR_ULL, 0x7c),
                ] {
                    if llr & bit & c.update_bits() != 0 {
                        registers.push(reg);
                    }
                }
                if llr & LLR_UB1 == 0 {
                    c.br1 = c.br1_prog;
                }
                self.links[x] = Some(LinkLoad {
                    address: (c.lbar & 0xffff0000) | (llr & 0xfffc),
                    registers,
                    index: 0,
                    updated_bndt: llr & LLR_UB1 != 0,
                });
            }
        }
        e
    }
    /// Copy up to `PREFETCH` bytes of each batching-eligible channel's active source block.
    pub fn prefetch(
        &mut self,
        read_byte: &mut dyn FnMut(u32) -> Option<u8>,
        is_periph: &dyn Fn(u32) -> bool,
    ) {
        if !self.clock {
            return;
        }
        for (x, c) in self.ch.iter_mut().enumerate() {
            let want = c.bndt().min(PREFETCH) as usize;
            if c.running()
                && !c.trig()
                && self.links[x].is_none()
                && c.inline_ok()
                && !is_periph(c.sar)
                && is_periph(c.dar)
                && c.pre_at == c.sar
                && want > 0
                && c.pre.len() >= want.min((PREFETCH as usize) / 2).max(1)
            {
                continue;
            }
            c.pre.clear();
            if !c.running()
                || c.trig()
                || self.links[x].is_some()
                || !c.inline_ok()
                || is_periph(c.sar)
                || !is_periph(c.dar)
            {
                continue;
            }
            c.pre_at = c.sar;
            let n = c.bndt().min(PREFETCH);
            for k in 0..n {
                match read_byte(c.sar.wrapping_add(k)) {
                    Some(b) => c.pre.push_back(b),
                    None => break,
                }
            }
        }
    }
    pub fn invalidate_prefetch(&mut self) {
        for c in &mut self.ch {
            c.pre.clear();
        }
    }
    pub fn watch_ranges(&self, out: &mut Vec<(u32, u32)>) {
        for c in &self.ch {
            if let Some(r) = c.source_range() {
                out.push(r);
            }
        }
    }
    /// Refresh prefetched source bytes after a memory write and report any race within FIFO depth.
    pub fn source_written(
        &mut self,
        addr: u32,
        len: u32,
        mem_byte: &mut dyn FnMut(u32) -> Option<u8>,
    ) -> Vec<DmaRace> {
        let mut races = Vec::new();
        for (x, c) in self.ch.iter_mut().enumerate() {
            if c.source_range().is_none() {
                continue;
            }
            let s = c.sar;
            let e = c.sar.wrapping_add(c.bndt());
            let end = addr.wrapping_add(len);
            if addr >= e || end <= s {
                continue;
            }
            if !c.pre.is_empty() {
                let ps = c.pre_at;
                let pe = c.pre_at.wrapping_add(c.pre.len() as u32);
                for a in addr.max(ps)..end.min(pe) {
                    if let Some(b) = mem_byte(a) {
                        c.pre[(a - ps) as usize] = b;
                    }
                }
            }
            let ahead = addr.max(s) - s;
            if ahead < c.fifo {
                races.push(DmaRace {
                    channel: x as u8,
                    address: addr,
                    ahead,
                    fifo: c.fifo,
                });
            }
        }
        races
    }
    /// Lower bound on the earliest position where an inline-eligible channel serving `req` needs
    /// a CPU boundary (enabled IRQ flag, linked-list load, or prefetch exhaustion).
    /// Returns `None` if any active channel on `req` cannot be served inline.
    pub fn quiet_until(
        &self,
        req: u8,
        now: u64,
        slack: u32,
        per_beat: u64,
        dest: &dyn Fn(u32) -> bool,
    ) -> Option<u64> {
        if !self.clock {
            return None;
        }
        let mut t = u64::MAX;
        for (x, c) in self.ch.iter().enumerate() {
            if !c.running() || c.swreq() || c.trig() || c.reqsel() != usize::from(req) {
                continue;
            }
            if self.links[x].is_some()
                || !c.inline_ok()
                || !dest(c.dar)
                || (c.bndt() > 0 && (c.pre.is_empty() || c.pre_at != c.sar))
            {
                return None;
            }
            let items = |bytes: u32| bytes / c.ddw().max(1) + c.outq.len() as u32;
            let ie = c.cr & FLAGS;
            let mut lim = items(c.pre.len() as u32);
            if ie & (F_TC | F_DTE | F_ULE | F_USE) != 0 || c.llr != 0 {
                lim = lim.min(items(c.bndt()));
            }
            if ie & F_HT != 0 && !c.ht && c.blk_size > 0 {
                let need = c.blk_size.div_ceil(2).saturating_sub(c.blk_done);
                lim = lim.min(need.div_ceil(c.sdw().max(1)));
            }
            if lim <= slack {
                return Some(now);
            }
            t = t.min(now.saturating_add(u64::from(lim - slack).saturating_mul(per_beat.max(1))));
        }
        Some(t)
    }
    /// True if `offset` addresses a channel status register (`CxSR`) whose read is pure.
    pub(crate) fn is_pure_sr_offset(offset: u32) -> bool {
        matches!(Self::chan(offset & !3), Some((_, 0x10)))
    }
    /// Plan one inline step for an active request `req` targeting `dest` using prefetched source bytes.
    pub fn plan_inline(&self, req: u8, dest: &dyn Fn(u32) -> bool) -> Option<InlineAction> {
        if !self.clock {
            return None;
        }
        for (x, c) in self.ch.iter().enumerate() {
            if !c.running()
                || c.trig()
                || self.links[x].is_some()
                || !c.inline_ok()
                || c.reqsel() != usize::from(req)
                || !dest(c.dar)
            {
                continue;
            }
            match c.next(true) {
                Next::Wait => continue,
                Next::Write => {
                    return Some(InlineAction::Write {
                        transaction: Transaction {
                            channel: x,
                            operation: DmaOperation::Write {
                                address: c.dar,
                                width: c.ddw() as u8,
                                value: c.dst_order(c.outq.front().unwrap().0),
                            },
                            generation: self.generation[x],
                            link: false,
                        },
                    });
                }
                Next::Read => {
                    let w = c.sdw() as usize;
                    if c.pre_at != c.sar || c.pre.len() < w {
                        continue;
                    }
                    let mut val = 0u32;
                    for k in 0..w {
                        val |= u32::from(c.pre[k]) << (8 * k);
                    }
                    return Some(InlineAction::ReadFromPrefetch {
                        transaction: Transaction {
                            channel: x,
                            operation: DmaOperation::Read {
                                address: c.sar,
                                width: w as u8,
                            },
                            generation: self.generation[x],
                            link: false,
                        },
                        value: val,
                    });
                }
                Next::BlockEnd => {
                    if c.llr != 0 {
                        continue;
                    }
                    return Some(InlineAction::Boundary {
                        transaction: Transaction {
                            channel: x,
                            operation: DmaOperation::Boundary,
                            generation: self.generation[x],
                            link: false,
                        },
                    });
                }
            }
        }
        None
    }
}
impl MmioDevice for Gpdma {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x1000)?;
        Ok(super::access::extract(self.image(o & !3), o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        self.peek(o, a)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        super::access::check(o, a, 0x1000)?;
        if !self.clock {
            return Ok(Effects::default());
        }
        let v = super::access::payload(v, o, a.width);
        let o = o & !3;
        match Self::chan(o) {
            None => match o {
                0 => self.seccfgr = v & 0xffff,
                4 => self.privcfgr = v & 0xffff,
                8 => self.rcfglockr |= v & 0xffff,
                _ => {}
            },
            Some((x, r)) => {
                if x >= self.ch.len() {
                    return Ok(Effects::default());
                }
                if r == 12 {
                    self.ch[x].sr &= !(v & FLAGS);
                } else if r == 20 {
                    let old = self.ch[x].cr;
                    self.control(x, v);
                    if (old ^ self.ch[x].cr) & (CR_EN | CR_SUSP) != 0 || v & 2 != 0 {
                        self.generation[x] = self.generation[x].wrapping_add(1);
                        if self.turn == x {
                            self.credit = 0;
                        }
                    }
                } else {
                    let c = &mut self.ch[x];
                    if !c.en() {
                        match r {
                            0 => c.lbar = v & 0xffff0000,
                            0x40 => {
                                c.tr1 = v
                                    & TR1_MASK
                                    & if self.seccfgr & (1 << x) != 0 {
                                        u32::MAX
                                    } else {
                                        0x7fff7fff
                                    }
                            }
                            0x44 => c.tr2 = v & self.tr2_mask,
                            0x48 => {
                                c.br1 = v & c.br1_mask();
                                c.br1_prog = c.br1;
                            }
                            0x4c => c.sar = v,
                            0x50 => c.dar = v,
                            0x54 if c.two_d => c.tr3 = v & 0x1fff1fff,
                            0x58 if c.two_d => c.br2 = v,
                            0x7c => c.llr = v & c.llr_mask(),
                            _ => {}
                        }
                    }
                }
            }
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, o: u32, v: Option<u32>, a: Access) -> Option<AccessLimitation> {
        let v = super::access::payload(v?, o, a.width);
        if !self.clock {
            return Some(AccessLimitation::ClockDisabledWrite);
        }
        let (x, r) = Self::chan(o & !3)?;
        let c = self.ch.get(x)?;
        if r == 0x14 && v & 1 != 0 && c.bndt() != 0 && !c.swreq() && !self.connected[c.reqsel()] {
            return Some(AccessLimitation::RegisterNotModeled);
        }
        if r == 0x14
            && c.trig()
            && v & 1 != 0
            && self.trigger_mask & (1u64 << c.trigger_source()) == 0
        {
            Some(AccessLimitation::BitsNotModeled {
                bits: c.tr2 & 0x03000000,
            })
        } else {
            None
        }
    }
}
impl Resettable for Gpdma {
    fn reset(&mut self, _: u64) {
        self.warning = None;
        self.generation = self.generation.map(|g| g.wrapping_add(1));
        self.seccfgr = 0;
        self.privcfgr = 0;
        self.rcfglockr = 0;
        self.published_tcf = 0;
        self.turn = 0;
        self.credit = 0;
        for (c, l) in self.ch.iter_mut().zip(&mut self.links) {
            *c = Ch {
                two_d: c.two_d,
                fifo: c.fifo,
                sr: 1,
                ..Default::default()
            };
            *l = None;
        }
    }
}
