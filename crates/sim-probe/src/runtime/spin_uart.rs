//! USARTv1 SR is NOT a pure read. It arms a latch and re-delivers RX nets.
//! Witness a full test/branch/load trip and its normal FIFO settlement before
//! folding any repeats. The last trip is real too, to stamp the pin fabric and
//! inactive timer/ethernet inputs at exactly the last original read position.
use super::*;
use crate::{component::Width, ip::component::Component};

const PERIOD: u64 = 3;

#[derive(PartialEq, Eq)]
pub(in crate::runtime) struct UartWitness {
    head: u64,
    addr: u64,
    status: u32,
    position: u64,
    retired: u64,
    events: usize,
    cost: usize,
    topology: u64,
    sequence: u64,
    deadline: Option<u64>,
}

impl Path {
    pub(super) fn uart_candidate(self, rt: &Runtime, now: u64) -> Option<UartWitness> {
        // Path::decode already checked the load/test/branch dataflow, the
        // unmodified base register and the exact back edge. No literal loads.
        let ld = self.words[0];
        if self.insts != 3 || ld & 0xf800 != 0x6800 || rt.pc() != self.pc_at(1) {
            return None;
        }
        let cpu = &rt.core.vm.cpu;
        let reg = |index: u16| {
            let name = ["r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7"][usize::from(index & 7)];
            Some(cpu.read_var::<u32>(cpu.arch.sleigh.get_varnode(name)?))
        };
        let addr = u64::from(reg(ld >> 3)?) + u64::from((ld >> 6) & 31) * 4;
        if addr % 4 != 0 || addr < rt.null_guard() || addr > u64::from(u32::MAX) {
            return None;
        }
        let m = rt.machine.borrow();
        let (id, offset) = m.resolve(addr, Width::Word).ok()?;
        let Component::Usart(u) = &m.components[id.0] else {
            return None;
        };
        if offset != crate::ip::usart::SR || !m.domains.enabled[id.0] || m.domains.held[id.0] {
            return None;
        }
        let status = u.stable_poll_status()?;
        if reg(ld)? != status
            || rt.guard_path(false, Poll::Uart).is_some()
            || !m.spin_bus_quiet()
            || m.domains
                .rmii
                .iter()
                .any(|(mac, _, _)| m.domains.enabled[mac.0])
        {
            return None;
        }
        let nv = rt.arch.nvic();
        let n = nv.borrow();
        let privileged = rt.arch.privileged(&rt.core);
        if !n.mpu().allows(addr, 4, perm::READ, privileged, false)
            || !n.mpu().allows(self.head, 6, perm::EXEC, privileged, false)
        {
            return None;
        }
        for i in 0..3 {
            if physical::<2>(rt, self.head + 2 * i as u64, perm::EXEC)?
                != self.words[i].to_le_bytes()
            {
                return None;
            }
        }
        let cost = m.pins.uart_poll_cost(id, &m.domains.enabled)?;
        Some(UartWitness {
            head: self.head,
            addr,
            status,
            cost,
            position: now,
            retired: rt.executed_instructions(),
            events: rt.chunk.get().events_used,
            topology: m.topology_gen,
            sequence: m.sequence,
            deadline: rt.next_deadline(),
        })
    }
}

impl Runtime {
    pub(super) fn uart_step(
        &mut self,
        mut point: UartWitness,
        previous: Option<UartWitness>,
        witness: &mut Option<UartWitness>,
        normal: u64,
    ) -> Result<Step, CoreError> {
        let mut chunk = self.chunk.get();
        let s = self.spin.as_mut().unwrap();
        // Keep a complete real tail, at least one event unit in reserve and
        // the original grant. No waking certificate or cross-slice prediction.
        let bound = normal
            .min(u64::MAX - point.retired)
            .min(u64::MAX - point.position)
            .min(point.deadline.map_or(u64::MAX, |t| {
                t.saturating_sub(point.position).saturating_sub(1)
            }));
        let trips = (bound / PERIOD).min(
            (chunk
                .events_budget
                .saturating_sub(point.events)
                .saturating_sub(1)
                / point.cost) as u64,
        );
        if trips < 2 {
            return self.core.run_steps(normal);
        }
        if previous.as_ref() == Some(&point) && self.core.spin_matches(&s.fixed_buf) {
            let repeats = trips - 1;
            let extra = PERIOD * repeats;
            let charge = repeats as usize * point.cost;
            self.core.retire_spin_periods(extra)?;
            chunk.events_used += charge;
            self.chunk.set(chunk);
            self.machine.borrow_mut().topology_gen = point.topology.wrapping_add(charge as u64);
            s.metrics.certificates += 1;
            s.metrics.iterations += repeats;
            s.metrics.markers += extra;
            *s.metrics.by_pc.entry(point.head).or_default() += repeats;
        } else {
            s.fixed_buf.clear();
            self.core.spin_fixed(&mut s.fixed_buf);
            point.position += PERIOD;
            point.retired += PERIOD;
            point.events += point.cost;
            point.topology = point.topology.wrapping_add(point.cost as u64);
            *witness = Some(point);
            // If the branch exits, do not split the caller's normal grant.
            // A taken trip exits at the pending RX work after the load.
            return self.core.run_steps(normal);
        }
        self.core.run_steps(PERIOD)
    }
}
