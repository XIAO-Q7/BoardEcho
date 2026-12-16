//! Phase 7 acceleration paths: batched SPI master stepping, GPDMA source prefetch/inline
//! service, and DMA source-buffer race tracking.
use crate::{
    component::{ComponentId, Timed, Width},
    diagnostics::{SoftWarningKind, WarningSource},
    dma::DmaMemory,
    fabric::pinmux::{BatchedSpiPin, FastSpiTarget},
    ip::{component::Component, gpdma::InlineAction},
    EventKind, Machine,
};

impl Machine {
    fn ensure_spi_batch_cache(&mut self, id: ComponentId) -> bool {
        if !self.accel.spi_batch || !self.components[id.0].is_spi() {
            return false;
        }
        if self.spi_batch_cache[id.0].0 != self.topology_gen {
            let pins = self.pins.spi_batch_pins(id, &self.components, &self.board);
            let fast = if self.accel.spi_tx_fast {
                pins.as_deref()
                    .and_then(|p| self.pins.spi_fast_target(p, &self.board))
            } else {
                None
            };
            self.spi_batch_cache[id.0] = (self.topology_gen, pins);
            self.spi_fast_cache[id.0] = (self.topology_gen, fast);
        }
        self.spi_batch_cache[id.0].1.is_some()
    }

    pub(crate) fn spi_fast_eligible(&self, id: ComponentId) -> bool {
        if !self.accel.spi_batch || !self.transaction_spi() || !self.components[id.0].is_spi() {
            return false;
        }
        if self.spi_fast_cache[id.0].0 == self.topology_gen {
            self.spi_fast_cache[id.0].1.is_some()
        } else {
            self.pins
                .spi_batch_pins(id, &self.components, &self.board)
                .as_deref()
                .and_then(|p| self.pins.spi_fast_target(p, &self.board))
                .is_some()
        }
    }

    fn ensure_spi_fast_target(&mut self, id: ComponentId) -> Option<FastSpiTarget> {
        if !self.transaction_spi() || !self.ensure_spi_batch_cache(id) {
            return None;
        }
        if self.spi_fast_cache[id.0].0 != self.topology_gen {
            let fast = self.spi_batch_cache[id.0]
                .1
                .as_deref()
                .and_then(|p| self.pins.spi_fast_target(p, &self.board));
            self.spi_fast_cache[id.0] = (self.topology_gen, fast);
        }
        self.spi_fast_cache[id.0].1
    }

    pub(crate) fn spi_batch_eligible(&self, id: ComponentId) -> bool {
        if !self.accel.spi_batch || !self.components[id.0].is_spi() {
            return false;
        }
        if self.spi_batch_cache[id.0].0 == self.topology_gen {
            self.spi_batch_cache[id.0].1.is_some()
        } else {
            self.pins
                .spi_batch_pins(id, &self.components, &self.board)
                .is_some()
        }
    }

    fn dma_quiet_for(&self, spi_id: ComponentId, port: u8) -> Option<u64> {
        if !self.accel.dma_batch || self.dma_throttle.is_some() {
            return None;
        }
        let (slack, per_beat) = self.components[spi_id.0].spi_dma_pace(port)?;
        let dest = |addr: u32| {
            self.addresses
                .resolve_access(u64::from(addr), 1)
                .is_some_and(|(cid, _)| cid == spi_id)
        };
        let mut earliest = u64::MAX;
        for &(ctrl, req, src, p) in &self.domains.dma {
            if src != spi_id || p != port {
                continue;
            }
            if !self.domains.enabled[ctrl.0] || self.domains.held[ctrl.0] {
                continue;
            }
            // F4 streams use split bus transactions, never the GPDMA prefetch path.
            if matches!(&self.components[ctrl.0], Component::DmaF4(d) if d.listens(req)) {
                return None;
            }
            if let Component::Gpdma(d) = &self.components[ctrl.0] {
                let q = d.quiet_until(req, self.now, slack, per_beat, &dest)?;
                earliest = earliest.min(q);
            }
        }
        Some(earliest)
    }

