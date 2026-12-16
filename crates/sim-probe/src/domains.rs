//! Chip-owned clock distribution and reset lines. Models do not borrow each other.
use crate::{component::*, ip::component::Component, Machine};
impl Machine {
    pub fn system_reset(&mut self) {
        self.system_reset_cause(ResetCause::Software);
    }
    pub fn system_reset_cause(&mut self, cause: ResetCause) {
        self.reset_request = None;
        self.dma_throttle = None;
        self.dma_units = 0;
        self.dma_position = self.now;
        self.pending.retain(|w| {
            matches!(
                w,
                crate::Work::Input { .. }
                    | crate::Work::Analog { .. }
                    | crate::Work::Digital(_)
                    | crate::Work::SerialByte { .. }
                    | crate::Work::SerialFault { .. }
                    | crate::Work::PartInput { .. }
                    | crate::Work::PartDeadline(_)
                    | crate::Work::Frame { .. }
            )
        });
        self.pending
            .extend(self.cpu_nets.drain(..).map(crate::Work::Digital));
        self.cpu_settle_at = None;
        self.cpu_active = false;
        self.cpu_dma_dirty = false;
        self.cpu_dma_settle_at = None;
        self.domains.held.fill(false);
        for i in 0..self.components.len() {
            match &mut self.components[i] {
                Component::Tamp(_) => {}
                Component::RtcU5(r) => r.system_reset(self.now),
                Component::Rtc(r) => r.system_reset(self.now),
                Component::Rcc(r) => r.reset_cause(cause),
                c => c.reset(self.now),
            }
            self.refresh_irqs(ComponentId(i));
            self.refresh_digital(ComponentId(i));
            self.record(crate::EventKind::Reset(ComponentId(i)));
        }
        self.apply_domains();
        self.bump_topology();
        self.mark_dma_watch_dirty();
        self.invalidate_dma_prefetch();
    }
    pub(crate) fn sync_adc_f4(&mut self, id: ComponentId) {
        let Some((common, adcs)) = self.domains.adc_f4_group else {
            return;
        };
        if id == common {
            let Component::AdcF4Common(c) = &self.components[id.0] else {
                unreachable!()
            };
            let ccr = c.ccr;
            for id in adcs {
                let Component::AdcF4(a) = &mut self.components[id.0] else {
                    unreachable!()
                };
                a.ccr = ccr;
            }
        } else if let Component::AdcF4(a) = &self.components[id.0] {
            if let Some(i) = adcs.iter().position(|&adc| adc == id) {
                let state = a.state();
                let Component::AdcF4Common(c) = &mut self.components[common.0] else {
                    unreachable!()
                };
                c.data[i] = state;
            }
        }
    }
    pub(crate) fn sync_can_filters(&mut self, id: ComponentId) {
        let Component::BxCan(can) = &mut self.components[id.0] else {
            return;
        };
        let Some(filters) = can.take_filter_update() else {
            return;
        };
        if let Some(&(_, slave)) = self
            .domains
            .can_pairs
            .iter()
            .find(|&&(master, _)| master == id)
        {
            let Component::BxCan(peer) = &mut self.components[slave.0] else {
                unreachable!()
            };
            peer.set_filters(filters);
        }
    }
    pub fn clock_hz(&self) -> u64 {
        self.domains.frequency
    }
    pub(crate) fn refresh_ethernet_paths(&mut self) {
        let a = Access {
            position: self.now,
            width: Width::Word,
        };
        for &(id, syscfg, rcc) in &self.domains.rmii {
            let mut path = self.pins.rmii_path(id, &self.components, &self.board);
            path.selected = self.components[syscfg.0].peek(4, a).unwrap_or(0) & (1 << 23) != 0;
            if let Some(rcc) = rcc {
                let Component::Rcc(r) = &self.components[rcc.0] else {
                    unreachable!()
                };
                path.tx_clock = r.gate(0x30, 26);
                path.rx_clock = r.gate(0x30, 27);
            } else {
                path.tx_clock = true;
                path.rx_clock = true;
            }
            let Component::Eth(eth) = &mut self.components[id.0] else {
                unreachable!()
            };
            eth.set_path(path, self.now);
        }
    }
    pub(crate) fn refresh_supplies(&mut self) {
        for &(src, dst, offset, bit) in &self.domains.supplies {
            let Component::Pwr(p) = &self.components[src.0] else {
                unreachable!()
            };
            let on = p.bit(offset, bit);
            match &mut self.components[dst.0] {
                Component::Adc(a) => a.set_supply(on),
                Component::OtgFs(u) => u.set_supply(on),
                _ => unreachable!(),
            }
        }
    }
    pub fn simulated_seconds(&self) -> f64 {
        self.domains.seconds
            + (self.now - self.domains.epoch) as f64 / self.domains.frequency.max(1) as f64
    }
    pub(crate) fn apply_domains(&mut self) {
        let seconds = self.simulated_seconds();
        let pll = self.components.iter().find_map(|c| match c {
            Component::Rcc(r) => Some(r.pll_ready(self.now)),
            _ => None,
        });
        if let Some(ready) = pll {
            for c in self.components.iter_mut() {
                if let Component::Pwr(p) = c {
                    p.set_pll_ready(ready);
                }
            }
        }
        let frequency = self
            .components
            .iter()
            .find_map(|c| match c {
                Component::Rcc(r) => Some(r.hclk_hz().max(1)),
                _ => None,
            })
            .unwrap_or(self.domains.frequency);
        if frequency != self.domains.frequency {
            self.domains.seconds = self.simulated_seconds();
            self.domains.epoch = self.now;
            for part in &mut self.board.parts {
                part.model
                    .clock_change(self.now, self.domains.frequency, frequency);
            }
            self.domains.frequency = frequency;
        }
        for c in self.components.iter_mut() {
            match c {
                Component::Iwdg(w) => w.set_time(self.now, seconds, frequency),
                Component::RtcU5(r) => r.set_time(self.now, seconds, frequency),
                Component::Rtc(r) => r.set_time(self.now, seconds, frequency),
                _ => {}
            }
        }
        let mut updates = vec![];
        for (rcc, target, b) in &self.domains.clocks {
            let Component::Rcc(r) = &self.components[rcc.0] else {
                unreachable!()
            };
            // ADC123 share ADCRST; the common block accepts writes with any ADC clock.
            let common = matches!(self.components[target.0], Component::AdcF4Common(_));
            let on = if common {
                (8..=10).any(|bit| r.gate(b.enable, bit))
            } else {
                r.gate(b.enable, b.bit)
            };
            let reset_bit = if common || matches!(self.components[target.0], Component::AdcF4(_)) {
                8
            } else {
                b.bit
            };
            let backup = matches!(
                self.components[target.0],
                Component::RtcU5(_) | Component::Tamp(_)
            );
            let reset = !backup && r.in_reset(b.enable, reset_bit);
            let bus = r.pclk_div(u32::from(b.bus));
            let kernel = b.kernel.as_ref().map(|k| {
                k.sources
                    .get(r.selection(k.offset, k.shift, k.width) as usize)
                    .map_or(0.0, |s| r.source_hz(*s))
            });
            let ratio = kernel.map_or(bus as f64, |hz| {
                if hz > 0.0 {
                    r.hclk_hz() as f64 / hz
                } else {
                    0.0
                }
            });
            updates.push((
                *target,
                on,
                reset,
                r.pll_ready(self.now),
                r.timer_div(b.bus),
                bus,
                ratio,
                kernel.map(|_| ratio),
                r.source_hz(crate::ip::rcc::ClockSource::Hsi) > 0.0,
            ));
        }
        for c in self.components.iter_mut() {
            if let Some(f) = c.flash_mut() {
                f.set_time(self.now, seconds, frequency);
            }
        }
        for (id, on, reset, pll_ready, timer_div, bus, ratio, kernel, hsi_on) in updates {
            if reset && !self.domains.held[id.0] {
                self.reset_instance(id).expect("validated component");
            }
            if !matches!(
                self.components[id.0],
                Component::RtcU5(_) | Component::Tamp(_)
            ) {
                self.domains.held[id.0] = reset;
            }
            self.domains.enabled[id.0] = on && !reset;
            let limited = match &self.components[id.0] {
                Component::SpiV1(s) => s.clock_transition_limited(on && !reset, bus),
                Component::SpiV2(s) => s.clock_transition_limited(on && !reset, bus, kernel),
                Component::UsartV2(u) => u.clock_transition_limited(on && !reset, bus, kernel),
                Component::Usart(u) => {
                    u.clock_transition_limited(on && !reset, ratio.max(1.0) as u32)
                }
                _ => false,
            };
            if limited {
                self.soft_warnings.record(
                    self.now,
                    crate::diagnostics::WarningSource::Component(id),
                    crate::diagnostics::SoftWarningKind::LegacySerialClockTransition,
                );
            }
            match &mut self.components[id.0] {
                Component::Eth(m) => m.set_clock(on && !reset, self.domains.frequency, self.now),
                Component::OtgFs(m) => {
                    m.set_clock(on && !reset);
                    m.set_kernel(kernel.is_none_or(|k| k > 0.0));
                }
                Component::AesU5(m) => m.set_clock(on && !reset),
                Component::HashU5(m) => m.set_clock(on && !reset),
                Component::Crc(m) => m.set_clock(on && !reset),
                Component::Rng(m) => m.set_clock_domain(on && !reset, pll_ready),
                Component::System(m) => m.set_clock(on && !reset, hsi_on),
                Component::Timer(t) => t.set_clock(on && !reset, timer_div, self.now),
                Component::AdcF4Common(c) => c.clock_disabled = !on || reset,
                Component::AdcF4(a) => a.set_clock(on && !reset, bus, self.now),
                Component::Adc(a) => a.set_clock_domain(on && !reset, bus as f64, ratio),
                Component::Dma2d(m) => m.set_clock(on && !reset),
                Component::DmaF4(d) => d.set_clock(on && !reset),
                Component::Gpdma(d) => d.set_clock(on && !reset),
                Component::Dac(d) => d.set_clock(on && !reset),
                Component::Usart(u) => u.set_clock(on && !reset, ratio.max(1.0) as u32, self.now),
                Component::Lptim(t) => t.set_clock(on && !reset, ratio, self.now),
                Component::FdCan(c) => c.set_clock(on && !reset, bus, kernel, self.now),
                Component::BxCan(c) => c.set_clock(on && !reset, bus, self.now),
                Component::Wwdg(w) => w.set_clock(on && !reset, bus, self.now),
                Component::SpiV1(s) => s.set_clock(on && !reset, bus),
                Component::SpiV2(s) => s.set_clock(on && !reset, bus, kernel, self.now),
                Component::I2cV1(m) => m.set_clock(on && !reset, bus, self.now),
                Component::I2c(m) => {
                    if m.clock_transition_limited(on && !reset, bus, kernel) {
                        self.soft_warnings.record(
                            self.now,
                            crate::diagnostics::WarningSource::Component(id),
                            crate::diagnostics::SoftWarningKind::ClockPhaseApproximation,
                        );
                    }
                    m.set_clock_at(on && !reset, bus, kernel, self.now);
                }
                Component::UsartV2(m) => m.set_clock(on && !reset, bus, kernel, self.now),
                _ => {}
            }
            self.effects(id, Effects::default());
        }
        self.refresh_supplies();
        let mut rtc_updates = vec![];
        for &(rcc, pwr, rtc) in &self.domains.rtc {
            let Component::Rcc(r) = &self.components[rcc.0] else {
                unreachable!()
            };
            let (hz, reset) = r.rtc_clock(self.now);
            let Component::Pwr(p) = &self.components[pwr.0] else {
                unreachable!()
            };
            rtc_updates.push((
                rtc,
                hz,
                reset,
                if r.params.u5 {
                    p.bit(0x28, 0)
                } else {
                    p.bit(0, 8)
                },
            ));
        }
        for (id, hz, reset, dbp) in rtc_updates {
            if reset && !self.domains.held[id.0] {
                self.reset_instance(id).expect("validated RTC");
            }
            self.domains.held[id.0] = reset;
            match &mut self.components[id.0] {
                Component::Rtc(r) => {
                    r.set_supply(dbp);
                    r.set_clock(hz > 0.0 && !reset, hz, seconds);
                }
                Component::RtcU5(r) => {
                    r.set_supply(dbp);
                    r.set_clock(hz > 0.0 && !reset, hz, seconds);
                }
                Component::Tamp(t) => t.set_supply(dbp),
                _ => unreachable!(),
            }
            self.refresh_irqs(id);
        }
        for (src, dst, b) in &self.domains.ti_clocks {
            let Component::Rcc(r) = &self.components[src.0] else {
                unreachable!()
            };
            let hz = r.source_hz(b.source);
            let num = r.hclk_hz() * 1_000_000;
            let den = (hz * 2_000_000.0).round() as u64;
            if let Component::Timer(t) = &mut self.components[dst.0] {
                t.set_ti1_source(
                    b.selection,
                    if den == 0 { 0 } else { num },
                    den.max(1),
                    b.gate,
                    self.now,
                );
            }
        }
    }
}
