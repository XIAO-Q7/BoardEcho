//! Bounded GPIO mirrors. The flash index is only a hint. Walk the actual
//! instructions with the interpreter, without predicting branch conditions or
//! synthesising register values. No certificate survives a dispatch boundary.
use super::*;
use crate::{
    component::Width,
    ip::gpio::{IDR, ODR},
};

const MAX_WORDS: usize = 24;

#[derive(Clone, Copy)]
pub(super) struct Mirror {
    head: u64,
    count: usize,
    offsets: [u8; MAX_WORDS],
    words: [u16; MAX_WORDS],
}

#[derive(Clone, Copy)]
struct Access {
    store: bool,
    base: usize,
    data: usize,
    offset: u32,
}

// Only word loads/stores without writeback. No PC, SP, IT, indirect branches,
// stack, calls or exclusive accesses in the witnessed path.
fn access(a: u16, b: u16) -> Option<Access> {
    match a {
        0x6000..=0x6fff => Some(Access {
            store: a & 0x800 == 0,
            base: usize::from((a >> 3) & 7),
            data: usize::from(a & 7),
            offset: u32::from((a >> 6) & 31) * 4,
        }),
        0xf8c0..=0xf8df if a & 15 < 13 && b >> 12 < 13 => Some(Access {
            store: a & 16 == 0,
            base: usize::from(a & 15),
            data: usize::from(b >> 12),
            offset: u32::from(b & 0xfff),
        }),
        _ => None,
    }
}

impl Mirror {
    pub(super) fn index(map: &mut BTreeMap<u64, Self>, head: u64, code: &[u16]) {
        // Caller has already decoded the final backward branch and its target.
        if !(3..=MAX_WORDS).contains(&code.len()) {
            return;
        }
        let last = code.len() - 1;
        let mut path = Self {
            head,
            count: 0,
            offsets: [0; MAX_WORDS],
            words: [0; MAX_WORDS],
        };
        let (mut read, mut written) = (false, false);
        let mut i = 0;
        while i < last {
            path.offsets[path.count] = i as u8;
            path.count += 1;
            let (a, b) = (code[i], code[i + 1]);
            if let Some(op) = access(a, b) {
                read |= !op.store;
                written |= op.store;
                i += if a >= 0xf800 { 2 } else { 1 };
            } else if a < 0x0800 || a & 0xf800 == 0x2800 {
                i += 1; // LSLS, CMP immediate
            } else if matches!(a >> 8, 0xd0 | 0xd1 | 0xd4 | 0xd5) && a & 128 == 0 {
                // Only the taken forward edge is eligible. If the CPU takes
                // the other path we return *before* executing its first op.
                i += 2 + usize::from(a & 0xff);
            } else if a & 15 < 13
                && (b >> 8) & 15 < 13
                && b & 0x8000 == 0
                && ((a & 0xfff0 == 0xf3c0
                    && b & 0x20 == 0
                    && ((b >> 12) & 7) * 4 + ((b >> 6) & 3) + (b & 31) < 32)
                    || (a & 0xfff0 == 0xf000 && b & 0x7000 == 0))
            {
                i += 2; // UBFX, AND.W with unrotated imm8
            } else {
                return;
            }
        }
        if i != last || !read || !written {
            return;
        }
        path.offsets[path.count] = last as u8;
        path.count += 1;
        path.words[..code.len()].copy_from_slice(code);
        // MMIO stores return control at the following instruction. One anchor
        // per loop is sufficient; avoid probing every phase on the slow path.
        for k in (0..path.count - 1).rev() {
            let j = usize::from(path.offsets[k]);
            if access(code[j], code[j + 1]).is_some_and(|op| op.store) {
                path.offsets[..path.count].rotate_left(k + 1);
                map.insert(path.pc(0), path);
                return;
            }
        }
    }

    fn pc(&self, i: usize) -> u64 {
        self.head + 2 * u64::from(self.offsets[i])
    }

    fn allowed(&self, rt: &Runtime, i: usize) -> bool {
        let j = usize::from(self.offsets[i]);
        let pc = self.pc(i);
        let a = self.words[j];
        let b = self.words.get(j + 1).copied().unwrap_or(0);
        if physical::<2>(rt, pc, perm::EXEC) != Some(a.to_le_bytes())
            || (a >= 0xf000 && physical::<2>(rt, pc + 2, perm::EXEC) != Some(b.to_le_bytes()))
        {
            return false;
        }
        let Some(op) = access(a, b) else { return true };
        let r = rt.registers().r;
        let addr = u64::from(r[op.base].wrapping_add(op.offset));
        let m = rt.machine.borrow();
        matches!(
            rt.core.vm.cpu.mem.mapping.get(addr),
            Some(MemoryMapping::Io(_))
        ) && if op.store {
            m.gpio_word(addr, ODR) && m.peek(addr, Width::Word) == Ok(r[op.data])
        } else {
            m.gpio_word(addr, IDR)
        }
    }
}