    /// Earliest deadline that requires stopping CPU execution (lazy bound for batched SPI/DMA).
    pub(crate) fn effective_deadline(&self) -> Option<u64> {
        if !self.accel.spi_batch {
            return self.earliest_deadline();
        }
        let mut min_d = self.components.deadlines().non_spi;
        let mut consider = |d: Option<u64>| {
            if let Some(v) = d {
                min_d = Some(min_d.map_or(v, |cur| cur.min(v)));
            }
        };
        for &id in &self.spi_ids {
            let comp = &self.components[id.0];
            if self.spi_batch_eligible(id) {
                consider(comp.spi_step_due_lazy());
                for port in 0..=1u8 {
                    if let Some(r) = comp.spi_dma_request_due(port) {
                        let t = match self.dma_quiet_for(id, port) {
                            Some(u64::MAX) => continue,
                            Some(q) => q.max(r),
                            None => r,
                        };
                        consider(Some(t));
                    }
                }
            } else {
                consider(comp.next_deadline());
            }
        }
        self.external_deadline(min_d)
    }

    fn earliest_non_batched_deadline(&self) -> Option<u64> {
        let minimum = self
            .spi_ids
            .iter()
            .copied()
            .filter(|&id| !self.spi_batch_eligible(id))
            .filter_map(|id| self.components[id.0].next_deadline())
            .chain(self.components.deadlines().non_spi)
            .min();
        self.external_deadline(minimum)
    }

    fn spi_has_any_dma_request(&self, id: ComponentId) -> bool {
        match &self.components[id.0] {
            Component::SpiV1(s) => s.dma_request(0) || s.dma_request(1),
            Component::SpiV2(s) => s.dma_request(0) || s.dma_request(1),
            _ => false,
        }
    }

    /// Step one batched SPI edge using cached pins with zero heap allocations.
    pub(crate) fn step_batched_spi_cached(&mut self, id: ComponentId, t: u64) -> bool {
        let Some(pins) = self.spi_batch_cache[id.0].1.take() else {
            return false;
        };
        let changed = self.step_batched_spi_with_pins(id, t, &pins);
        if self.spi_batch_cache[id.0].0 == self.topology_gen
            && self.spi_batch_cache[id.0].1.is_none()
        {
            self.spi_batch_cache[id.0].1 = Some(pins);
        }
        changed
    }

    fn step_batched_spi_with_pins(
        &mut self,
        id: ComponentId,
        t: u64,
        pins: &[BatchedSpiPin],
    ) -> bool {
        self.now = t;
        let _ = self.components[id.0].on_deadline();
        let exhausted = match &mut self.components[id.0] {
            Component::SpiV1(m) => m.time.take_exhausted(),
            Component::SpiV2(m) => m.time.take_exhausted(),
            _ => false,
        };
        if exhausted {
            self.soft_warnings.record(
                t,
                WarningSource::Component(id),
                SoftWarningKind::TimeRangeExhausted,
            );
        }
        if let Component::SpiV1(m) = &mut self.components[id.0] {
            for (position, message) in m.take_log() {
                self.peripheral_logs.push(crate::PeripheralLog {
                    component: id,
                    position,
                    kind: None,
                    message,
                });
            }
        }
        let mut changed = self.refresh_irqs(id);
        let hz = self.clock_hz();
        let mut pin_changes = std::mem::take(&mut self.spi_pin_scratch);
        let mut part_effects = std::mem::take(&mut self.spi_part_scratch);
        self.pins.replay_spi_pins(
            id,
            pins,
            &mut self.components,
            &mut self.board,
            t,
            hz,
            &mut self.soft_warnings,
            &mut pin_changes,
            &mut part_effects,
        );
        for &(part, drive_changed) in &part_effects {
            self.part_effects(part, drive_changed);
        }
        for &(pin, level) in &pin_changes {
            self.record(EventKind::Pin { pin, level });
        }
        self.spi_pin_scratch = pin_changes;
        self.spi_part_scratch = part_effects;
        if self.accel.dma_batch
            && !self.domains.controllers.is_empty()
            && self.spi_has_any_dma_request(id)
            && self.dma_inline(id)
        {
            changed = true;
        }
        changed
    }

