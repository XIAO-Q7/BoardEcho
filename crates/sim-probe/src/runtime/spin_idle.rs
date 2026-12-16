//! Closed nine-instruction call path emitted by GCC for FreeRTOS idle.
//! Decode targets from flash; neither symbols nor firmware hashes are trusted.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Idle {
    head: u64,
    pub(super) sites: [u64; 9],
    // BL has two halfwords. All other instructions have one.
    code: [u16; 10],
}

impl Idle {
    pub(super) fn decode(base: u64, code: &[u16], i: usize) -> Option<Self> {
        let w = code.get(i..i + 5)?;
        if w[0] & 0xf800 != 0xf000 || w[1] & 0xd000 != 0xd000 || w[2..] != [0x6823, 0x2b01, 0xd9fa]
        {
            return None;
        }
        let s = u32::from((w[0] >> 10) & 1);
        let j = u32::from(w[1]);
        let imm = (s << 24)
            | ((1 ^ ((j >> 13) & 1) ^ s) << 23)
            | ((1 ^ ((j >> 11) & 1) ^ s) << 22)
            | (u32::from(w[0] & 1023) << 12)
            | ((j & 2047) << 1);
        let rel = ((imm << 7) as i32) >> 7;
        let h = i.checked_add_signed(2 + (rel / 2) as isize)?;
        let b = code.get(h..h + 4)?;
        if b[0] != 0xb5f8 || b[1] & 0xff00 != 0x4d00 || b[2] != 0x682b || b[3] & 0xfd07 != 0xb103 {
            return None;
        }
        let pop = h + 5 + usize::from(((b[3] >> 4) & 32) | ((b[3] >> 3) & 31));
        if *code.get(pop)? != 0xbdf8 {
            return None;
        }
        let sites =
            [i, h, h + 1, h + 2, h + 3, pop, i + 2, i + 3, i + 4].map(|idx| base + 2 * idx as u64);
        Some(Self {
            head: sites[0],
            sites,
            code: [w[0], w[1], b[0], b[1], b[2], b[3], 0xbdf8, w[2], w[3], w[4]],
        })
    }

    /// Check the entire concrete footprint before running the witness period.
    /// Push stores must already equal their incoming values; neither load may
    /// alias the stack. Pop therefore restores the original registers and PC.
    pub(super) fn closed(self, rt: &Runtime) -> bool {
        self.closed_at_phase(rt, 0)
    }

    /// Sound closedness check at any instruction phase 0..9 of the idle loop.
    pub(super) fn closed_at_phase(self, rt: &Runtime, phase: usize) -> bool {
        if phase >= 9 {
            return false;
        }
        let addresses = [
            self.head,
            self.head + 2,
            self.sites[1],
            self.sites[2],
            self.sites[3],
            self.sites[4],
            self.sites[5],
            self.sites[6],
            self.sites[7],
            self.sites[8],
        ];
        if addresses
            .into_iter()
            .zip(self.code)
            .any(|(a, w)| physical::<2>(rt, a, perm::EXEC) != Some(w.to_le_bytes()))
        {
            return false;
        }
        let word = |a: u64, access: u8| {
            if !rt.core.ram_contains(a, 4)
                || a % 4 != 0
                || a < rt.null_guard()
                || rt
                    .dma_watch_ranges
                    .iter()
                    .any(|&(lo, hi)| a < u64::from(hi) && a + 4 > u64::from(lo))
            {
                return None;
            }
            physical::<4>(rt, a, access).map(u32::from_le_bytes)
        };
        let sp = u64::from(rt.core.stack_pointer());
        let pushed = (2..=5).contains(&phase);
        let Some(orig_sp) = (if pushed { sp.checked_add(24) } else { Some(sp) }) else {
            return false;
        };
        let Some(stack_base) = orig_sp.checked_sub(24) else {
            return false;
        };
        if orig_sp % 4 != 0
            || !rt.core.ram_contains(stack_base, 24)
            || stack_base < u64::from(rt.arch.stack_limit(&rt.core).1)
        {
            return false;
        }
        let literal = ((self.sites[2] + 4) & !3) + 4 * u64::from(self.code[3] & 255);
        if !rt.core.flash_contains(literal, 4) || literal < rt.null_guard() {
            return false;
        }
        let Some(ptr) = physical::<4>(rt, literal, perm::READ) else {
            return false;
        };
        let cleanup = u32::from_le_bytes(ptr);
        let Ok(ready) = rt.core.read_reg_named("r4") else {
            return false;
        };
        if [cleanup, ready]
            .iter()
            .any(|a| (orig_sp - 24..orig_sp).contains(&u64::from(*a)))
            || word(cleanup.into(), perm::READ) != Some(0)
        {
            return false;
        }
        let Some(ready_val) = word(ready.into(), perm::READ).filter(|&n| n <= 1) else {
            return false;
        };
        let slot = |i: u64| word(orig_sp - 24 + i * 4, perm::READ | perm::WRITE);
        let expected_lr = (self.head + 5) as u32;
        if slot(5) != Some(expected_lr) || slot(1) != Some(ready) {
            return false;
        }
        // Outside the helper's r3/r5 clobber window, stack slots must already equal
        // incoming registers so PUSH is idempotent and POP restores the fixed point.
        for (i, reg) in ["r3", "r4", "r5", "r6", "r7"].into_iter().enumerate() {
            let skip = (i == 0 && matches!(phase, 4 | 5 | 7 | 8))
                || (i == 2 && matches!(phase, 3 | 4 | 5));
            if skip {
                if slot(i as u64).is_none() {
                    return false;
                }
                continue;
            }
            let Ok(v) = rt.core.read_reg_named(reg) else {
                return false;
            };
            if slot(i as u64) != Some(v) {
                return false;
            }
        }
        if matches!(phase, 1..=5) && rt.core.read_reg_named("lr").ok() != Some(expected_lr) {
            return false;
        }
        if matches!(phase, 3..=5) && rt.core.read_reg_named("r5").ok() != Some(cleanup) {
            return false;
        }
        if matches!(phase, 4 | 5) && rt.core.read_reg_named("r3").ok() != Some(0) {
            return false;
        }
        if matches!(phase, 7 | 8) && rt.core.read_reg_named("r3").ok() != Some(ready_val) {
            return false;
        }
        if phase == 8 {
            let cpu = &rt.core.vm.cpu;
            let flag = |name| {
                cpu.arch
                    .sleigh
                    .get_varnode(name)
                    .map(|v| cpu.read_dynamic(v.into()).zxt())
            };
            // BLS taken iff !C || Z.
            if flag("CY") == Some(1) && flag("ZR") != Some(1) {
                return false;
            }
        }
        true
    }
}

