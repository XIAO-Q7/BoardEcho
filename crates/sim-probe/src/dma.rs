//! DMA bus side of one split transaction. Runtime implements this on actual executor RAM.
use crate::{
    component::*,
    ip::{
        component::Component,
        gpdma::{DmaOperation, Transaction},
    },
    Error, EventKind, Machine,
};
pub trait DmaMemory {
    fn read(&mut self, address: u32, width: u8) -> Option<u32>;
    fn write(&mut self, address: u32, width: u8, value: u32) -> bool;
}

#[cfg(test)]
mod pacing;
#[cfg(test)]
mod retirement_tests {
    use super::*;
    struct Unmapped;
    impl DmaMemory for Unmapped {
        fn read(&mut self, _: u32, _: u8) -> Option<u32> {
            None
        }
        fn write(&mut self, _: u32, _: u8, _: u32) -> bool {
            false
        }
    }
    #[test]
    fn ethernet_dma_started_by_cpu_waits_for_instruction_retirement() {
        let mut c = crate::chip::CortexM4Minimal::peripherals();
        c.instances.push(crate::chip::Instance {
            name: "eth".into(),
            base: 0x40028000,
            model: crate::chip::ModelConfig::Eth(crate::ip::eth_f4::PhyMode::None),
        });
        let mut m = Machine::new(c).unwrap();
        m.advance_to(0, 10000).unwrap();
        m.begin_cpu_instruction();
        m.write(0x40029018, 1 << 13, Width::Word).unwrap();
        m.finish_cpu_instruction(1);
        loop {
            match m.advance_with_memory(1, 1, &mut Unmapped) {
                Ok(_) => break,
                Err(Error::BudgetExceeded { .. }) => {}
                Err(e) => panic!("{e:?}"),
            }
        }
        let transfers: Vec<_> = m
            .take_trace()
            .into_iter()
            .filter(|e| matches!(e.kind, EventKind::Dma { .. }))
            .collect();
        assert!(!transfers.is_empty());
        assert!(transfers.iter().all(|e| e.position == 1), "{transfers:?}");
    }
}
mod bus;
pub(crate) use bus::DmaBus;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BusTransaction {
    Gpdma(Transaction),
    DmaF4(Transaction),
    Ethernet(DmaOperation),
    Dma2d(DmaOperation),
}
impl BusTransaction {
    fn operation(self) -> DmaOperation {
        match self {
            Self::Gpdma(p) | Self::DmaF4(p) => p.operation,
            Self::Ethernet(op) | Self::Dma2d(op) => op,
        }
    }
}
impl Machine {
    pub(crate) fn request_level(&self, id: ComponentId, port: u8) -> bool {
        if !self.domains.enabled[id.0] || self.domains.held[id.0] {
            return false;
        }
        match &self.components[id.0] {
            Component::AesU5(m) => m.dma_request(port),
            Component::HashU5(m) => m.dma_request(),
            Component::I2cV1(m) => m.dma_request(port),
            Component::Cordic(d) => d.dma_request(port),
            Component::Fmac(d) => d.dma_request(port),
            Component::Dac(d) => d.dma_request(port),
            Component::Adc(a) => a.dma_request(),
            Component::AdcF4(a) => a.dma_request(),
            Component::Lptim(t) => t.dma_request(port),
            Component::Timer(t) => t.dma_request(port),
            Component::Usart(u) => u.dma_request(port),
            Component::SpiV1(s) => s.dma_request(port),
            Component::OctoSpi(s) => s.dma_request(),
            Component::SpiV2(s) => s.dma_request(port),
            Component::I2c(m) => m.dma_request(port),
            Component::UsartV2(m) => m.dma_request(port),
            _ => false,
        }
    }
    fn plan_controller(&self, id: ComponentId) -> Option<BusTransaction> {
        let i = id.0;
        if !self.domains.enabled[i] || self.domains.held[i] {
            return None;
        }
        let c = &self.components[i];
        if let Component::Eth(eth) = c {
            return eth.dma_plan().map(BusTransaction::Ethernet);
        }
        if let Component::Dma2d(d) = c {
            return d.dma_plan().map(BusTransaction::Dma2d);
        }
        if let Component::DmaF4(d) = c {
            if !d.active() {
                return None;
            }
            let mut levels = [false; 64];
            for &(controller, req, source, port) in &self.domains.dma {
                if controller.0 == i && d.listens(req) {
                    levels[usize::from(req)] = self.request_level(source, port);
                }
            }
            if let Some(p) = d.plan(&levels) {
                return Some(BusTransaction::DmaF4(p));
            }
        }
        if let Component::Gpdma(d) = c {
            if !d.active() {
                return None;
            }
            let mut levels = [false; 136];
            for &(controller, req, source, port) in &self.domains.dma {
                if controller.0 == i {
                    levels[usize::from(req)] = self.request_level(source, port);
                }
            }
            if let Some(p) = d.plan(&levels) {
                return Some(BusTransaction::Gpdma(p));
            }
        }
        None
    }
    fn dma_step(&mut self, id: ComponentId, transaction: BusTransaction, mem: &mut dyn DmaMemory) {
        let width = |w| match w {
            1 => Width::Byte,
            2 => Width::Half,
            4 => Width::Word,
            _ => unreachable!(),
        };
        let operation = transaction.operation();
        let mut ram_written: Option<(u32, u32)> = None;
        let result = match operation {
            DmaOperation::Boundary => Ok(0),
            DmaOperation::Read { address, width: w } => {
                if self
                    .addresses
                    .resolve_access(u64::from(address), u64::from(w))
                    .is_some()
                {
                    self.read(u64::from(address), width(w)).map_err(|_| ())
                } else {
                    mem.read(address, w).ok_or(())
                }
            }
            DmaOperation::Write {
                address,
                width: w,
                value,
            } => {
                if self
                    .addresses
                    .resolve_access(u64::from(address), u64::from(w))
                    .is_some()
                {
                    self.write(u64::from(address), value, width(w))
                        .map(|_| 0)
                        .map_err(|_| ())
                } else if !self.sram_protected(address, w) && mem.write(address, w, value) {
                    ram_written = Some((address, u32::from(w)));
                    Ok(0)
                } else {
                    Err(())
                }
            }
        };
        let channel = match (transaction, &mut self.components[id.0]) {
            (BusTransaction::Ethernet(op), Component::Eth(eth)) => {
                eth.dma_commit(op, result, self.now);
                0
            }
            (BusTransaction::Dma2d(op), Component::Dma2d(d)) => {
                d.dma_commit_at(op, result, self.now);
                0
            }
            (BusTransaction::Gpdma(p), Component::Gpdma(d)) => {
                let e = d.commit(p, result);
                self.dma_channel_effects(id, p, e, result.is_err());
                p.channel as u8
            }
            (BusTransaction::DmaF4(p), Component::DmaF4(d)) => {
                let e = d.commit(p, result);
                self.dma_channel_effects(id, p, e, result.is_err());
                p.channel as u8
            }
            _ => unreachable!(),
        };
        self.record(EventKind::Dma {
            controller: id,
            channel,
            operation,
            success: result.is_ok(),
        });
        if let Some((addr, len)) = ram_written {
            self.notify_dma_source_written(addr, len, &mut |a| mem.read(a, 1).map(|v| v as u8));
        }
        self.effects(id, Effects::default());
    }
    fn dma_channel_effects(
        &mut self,
        id: ComponentId,
        p: Transaction,
        e: crate::ip::gpdma::DmaEffects,
        failed: bool,
    ) {
        if matches!(p.operation, DmaOperation::Boundary) || failed {
            self.mark_dma_watch_dirty();
        }
        let mut digest_irq = None;
        for &(controller, req, source, port) in &self.domains.dma {
            if controller != id {
                continue;
            }
            if e.ack == Some(req) {
                if let Component::Lptim(t) = &mut self.components[source.0] {
                    t.dma_ack();
                }
                if let Component::Timer(t) = &mut self.components[source.0] {
                    t.dma_ack(port);
                }
            }
            if e.done == Some(req) {
                if let Component::HashU5(h) = &mut self.components[source.0] {
                    h.dma_done();
                    digest_irq = Some(source);
                }
                if let Component::I2cV1(i) = &mut self.components[source.0] {
                    i.dma_done(port);
                }
                if let Component::SpiV1(s) = &mut self.components[source.0] {
                    s.dma_done(port);
                }
                if let Component::Adc(a) = &mut self.components[source.0] {
                    a.dma_done();
                }
            }
        }
        if let Some(source) = digest_irq {
            self.refresh_irqs(source);
        }
    }
    /// Same scheduler, with explicit access to CPU memory. Budget counts every read/write/boundary.
    pub fn advance_with_memory(
        &mut self,
        target: u64,
        budget: usize,
        mem: &mut dyn DmaMemory,
    ) -> Result<usize, Error> {
        if self.domains.controllers.is_empty() {
            return self.advance_to(target, budget);
        }
        if target < self.now {
            return Err(Error::TimeReversal);
        }
        let mut used = 0;
        loop {
            if self.reset_request.is_some() {
                return Ok(used);
            }
            if self.pending_count() == 0 && self.cpu_settle_at.is_none() {
                if let Some(grant) = self.next_dma() {
                    if used == budget {
                        return Err(Error::BudgetExceeded {
                            position: self.now,
                            processed: used,
                            pending: 1,
                        });
                    }
                    self.service_grant(grant, mem);
                    used += 1;
                    continue;
                }
                if self.dma_bus.next.is_none() && self.accel.spi_batch && budget - used >= 2 {
                    let fast = self.drain_batched_spi_until(target, budget - used);
                    if fast > 0 {
                        used += fast;
                        continue;
                    }
                }
            }
            // A sliced run can leave propagation queued at the current boundary.
            // Drain that boundary before considering a later deadline, so DMA gets
            // its request slot even when each call has only one event of budget.
            let next = if self.pending.is_empty() {
                self.earliest_deadline().map_or(target, |d| d.min(target))
            } else {
                self.now
            };
            match self.advance_to(next, budget - used) {
                Ok(n) => used += n,
                Err(Error::BudgetExceeded {
                    position,
                    processed,
                    pending,
                }) => {
                    return Err(Error::BudgetExceeded {
                        position,
                        processed: used + processed,
                        pending,
                    })
                }
                Err(e) => return Err(e),
            }
            // Yield at memory visibility, before servicing the next DMA grant.
            if self.flash_due || self.ram_clear != 0 {
                return Ok(used);
            }
            if self.now == target && self.next_dma().is_none() {
                return Ok(used);
            }
        }
    }
    /// With no CPU write, bus masters can only acquire work from queued
    /// ingress, an intrinsic timed transition, or an already planned bus
    /// operation. All but the latter appear in earliest_deadline(). Decline
    /// every armed DMA stream/channel (including one stalled waiting for a request).
    pub(crate) fn spin_bus_quiet(&self) -> bool {
        self.dma_bus.next.is_none()
            && self.reset_request.is_none()
            && !self.dma_pending()
            && self
                .domains
                .controllers
                .iter()
                .all(|id| match &self.components[id.0] {
                    Component::Eth(_) => true,
                    Component::DmaF4(d) => !d.active(),
                    Component::Dma2d(d) => d.is_idle(),
                    Component::Gpdma(d) => !d.active(),
                    _ => false,
                })
    }
    // An active transfer must reach each real grant even in a certified polling loop.
    pub(crate) fn spin_bus_quiet_until(&self) -> Option<u64> {
        self.spin_bus_quiet().then_some(u64::MAX)
    }
    pub(crate) fn dma_pending(&self) -> bool {
        self.next_dma().is_some()
    }
}