    /// Serve eligible memory-to-peripheral GPDMA channels inline using prefetched source bytes.
    /// Returns true if any controller IRQ level changed.
    pub(crate) fn dma_inline(&mut self, spi_id: ComponentId) -> bool {
        if !self.accel.dma_batch
            || self.dma_throttle.is_some()
            || self.domains.controllers.is_empty()
        {
            return false;
        }
        let was_cpu = self.cpu_active;
        self.cpu_active = false;
        let mut irq_changed = false;
        let route_count = self.domains.dma.len();
        for idx in 0..route_count {
            let (ctrl, req, src, port) = self.domains.dma[idx];
            if src != spi_id || !self.domains.enabled[ctrl.0] || self.domains.held[ctrl.0] {
                continue;
            }
            while self.request_level(spi_id, port) && self.dma_throttle.is_none() {
                let action = {
                    let dest = |addr: u32| {
                        self.addresses
                            .resolve_access(u64::from(addr), 1)
                            .is_some_and(|(cid, _)| cid == spi_id)
                    };
                    let Component::Gpdma(d) = &self.components[ctrl.0] else {
                        break;
                    };
                    d.plan_inline(req, &dest)
                };
                let Some(action) = action else {
                    break;
                };
                if self.dma_position != self.now {
                    self.dma_units = 0;
                    self.dma_position = self.now;
                }
                self.dma_units += 1;
                if self.dma_units >= 1 << 20 {
                    self.dma_throttle = self.now.checked_add(1);
                }
                match action {
                    InlineAction::ReadFromPrefetch { transaction, value } => {
                        let Component::Gpdma(d) = &mut self.components[ctrl.0] else {
                            unreachable!()
                        };
                        let _ = d.commit(transaction, Ok(value));
                        self.record(EventKind::Dma {
                            controller: ctrl,
                            channel: transaction.channel as u8,
                            operation: transaction.operation,
                            success: true,
                        });
                    }
                    InlineAction::Write { transaction } => {
                        let crate::ip::gpdma::DmaOperation::Write {
                            address,
                            width,
                            value,
                        } = transaction.operation
                        else {
                            unreachable!()
                        };
                        let w = match width {
                            1 => Width::Byte,
                            2 => Width::Half,
                            4 => Width::Word,
                            _ => unreachable!(),
                        };
                        let res = self
                            .write(u64::from(address), value, w)
                            .map(|_| 0)
                            .map_err(|_| ());
                        if !self.pending.is_empty() {
                            let _ = self.advance_to(self.now, 64);
                        }
                        let Component::Gpdma(d) = &mut self.components[ctrl.0] else {
                            unreachable!()
                        };
                        let e = d.commit(transaction, res);
                        if e.done == Some(req) {
                            if let Component::SpiV1(s) = &mut self.components[spi_id.0] {
                                s.dma_done(port);
                            }
                        }
                        self.record(EventKind::Dma {
                            controller: ctrl,
                            channel: transaction.channel as u8,
                            operation: transaction.operation,
                            success: res.is_ok(),
                        });
                    }
                    InlineAction::Boundary { transaction } => {
                        let Component::Gpdma(d) = &mut self.components[ctrl.0] else {
                            unreachable!()
                        };
                        let e = d.commit(transaction, Ok(0));
                        if e.done == Some(req) {
                            if let Component::SpiV1(s) = &mut self.components[spi_id.0] {
                                s.dma_done(port);
                            }
                        }
                        self.record(EventKind::Dma {
                            controller: ctrl,
                            channel: transaction.channel as u8,
                            operation: transaction.operation,
                            success: true,
                        });
                        self.dma_watch_dirty = true;
                    }
                }
                if self.refresh_irqs(ctrl) {
                    irq_changed = true;
                }
            }
        }
        self.cpu_active = was_cpu;
        irq_changed
    }