impl Runtime {
    pub(super) fn idle_step(
        &mut self,
        p: Idle,
        phase: usize,
        normal: u64,
        budget: u64,
        now: u64,
        single: bool,
    ) -> Result<Step, CoreError> {
        const N: u64 = 9;
        if phase != 0 {
            let step_count = normal.min(budget).min(N - phase as u64);
            return self.core.run_steps(step_count);
        }
        let deadline = self.next_deadline();
        let bound = budget
            .min(deadline.map_or(u64::MAX, |d| d.saturating_sub(now).saturating_sub(1)))
            .min(u64::MAX - self.executed_instructions());
        let rejection = if single || normal < N || bound < N {
            Some("fuel")
        } else if let Some(reason) = self.spin_guard(true) {
            Some(reason)
        } else if !p.closed(self) {
            Some("footprint")
        } else {
            None
        };
        if let Some(reason) = rejection {
            *self
                .spin
                .as_mut()
                .unwrap()
                .metrics
                .rejected
                .entry((p.head, reason))
                .or_default() += 1;
            return self.core.run_steps(normal);
        }
        let mut fixed = std::mem::take(&mut self.spin.as_mut().unwrap().fixed_buf);
        fixed.clear();
        self.core.spin_fixed(&mut fixed);
        let before = self.executed_instructions();
        let step = self.core.run_steps(N)?;
        let matched = self.core.spin_matches(&fixed);
        self.spin.as_mut().unwrap().fixed_buf = fixed;
        if step != Step::Executed || self.executed_instructions() - before != N || !matched {
            return Ok(step);
        }
        let k = (bound - N) / N;
        let extra = k * N;
        if extra > 0 {
            self.core.retire_spin_periods(extra)?;
            let s = self.spin.as_mut().unwrap();
            s.metrics.certificates += 1;
            s.metrics.iterations += k;
            s.metrics.markers += extra;
            *s.metrics.by_pc.entry(p.head).or_default() += k;
        }
        let residual = bound - N - extra;
        let step = if residual > 0 {
            self.core.run_steps(residual)?
        } else {
            step
        };
        let end_phase = residual as usize;
        if step != Step::Executed
            || self.pc() != p.sites[end_phase]
            || self.executed_instructions() - before != bound
        {
            return Err(CoreError::Execution {
                pc: p.head,
                exit: "idle spin residual violated certificate".into(),
            });
        }
        let executed = self.executed_instructions();
        let s = self.spin.as_mut().unwrap();
        if extra > 0 {
            s.landing = Some((now + bound, executed));
        }
        s.wake = Some(SpinWake::Idle {
            idle: p,
            phase: residual as u8,
            pos: now + bound,
            count: executed,
            deadline,
        });
        Ok(step)
    }
}
