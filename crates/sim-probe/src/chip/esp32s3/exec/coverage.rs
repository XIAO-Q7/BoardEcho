//! Host-only union of both VMs' 16-byte decoder reads. A failing successor
//! embedded in an otherwise successful translation depends on bytes too.
use crate::chip::esp32s3::*;
use icicle_vm::{
    cpu::{
        lifter::{BlockExit, Target},
        BlockGroup,
    },
    BlockTable, CodeInjector,
};
use std::cell::RefCell;

#[derive(Clone)]
pub(in crate::chip::esp32s3) struct Coverage {
    bytes: Rc<RefCell<Vec<u64>>>,
    pub fast: Rc<Cell<bool>>,
    pub slot: Rc<Cell<bool>>,
    // CPU writes intersecting a dependency; executed-page writes outside it.
    counts: Rc<Cell<[u64; 2]>>,
}
impl Default for Coverage {
    fn default() -> Self {
        Self {
            bytes: Rc::new(RefCell::new(vec![
                0;
                ((DIGITAL_SIZE + 2 * RTC_SIZE) as usize)
                    / 64
            ])),
            fast: Default::default(),
            slot: Default::default(),
            counts: Default::default(),
        }
    }
}
impl Coverage {
    pub fn clear(&self) {
        self.bytes.borrow_mut().fill(0);
    }
    pub fn counts(&self) -> [u64; 2] {
        self.counts.get()
    }
    // All aperture ends, aliases and pages are 64-byte aligned. Split at
    // word boundaries before canonicalizing: lookahead can straddle aliases.
    fn words(mut a: u64, mut n: usize, mut visit: impl FnMut(usize, u64)) {
        while n != 0 {
            let bit = (a & 63) as usize;
            let len = n.min(64 - bit);
            if let Ok(addr) = u32::try_from(a) {
                if let Some(p) = physical_offset(addr) {
                    let mask = (u64::MAX >> (64 - len)) << bit;
                    visit(p as usize / 64, mask);
                }
            }
            n -= len;
            a = a.wrapping_add(len as u64);
        }
    }
    pub fn invalidate_write(&self, addr: u64, size: usize, executed: bool, guest: bool) -> bool {
        if !self.fast.get() {
            return executed;
        }
        let mut hit = false;
        let words = self.bytes.borrow();
        Self::words(addr, size, |i, m| hit |= words[i] & m != 0);
        if guest && (hit || executed) {
            let mut n = self.counts.get();
            n[usize::from(!hit)] += 1;
            self.counts.set(n);
        }
        hit || !guest && executed
    }
}
impl CodeInjector for Coverage {
    fn inject(&mut self, _: &mut icicle_vm::cpu::Cpu, group: &BlockGroup, code: &mut BlockTable) {
        if !self.fast.get() {
            return;
        }
        let mut words = self.bytes.borrow_mut();
        let mut mark = |pc| Self::words(pc, 16, |i, m| words[i] |= m);
        let mut invalid = |t: Target| {
            if let Target::Invalid(_, pc) = t {
                Some(pc)
            } else {
                None
            }
        };
        for id in group.range() {
            let block = &code.blocks[id];
            for s in &block.pcode.instructions {
                if s.op == pcode::Op::InstructionMarker {
                    mark(s.inputs.first().as_u64());
                }
            }
            // BlockExit::targets deliberately filters Invalid targets out.
            match block.exit {
                BlockExit::Jump { target } => {
                    if let Some(pc) = invalid(target) {
                        mark(pc);
                    }
                }
                BlockExit::Branch {
                    target,
                    fallthrough,
                    ..
                } => {
                    for pc in [target, fallthrough].into_iter().filter_map(&mut invalid) {
                        mark(pc);
                    }
                }
                _ => (),
            }
        }
    }
}

#[test]
fn raw_invalid_edges_cover_both_aliases_without_an_executed_page() {
    // The pinned VM exposes these edges through BlockExit, but drops them
    // from targets(). Check both arms independently of an executed-page bit.
    let mut machine = super::wave7_tests::machine(&[6, 255, 255]);
    let pc = machine.entry();
    let vm = &mut machine.cores[0];
    let group = vm.lift(pc.into()).unwrap();
    let c = Coverage::default();
    c.fast.set(true);
    let at = I1 + 0x3ffb;
    let rtc = 0x600feff8u64;
    let bad = |p| Target::Invalid(icicle_vm::cpu::DecodeError::InvalidInstruction, p);
    vm.code.blocks[group.blocks.0].exit = BlockExit::Branch {
        cond: 1u8.into(),
        target: bad(at.into()),
        fallthrough: bad(rtc),
    };
    let mut injector = c.clone();
    injector.inject(&mut vm.cpu, &group, &mut vm.code);
    for a in [u64::from(D1 + 0x400a), rtc + 15] {
        assert!(c.invalidate_write(a, 1, false, true));
        assert!(!c.invalidate_write(a + 1, 1, false, true));
    }
    assert!(c.invalidate_write(u64::from(D1 + 0x5000), 4, true, false)); // DMA/debug
}