    /// Fast inline GPDMA service during transaction-level SPI bursts: feeds `SPI_TXDR`
    /// directly from prefetched SRAM without per-beat `EventKind::Dma` trace churn.
    fn dma_inline_spi_fast(&mut self, spi_id: ComponentId) -> bool {
        if !self.accel.dma_batch
            || self.dma_throttle.is_some()
            || self.domains.controllers.is_empty()
        {
            return false;
        }
        let was_cpu = self.cpu_active;
        self.cpu_active = false;
        let mut irq_changed = false;
        let route_count = self.domains.dma.len();
        for idx in 0..route_count {
            let (ctrl, req, src, port) = self.domains.dma[idx];
            if src != spi_id || !self.domains.enabled[ctrl.0] || self.domains.held[ctrl.0] {
                continue;
            }
            while self.request_level(spi_id, port) && self.dma_throttle.is_none() {
                let action = {
                    let dest = |addr: u32| {
                        self.addresses
                            .resolve_access(u64::from(addr), 1)
                            .is_some_and(|(cid, _)| cid == spi_id)
                    };
                    let Component::Gpdma(d) = &self.components[ctrl.0] else {
                        break;
                    };
                    d.plan_inline(req, &dest)
                };
                let Some(action) = action else {
                    break;
                };
                if self.dma_position != self.now {
                    self.dma_units = 0;
                    self.dma_position = self.now;
                }
                self.dma_units += 1;
                if self.dma_units >= 1 << 20 {
                    self.dma_throttle = self.now.checked_add(1);
                }
                match action {
                    InlineAction::ReadFromPrefetch { transaction, value } => {
                        let Component::Gpdma(d) = &mut self.components[ctrl.0] else {
                            unreachable!()
                        };
                        let _ = d.commit(transaction, Ok(value));
                    }
                    InlineAction::Write { transaction } => {
                        let crate::ip::gpdma::DmaOperation::Write {
                            address,
                            width,
                            value,
                        } = transaction.operation
                        else {
                            unreachable!()
                        };
                        let fast_txdr = self
                            .addresses
                            .resolve_access(u64::from(address), u64::from(width))
                            .is_some_and(|(cid, off)| {
                                cid == spi_id
                                    && off == 0x20
                                    && matches!(self.components[spi_id.0], Component::SpiV2(_))
                            });
                        let res = if fast_txdr {
                            let now = self.now;
                            if let Component::SpiV2(s) = &mut self.components[spi_id.0] {
                                s.push_tx_frame_fast(value, now);
                            }
                            Ok(0)
                        } else {
                            let w = match width {
                                1 => Width::Byte,
                                2 => Width::Half,
                                4 => Width::Word,
                                _ => unreachable!(),
                            };
                            let r = self
                                .write(u64::from(address), value, w)
                                .map(|_| 0)
                                .map_err(|_| ());
                            if !self.pending.is_empty() {
                                let _ = self.advance_to(self.now, 64);
                            }
                            r
                        };
                        let Component::Gpdma(d) = &mut self.components[ctrl.0] else {
                            unreachable!()
                        };
                        let e = d.commit(transaction, res);
                        if e.done == Some(req) {
                            if let Component::SpiV1(s) = &mut self.components[spi_id.0] {
                                s.dma_done(port);
                            }
                        }
                    }
                    InlineAction::Boundary { transaction } => {
                        let Component::Gpdma(d) = &mut self.components[ctrl.0] else {
                            unreachable!()
                        };
                        let e = d.commit(transaction, Ok(0));
                        if e.done == Some(req) {
                            if let Component::SpiV1(s) = &mut self.components[spi_id.0] {
                                s.dma_done(port);
                            }
                        }
                        self.dma_watch_dirty = true;
                    }
                }
                if self.refresh_irqs(ctrl) {
                    irq_changed = true;
                }
            }
        }
        self.cpu_active = was_cpu;
        irq_changed
    }