impl Runtime {
    pub(super) fn mirror_step(
        &mut self,
        p: Mirror,
        normal: u64,
        budget: u64,
        now: u64,
    ) -> Result<Step, CoreError> {
        let period = p.count as u64;
        let before = self.executed_instructions();
        if normal < period
            || budget < period * 2
            || before < self.spin.as_ref().unwrap().retry_gpio_at
        {
            return self.core.run_steps(normal);
        }
        // On active paths (e.g. a real function call while the key is held)
        // amortise failed probes. This hint can only suppress optimisation.
        self.spin.as_mut().unwrap().retry_gpio_at = before.saturating_add(1024);
        if self.spin_guard(false).is_some() || !self.machine.borrow().mirror_bus_quiet() {
            return self.core.run_steps(normal);
        }
        let bound = budget.min(u64::MAX - before).min(u64::MAX - now).min(
            self.next_deadline()
                .map_or(u64::MAX, |t| t.saturating_sub(now).saturating_sub(1)),
        );
        if bound < period * 2 {
            return self.core.run_steps(normal);
        }
        let mut fixed = std::mem::take(&mut self.spin.as_mut().unwrap().fixed_buf);
        fixed.clear();
        self.core.spin_fixed(&mut fixed);
        let result = self.witness_mirror(&p, normal, &fixed, bound, now);
        self.spin.as_mut().unwrap().fixed_buf = fixed;
        result
    }

    fn witness_mirror(
        &mut self,
        p: &Mirror,
        normal: u64,
        fixed: &[u128],
        bound: u64,
        now: u64,
    ) -> Result<Step, CoreError> {
        let before = self.executed_instructions();
        let events = self.chunk.get().events_used;
        let topology = self.machine.borrow().topology_gen;
        let warnings = self.machine.borrow().soft_warnings().to_vec();
        for i in 0..p.count {
            if self.pc() != p.pc(i) || !p.allowed(self, i) {
                return if i == 0 {
                    self.core.run_steps(normal)
                } else {
                    Ok(Step::Executed)
                };
            }
            // One real step at a time so a changed store, non-taken branch,
            // diagnostic or unexpected work cannot escape this instruction.
            let step = self.core.run_steps(1)?;
            let m = self.machine.borrow();
            if step != Step::Executed
                || self.executed_instructions() != before + i as u64 + 1
                || self.chunk.get().events_used != events
                || self
                    .next_deadline()
                    .is_some_and(|d| d <= now + p.count as u64)
                || m.has_immediate_work()
                || m.has_diagnostic_trap()
                || self.mpu_fault.get().is_some()
                || self.io_fault.borrow().is_some()
            {
                return Ok(step);
            }
        }
        let n = p.count as u64;
        let repeats = bound / n - 1;
        let extra = repeats * n;
        if self.pc() != p.pc(0)
            || !self.core.spin_matches(fixed)
            || self.spin_guard(false).is_some()
            || self.next_deadline().is_some_and(|t| t <= now + n + extra)
        {
            return Ok(Step::Executed);
        }
        let mut m = self.machine.borrow_mut();
        if !m.mirror_bus_quiet()
            || !m
                .soft_warnings
                .repeat_gpio_reads(&warnings, now, n, repeats)
        {
            return Ok(Step::Executed);
        }
        self.core.retire_spin_periods(extra)?;
        let bumps = m.topology_gen.wrapping_sub(topology);
        m.topology_gen = m.topology_gen.wrapping_add(bumps.wrapping_mul(repeats));
        drop(m);
        let retired = self.executed_instructions();
        let s = self.spin.as_mut().unwrap();
        s.retry_gpio_at = 0;
        s.landing = Some((now + n + extra, retired));
        s.metrics.certificates += 1;
        s.metrics.iterations += repeats;
        s.metrics.markers += extra;
        s.metrics.gpio_markers += extra;
        *s.metrics.by_pc.entry(p.head).or_default() += repeats;
        Ok(Step::Executed)
    }
}

impl Machine {
    // GPIO writes also refresh the RMII path. Unlike the read-only spin
    // case, don't fold those refreshes while a MAC is clocked.
    fn mirror_bus_quiet(&self) -> bool {
        self.spin_bus_quiet()
            && self
                .domains
                .rmii
                .iter()
                .all(|(id, _, _)| !self.domains.enabled[id.0])
    }
}
