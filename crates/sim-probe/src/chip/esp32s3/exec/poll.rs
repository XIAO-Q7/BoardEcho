//! A certificate contains only decoded instruction shape. The scheduler checks
//! every live operand and device, permission and time bound again on admission.
use crate::chip::esp32s3::*;
use icicle_vm::{cpu::BlockGroup, BlockTable, CodeInjector};
use std::{cell::RefCell, collections::HashMap};

const MAX_OPS: usize = 10;
const REACH: u32 = 3 * (MAX_OPS as u32 - 1);
type Ar = usize;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Count(Ar),
    Sub(Ar, Ar, Ar),

    Memw,
    Literal(Ar, u32),
    Load(Ar, Ar, u32, u32),
    Dec(Ar),
    Const(Ar, u32),
    Jump(u32),
    Immediate(Cond, Ar, u32, u32),
    Field(Ar, Ar, u32, u32),
    And(Ar, Ar, Ar),
    Zero(Ar, bool, u32),
    Compare(Cond, Ar, Ar, u32),
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cond {
    Equal,
    Unequal,
    Below,
    AtLeast,
    Any,
    None,
    All,
    NotAll,
    BitSet,
    BitClear,
}
impl Cond {
    fn taken(self, a: u32, b: u32) -> bool {
        match self {
            Self::Equal => a == b,
            Self::Unequal => a != b,
            Self::Below => a < b,
            Self::AtLeast => a >= b,
            Self::Any => a & b != 0,
            Self::None => a & b == 0,
            Self::All => !a & b == 0,
            Self::NotAll => !a & b != 0,
            Self::BitSet => a & (1 << (b & 31)) != 0,
            Self::BitClear => a & (1 << (b & 31)) == 0,
        }
    }
}
// SLEIGH can print an exported bit pattern (MOVI.N 0xff) or a signed
// literal (MOVI -0x800). The prefix and loop decoders must agree on sext.
pub(in crate::chip::esp32s3) fn movi_value(text: &str, narrow: bool) -> Option<u32> {
    let raw = if let Some(hex) = text.strip_prefix("-0x") {
        i32::from_str_radix(hex, 16).ok()?.checked_neg()? as u32
    } else if let Some(hex) = text.strip_prefix("0x") {
        u32::from_str_radix(hex, 16).ok()?
    } else {
        text.parse::<i64>().ok()? as u32
    };
    Some(if narrow {
        raw as i8 as u32
    } else {
        raw as i16 as u32
    })
}