    /// Attempt to execute one or more contiguous master frames for a fast-SPI display
    /// target in a single transaction-level burst without per-half-bit pin replay.
    /// Returns `Some((irq_changed, frames_completed))` if at least one frame completed.
    fn try_step_fast_spi_burst(
        &mut self,
        id: ComponentId,
        limit: u64,
        max_frames: usize,
    ) -> Option<(bool, usize)> {
        if max_frames == 0 {
            return None;
        }
        let target = self.ensure_spi_fast_target(id)?;
        let first_info = self.components[id.0].spi_fast_tx_ready()?;
        if first_info.end_t > limit {
            return None;
        }
        let can_target = self
            .board
            .get(target.part)
            .ok()
            .is_some_and(|p| p.can_fast_spi(first_info.idle_sck));
        if !can_target {
            return None;
        }
        let mut buf = std::mem::take(&mut self.spi_fast_buf);
        buf.clear();
        let first_rise = first_info.first_rise;
        let bit_period = first_info.bit_period;
        let byte_period = first_info.byte_period;
        let idle_sck = first_info.idle_sck;
        let mut expected_next_rise = first_rise;
        let mut final_sck = idle_sck;
        let mut final_mosi = false;
        let mut last_end_t = first_info.end_t;
        let mut frames = 0usize;
        let mut irq_changed = false;

        while frames < max_frames {
            let Some(info) = self.components[id.0].spi_fast_tx_ready() else {
                break;
            };
            if info.end_t > limit {
                break;
            }
            if frames > 0
                && (info.bit_period != bit_period
                    || info.byte_period != byte_period
                    || info.idle_sck != idle_sck
                    || info.first_rise != expected_next_rise)
            {
                break;
            }
            self.now = info.end_t;
            let (bytes, sck, mosi, exhausted) = match &mut self.components[id.0] {
                Component::SpiV1(s) => {
                    let (b, sck, mosi) = s.fast_step_frame(info);
                    (b, sck, mosi, s.time.take_exhausted())
                }
                Component::SpiV2(s) => {
                    let (b, sck, mosi) = s.fast_step_frame(info);
                    (b, sck, mosi, s.time.take_exhausted())
                }
                _ => break,
            };
            buf.extend_from_slice(&bytes[..usize::from(info.n_bytes)]);
            if exhausted {
                self.soft_warnings.record(
                    info.end_t,
                    WarningSource::Component(id),
                    SoftWarningKind::TimeRangeExhausted,
                );
            }
            if let Component::SpiV1(m) = &mut self.components[id.0] {
                for (position, message) in m.take_log() {
                    self.peripheral_logs.push(crate::PeripheralLog {
                        component: id,
                        position,
                        kind: None,
                        message,
                    });
                }
            }
            last_end_t = info.end_t;
            final_sck = sck;
            final_mosi = mosi;
            expected_next_rise = info
                .first_rise
                .saturating_add(u64::from(info.n_bytes).saturating_mul(info.byte_period));
            frames += 1;

            if self.refresh_irqs(id) {
                irq_changed = true;
            }
            if self.accel.dma_batch
                && !self.domains.controllers.is_empty()
                && self.spi_has_any_dma_request(id)
                && self.dma_inline_spi_fast(id)
            {
                irq_changed = true;
            }
            if irq_changed
                || self.has_diagnostic_trap()
                || !self.pending.is_empty()
                || (self.spi_has_any_dma_request(id) && self.dma_pending())
            {
                break;
            }
        }
        if frames > 0 {
            let hz = self.clock_hz();
            let delivered = self.board.deliver_fast_spi(
                target.part,
                target.scl_port,
                target.sda_port,
                &buf,
                first_rise,
                bit_period,
                byte_period,
                final_sck,
                final_mosi,
                hz,
            );
            debug_assert!(delivered);
            self.part_effects(target.part, false);
            self.pins.sync_fast_spi_pins(
                id,
                target,
                &mut self.components,
                last_end_t,
                final_sck,
                final_mosi,
            );
        }
        self.spi_fast_buf = buf;
        (frames > 0).then_some((irq_changed, frames))
    }

