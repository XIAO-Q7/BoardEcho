//! Discover short, read-only Thumb loops while the F4 Flash controller is busy.
//! Guest code may run from SRAM and use a tick-reading subroutine. No symbols,
//! fixed PCs, cached RAM translations or knowledge of the timeout are required.
use super::*;
use crate::{
    component::{ComponentId, Width},
    ip::component::Component,
};

// Leave the BSY rounding boundary to ordinary execution, plus one full trip.
const FRINGE: u64 = 4;

impl Runtime {
    pub(super) fn flash_poll_ready(&self, id: ComponentId, now: u64, normal: u64) -> bool {
        let m = self.machine.borrow();
        let Component::FlashF4(f) = &m.components[id.0] else {
            return false;
        };
        // Only fold the prefix. The original batch may end exactly on BSY
        // completion, so leave the deadline and rounding fringe to the VM.
        let end = now.saturating_add(normal);

        f.busy_through(end.saturating_sub(FRINGE))
            && !m.read_clock_gated(id)
            && self.next_deadline().is_none_or(|d| d >= end)
            && !m.has_diagnostic_trap()
            && m.spin_bus_quiet()
            && self.guard_path(false, Poll::FlashEntry).is_none()
    }

    // Some(true) denotes a verified Flash SR load. All other accepted loads
    // must address initialized, ordinary physical memory (including literals).
    fn flash_poll_op(&self, id: ComponentId) -> Option<bool> {
        let pc = self.pc();
        let nv = self.arch.nvic();
        let n = nv.borrow();
        let privileged = self.arch.privileged(&self.core);
        let fetch = |a: u64| {
            if a < self.null_guard()
                || a >= 0xffff_ff00
                || !n.mpu().allows(a, 2, perm::EXEC, privileged, false)
            {
                return None;
            }
            Some(u16::from_le_bytes(physical::<2>(self, a, perm::EXEC)?))
        };
        let w = fetch(pc)?;
        let addr = match w {
            // Low-register arithmetic, comparisons, shifts and direct branches.
            0x0000..=0x43ff | 0xd000..=0xddff | 0xe000..=0xe7ff => return Some(false),
            _ if w & 0xf500 == 0xb100 => return Some(false), // CBZ/CBNZ
            0xf000..=0xf7ff if fetch(pc + 2)? & 0xd000 == 0xd000 => return Some(false), // BL
            0x4770 => {
                // BX LR, never exception return or mode switch
                let lr = self.registers().lr;
                return (lr & 1 == 1 && lr < 0xffff_ff00).then_some(false);
            }
            0x4800..=0x4fff => ((pc + 4) & !3) + u64::from(w & 255) * 4,
            0x6800..=0x6fff => {
                let base = self.registers().r[usize::from((w >> 3) & 7)];
                u64::from(base) + u64::from((w >> 6) & 31) * 4
            }
            _ => return None,
        };
        if addr < self.null_guard()
            || addr > 0xffff_fffc
            || addr % 4 != 0
            || !n.mpu().allows(addr, 4, perm::READ, privileged, false)
        {
            return None;
        }
        if self.core.ram_contains(addr, 4) || self.core.flash_contains(addr, 4) {
            physical::<4>(self, addr, perm::READ)?;
            return Some(false);
        }
        let (source, offset) = self.machine.borrow().resolve(addr, Width::Word).ok()?;
        (source == id && offset == 12).then_some(true)
    }

    pub(super) fn flash_poll_step(
        &mut self,
        id: ComponentId,
        normal: u64,
    ) -> Result<Step, CoreError> {
        const MAX_TRIP: u64 = 24;
        let anchor = self.executed_instructions();
        let chunk = self.chunk.get();
        // A program store or exception entry can invalidate the VM cursor.
        // Let the runtime settle a short, entirely real prologue (including
        // any exception return) before attempting discovery on a later grant.
        if normal >= 4 * MAX_TRIP && self.core.vm.get_current_block().is_none() {
            return self.core.run_steps(MAX_TRIP);
        }
        let mut point = None;
        let mut left = normal;
        // Anchor *after* the real status read, independent of caller phase.
        // At most one approach and two trips. No witness survives this call.
        for used in 1..=(3 * MAX_TRIP).min(left - 1) {
            let Some(sr) = self.flash_poll_op(id) else {
                break;
            };
            let step = self.core.run_steps(1)?;
            if step != Step::Executed
                || self.pc() >= 0xffff_ff00
                || self.executed_instructions().checked_sub(anchor) != Some(used)
                || self.chunk.get().events_used != chunk.events_used
                || self.machine.borrow().has_immediate_work()
                || self.machine.borrow().has_diagnostic_trap()
                || (sr && self.next_deadline().is_some_and(|d| d < chunk.horizon))
            {
                return Ok(step);
            }
            left -= 1;
            let previous = point.map_or(0, |(n, _, _)| n);
            let period = used - previous;
            if period > MAX_TRIP {
                break;
            }
            if !sr {
                continue;
            }
            if self.guard_path(false, Poll::Flash).is_some() {
                break;
            }
            let pc = self.pc();
            let fixed = &mut self.spin.as_mut().unwrap().fixed_buf;
            if let Some((_, head, retried)) = point {
                if pc != head {
                    break;
                }
                let repeats = (left.saturating_sub(FRINGE) / period).saturating_sub(1);
                if repeats == 0 {
                    break;
                }
                if self.core.spin_matches(fixed) {
                    let skipped = period * repeats;
                    self.core.retire_spin_periods(skipped)?;
                    left -= skipped;
                    let metrics = &mut self.spin.as_mut().unwrap().metrics;
                    metrics.certificates += 1;
                    metrics.markers += skipped;
                    metrics.iterations += repeats;
                    *metrics.by_pc.entry(head).or_default() += repeats;
                    break;
                }
                if retried {
                    break;
                }
            }
            point = Some((used, pc, previous != 0));
            fixed.clear();
            self.core.spin_fixed(fixed);
        }
        // One real final period restores the original last SR clock epoch and
        // IRQ refresh position. The residual is interpreted in the same chunk.
        self.core.run_steps(left)
    }
}