impl Op {
    fn decode(text: &str, width: u64) -> Option<Self> {
        let (mn, args) = text.split_once(' ').unwrap_or((text, ""));
        if width != if mn.ends_with(".n") { 2 } else { 3 } {
            return None;
        }
        let mut args = args
            .trim_end_matches(',')
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty());
        fn ar(s: &str) -> Option<Ar> {
            s.strip_prefix('a')?.parse().ok().filter(|n| *n < 16)
        }
        fn num(s: &str) -> Option<u32> {
            s.strip_prefix("0x").map_or_else(
                || s.parse::<i64>().ok().map(|n| n as u32),
                |s| u32::from_str_radix(s, 16).ok(),
            )
        }
        let op = match mn {
            "memw" => Self::Memw,
            "rsr" => {
                let d = ar(args.next()?)?;
                if args.next()? != "CCOUNT" {
                    return None;
                }
                Self::Count(d)
            }
            "sub" => Self::Sub(ar(args.next()?)?, ar(args.next()?)?, ar(args.next()?)?),

            "l32r" => {
                let d = ar(args.next()?)?;
                let a = args.next()?.strip_prefix("0x")?;
                // SLEIGH may print the carry from its unsigned offset (e.g.
                // 0x4400011f0). The actual LX7 data operand is 32 bits.
                Self::Literal(d, u64::from_str_radix(a, 16).ok()? as u32)
            }
            "l32i" | "l32i.n" | "l8ui" | "l16ui" => Self::Load(
                ar(args.next()?)?,
                ar(args.next()?)?,
                num(args.next()?)?,
                match mn {
                    "l8ui" => 1,
                    "l16ui" => 2,
                    _ => 4,
                },
            ),
            "addi" | "addi.n" => {
                let d = ar(args.next()?)?;
                let src = ar(args.next()?)?;
                if d != src
                    || !matches!(
                        args.next()?,
                        "-1" | "-0x1" | "0xffffffff" | "0xffffffffffffffff"
                    )
                {
                    return None;
                }
                Self::Dec(d)
            }
            "movi" | "movi.n" => {
                let d = ar(args.next()?)?;
                Self::Const(d, movi_value(args.next()?, mn == "movi.n")?)
            }
            "j" => Self::Jump(num(args.next()?)?),
            "bbci" | "bbsi" | "beqi" | "bnei" => Self::Immediate(
                match mn {
                    "bbci" => Cond::BitClear,
                    "bbsi" => Cond::BitSet,
                    "beqi" => Cond::Equal,
                    _ => Cond::Unequal,
                },
                ar(args.next()?)?,
                num(args.next()?)?,
                num(args.next()?)?,
            ),
            "extui" => {
                let (d, s) = (ar(args.next()?)?, ar(args.next()?)?);
                let (shift, bits) = (num(args.next()?)?, num(args.next()?)?);
                if shift >= 32 || !(1..=16).contains(&bits) {
                    return None;
                }
                Self::Field(d, s, shift, (1 << bits) - 1)
            }
            "and" => Self::And(ar(args.next()?)?, ar(args.next()?)?, ar(args.next()?)?),
            "beqz" | "bnez" | "beqz.n" | "bnez.n" => Self::Zero(
                ar(args.next()?)?,
                mn.starts_with("beqz"),
                num(args.next()?)?,
            ),
            "ball" | "bnall" | "bany" | "bnone" => {
                // These four SLEIGH constructors print the target first.
                let t = num(args.next()?)?;
                let cond = match mn {
                    "ball" => Cond::All,
                    "bnall" => Cond::NotAll,
                    "bany" => Cond::Any,
                    _ => Cond::None,
                };
                Self::Compare(cond, ar(args.next()?)?, ar(args.next()?)?, t)
            }
            "bbc" | "bbs" | "bltu" | "bgeu" => {
                let cond = match mn {
                    "bbc" => Cond::BitClear,
                    "bbs" => Cond::BitSet,
                    "bltu" => Cond::Below,
                    _ => Cond::AtLeast,
                };
                Self::Compare(
                    cond,
                    ar(args.next()?)?,
                    ar(args.next()?)?,
                    num(args.next()?)?,
                )
            }
            _ => return None,
        };
        args.next().is_none().then_some(op)
    }
    fn target(self) -> Option<u32> {
        match self {
            Self::Zero(_, _, t)
            | Self::Compare(_, _, _, t)
            | Self::Immediate(_, _, _, t)
            | Self::Jump(t) => Some(t),
            _ => None,
        }
    }
}
#[cfg(test)]
#[test]
fn poll_signed_constants_match_every_scalar_encoding() {
    // Generate the RRI8 and RI7 fields directly. In particular, 0xff from
    // MOVI.N denotes -1, whereas the same literal from MOVI denotes +255.
    let mut code = Vec::new();
    for v in -2048i32..=2047 {
        code.extend([0xb2, 0xa0 | ((v >> 8) as u8 & 15), v as u8]);
    }
    for v in -32i32..=95 {
        code.extend([0x0c | (v as u8 & 0x70), 0x0b | ((v as u8) << 4)]);
    }
    code.extend([6, 255, 255]); // J .
    let mut m = wave7_tests::machine(&code);
    for (values, width) in [(-2048i32..=2047, 3), (-32..=95, 2)] {
        for v in values {
            let pc = m.pcs()[0];
            m.run_budget(1, u64::MAX).unwrap();
            assert_eq!(m.pcs()[0], pc + width);
            assert_eq!(m.register(0, "a11"), Some(v as u32));
            let text = m.cores[0].get_disasm(pc).unwrap();
            let decoded = Op::decode(text, width);
            assert!(
                matches!(decoded, Some(Op::Const(11, x)) if x == v as u32),
                "{text}: expected {v}"
            );
        }
    }
}