    /// Tight zero-allocation loop draining batched SPI edges up to `target` without returning
    /// to `advance_with_memory` on every single SCK edge.
    pub(crate) fn drain_batched_spi_until(&mut self, target: u64, budget: usize) -> usize {
        if !self.accel.spi_batch || budget < 2 || !self.pending.is_empty() {
            return 0;
        }
        // Chip assembly fixes the SPI set in component order. Recheck the
        // topology generation, not the kind of every device, on each drain.
        let mut any_spi = false;
        for index in 0..self.spi_ids.len() {
            if self.ensure_spi_batch_cache(self.spi_ids[index]) {
                any_spi = true;
            }
        }
        if !any_spi {
            return 0;
        }
        let mut limit = self
            .earliest_non_batched_deadline()
            .map_or(target, |d| d.min(target));
        let mut used = 0usize;
        while used < budget
            && self.reset_request.is_none()
            && self.pending.is_empty()
            && !self.has_diagnostic_trap()
        {
            let mut earliest: Option<(u64, ComponentId)> = None;
            let mut second_spi: Option<u64> = None;
            for &ComponentId(i) in &self.spi_ids {
                if self.spi_batch_cache[i].0 != self.topology_gen
                    || self.spi_batch_cache[i].1.is_none()
                {
                    continue;
                }
                if let Some(t) = self.components[i].next_deadline() {
                    if t <= limit {
                        if earliest.is_none_or(|(best, _)| t < best) {
                            if let Some((prev, _)) = earliest {
                                second_spi = Some(second_spi.map_or(prev, |s| s.min(prev)));
                            }
                            earliest = Some((t, ComponentId(i)));
                        } else {
                            second_spi = Some(second_spi.map_or(t, |s| s.min(t)));
                        }
                    }
                }
            }
            let Some((t, id)) = earliest else {
                break;
            };
            // Do not step past a non-batched event at `t`
            if self.earliest_non_batched_deadline().is_some_and(|d| d <= t) {
                break;
            }
            let burst_limit = second_spi.map_or(limit, |s| limit.min(s.saturating_sub(1)));
            if self
                .try_step_fast_spi_burst(id, burst_limit, 65536)
                .is_some()
            {
                used += 1;
            } else {
                let _ = self.step_batched_spi_cached(id, t);
                used += 1;
            }
            // If SPI raised a DMA request that inline service could not clear (e.g., prefetch
            // ran out or RX DMA or LLI needed), return to advance_with_memory immediately.
            if self.spi_has_any_dma_request(id) && self.dma_pending() {
                break;
            }
            if let Some(d) = self
                .board
                .deadlines(self.clock_hz())
                .map(|(_, pt)| pt)
                .min()
            {
                limit = limit.min(d);
            }
        }
        used
    }

    /// Replay all batched SPI master steps (and interleaved board part timers) up to `up_to`.
    /// Returns `(irq_or_dma_changed, steps_replayed)`.
    pub(crate) fn catch_up_batched(&mut self, up_to: u64) -> (bool, usize) {
        let (interesting, steps, _) = self.catch_up_batched_inner(up_to, false);
        (interesting, steps)
    }

