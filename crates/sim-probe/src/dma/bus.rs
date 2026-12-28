//! Arbitration for split STM32 DMA transactions. Positions are HCLK units,
//! not event budgets. A destination is never modified at reservation time.
use super::*;
use crate::{
    chip::ChipConfig,
    diagnostics::{SoftWarningKind, WarningSource},
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Port {
    Ram(usize),
    Flash,
    Apb(u8),
    Ahb(usize),
    Other,
    Internal(usize),
}
#[derive(Clone, Copy, Debug)]
struct Transfer {
    tx: BusTransaction,
    port: Port,
    end: u64,
}
#[derive(Clone, Copy, Debug, Default)]
struct Master {
    // A reserved port is occupied through the final data phase, inclusively.
    occupied: Option<(Port, u64)>,
    pending: Option<Transfer>,
    blocked_until: Option<u64>,
}
#[derive(Clone, Debug)]
pub(crate) struct DmaBus {
    pub(crate) next: Option<u64>,
    slots: Vec<Master>,
    turn: BTreeMap<Port, usize>,
    ram: Vec<std::ops::Range<u64>>,
    flash: Option<(std::ops::Range<u64>, u64)>,
    interval: u64,
    word_extra: [u8; 2],
}
pub(super) struct Grant {
    slot: usize,
    tx: BusTransaction,
    port: Port,
    cost: u64,
    finish: bool,
}
impl DmaBus {
    pub(crate) fn new(c: &ChipConfig) -> Self {
        use crate::chip::ModelConfig;
        let flash = c.connections.dma_flash.clone().and_then(|range| {
            c.instances
                .iter()
                .find(|x| {
                    matches!(
                        &x.model,
                        ModelConfig::FlashU5 { .. }
                            | ModelConfig::FlashF4 { .. }
                            | ModelConfig::FlashH5 { .. }
                    )
                })
                .map(|x| (range, x.base))
        });
        Self {
            next: None,
            slots: Vec::new(),
            turn: BTreeMap::new(),
            ram: c.connections.dma_ram.clone(),
            word_extra: c.connections.dma_word_extra,
            flash,
            interval: u64::from(c.connections.dma_grant_interval.max(1)),
        }
    }
    pub(crate) fn set_masters(&mut self, n: usize) {
        self.slots.resize(n, Master::default());
    }
    pub(crate) fn reset(&mut self) {
        self.next = None;
        self.turn.clear();
        self.slots.fill(Master::default());
    }
    pub(crate) fn cancel(&mut self, i: usize) {
        self.slots[i].pending = None;
    }
    fn wake(&mut self, t: Option<u64>) {
        if let Some(t) = t {
            self.next = Some(self.next.map_or(t, |d| d.min(t)));
        }
    }
    pub(crate) fn release(&mut self, now: u64) {
        self.next = self
            .slots
            .iter()
            .flat_map(|s| {
                [
                    s.pending.map(|p| p.end),
                    s.blocked_until.and_then(|t| t.checked_add(1)),
                    s.occupied.and_then(|(_, t)| t.checked_add(1)),
                ]
            })
            .flatten()
            .filter(|&t| t > now)
            .min();
    }
}
impl Machine {
    fn dma_port(&self, index: usize, operation: DmaOperation) -> (Port, u64) {
        let (a, w) = match operation {
            DmaOperation::Read { address, width } | DmaOperation::Write { address, width, .. } => {
                (u64::from(address), u64::from(width))
            }
            DmaOperation::Boundary => return (Port::Internal(index), 1),
        };
        if let Some((target, _)) = self.addresses.resolve_access(a, w) {
            for (rcc, id, b) in &self.domains.clocks {
                if *id == target && b.bus != 0 {
                    if let Component::Rcc(r) = &self.components[rcc.0] {
                        // APB setup and access; sample the prescaler at grant.
                        return (Port::Apb(b.bus), 2 * r.pclk_div(b.bus.into()));
                    }
                }
            }
            return (Port::Ahb(target.0), 1);
        }
        if let Some(i) = self.dma_bus.ram.iter().position(|r| r.contains(&a)) {
            return (Port::Ram(i), 1);
        }
        if let Some((range, acr)) = &self.dma_bus.flash {
            if range.contains(&a) && matches!(operation, DmaOperation::Read { .. }) {
                // Uncached single accesses. No claim of ART/cache-line hits.
                return (
                    Port::Flash,
                    1 + u64::from(self.peek(*acr, Width::Word).unwrap_or(0) & 15),
                );
            }
        }
        (Port::Other, 1)
    }
    // Pure selection: zero budget, debugger queries and scheduling lookahead
    // cannot consume a request or change round-robin state.
    pub(super) fn next_dma(&self) -> Option<Grant> {
        let bus = &self.dma_bus;
        let mut best: Option<Grant> = None;
        for (i, &id) in self.domains.controllers.iter().enumerate() {
            let s = &bus.slots[i];
            if let Some(p) = s.pending {
                if p.end <= self.now {
                    return Some(Grant {
                        slot: i,
                        tx: p.tx,
                        port: p.port,
                        cost: 1,
                        finish: true,
                    });
                }
                continue;
            }
            if s.blocked_until.is_some_and(|t| self.now <= t) {
                continue;
            }
            let Some(tx) = self.plan_controller(id) else {
                continue;
            };
            let (port, mut cost) = self.dma_port(i, tx.operation());
            // Account once per source grant. Select phase from committed bytes,
            // never advance it when peeking, losing arbitration or cancelling.
            if let (Port::Ram(src), BusTransaction::Gpdma(p), Component::Gpdma(g)) =
                (port, tx, &self.components[id.0])
            {
                if bus.word_extra != [0; 2] {
                    if let Some((dst, word)) = g.word_copy(p) {
                        if let Some(bank) = bus.ram.iter().position(|r| r.contains(&dst)) {
                            let half = u64::from(bus.word_extra[usize::from(bank != src)]);
                            cost += half / 2 + (half & 1) * u64::from(word & 1);
                        }
                    }
                }
            }
            if bus
                .slots
                .iter()
                .any(|s| s.occupied.is_some_and(|(p, t)| p == port && self.now <= t))
            {
                continue;
            }
            if let Some(g) = &best {
                if g.port != port {
                    continue;
                }
                let turn = bus.turn.get(&port).copied().unwrap_or(0);
                if g.slot >= turn || i < turn {
                    continue;
                }
            }
            best = Some(Grant {
                slot: i,
                tx,
                port,
                cost,
                finish: false,
            });
        }
        best
    }
    pub(super) fn service_grant(&mut self, g: Grant, mem: &mut dyn DmaMemory) {
        let id = self.domains.controllers[g.slot];
        if g.finish {
            self.dma_bus.slots[g.slot].pending = None;
            // A channel may have been suspended, aborted, reset or lost its
            // peripheral request while the bridge was occupied. Never replay
            // stale data; arbitrate the current request again on the next tick.
            if self.plan_controller(id) != Some(g.tx) {
                return;
            }
        } else {
            let bus = &mut self.dma_bus;
            let slot = &mut bus.slots[g.slot];
            let Some(end) = self.now.checked_add(g.cost - 1) else {
                slot.blocked_until = Some(u64::MAX);
                self.soft_warnings.record(
                    self.now,
                    WarningSource::Component(id),
                    SoftWarningKind::TimeRangeExhausted,
                );
                return;
            };
            bus.turn
                .insert(g.port, (g.slot + 1) % self.domains.controllers.len());
            slot.occupied = Some((g.port, end));
            slot.blocked_until = Some(end.max(self.now.saturating_add(bus.interval - 1)));
            if end > self.now {
                slot.pending = Some(Transfer {
                    tx: g.tx,
                    port: g.port,
                    end,
                });
                bus.wake(Some(end));
                return;
            }
            bus.wake(end.checked_add(1));
        }
        self.dma_step(id, g.tx, mem);
    }
}
