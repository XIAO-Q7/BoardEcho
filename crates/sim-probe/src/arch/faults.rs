//! Debugger evidence only: never read guest memory or consume NVIC status.
use super::Nvic;
use crate::{
    core::{Core, CpuRegisters},
    Machine,
};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

const LIMIT: usize = 32;
#[derive(Clone, Debug, Default)]
pub struct FaultHistory {
    pub total: u64,
    pub events: VecDeque<FaultRecord>,
    dispatched: Option<usize>,
}
#[derive(Clone, Debug, Default)]
pub struct FaultRecord {
    pub sequence: u64,
    pub position: u64,
    pub seconds: f64,
    pub cause: usize,
    pub target: usize,
    pub flags: u32,
    pub registers: CpuRegisters,
    pub cfsr: u32,
    pub hfsr: u32,
    pub mmfar: Option<u32>,
    pub bfar: Option<u32>,
    pub mpu_interval: Option<(u64, u64)>,
}
impl FaultHistory {
    fn push(&mut self, mut event: FaultRecord) {
        // Keep the original site even during a fault storm.
        if self.events.len() == LIMIT {
            self.events.remove(1);
        }
        self.total = self.total.saturating_add(1);
        event.sequence = self.total;
        self.events.push_back(event);
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn capture(
        &mut self,
        core: &Core,
        n: &Nvic,
        machine: Option<Rc<RefCell<Machine>>>,
        cause: usize,
        target: usize,
        flags: u32,
        entering: Option<usize>,
    ) {
        let (position, seconds) = machine.map_or((n.system.now, 0.), |m| {
            let m = m.borrow();
            (m.position(), m.simulated_seconds())
        });
        let scb = &n.system;
        self.dispatched = Some(target);
        if let Some(exception) = entering {
            if let Some(last) = self.events.back_mut().filter(|f| {
                f.target == exception
                    && f.position == position
                    && f.registers.pc == core.pc() as u32
            }) {
                last.flags |= flags;
                last.target = target;
                last.cfsr = scb.cfsr;
                last.hfsr = scb.hfsr;
                return;
            }
        }
        let mmfar = (flags & (1 << 7) != 0).then_some(scb.mmfar);
        // Icicle stores the selected bank in live r13. Its backing slot is
        // synchronized on a bank switch, not after every guest push/pop.
        let mut registers = core.registers();
        if registers.xpsr & 0x1ff == 0 && registers.control & 2 != 0 {
            registers.psp = registers.sp;
        } else {
            registers.msp = registers.sp;
        }
        self.push(FaultRecord {
            sequence: 0,
            position,
            seconds,
            cause,
            target,
            flags,
            registers,
            cfsr: scb.cfsr,
            hfsr: scb.hfsr,
            mmfar,
            bfar: (flags & (1 << 15) != 0).then_some(scb.bfar),
            mpu_interval: mmfar.map(|a| n.mpu().interval(a)),
        });
    }
    pub(super) fn stacking_error(&mut self, n: &Nvic) {
        if let Some(record) = self.events.back_mut().filter(|f| f.target == 4) {
            record.flags |= 1 << 4;
            record.cfsr = n.system.cfsr;
        }
    }
    pub(super) fn on_entry(
        &mut self,
        core: &Core,
        n: &Nvic,
        machine: Option<Rc<RefCell<Machine>>>,
        exception: usize,
    ) {
        // Directly pended exceptions (including a masked SVC) have no dispatch record.
        if self.dispatched != Some(exception) {
            self.capture(core, n, machine, exception, exception, 0, None);
        }
        self.dispatched = None;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retain_first_and_recent() {
        let mut h = FaultHistory::default();
        for _ in 0..40 {
            h.push(FaultRecord::default());
        }
        assert_eq!((h.total, h.events.len()), (40, 32));
        assert_eq!(
            (
                h.events[0].sequence,
                h.events[1].sequence,
                h.events[31].sequence
            ),
            (1, 10, 40)
        );
    }
}
