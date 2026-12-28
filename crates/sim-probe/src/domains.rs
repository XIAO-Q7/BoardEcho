//! Chip-owned clock distribution and reset lines. Models do not borrow each other.
use crate::{component::*, ip::component::Component, Machine};
impl Machine {
    pub fn system_reset(&mut self) {
        self.system_reset_cause(ResetCause::Software);
    }
    pub fn system_reset_cause(&mut self, cause: ResetCause) {
        self.reset_request = None;
        self.dma_bus.reset();
        self.posted_until = 0;
        self.xip_dirty = self.ospi.is_some();
        self.deep_sleep = None;
        self.flash_due = false;
        self.ram_clear = 0;
        self.sram_wp = 0;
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
                Component::System(s) if cause == ResetCause::Standby => {
                    use crate::component::Resettable;
                    s.reset(self.now);
                    s.woke(true);
                }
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
    pub(crate) fn begin_deep_sleep(&mut self) -> bool {
        if self.deep_sleep.is_some() {
            return true;
        }
        self.deep_sleep = self.components.iter().find_map(|c| match c {
            Component::System(s) => s.h5_power(),
            _ => None,
        });
        if self.deep_sleep.is_none() {
            return false;
        }
        self.apply_domains();
        true
    }
    pub(crate) fn leave_stop(&mut self) {
        self.deep_sleep = None;
        for c in self.components.iter_mut() {
            match c {
                Component::Rcc(r) => r.leave_stop(self.now),
                Component::System(p) => p.woke(false),
                _ => (),
            }
        }
        self.apply_domains();
    }
    pub(crate) fn sync_adcs(&mut self, id: ComponentId) {
        if let Some([common, a, b]) = self.domains.adc_pair {
            if id == common {
                let Component::AdcCommon(c) = &self.components[id.0] else {
                    unreachable!()
                };
                let ccr = c.ccr;
                for member in [a, b] {
                    let Component::Adc(adc) = &mut self.components[member.0] else {
                        unreachable!()
                    };
                    adc.set_common(ccr);
                }
            } else if id == a || id == b {
                let Component::Adc(adc) = &self.components[id.0] else {
                    unreachable!()
                };
                let data = adc.state();
                let Component::AdcCommon(c) = &mut self.components[common.0] else {
                    unreachable!()
                };
                c.data[usize::from(id == b)] = data;
            }
        }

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
            let qos = matches!(self.components[syscfg.0], Component::H5Control(_));
            path.selected = if qos {
                self.components[syscfg.0].peek(0x100, a).unwrap_or(0) & 0xe00000 == 0x800000
            } else {
                self.components[syscfg.0].peek(4, a).unwrap_or(0) & (1 << 23) != 0
            };
            if let Some(rcc) = rcc {
                let Component::Rcc(r) = &self.components[rcc.0] else {
                    unreachable!()
                };
                let (en, tx, rx) = if qos { (0x88, 20, 21) } else { (0x30, 26, 27) };
                path.tx_clock = r.gate(en, tx);
                path.rx_clock = r.gate(en, rx);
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
        let usb_supply = self
            .components
            .iter()
            .any(|c| matches!(c,Component::System(s) if s.usb_supply()));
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
            let on = on
                && (self.deep_sleep.is_none()
                    || backup
                    || matches!(self.components[target.0], Component::Gpio(_))
                    || (matches!(self.components[target.0], Component::Lptim(_))
                        && b.kernel.as_ref().is_some_and(|k| {
                            matches!(
                                k.sources
                                    .get(r.selection(k.offset, k.shift, k.width) as usize),
                                Some(
                                    crate::ip::rcc::ClockSource::Lse
                                        | crate::ip::rcc::ClockSource::Lsi
                                )
                            )
                        })));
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
        let (hs48, lse) = self
            .components
            .iter()
            .find_map(|c| {
                if let Component::Rcc(r) = c {
                    use crate::ip::rcc::ClockSource::*;
                    Some((r.source_hz(Hsi48) > 0., r.source_hz(Lse) as u64))
                } else {
                    None
                }
            })
            .unwrap_or_default();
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
                Component::Cordic(m) => m.set_clock(on && !reset, self.now),
                Component::Fmac(m) => m.set_clock(on && !reset, self.now),
                Component::Rng(m) if kernel.is_some() => {
                    m.set_kernel(on && !reset, ratio, self.now)
                }
                Component::Rng(m) => m.set_clock_domain(on && !reset, pll_ready),
                Component::H5Control(c) => {
                    c.clock(on && !reset, frequency, bus, hsi_on, hs48, lse, self.now)
                }
                Component::OctoSpi(x) => x.clock(on && !reset, ratio, self.now),
                Component::UsbDrd(u) => u.clock(on && !reset, kernel, frequency, usb_supply),
                Component::System(m) => m.set_clock(on && !reset, hsi_on),
                Component::Timer(t) => t.set_clock(on && !reset, timer_div, self.now),
                Component::AdcCommon(c) => c.clock_disabled = !on || reset,
                Component::AdcF4Common(c) => c.clock_disabled = !on || reset,
                Component::AdcF4(a) => a.set_clock(on && !reset, bus, self.now),
                Component::Adc(a) => a.clock_at(on && !reset, bus as f64, ratio, self.now),
                Component::Dma2d(m) => m.set_clock(on && !reset),
                Component::DmaF4(d) => d.set_clock(on && !reset),
                Component::Gpdma(d) => d.set_clock(on && !reset),
                Component::Dac(d) => d.clock_at(on && !reset, self.now),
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
            let dbp = match &self.components[pwr.0] {
                Component::System(s) => s.backup_write(),
                Component::Pwr(p) if r.params.layout == crate::ip::rcc::Layout::U5 => {
                    p.bit(0x28, 0)
                }
                Component::Pwr(p) => p.bit(0, 8),
                _ => unreachable!(),
            };
            if r.params.layout == crate::ip::rcc::Layout::H5 {
                let Component::Rcc(r) = &mut self.components[rcc.0] else {
                    unreachable!()
                };
                r.backup_unlocked = dbp;
            }
            rtc_updates.push((rtc, hz, reset, dbp));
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