    fn catch_up_batched_inner(
        &mut self,
        up_to: u64,
        defer_mid_frame: bool,
    ) -> (bool, usize, Option<u64>) {
        if !self.accel.spi_batch {
            return (false, 0, None);
        }
        let saved_now = self.now;
        let was_cpu = self.cpu_active;
        self.cpu_active = false;
        let mut steps = 0usize;
        let mut interesting = false;
        let mut earliest_deferred: Option<u64> = None;
        loop {
            if self.reset_request.is_some() {
                break;
            }
            let mut earliest: Option<(u64, ComponentId)> = None;
            let mut second_spi: Option<u64> = None;
            for index in 0..self.spi_ids.len() {
                let id = self.spi_ids[index];
                let i = id.0;
                if !self.ensure_spi_batch_cache(id) {
                    continue;
                }
                if let Some(t) = self.components[i].next_deadline() {
                    if t <= up_to {
                        if defer_mid_frame
                            && self.spi_fast_eligible(id)
                            && self.components[i].spi_fast_tx_ready().is_some_and(|info| {
                                let last_sample = info.end_t.saturating_sub(info.bit_period / 2);
                                up_to < last_sample
                            })
                        {
                            earliest_deferred = Some(earliest_deferred.map_or(t, |cur| cur.min(t)));
                            continue;
                        }
                        if earliest.is_none_or(|(best, _)| t < best) {
                            if let Some((prev, _)) = earliest {
                                second_spi = Some(second_spi.map_or(prev, |s| s.min(prev)));
                            }
                            earliest = Some((t, id));
                        } else {
                            second_spi = Some(second_spi.map_or(t, |s| s.min(t)));
                        }
                    }
                }
            }
            let Some((t, id)) = earliest else {
                break;
            };
            if earliest_deferred.is_some_and(|d| t > d) {
                break;
            }
            loop {
                let next_part = self
                    .board
                    .deadlines(self.clock_hz())
                    .filter(|&(_, pt)| pt < t)
                    .min_by_key(|&(_, pt)| pt);
                let Some((part, pt)) = next_part else {
                    break;
                };
                self.now = pt;
                let hz = self.clock_hz();
                let changed = self
                    .board
                    .get_mut(part)
                    .expect("active board part")
                    .on_deadline(pt, hz);
                self.part_effects(part, changed);
            }
            let next_board = self
                .board
                .deadlines(self.clock_hz())
                .map(|(_, pt)| pt)
                .min();
            let mut burst_limit = earliest_deferred.map_or(up_to, |d| up_to.min(d));
            if let Some(s) = second_spi {
                burst_limit = burst_limit.min(s.saturating_sub(1));
            }
            if let Some(b) = next_board {
                burst_limit = burst_limit.min(b.saturating_sub(1));
            }
            if let Some((changed, _frames)) = self.try_step_fast_spi_burst(id, burst_limit, 65536) {
                if changed {
                    interesting = true;
                }
                steps += 1;
            } else {
                if self.step_batched_spi_cached(id, t) {
                    interesting = true;
                }
                steps += 1;
            }
        }
        if steps > 0 {
            let part_up_to = earliest_deferred.map_or(up_to, |d| up_to.min(d));
            loop {
                let next_part = self
                    .board
                    .deadlines(self.clock_hz())
                    .filter(|&(_, pt)| pt <= part_up_to)
                    .min_by_key(|&(_, pt)| pt);
                let Some((part, pt)) = next_part else {
                    break;
                };
                self.now = pt;
                let hz = self.clock_hz();
                let changed = self
                    .board
                    .get_mut(part)
                    .expect("active board part")
                    .on_deadline(pt, hz);
                self.part_effects(part, changed);
            }
        }
        if saved_now > self.now {
            self.now = saved_now;
        }
        self.cpu_active = was_cpu;
        (interesting, steps, earliest_deferred)
    }

    /// Bring logical time and batched SPI/DMA state up to `pos` before an in-chunk CPU MMIO access.
    pub(crate) fn catch_up_for_mmio(&mut self, pos: u64) -> (bool, usize) {
        self.catch_up_for_mmio_inner(pos, false)
    }

    /// Same as `catch_up_for_mmio`, optionally deferring a mid-frame fast-SPI byte when
    /// the access is a pure read of `SPI->SR` or `GPDMA->CSR`.
    pub(crate) fn catch_up_for_mmio_inner(
        &mut self,
        pos: u64,
        defer_mid_frame: bool,
    ) -> (bool, usize) {
        let (interesting, steps, deferred) = self.catch_up_batched_inner(pos, defer_mid_frame);
        let safe_pos = deferred.map_or(pos, |d| pos.min(d));
        if safe_pos > self.now {
            self.now = safe_pos;
        }
        (interesting, steps)
    }

    /// Refill GPDMA source prefetch copies for batching-eligible channels.
    pub(crate) fn prefetch_dma(&mut self, mem: &mut dyn DmaMemory) {
        if !self.accel.dma_batch || self.domains.controllers.is_empty() {
            return;
        }
        let controllers = self.domains.controllers.clone();
        for id in controllers {
            if !self.domains.enabled[id.0] || self.domains.held[id.0] {
                continue;
            }
            let addresses = &self.addresses;
            let is_periph = |a: u32| addresses.resolve_access(u64::from(a), 1).is_some();
            if let Component::Gpdma(d) = &mut self.components[id.0] {
                let mut rd = |a: u32| mem.read(a, 1).map(|v| v as u8);
                d.prefetch(&mut rd, &is_periph);
            }
        }
    }

