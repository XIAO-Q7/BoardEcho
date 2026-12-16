//! Pure Thumb delays. Only NOP*; SUBS Rlo,#1; BNE head is admitted.
//! No memory, implicit time reads, calls, or live-in flags in a complete trip.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Countdown {
    head: u64,
    period: u8,
    counter: u8,
}

impl Countdown {
    pub(super) fn decode(head: u64, words: &[u16]) -> Option<Self> {
        let [padding @ .., sub, branch] = words else {
            return None;
        };
        if words.len() > 8
            || sub & 0xf8ff != 0x3801
            || *branch != (0xd100 | u16::from((-(words.len() as i8) - 1) as u8))
            || !padding.iter().all(|&w| w == 0xbf00)
        {
            return None;
        }
        Some(Self {
            head,
            period: words.len() as u8,
            counter: ((sub >> 8) & 7) as u8,
        })
    }

    fn valid(self, rt: &Runtime) -> bool {
        let mut words = [0; 8];
        let code = &mut words[..usize::from(self.period)];
        for (i, w) in code.iter_mut().enumerate() {
            let Some(raw) = physical::<2>(rt, self.head + 2 * i as u64, perm::EXEC) else {
                return false;
            };
            *w = u16::from_le_bytes(raw);
        }
        Self::decode(self.head, code).is_some_and(|p| p.counter == self.counter)
    }
}

impl Runtime {
    pub(super) fn countdown_step(
        &mut self,
        p: Countdown,
        normal: u64,
        now: u64,
    ) -> Result<Step, CoreError> {
        let period = u64::from(p.period);
        let phase = (self.pc() - p.head) / 2;
        let before = self.executed_instructions();
        // Never extend the ordinary interpreter horizon, even in SPI batch mode.
        let bound = normal.min(u64::MAX - before).min(u64::MAX - now).min(
            self.next_deadline()
                .map_or(u64::MAX, |t| t.saturating_sub(now).saturating_sub(1)),
        );
        if bound < 32 * period
            || self.spin_guard(false).is_some()
            || !self.machine.borrow().spin_bus_quiet()
            || !p.valid(self)
        {
            return self.core.run_steps(normal);
        }
        let name = ["r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7"][usize::from(p.counter)];
        let Some(reg) = self
            .core
            .vm
            .cpu
            .arch
            .sleigh
            .get_varnode(name)
            .filter(|v| v.size == 4)
        else {
            return self.core.run_steps(normal);
        };
        // Finish any partial trip (branch may use externally changed flags), then
        // execute an entire trip to verify the loop including the taken branch.
        let suffix = (period - phase) % period;
        if suffix != 0 {
            let step = self.core.run_steps(suffix)?;
            if step != Step::Executed
                || self.pc() != p.head
                || self.executed_instructions() != before + suffix
            {
                return Ok(step);
            }
        }
        let initial = self.core.vm.cpu.read_var::<u32>(reg);
        let witness = suffix + period;
        let step = self.core.run_steps(period)?;
        if step != Step::Executed
            || self.pc() != p.head
            || self.executed_instructions() != before + witness
            || self.core.vm.cpu.read_var::<u32>(reg) != initial.wrapping_sub(1)
            || self.spin_guard(false).is_some()
        {
            return Ok(step);
        }
        let value = self.core.vm.cpu.read_var::<u32>(reg);
        let trips = u64::from(value).min((bound - witness) / period);
        if trips < 32 {
            return Ok(step);
        }
        // Leave one full trip for the interpreter. SUBS regenerates all NZCV
        // flags and BNE materialises the correct VM continuation, even on exit.
        let skip = trips - 1;
        let extra = skip * period;
        self.core.retire_spin_periods(extra)?;
        self.core.vm.cpu.write_var::<u32>(reg, value - skip as u32);
        let metrics = &mut self.spin.as_mut().unwrap().metrics;
        metrics.certificates += 1;
        metrics.iterations += skip;
        metrics.markers += extra;
        *metrics.by_pc.entry(p.head).or_default() += skip;
        self.core.run_steps(period)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::{image, processors};
    use crate::harness::TargetPreset;

    #[test]
    fn countdown_rejects_other_control_flow_and_side_effects() {
        for invalid in [
            0xbf10, 0xbf20, 0xbf30, 0xbf40, 0xbf08, 0x6001, 0x6801, 0x3001,
        ] {
            let code = [invalid, 0x3801, 0xd1fc];
            assert!(Countdown::decode(0, &code).is_none());
            assert!(Path::decode(0, &[invalid, 0xe7fd]).is_none());
        }
        for bad in [[0x3802, 0xd1fd], [0x3801, 0xd0fd], [0x3801, 0xd1fe]] {
            assert!(Countdown::decode(0, &bad).is_none());
        }
    }

    #[test]
    fn countdown_systick_and_debug_match_the_interpreter() {
        // Start at zero to exercise unsigned wrap. ISR captures the stacked
        // return PC and xPSR, then returns to the interrupted countdown.
        let mut fw = image(&[0xbf00, 0x3b01, 0xd1fc]);
        fw[60..64].copy_from_slice(&0x0800_0141u32.to_le_bytes());
        fw.resize(0x140, 0);
        for word in [0x2000u16, 0x6030, 0x9c06, 0x9d07, 0x4770] {
            fw.extend(word.to_le_bytes());
        }
        for reload in [0, 3000, 3001, 3002] {
            let run = |fast| {
                let mut rt = TargetPreset::Stm32f429zi
                    .build_runtime(&processors(), &fw, None, false)
                    .unwrap();
                rt.set_interpreter_batch(if fast { 256 } else { 1 });
                rt.set_spin_ff(fast);
                rt.write_register("r3", 0).unwrap();
                rt.write_register("r6", 0xe000_e010).unwrap();
                if reload != 0 {
                    for (addr, value) in [(0xe000_e014, reload), (0xe000_e018, 0), (0xe000_e010, 7)]
                    {
                        rt.arch.nvic().borrow_mut().write(addr, value, 4).unwrap();
                    }
                } else {
                    assert!(rt.add_sw_breakpoint(0x0800_0104));
                }
                let r = rt.run(
                    RunBudget {
                        instructions: 6003,
                        positions: 6003,
                        events: 16384,
                    },
                    &CancellationToken::default(),
                );
                let regs = rt.registers();
                if reload == 0 {
                    assert_eq!(r.reason, StopReason::Breakpoint);
                    assert_eq!(rt.spin_metrics().markers, 0);
                } else {
                    assert!((0x0800_0100..=0x0800_0104).contains(&regs.r[4]));
                    if fast {
                        assert!(rt.spin_metrics().markers > 1000);
                    }
                }
                (
                    r.reason,
                    r.position,
                    r.executed,
                    r.events_processed,
                    regs,
                    rt.irq_snapshot(),
                )
            };
            assert_eq!(run(false), run(true), "reload {reload}");
        }
    }
}