#[derive(Clone, Copy)]
struct Site {
    pc: u32,
    width: u32,
    op: Op,
}
impl Site {
    fn apply(
        self,
        c: &mut icicle_vm::cpu::Cpu,
        regs: &[pcode::VarNode; 16],
        count: u32,
    ) -> Option<u32> {
        let mut next = self.pc + self.width;

        let r = |a: Ar| c.read_var::<u32>(regs[a]);
        let write = match self.op {
            Op::Count(d) => Some((d, count)),
            Op::Sub(d, s, b) => Some((d, r(s).wrapping_sub(r(b)))),
            Op::Dec(d) => Some((d, r(d).wrapping_sub(1))),
            Op::Field(d, s, shift, mask) => Some((d, (r(s) >> shift) & mask)),
            Op::Const(d, v) => Some((d, v)),
            Op::And(d, s, m) => Some((d, r(s) & r(m))),
            Op::Literal(d, addr) => {
                let a = u64::from(addr);
                if addr & 3 != 0 {
                    return None;
                }
                let page = c.mem.get_physical(c.mem.get_physical_index(a)?).data();
                let perm = perm::READ | perm::INIT;
                let v = u32::from_le_bytes(page.read(a, perm).ok()?);
                Some((d, v))
            }
            Op::Load(d, b, off, width) => {
                let a = u64::from(r(b).wrapping_add(off));
                canonical(a as u32, width)?;
                let page = c.mem.get_physical(c.mem.get_physical_index(a)?).data();
                let perm = perm::READ | perm::INIT;
                let v = match width {
                    1 => u32::from(page.read::<1>(a, perm).ok()?[0]),
                    2 => u32::from(u16::from_le_bytes(page.read(a, perm).ok()?)),
                    _ => u32::from_le_bytes(page.read(a, perm).ok()?),
                };
                Some((d, v))
            }
            op => {
                next = match op {
                    Op::Jump(t) => t,
                    Op::Compare(cond, x, y, t) if cond.taken(r(x), r(y)) => t,
                    Op::Immediate(cond, x, y, t) if cond.taken(r(x), y) => t,
                    Op::Zero(x, z, t) if (r(x) == 0) == z => t,
                    _ => next,
                };
                None
            }
        };
        if let Some((d, v)) = write {
            c.write_var(regs[d], v);
        }
        Some(next)
    }
}
struct Loop {
    body: Vec<Site>,
    end: u32,
    countdown: Option<Ar>,
}
impl Loop {
    fn recognize(map: &HashMap<u32, Site>, start: u32) -> Option<Self> {
        use Op::*;
        let mut body = Vec::with_capacity(MAX_OPS);
        let mut pc = start;
        loop {
            let &s = map.get(&pc)?;
            pc = pc.checked_add(s.width)?;
            body.push(s);
            if let Some(t) = s.op.target() {
                if t < pc && t != start {
                    return None;
                }
                if t == start {
                    break;
                }
            }
            if body.len() == MAX_OPS {
                return None;
            }
        }
        let ops: Vec<_> = body.iter().map(|s| s.op).collect();
        let mut countdown = None;
        match ops.as_slice() {
            [Count(t), Sub(d, s, b), Compare(Cond::Below | Cond::AtLeast, x, y, _)]
                if t == s
                    && (x == d || y == d)
                    && ![t, d].contains(&b)
                    && ![t, d].contains(&if x == d { y } else { x }) => {}
            _ => {
                // A full iteration is idempotent if every source is either
                // invariant or was defined earlier in that iteration. A narrow
                // branch has only a forward displacement: accept its fallthrough
                // on the repeating path, followed by a direct jump to the head.
                let mut written = 0u16;
                let mut live_in = 0u16;
                let mut loads = 0;
                let mut tests = 0;
                // A finite poll has one extra live value, used only by the
                // final decrement and BNEZ. Prove the rest just like a plain poll.
                let prefix = match ops.as_slice() {
                    [.., Dec(d), Zero(s, false, t)] if d == s && *t == start => {
                        countdown = Some(*d);
                        &body[..body.len() - 2]
                    }
                    _ => &body[..],
                };
                let bit = |a: Ar| 1u16 << a;
                for site in prefix {
                    let (reads, writes) = match site.op {
                        Literal(d, _) => (0, bit(d)),
                        Load(d, base, _, _) => {
                            loads += 1;
                            (bit(base), bit(d))
                        }
                        Const(d, _) => (0, bit(d)),
                        Field(d, s, ..) => (bit(s), bit(d)),
                        And(d, s, m) => (bit(s) | bit(m), bit(d)),
                        Zero(s, ..) | Immediate(_, s, ..) => {
                            tests += 1;
                            (bit(s), 0)
                        }
                        Compare(_, s, m, _) => {
                            tests += 1;
                            (bit(s) | bit(m), 0)
                        }
                        Memw => (0, 0),
                        Jump(t) if t == start => (0, 0),
                        _ => return None,
                    };
                    if site.op.target().is_some_and(|t| t != start && t < pc) {
                        return None;
                    }
                    live_in |= reads & !written;
                    written |= writes;
                }
                if loads != 1
                    || tests == 0
                    || written & live_in != 0
                    || countdown.is_some_and(|d| (written | live_in) & bit(d) != 0)
                {
                    return None;
                }
            }
        }
        Some(Self {
            body,
            end: pc,
            countdown,
        })
    }
    fn bound(&self, phase: usize, ctx: &Inputs<'_>, cap: u64) -> Option<u64> {
        let Inputs {
            vm,
            memory: _,
            core,
            watch,
            devices,
            regs,
            count,
            lend,
            iattr,
            dattr,
        } = ctx;
        let r = |a: Ar| vm.cpu.read_var::<u32>(regs[a]);
        let start = self.body[0].pc;
        if (start..=self.end).contains(lend) {
            return None;
        }
        for s in &self.body {
            if watch.contains(*core, s.pc)
                || vm.code.breakpoints.contains(&u64::from(s.pc))
                || !(1..=6).contains(&((iattr >> ((s.pc >> 29) * 4)) & 15))
                || devices.pms.denied(*core, s.pc, s.width, 20).is_some()
            {
                return None;
            }
        }
        if let Op::Count(t) = self.body[0].op {
            let Op::Sub(d, _, b) = self.body[1].op else {
                unreachable!()
            };
            let Op::Compare(cond, x, y, _) = self.body[2].op else {
                unreachable!()
            };
            let base = r(b);
            let limit = r(if x == d { y } else { x });
            let taken = |age| {
                if x == d {
                    cond.taken(age, limit)
                } else {
                    cond.taken(limit, age)
                }
            };
            let age = count.wrapping_sub(base);
            // The current partial iteration can still exit before the next RSR.
            if phase == 1 && !taken(r(t).wrapping_sub(base)) || phase == 2 && !taken(r(d)) {
                return Some(cap.min(3 - phase as u64));
            }
            let first_sample = 1 + ((3 - phase) % 3) as u64;
            if !taken(age) {
                return Some(cap.min(first_sample + 2));
            }
            // All samples through last are on the repeating path. Include the
            // first possibly different RSR, SUB and branch, but no successor:
            // the suffix materializes that branch with its actual counter value.
            let last = match (cond, x == d) {
                (Cond::Below, true) => limit - 1,
                (Cond::AtLeast, false) => limit,
                _ => u32::MAX,
            };
            let crossing = u64::from(last - age) + 1;
            let sample = first_sample + (crossing.saturating_sub(first_sample)).div_ceil(3) * 3;
            return Some(cap.min(sample + 2));
        }
        let read_literal = |lit_addr: u32| -> Option<u32> {
            if lit_addr & 3 != 0
                || !matches!((dattr >> ((lit_addr >> 29) * 4)) & 15, 0..=2 | 4..=6)
                || devices.pms.denied(*core, lit_addr, 4, 28).is_some()
            {
                return None;
            }
            if canonical(lit_addr, 4).is_none() && !executable(u64::from(lit_addr), true) {
                return None;
            }
            let a = u64::from(lit_addr);
            let page = ctx
                .memory
                .get_physical(ctx.memory.get_physical_index(a)?)
                .data();
            let perm = perm::READ | perm::INIT;
            Some(u32::from_le_bytes(page.read(a, perm).ok()?))
        };
        let read_poll = |addr: u32, width: u32| -> Option<u32> {
            if !addr.is_multiple_of(width)
                || !matches!((dattr >> ((addr >> 29) * 4)) & 15, 0..=2 | 4..=6)
                || devices.pms.denied(*core, addr, width, 28).is_some()
            {
                return None;
            }
            if canonical(addr, width).is_some() {
                // The owner holds the shared SRAM mapping even if the polling
                // core was not the last initiator. No admitted peer loop writes.
                let mem = ctx.memory;
                let a = u64::from(addr);
                let page = mem.get_physical(mem.get_physical_index(a)?).data();
                let perm = perm::READ | perm::INIT;
                Some(match width {
                    1 => u32::from(page.read::<1>(a, perm).ok()?[0]),
                    2 => u32::from(u16::from_le_bytes(page.read(a, perm).ok()?)),
                    _ => u32::from_le_bytes(page.read(a, perm).ok()?),
                })
            } else if width == 4 {
                // Pure status words (USB EP1_CONF, UART FIFO counts, GP-SPI status).
                // event_bound fences any handoff that could change them; a certified TX burst
                // additionally fences descriptor writeback and phase completion.
                devices.poll_sample(u64::from(addr))
            } else {
                None
            }
        };
        // From any phase, at most counter-1 whole periods are certain to
        // repeat. Leave the zero transition (including wrap) to normal execution.
        let cap = if let Some(d) = self.countdown {
            cap.min(u64::from(r(d).checked_sub(1)?) * self.body.len() as u64)
        } else {
            cap
        };
        // Execute the partial iteration on the live ARs, then a full iteration.
        // On every subsequent iteration the load overwrites the first temporary;
        // every intermediate consumes its predecessor, and no invariant AR is written.
        let mut a = std::array::from_fn::<_, 16, _>(r);
        for from in [phase, 0] {
            for s in &self.body[from..] {
                match s.op {
                    Op::Memw | Op::Jump(_) => (),
                    Op::Dec(d) => a[d] = a[d].wrapping_sub(1),
                    Op::Const(d, v) => a[d] = v,
                    Op::Literal(d, lit_addr) => a[d] = read_literal(lit_addr)?,
                    Op::Load(d, base, off, width) => {
                        a[d] = read_poll(a[base].wrapping_add(off), width)?;
                    }
                    Op::Field(d, s, shift, mask) => a[d] = (a[s] >> shift) & mask,
                    Op::And(d, s, m) => a[d] = a[s] & a[m],
                    Op::Zero(s, zero, t) if ((a[s] == 0) == zero) == (t == start) => (),
                    Op::Immediate(cond, s, v, t) if cond.taken(a[s], v) == (t == start) => (),
                    Op::Compare(cond, s, m, t) if cond.taken(a[s], a[m]) == (t == start) => (),
                    _ => return None,
                }
            }
        }
        Some(cap)
    }
}
pub(in crate::chip::esp32s3) struct Inputs<'a> {
    pub vm: &'a Vm,
    pub memory: &'a Mmu,
    pub core: usize,
    pub watch: &'a Watch,
    pub devices: &'a devices::Devices,
    pub regs: &'a [pcode::VarNode; 16],
    pub count: u32,
    pub lend: u32,
    pub iattr: u32,
    pub dattr: u32,
}