    pub(crate) fn invalidate_dma_prefetch(&mut self) {
        for &id in &self.domains.controllers {
            if let Component::Gpdma(d) = &mut self.components[id.0] {
                d.invalidate_prefetch();
            }
        }
    }

    pub(crate) fn dma_watch_ranges(&self) -> Vec<(u32, u32)> {
        let mut ranges = Vec::new();
        for &id in &self.domains.controllers {
            if let Component::Gpdma(d) = &self.components[id.0] {
                d.watch_ranges(&mut ranges);
            }
        }
        ranges
    }

    pub(crate) fn take_dma_watch_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dma_watch_dirty)
    }

    pub(crate) fn mark_dma_watch_dirty(&mut self) {
        self.dma_watch_dirty = true;
    }

    pub(crate) fn notify_dma_source_written(
        &mut self,
        addr: u32,
        len: u32,
        mem_byte: &mut dyn FnMut(u32) -> Option<u8>,
    ) {
        let controllers = self.domains.controllers.clone();
        for id in controllers {
            let races = if let Component::Gpdma(d) = &mut self.components[id.0] {
                d.source_written(addr, len, mem_byte)
            } else {
                continue;
            };
            for r in races {
                self.soft_warnings.record(
                    self.now,
                    WarningSource::Component(id),
                    SoftWarningKind::DmaBufferRace {
                        channel: r.channel,
                        address: r.address,
                        ahead: r.ahead,
                        fifo: r.fifo,
                    },
                );
            }
        }
    }

    /// Called from a CPU memory write hook when a store hits an active GPDMA source buffer.
    pub(crate) fn on_cpu_dma_source_written(
        &mut self,
        pos: u64,
        addr: u32,
        len: u32,
        mem_byte: &mut dyn FnMut(u32) -> Option<u8>,
    ) {
        let _ = self.catch_up_for_mmio(pos);
        self.notify_dma_source_written(addr, len, mem_byte);
    }

    /// Check if `next` has ONLY a single batched SPI deadline due (no other work at `next`),
    /// allowing `advance_to` to fast-step it via `step_batched_spi_cached`.
    pub(crate) fn single_batched_spi_at(&mut self, next: u64) -> Option<ComponentId> {
        if !self.accel.spi_batch {
            return None;
        }
        if self.cpu_dma_settle_at == Some(next)
            || self.dma_throttle == Some(next)
            || self.cpu_settle_at == Some(next)
            || self
                .inputs
                .first_key_value()
                .is_some_and(|((p, _), _)| *p == next)
            || self
                .analog_inputs
                .first_key_value()
                .is_some_and(|((p, _), _)| *p == next)
            || self
                .serial_inputs
                .first_key_value()
                .is_some_and(|((p, _), _)| *p == next)
            || self
                .part_inputs
                .first_key_value()
                .is_some_and(|((p, _), _)| *p == next)
            || self
                .frame_inputs
                .first_key_value()
                .is_some_and(|((p, _), _)| *p == next)
            || self
                .board
                .deadlines(self.clock_hz())
                .any(|(_, d)| d == next)
        {
            return None;
        }
        let due = self.components.deadlines();
        if due.all != Some(next) {
            return None;
        }
        let id = due.unique?;
        self.ensure_spi_batch_cache(id).then_some(id)
    }

    pub(crate) fn has_immediate_work(&self) -> bool {
        self.pending_count() != 0 || self.reset_request.is_some() || self.dma_pending()
    }
    pub(crate) fn is_component_gpdma(&self, id: ComponentId) -> bool {
        matches!(self.components[id.0], Component::Gpdma(_))
    }
    pub(crate) fn snapshot_irq_levels(&self) -> std::sync::Arc<Vec<Vec<bool>>> {
        self.levels.clone()
    }
    pub(crate) fn irq_levels_differ(&self, before: &std::sync::Arc<Vec<Vec<bool>>>) -> bool {
        !std::sync::Arc::ptr_eq(&self.levels, before) && self.levels.as_ref() != before.as_ref()
    }
}