#[derive(Default)]
struct Generation {
    sites: HashMap<u32, Site>,
    loops: HashMap<u32, (Rc<Loop>, usize)>,
    veto: bool,
}
#[derive(Clone, Default)]
pub(in crate::chip::esp32s3) struct Shapes(Rc<RefCell<Generation>>, Rc<Cell<bool>>, Rc<Cell<bool>>);
impl Shapes {
    pub fn has_hooks(&self) -> bool {
        self.0.borrow().veto
    }

    #[cfg(test)]
    pub fn shape_counts(&self) -> (usize, usize, bool) {
        let g = self.0.borrow();
        (g.sites.len(), g.loops.len(), g.veto)
    }

    /// Dependency of a certified companion lane. None inside Some denotes
    /// CCOUNT alone. For SRAM, protect physical bytes including the I-bus alias.
    /// No peripheral reads are permitted in a native companion slice.
    pub fn dependency(&self, pc: u32, reg: impl Fn(Ar) -> u32) -> Option<Option<(u32, u32)>> {
        let g = self.0.borrow();
        let (l, _) = g.loops.get(&pc)?;
        if l.countdown.is_some() {
            return None; // The relaxed companion shortcut requires an idempotent body.
        }
        if matches!(l.body[0].op, Op::Count(_)) {
            return Some(None);
        }
        l.body.iter().find_map(|s| match s.op {
            Op::Load(_, b, off, width) => {
                let start = canonical(reg(b).wrapping_add(off), width)?;
                Some(Some((start, start + width)))
            }
            _ => None,
        })
    }
    pub fn ordered_slot(
        &self,
        vm: &mut Vm,
        regs: &[pcode::VarNode; 16],
        core: usize,
        pms: &memprot::Pms,
        attrs: [u32; 2],
        state: (u32, u32),
    ) -> bool {
        let (lend, count) = state;
        let pc = vm.cpu.read_pc() as u32;
        let g = self.0.borrow();
        let Some((l, phase)) = g.loops.get(&pc) else {
            return false;
        };
        let s = l.body[*phase];
        if s.pc + s.width == lend
            || !(1..=6).contains(&((attrs[0] >> ((pc >> 29) * 4)) & 15))
            || pms.denied(core, pc, s.width, 20).is_some()
        {
            return false;
        }
        if let Op::Load(_, b, off, width) = s.op {
            let a = vm.cpu.read_var::<u32>(regs[b]).wrapping_add(off);
            if !(canonical(a, width).is_some()
                && a.is_multiple_of(width)
                && matches!((attrs[1] >> ((a>>29)*4)) & 15,0..=2 | 4..=6)
                && pms.denied(core, a, width, 28).is_none())
            {
                return false;
            }
        }
        let Some(next) = s.apply(&mut vm.cpu, regs, count) else {
            return false;
        };
        vm.cpu.write_pc(next.into());
        vm.cpu.icount += 1;
        true
    }
    /// A companion uses the ordered SRAM/CCOUNT proof. For a lone core the
    /// caller supplies the already advanced devices, and we only accept a
    /// clock loop or an invariant, side-effect-free status word. Reject before
    /// touching any state so the normal VM suffix can handle every other case.
    pub fn materialize(
        &self,
        vm: &mut Vm,
        regs: &[pcode::VarNode; 16],
        count: u32,
        k: u64,
        single: Option<&devices::Devices>,
    ) -> Option<u32> {
        let g = self.0.borrow();
        let pc = vm.cpu.read_pc() as u32;
        let (l, phase) = g.loops.get(&pc)?;
        let status = if let Some(dev) = single {
            // Recognition proves exactly one load. A head load (possibly
            // following MEMW) reads a live-in base that the body cannot write.
            let first = l.body.iter().find(|s| s.op != Op::Memw)?;
            match first.op {
                Op::Count(_) => None,
                Op::Load(_, b, off, 4)
                    if !l.body.iter().any(|s| matches!(s.op, Op::Literal(..))) =>
                {
                    let addr = vm.cpu.read_var::<u32>(regs[b]).wrapping_add(off);
                    Some(dev.poll_sample(addr.into())?)
                }
                _ => return None,
            }
        } else {
            None
        };
        let period = l.body.len() as u64;
        let mut j = l.skip_whole(vm, regs, k);
        let mut phase = *phase;
        let mut last;
        let mut next;
        loop {
            let mut site = l.body[phase];
            if let (Op::Load(d, ..), Some(v)) = (site.op, status) {
                site.op = Op::Const(d, v);
            }
            last = site.pc;
            next = site.apply(&mut vm.cpu, regs, count.wrapping_add(j as u32 + 1))?;
            j += 1;
            if j == k {
                break;
            }
            phase += 1;
            if phase == period as usize {
                phase = 0;
            }
            debug_assert_eq!(l.body[phase].pc, next);
        }
        vm.cpu.write_pc(next.into());
        vm.cpu.icount += k;
        Some(last)
    }
    /// Advance whole trips, leaving the initial partial and at least one
    /// complete trip to the VM. Only an independent timeout carries across trips.
    pub fn skip_periods(&self, vm: &mut Vm, regs: &[pcode::VarNode; 16], k: u64) -> u64 {
        let g = self.0.borrow();
        let l = &g.loops[&(vm.cpu.read_pc() as u32)].0;
        l.skip_whole(vm, regs, k)
    }
    pub fn contains(&self, pc: u32) -> bool {
        self.available() && self.0.borrow().loops.contains_key(&pc)
    }
    pub fn available(&self) -> bool {
        self.2.get()
    }
    pub fn clear(&self) {
        self.2.set(false);
        *self.0.borrow_mut() = Generation::default();
    }
    pub fn enable(&self, enable: bool) {
        self.1.set(enable);
    }
    pub fn bound(&self, ctx: &Inputs<'_>, cap: u64) -> Option<u64> {
        let g = self.0.borrow();
        if g.veto {
            return None;
        }
        let (l, phase) = g.loops.get(&(ctx.vm.cpu.read_pc() as u32))?;
        l.bound(*phase, ctx, cap)
    }
}
impl Loop {
    fn skip_whole(&self, vm: &mut Vm, regs: &[pcode::VarNode; 16], k: u64) -> u64 {
        let period = self.body.len() as u64;
        let trips = (k / period).saturating_sub(2);
        if let Some(d) = self.countdown {
            let n = vm.cpu.read_var::<u32>(regs[d]);
            debug_assert!(trips < u64::from(n));
            vm.cpu.write_var(regs[d], n - trips as u32);
        }
        trips * period
    }
}
impl CodeInjector for Shapes {
    fn inject(&mut self, _: &mut icicle_vm::cpu::Cpu, group: &BlockGroup, code: &mut BlockTable) {
        if !self.1.get() {
            return;
        }
        let mut g = self.0.borrow_mut();
        let mut targets = Vec::new();
        for id in group.range() {
            for ins in &code.blocks[id].pcode.instructions {
                if matches!(ins.op, pcode::Op::Hook(_) | pcode::Op::HookIf(_)) {
                    self.2.set(false);
                    g.veto = true;
                    return;
                }
                if ins.op != pcode::Op::InstructionMarker {
                    continue;
                }
                let addr = ins.inputs.first().as_u64();
                let pc = addr as u32;
                let width = ins.inputs.second().as_u64();
                if !(iram(pc, width as u32)
                    || within(
                        pc,
                        width as u32,
                        media::ROM,
                        media::ROM + media::ROM_SIZE as u32,
                    ))
                {
                    continue;
                }
                let Some(op) = code.disasm.get(&addr).and_then(|mn| Op::decode(mn, width)) else {
                    continue;
                };
                // A VM can first translate a suffix and later lift the head
                // without revisiting the already cached conditional branch.
                if !g.sites.contains_key(&pc) {
                    for at in pc + 1..=pc + REACH {
                        if let Some(t) = g
                            .sites
                            .get(&at)
                            .and_then(|s| s.op.target())
                            .filter(|&t| t <= pc && at - t <= REACH)
                        {
                            targets.push(t);
                        }
                    }
                }
                g.sites.insert(
                    pc,
                    Site {
                        pc,
                        width: width as u32,
                        op,
                    },
                );
                if let Some(t) = op
                    .target()
                    .filter(|t| pc.checked_sub(*t).is_some_and(|n| n <= REACH))
                {
                    targets.push(t);
                }
            }
        }
        for t in targets {
            if g.loops.contains_key(&t) {
                continue;
            }
            if let Some(l) = Loop::recognize(&g.sites, t) {
                self.2.set(!g.veto);
                let l = Rc::new(l);
                for (idx, s) in l.body.iter().enumerate() {
                    g.loops.insert(s.pc, (l.clone(), idx));
                }
            }
        }
    }
}
