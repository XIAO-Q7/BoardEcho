//! Advance peripheral clocks and find the next observable event.
use super::super::system::{I2C_GATE, SPI_GATE};
use super::super::{gp_spi, mcpwm};
use super::{Devices, AUDIO_RX, AUDIO_TIMED, TW_ON, TW_RX, TW_TIMED};
use icicle_vm::cpu::mem::Mmu;

/// Native bus edge after the drive phase but before target data is sampled.
#[derive(Clone, Copy)]
pub(in crate::chip::esp32s3) struct BusSample {
    spi: [bool; 2],
    i2c: [bool; 2],
}
#[derive(Clone, Copy)]
pub(in crate::chip::esp32s3) struct TxBurst {
    pub window: super::gdma::TxWindow,
    port: usize,
    deadline: u64,
}

impl Devices {
    pub(in crate::chip::esp32s3) fn cache_uart_inputs(&mut self) {
        self.spi_private = self.private_spi_routes();
        self.spi_fast_targets = std::array::from_fn(|i| {
            if !self.spi_private[i] {
                return None;
            }
            let (sck, mosi) = self.pads.spi_fast_pads(i)?;
            self.board.as_deref()?.fast_spi_display_target(sck, mosi)
        });
        self.uart_static = self.static_uart_routes();
        self.uart_pending = self.pending_uarts();
    }
    pub(super) fn static_uart_routes(&self) -> [Option<Option<bool>>; 3] {
        let pins = self.board.as_ref().map_or(0, |b| b.non_display_inputs());
        std::array::from_fn(|i| self.pads.static_uart(12 + 3 * i as u8, pins))
    }
    pub(in crate::chip::esp32s3) fn set_fast_spi(&mut self, enabled: bool) {
        self.spi_fast_enabled = enabled;
    }
    pub(in crate::chip::esp32s3) fn set_fast_spi_runtime_ok(&mut self, ok: bool) {
        self.spi_fast_runtime_ok = ok;
    }
    #[inline]
    fn spi_fast_active(&self) -> bool {
        self.spi_fast_enabled
            && self.spi_fast_runtime_ok
            && !self.pads.watching_irqs()
            && (self.spi_fast_targets[0].is_some() || self.spi_fast_targets[1].is_some())
    }
    pub(super) fn private_spi_routes(&self) -> [bool; 2] {
        let pins = self.board.as_ref().map_or(0, |b| b.non_display_inputs());
        std::array::from_fn(|i| self.pads.private_spi(i, pins))
    }

    // A gated UART cannot shift. A clocked UART with a static RX route only
    // needs service until its transmitter, receiver and input history settle.
    pub(super) fn pending_uarts(&self) -> u8 {
        (0..3).fold(0, |mask, i| {
            mask | (u8::from(
                self.uart_clocked(i)
                    && self.uart_static[i].is_none_or(|pin| !self.uart[i].idle_at(pin)),
            ) << i)
        })
    }
    // A clock switch changes elapsed time per round, not the retirement count.
    // Called once per machine round, including rounds with no retired instructions.
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn tick(&mut self, stalled: [bool; 2]) {
        self.advance(stalled, 1, |_, _| ())
    }
    pub(in crate::chip::esp32s3) fn advance(
        &mut self,
        stalled: [bool; 2],
        n: u64,
        observe: impl FnMut(&Self, u64),
    ) {
        self.advance_on_bus(stalled, n, None, observe);
    }
    pub(in crate::chip::esp32s3) fn advance_on_bus(
        &mut self,
        stalled: [bool; 2],
        n: u64,
        mem: Option<&mut Mmu>,
        observe: impl FnMut(&Self, u64),
    ) {
        self.advance_rounds(stalled, n, mem, observe);
    }
    pub(in crate::chip::esp32s3) fn advance_rounds(
        &mut self,
        stalled: [bool; 2],
        n: u64,
        mem: Option<&mut Mmu>,
        observe: impl FnMut(&Self, u64),
    ) -> u64 {
        if self.clock_ports & super::ULP_SLEEP_TIMED != 0 && self.rtc.sleeping() {
            let q = self.system.tree.delta() * n;
            self.system.tree.time += q;
            let tail = self.advance_p21(q, mem, true);
            self.input_changed = false;
            return tail;
        }
        let elapsed = self.system.tree.advance(n);
        self.advance_digital(stalled, elapsed, mem, observe);
        0
    }
    pub(in crate::chip::esp32s3) fn advance_digital(
        &mut self,
        stalled: [bool; 2],
        elapsed: super::super::clocks::Tick,
        mut mem: Option<&mut Mmu>,
        observe: impl FnMut(&Self, u64),
    ) {
        self.begin_digital();
        let q = elapsed.xtal48 as u64 / 4;
        let bus_active = !self.idle_bus();
        if bus_active && self.other_buses_idle() {
            // USB is the only bus owner. In particular there are no SPI
            // fractional clocks or DMA slots to advance on CPU-only rounds.
            while let Some(at) = self.usb.next_edge().filter(|&t| t <= self.system.tree.time) {
                self.usb_edge(at);
            }
        } else if bus_active
            && self.only_spi_usb()
            && self.board.as_ref().and_then(|b| b.deadline()).is_none()
            && self.dma_distance().is_none()
        {
            // No other owner has fractional clocks to maintain. Avoid building
            // the general arbiter's deadline set if no shifter edge is due.
            let distances = [self.spi_distance(0), self.spi_distance(1)];
            if distances.iter().flatten().any(|&d| d <= q) {
                self.advance_buses::<false>(q, mem.as_deref_mut(), observe, 0);
            } else {
                for (spi, d) in self.gp_spi.iter_mut().zip(distances) {
                    if d.is_some() {
                        spi.elapse(q);
                    }
                }
                while let Some(at) = self.usb.next_edge().filter(|&t| t <= self.system.tree.time) {
                    self.usb_edge(at);
                }
            }
        } else if bus_active {
            self.advance_buses::<false>(q, mem.as_deref_mut(), observe, 0);
        }
        self.advance_domains(stalled, elapsed, mem, bus_active, 0);
    }

    pub(in crate::chip::esp32s3) fn begin_digital(&mut self) {
        if self.legacy_sha_due {
            self.crypto.sha.tick();
            self.legacy_sha_due = false;
        }
    }
    pub(in crate::chip::esp32s3) fn advance_domains(
        &mut self,
        stalled: [bool; 2],
        elapsed: super::super::clocks::Tick,
        mem: Option<&mut Mmu>,
        bus_active: bool,
        attached_uart: u8,
    ) {
        let q = elapsed.xtal48 as u64 / 4;
        if self.clock_ports & super::ULP_SLEEP_TIMED != 0 {
            self.advance_p21(q, mem, false);
        } else {
            self.rtc.tick(q);
        }
        self.entropy.tick(
            q,
            elapsed.apb48 as u64,
            self.rtc.clk(),
            self.system.clk[0] & !self.system.rst[0] & (1 << 28) == 0,
            self.analog.sar_ref(),
        );
        self.analog.tick(q, self.rtc.pll_power());
        for (i, g) in self.groups.iter_mut().enumerate() {
            if self.system.clk[0] & !self.system.rst[0] & (1 << (13 + i * 2)) != 0 {
                if let Some(reset) = g.tick(q, elapsed.apb48 as u64, self.rtc.clk()) {
                    self.rtc.pending.push(reset);
                }
            }
        }
        let watch_uart = self.clock_ports & (TW_RX | mcpwm::RX | AUDIO_RX | super::CAM_LISTEN) != 0;
        let before_tx = self.tx_levels();

        if self.clock_ports & super::UHCI_TIMED != 0 && self.uart_pending & self.uhci_listen == 0 {
            let i = self.uhci_listen.trailing_zeros() as usize;
            self.uhci.wire_tick(&mut self.uart[i], false, elapsed);
            self.refresh_uart_line(i);
            self.uhci_update();
        }
        if self.uart_pending & !attached_uart != 0 {
            let pins = self.uart_inputs();
            for (i, pin) in pins.into_iter().enumerate() {
                if self.uart_pending & !attached_uart & (1 << i) != 0 {
                    if self.uhci_listen & (1 << i) != 0 && self.system.clocked(8) {
                        let rx = self.uart[i].receiving();
                        self.uart[i].tick(pin, elapsed);
                        self.uhci.wire_tick(&mut self.uart[i], rx, elapsed);
                        self.uhci_update();
                    } else {
                        self.uart[i].tick(pin, elapsed);
                    }
                    self.refresh_uart_line(i);
                    if self.uart_static[i].is_some() && self.uart[i].idle_at(pin) {
                        self.uart_pending &= !(1 << i);
                    }
                }
            }
        }
        if self.clock_ports & super::UHCI_TIMED != 0 {
            self.uhci_service()
        }
        let changed_uart = before_tx != self.tx_levels();
        if (bus_active && self.clock_ports & super::USB_SERIAL_TIMED == 0
            || watch_uart
            || bus_active && !self.other_buses_idle())
            && (self.input_changed || changed_uart || !self.only_spi_usb())
            && (!watch_uart
                || changed_uart
                || self.clock_ports
                    & if self.clock_ports & (TW_RX | mcpwm::RX) != 0 {
                        3
                    } else {
                        1
                    }
                    != 0
                || self.rmt.ticking()
                || self.board.is_some())
        {
            self.refresh_lines(self.system.tree.time);
        }
        self.input_changed = false;
        if self.pads.watching_irqs() {
            self.pads.sample_irqs(&self.signals());
        }
        if self.system.clk[0] & !self.system.rst[0] & (1 << 29) == 0 {
            return;
        }
        self.timer.advance(elapsed.system_ticks, stalled);
    }

    fn spi_distance(&self, i: usize) -> Option<u64> {
        self.gp_spi[i]
            .distance()
            .filter(|_| self.system.clocked(SPI_GATE[i]))
    }
    fn i2c_distance(&self, i: usize) -> Option<u64> {
        self.i2c[i]
            .distance()
            .filter(|_| self.system.clocked(I2C_GATE[i]))
    }
    fn dma_distance(&self) -> Option<u64> {
        if self.system.gdma_clocked() {
            self.gdma.distance()
        } else {
            None
        }
    }
    fn rmt_distance(&self, now: u64) -> Option<u64> {
        if self.board.is_none() && !self.rmt.ticking() {
            return None;
        }
        let r = if self.rmt.ticking() && self.system.clocked(9) {
            self.rmt.distance(self.system.tree.apb_period())
        } else {
            None
        };
        r.into_iter()
            .chain(
                self.board
                    .as_ref()
                    .and_then(|b| b.deadline())
                    .map(|d| d.saturating_sub(now)),
            )
            .min()
    }
    fn p8_distance(&self, now: u64) -> Option<u64> {
        let gates = self.system.clk[0] & !self.system.rst[0];
        if gates & 0xc00 == 0 {
            return None;
        }
        let ledc = if gates & 0x800 != 0 && self.ledc.ticking() {
            self.ledc
                .distance(now, self.system.tree.apb_period(), self.rtc.clk())
        } else {
            None
        };
        ledc.into_iter().chain(self.pcnt.distance()).min()
    }
    fn adc_distance(&self) -> Option<u64> {
        if self.clock_ports & super::ADC_TIMED == 0 {
            None
        } else {
            #[cfg(test)]
            super::super::p8_idle_controls::work(39);
            self.adc.distance(&self.entropy, self.adc_env())
        }
    }
    fn audio_distance(&self, now: u64) -> Option<u64> {
        if self.clock_ports & AUDIO_TIMED == 0 {
            None
        } else {
            self.audio_due.into_iter().flatten().min().map(|q| q - now)
        }
    }
    fn pwm_distance(&self, now: u64) -> Option<u64> {
        if self.clock_ports & mcpwm::TIMED == 0 {
            return None;
        }
        #[cfg(test)]
        for (i, d) in self.pwm_ports.due.iter().enumerate() {
            if d.is_some() {
                super::super::p8_idle_controls::work(7 + 4 * i);
            }
        }
        self.pwm_ports
            .due
            .into_iter()
            .flatten()
            .min()
            .map(|q| q - now)
    }
    fn tw_distance(&self, now: u64) -> Option<u64> {
        if self.clock_ports & TW_TIMED == 0 {
            None
        } else {
            self.twai.distance(now, self.system.tree.apb_period())
        }
    }
    #[inline]
    pub(in crate::chip::esp32s3) fn idle_bus(&self) -> bool {
        self.clock_ports
            & (3 | TW_TIMED
                | mcpwm::TIMED
                | AUDIO_TIMED
                | super::TOUCH_TIMED
                | super::ADC_TIMED
                | super::USB_SERIAL_TIMED
                | super::USB_OTG_TIMED
                | super::SDMMC_TIMED
                | super::LCD_CAM_TIMED
                | super::HMAC_DS_TIMED
                | super::CRYPTO_TIMED)
            == 0
            && !self.rmt.ticking()
            && self.board.is_none()
    }
    #[inline]
    pub(super) fn other_buses_idle(&self) -> bool {
        self.clock_ports
            & (3 | TW_TIMED
                | mcpwm::TIMED
                | AUDIO_TIMED
                | super::TOUCH_TIMED
                | super::ADC_TIMED
                | super::USB_OTG_TIMED
                | super::SDMMC_TIMED
                | super::LCD_CAM_TIMED
                | super::HMAC_DS_TIMED
                | super::CRYPTO_TIMED)
            == 0
            && !self.rmt.ticking()
            && self.board.is_none()
    }
    /// clock_ports summarizes independent timed controllers on every write
    /// and service transition. The low two bits also include *idle* matrix
    /// drivers and GDMA routes, so check their actual clock owners separately.
    #[inline]
    pub(super) fn only_spi_usb(&self) -> bool {
        self.clock_ports
            & (TW_TIMED
                | TW_RX
                | mcpwm::TIMED
                | mcpwm::RX
                | AUDIO_TIMED
                | AUDIO_RX
                | super::CAM_LISTEN
                | super::TOUCH_TIMED
                | super::ADC_TIMED
                | super::USB_OTG_TIMED
                | super::SDMMC_TIMED
                | super::LCD_CAM_TIMED
                | super::HMAC_DS_TIMED
                | super::CRYPTO_TIMED
                | super::UHCI_TIMED
                | super::ULP_SLEEP_TIMED)
            == 0
            && !self.rmt.ticking()
            && !self.slow_bus_config
    }
    // These config bits change through MMIO or peripheral reset, never as
    // counters elapse. Keep gated consumers conservatively in the general path.
    pub(super) fn slow_bus_configured(&self) -> bool {
        self.pcnt.listening() || self.ledc.source() != 0 || self.i2c.iter().any(|c| c.clocked())
    }
    fn usb_distance(&self, now: u64) -> Option<u64> {
        if self.clock_ports & super::USB_SERIAL_TIMED == 0 {
            return None;
        }
        #[cfg(test)]
        super::super::p8_idle_controls::work(44);
        self.usb.next_edge().map(|q| q - now)
    }
    /// Capture timestamps are public JS integers. Quiet runs must leave the
    /// first unrepresentable frame to normal arbitration for an explicit stop.
    fn usb_run_distance(&self) -> Option<u64> {
        let now = self.system.tree.time;
        self.usb_distance(now)
            .map(|d| d.min((super::super::usb_serial_jtag::SAFE + 1).saturating_sub(now)))
    }
    pub(in crate::chip::esp32s3) fn usb_time_exhausted(&self) -> bool {
        self.clock_ports & (super::USB_SERIAL_TIMED | super::USB_OTG_TIMED) != 0
            && self.system.tree.time
                > super::super::usb_serial_jtag::SAFE - self.system.tree.delta()
    }
    fn usb_edge(&mut self, now: u64) {
        #[cfg(test)]
        super::super::p8_idle_controls::work(45);
        self.usb.edge(now);
        self.usb_irq = self.usb.irq();
    }
    pub(in crate::chip::esp32s3) fn bus_distance(&self) -> Option<u64> {
        self.bus_bound(false, None)
    }
    fn bus_bound(&self, batch_spi: bool, burst: Option<TxBurst>) -> Option<u64> {
        // USB is the only autonomous bus on many otherwise idle boards.
        // Its next frame does not require querying the other controllers.
        if self.other_buses_idle() {
            return self.usb_run_distance();
        }
        if self.only_spi_usb() {
            let spi = (0..2).filter_map(|i| {
                if let Some(b) = burst.filter(|b| b.port == i) {
                    Some(b.deadline)
                } else if batch_spi && self.spi_private[i] && self.system.clocked(SPI_GATE[i]) {
                    // This extends the CPU grant, not the shifter's step. All
                    // other deadlines below and the actual delivery guards in
                    // advance_buses still apply, including sub-byte cuts.
                    if self.spi_fast_targets[i].is_some() && self.spi_fast_active() {
                        if let Some(done) = self.gp_spi[i].display_tx_deadline() {
                            return Some(done);
                        }
                    }
                    self.gp_spi[i].byte_boundary(if self.gp_spi[i].dma_enabled() {
                        1
                    } else {
                        u32::MAX
                    })
                } else {
                    self.spi_distance(i)
                }
            });
            return spi
                .chain(self.usb_run_distance())
                .chain(if burst.is_none() {
                    self.dma_distance()
                } else {
                    None
                })
                .chain(
                    self.board
                        .as_ref()
                        .and_then(|b| b.deadline())
                        .map(|t| t.saturating_sub(self.system.tree.time)),
                )
                .min();
        }
        (0..2)
            .flat_map(|i| [self.spi_distance(i), self.i2c_distance(i)])
            .flatten()
            .chain(self.rmt_distance(self.system.tree.time))
            .chain(self.tw_distance(self.system.tree.time))
            .chain(self.pwm_distance(self.system.tree.time))
            .chain(self.audio_distance(self.system.tree.time))
            .chain(self.usb_run_distance())
            .chain(self.adc_distance())
            .chain(self.touch_distance(self.system.tree.time))
            .chain(self.lcd_distance(self.system.tree.time))
            .chain(self.sd_distance())
            .chain(self.otg_distance())
            .chain(self.crypto_distance())
            .chain(self.hmac_ds_distance())
            .chain(self.p8_distance(self.system.tree.time))
            .chain(self.dma_distance())
            .min()
    }
    // A private PIO grant can start or end inside a byte. In mode 0 only
    // SCK changes at drive and only MOSI can change at sample. Keep both
    // observation points at their real timestamp, including for commands
    // and diagnostic-producing data that cannot use whole-byte delivery.
    fn display_edge(
        &mut self,
        i: usize,
        target: super::super::p1_board::S3FastSpiTarget,
        step: u64,
        now: u64,
        observe: &mut impl FnMut(&Self, u64),
    ) {
        self.gp_spi[i].elapse(step);
        self.gp_spi[i].drive_edge();
        let (clk, old) = self.gp_spi[i].tx_pins();
        self.board
            .as_mut()
            .expect("private display")
            .spi_edge(target, true, clk, now);
        observe(self, now);
        // private_tx_edge excludes both RX and the input delay pipeline.
        self.gp_spi[i].sample_edge(crate::fabric::digital::Level::Floating);
        let (_, mosi) = self.gp_spi[i].tx_pins();
        if old != mosi {
            self.board
                .as_mut()
                .expect("private display")
                .spi_edge(target, false, mosi, now);
        }
        observe(self, now);
    }

    pub(in crate::chip::esp32s3) fn advance_buses<const PAUSE: bool>(
        &mut self,
        mut q: u64,
        mut mem: Option<&mut Mmu>,
        mut observe: impl FnMut(&Self, u64),
        preceding: u64,
    ) -> Option<BusSample> {
        let total = preceding + q;
        loop {
            if !PAUSE && self.spi_fast_active() && self.only_spi_usb() {
                let safe_cap = q.saturating_sub(self.system.tree.delta());
                if safe_cap > 0 {
                    let mut fast_done = false;
                    for i in 0..2 {
                        let Some(target) = self.spi_fast_targets[i] else {
                            continue;
                        };
                        if !self.spi_private[i] || !self.system.clocked(SPI_GATE[i]) {
                            continue;
                        }
                        let start_now = self.system.tree.time - q;
                        let other_spi = self.spi_distance(i ^ 1);
                        let dma = self.dma_distance();
                        let usb = self.usb_distance(start_now);
                        let board_dl = self
                            .board
                            .as_ref()
                            .and_then(|b| b.deadline())
                            .map(|d| d.saturating_sub(start_now));
                        let cap = [other_spi, dma, usb, board_dl]
                            .into_iter()
                            .flatten()
                            .fold(safe_cap, |acc, d| acc.min(d));
                        let batch = self.gp_spi[i].fast_tx_ready(cap).filter(|info| {
                            self.board.as_deref().is_some_and(|b| {
                                b.can_fast_spi(
                                    target,
                                    info.idle_sck,
                                    start_now + info.first_rise,
                                    info.bit_period,
                                )
                            })
                        });
                        let Some(info) = batch else {
                            // USB must win a tie; defer any shared work to the arbiter.
                            if let Some(step) = self.gp_spi[i].private_tx_edge().filter(|&d| {
                                d > 0
                                    && d <= cap
                                    && usb.is_none_or(|u| d < u)
                                    && self.board.is_some()
                                    && board_dl.is_none()
                                    && !self.input_changed
                                    && !self.gdma.active()
                                    && dma.is_none()
                                    && self.gp_spi[i ^ 1].idle_pio()
                            }) {
                                self.display_edge(i, target, step, start_now + step, &mut observe);
                                q -= step;
                                fast_done = true;
                                break;
                            }
                            continue;
                        };
                        let first = start_now + info.first_rise;
                        let dur = info.duration;
                        if other_spi.is_some() {
                            self.gp_spi[i ^ 1].elapse(dur);
                        }
                        let mut buf = std::mem::take(&mut self.spi_fast_buf);
                        let (final_sck, final_mosi) =
                            self.gp_spi[i].fast_step_data_out(info, &mut buf);
                        q -= dur;
                        let end_now = self.system.tree.time - q;
                        if let Some(board) = self.board.as_deref_mut() {
                            let delivered = board.deliver_fast_spi(
                                target,
                                &buf,
                                first,
                                info.bit_period,
                                info.byte_period,
                                final_sck,
                                final_mosi,
                            );
                            debug_assert!(delivered);
                        }
                        buf.clear();
                        self.spi_fast_buf = buf;
                        self.spi_handshakes();
                        self.refresh_lines(end_now);
                        fast_done = true;
                        break;
                    }
                    if fast_done {
                        if q == 0 && self.bus_distance() != Some(0) {
                            break;
                        }
                        continue;
                    }
                }
            }
            let spi = [self.spi_distance(0), self.spi_distance(1)];
            #[cfg(test)]
            super::gp_spi_tests::GENERAL.with(|n| n.set(n.get() + 1));
            let i2c = [self.i2c_distance(0), self.i2c_distance(1)];
            let dma = self.dma_distance();
            let tw = self.tw_distance(self.system.tree.time - q);
            let pwm = self.pwm_distance(self.system.tree.time - q);
            let audio = self.audio_distance(self.system.tree.time - q);
            let adc = self.adc_distance();
            let touch = self.touch_distance(self.system.tree.time - q);
            let lcd = self.lcd_distance(self.system.tree.time - q);
            let sd = self.sd_distance();
            let otg = self.otg_distance();
            let crypto = self.crypto_distance();
            let private = self.hmac_ds_distance();
            let usb = self.usb_distance(self.system.tree.time - q);
            let other = spi
                .into_iter()
                .chain(i2c)
                .flatten()
                .chain(audio)
                .chain(adc)
                .chain(touch)
                .chain(lcd)
                .chain(sd)
                .chain(otg)
                .chain(crypto)
                .chain(private)
                .chain(pwm)
                .chain(tw)
                .chain(dma)
                .chain(self.rmt_distance(self.system.tree.time - q))
                .chain(self.p8_distance(self.system.tree.time - q))
                .min();
            // Idle masters also keep fractional phase until their next command.
            let next = other.into_iter().chain(usb).min();
            let step = next.unwrap_or(q).min(q);
            for (i, c) in self.i2c.iter_mut().enumerate() {
                if c.clocked() && self.system.clocked(I2C_GATE[i]) {
                    c.elapse(step);
                }
            }
            let collision =
                sd == Some(step) && dma == Some(step) && self.sdmmc.grant_distance() == Some(step);
            let sd_wins = collision && self.sdmmc_priority;
            let otg_contends = otg == Some(step)
                && self.usb_otg.grant_due(step)
                && (dma == Some(step)
                    || sd == Some(step) && self.sdmmc.grant_distance() == Some(step));
            let otg_wins = otg_contends && self.usb_otg.arbitrate(true);
            if collision && !otg_wins {
                self.sdmmc_priority = !sd_wins
            } else if !otg_wins
                && sd.is_some()
                && (dma == Some(step) || self.sdmmc.grant_distance() == Some(step))
            {
                self.sdmmc_priority = false
            }
            if sd_wins || otg_wins && dma == Some(step) {
                self.gdma.defer_beat()
            } else if dma.is_some() && step != 0 {
                let mem = mem
                    .as_deref_mut()
                    .expect("active GDMA requires the shared SRAM bus");
                let ready = [self.psram_ready(false), self.psram_ready(true)];
                let bounds = self.psram_bounds();
                self.gdma.elapse(
                    step,
                    super::super::gdma_bus::Memory {
                        mem,
                        pms: &mut self.pms,
                        cache: &mut self.cache,
                        chip: self.flash.as_mut().and_then(|f| {
                            Some((f.psram.as_deref_mut()?, bounds.region(&f.sram_ace)))
                        }),
                        ready,
                        now: self.system.tree.time - (q - step),
                    },
                );
                self.spi_handshakes();
            }
            if dma == Some(step) && self.gdma.uhci_routed() {
                if self.uhci_listen != 0 {
                    self.uhci_update()
                }
                self.clock_ports = self.configured_ports();
            }
            if private.is_some() {
                self.hmac_ds_advance(step);
            }
            if crypto.is_some() || self.crypto_stream && dma == Some(step) {
                self.crypto_advance(step);
            } else if dma == Some(step) && self.gdma.crypto_routes() {
                // RX writeback can retire after DONE/EXIT withdrew the crypto request.
                self.clock_ports = self.configured_ports();
            }
            if self.rmt.ticking() && self.system.clocked(9) {
                self.rmt.elapse(step, self.system.tree.apb_period());
            }
            if self.system.clocked(10) && self.pcnt.distance().is_some() {
                self.pcnt.advance(step);
            }
            if self.system.clocked(11) && self.ledc.ticking() {
                self.ledc.advance(
                    self.system.tree.time - q,
                    step,
                    self.system.tree.apb_period(),
                    self.rtc.clk(),
                );
            }
            let mut due = [false; 2];
            for (i, due) in due.iter_mut().enumerate() {
                if let Some(d) = spi[i] {
                    self.gp_spi[i].elapse(step);
                    *due = d == step;
                    if *due {
                        self.gp_spi[i].drive_edge();
                    }
                }
            }
            if tw.is_some() {
                self.twai.elapse(step)
            }
            if adc.is_some() {
                let env = self.adc_env();
                let irq = self.adc.elapse(step, &self.entropy, env);
                self.rtc.latch_adc(irq);
                if adc == Some(step) || dma == Some(step) {
                    if self.system.gdma_clocked() {
                        self.adc.service(&mut self.gdma);
                    }
                    self.adc_summary();
                }
            }
            if adc.is_none() && dma == Some(step) && self.clock_ports & super::ADC_EXPORT != 0 {
                self.adc.service(&mut self.gdma);
                self.adc_summary();
            }
            if touch == Some(step) {
                let elapsed = total - (q - step);
                self.touch_edge(
                    self.system.tree.time - (q - step),
                    ((self.rtc.phase + 17 * (elapsed % 60000)) % 60000) as u32,
                );
            }
            if otg.is_some() {
                self.otg_advance(step, mem.as_deref_mut(), otg_contends && !otg_wins)
            }
            if sd.is_some() {
                self.sd_advance(
                    step,
                    self.system.tree.time - (q - step),
                    mem.as_deref_mut(),
                    collision && !sd_wins || otg_wins,
                )
            }
            q -= step;
            if next != Some(step) {
                break;
            }
            let now = self.system.tree.time - q;
            if usb == Some(step) {
                self.usb_edge(now);
                if other != Some(step) {
                    if q == 0 {
                        break;
                    }
                    continue;
                }
            }
            if lcd == Some(step)
                || dma == Some(step) && self.gdma.lcd_routed() && self.system.lcd_cam_clocked()
            {
                self.lcd_service(now, lcd == Some(step))
            }
            if audio == Some(step) || dma == Some(step) && self.gdma.audio_routes() {
                self.audio_service(now);
                for i in 0..2 {
                    if self.audio_due[i] == Some(now) {
                        self.audio[i].event(i, now, self.system.tree.apb_period());
                    }
                }
                self.audio_summary(now);
            }
            if pwm == Some(step) {
                for i in 0..2 {
                    if self.pwm_ports.due[i] == Some(now) {
                        #[cfg(test)]
                        super::super::p8_idle_controls::work(8 + i * 4);
                        self.pwm[i].advance(now, self.system.tree.apb_period());
                        #[cfg(test)]
                        super::super::p8_idle_controls::work(9 + i * 4);
                        self.pwm_update(i);
                    }
                }
            }
            if tw == Some(step) {
                self.twai.drive(now, self.system.tree.apb_period());
                self.tw_work()
            }
            self.refresh_lines(now);
            if self.clock_ports & TW_TIMED != 0 {
                self.twai.sample(self.system.tree.apb_period());
                self.clock_ports =
                    (self.clock_ports & !TW_RX) | if self.twai.listening() { TW_RX } else { 0 };
                self.tw_work();
            }
            let signals = self.signals();
            self.pads.sample_irqs(&signals);
            observe(self, now);
            let sample = BusSample {
                spi: due,
                i2c: i2c.map(|d| d == Some(step)),
            };
            if PAUSE {
                debug_assert_eq!(q, 0);
                return Some(sample);
            }
            self.sample_bus(now, sample);
            observe(self, now);
            if q == 0 && self.bus_distance() != Some(0) {
                break;
            }
        }
        None
    }
    pub(in crate::chip::esp32s3) fn sample_bus(&mut self, now: u64, sample: BusSample) {
        let signals = self.signals();
        for (i, due) in sample.spi.into_iter().enumerate() {
            if due {
                let level = self.pads.input_level(gp_spi::MISO[i], &signals);
                self.gp_spi[i].sample_edge(level);
            }
        }
        for (i, due) in sample.i2c.into_iter().enumerate() {
            if due {
                self.i2c[i].event();
            }
        }
        self.spi_handshakes();
        self.refresh_lines(now);
        if self.pads.watching_irqs() {
            self.pads.sample_irqs(&self.signals());
        }
    }
    pub(in crate::chip::esp32s3) fn private_tx_burst(&self, mem: &Mmu) -> Option<TxBurst> {
        if !self.gdma.active() || !self.system.gdma_clocked() || !self.only_spi_usb() {
            return None;
        }
        for (port, spi) in self.gp_spi.iter().enumerate() {
            if !self.spi_private[port] || !self.system.clocked(SPI_GATE[port]) || !spi.tx_shifting()
            {
                continue;
            }
            let Some(w) = self.gdma.private_tx(port) else {
                continue;
            };
            if w.len != 0 {
                let a = u64::from(w.start);
                if (super::extmem::D..super::extmem::D + 0x2000000).contains(&a) {
                    let (target, pa) = self.cache.translate((a - super::extmem::D) as usize)?;
                    if target != super::extmem::Target::Psram
                        || !self.cache.mmu_powered()
                        || !self.psram_ready(false)
                        || !self.pms.edma.permits(port as u8, w.start, false)
                        || !self
                            .psram_bounds()
                            .region(&self.flash.as_ref()?.sram_ace)
                            .contains(pa, w.len as usize)
                    {
                        return None;
                    }
                } else {
                    let page = mem.get_physical(mem.get_physical_index(a)?).data();
                    let at = (a % mem.page_size()) as usize;
                    if !self.pms.dma_permits(port as u8, w.start, false)
                        || page.perm[at..at + w.len as usize]
                            .iter()
                            .any(|v| v & icicle_vm::cpu::mem::perm::READ == 0)
                    {
                        return None;
                    }
                }
            }
            let fifo = if w.handoffs != 0 {
                spi.byte_boundary(w.handoffs)?
            } else {
                0
            };
            let deadline = spi.byte_boundary(u32::MAX)?.min(fifo.max(w.slots));
            return Some(TxBurst {
                port,
                window: w,
                deadline,
            });
        }
        None
    }

    pub(in crate::chip::esp32s3) fn event_distance(&self, stalled: [bool; 2], n: u64) -> u64 {
        self.event_bound(stalled, n, false)
    }
    pub(in crate::chip::esp32s3) fn event_bound(
        &self,
        stalled: [bool; 2],
        n: u64,
        batch_spi: bool,
    ) -> u64 {
        self.event_bound_tx(stalled, n, batch_spi, None)
    }
    pub(in crate::chip::esp32s3) fn event_bound_tx(
        &self,
        stalled: [bool; 2],
        mut n: u64,
        batch_spi: bool,
        burst: Option<TxBurst>,
    ) -> u64 {
        #[cfg(test)]
        if self.clock_ports & super::UHCI_TIMED != 0 {
            super::super::p8_idle_controls::work(51);
        }
        if self.clock_ports & super::USB_OTG_TIMED != 0 && self.usb_otg.transfer_active()
            || self.clock_ports & (super::UHCI_TIMED | super::SDMMC_TIMED) != 0
            || self.input_changed
            // An armed descriptor waiting on a peripheral request does not
            // consume SRAM slots. The SPI/I2C/etc. deadline below still stops
            // strictly before the edge which can make that request ready.
            || burst.is_none() && self.system.gdma_clocked() && self.gdma.active() && self.gdma.distance().is_some()
        {
            return 1;
        }
        if self.clock_ports & super::ULP_SLEEP_TIMED != 0 {
            let q = self.system.tree.delta();
            if let Some(d) = self.p21_distance() {
                n = n.min(d.div_ceil(q));
            }
            if self.rtc.sleeping() {
                if let Some(d) = self.touch_distance(self.system.tree.time) {
                    n = n.min(d.div_ceil(q));
                }
                if let Some(d) = self.rtc.wdt.remaining() {
                    n = n.min(self.rtc.slow_quanta(d).div_ceil(q));
                }
                if let Some(d) = self.rtc.swd.remaining() {
                    n = n.min(d.div_ceil(q));
                }
                return n.max(1);
            }
        }
        let mut clock = self.system.tree;
        let one = clock.round();
        let q = clock.delta();
        // Both P1 targets are edge driven. Display timing guards are checked on
        // the next command; neither target schedules an autonomous transition.
        if let Some(d) = self.bus_bound(batch_spi, burst) {
            n = n.min(d.div_ceil(q));
        }
        if let Some(end) = self.flash.as_ref().and_then(|f| f.nor.deadline()) {
            n = n.min(end.saturating_sub(self.system.tree.time).div_ceil(q));
        }
        let apb = one.apb48 as u64;
        if self.legacy_sha_due {
            return 1;
        }
        let gates = self.system.clk[0] & !self.system.rst[0];
        if self.uart_pending != 0 {
            let uart_inputs = self.uart_inputs();
            for (i, pin) in uart_inputs.into_iter().enumerate() {
                if self.uart_pending & (1 << i) != 0 {
                    if let Some(d) = self.uart[i].next(pin, one) {
                        n = n.min(d)
                    }
                }
            }
        }
        if gates & (1 << 29) != 0 {
            if let Some(d) = self.timer.next(stalled) {
                n = n.min(self.system.tree.until_systicks(d))
            }
        }
        for d in [self.analog.next(), self.rtc.swd.remaining()]
            .into_iter()
            .flatten()
        {
            n = n.min(d.div_ceil(q))
        }
        if let Some(d) = self.rtc.wdt.remaining() {
            n = n.min((d * 60000 - self.rtc.phase).div_ceil(17 * q))
        }
        if self.rtc.slow_clock_update_pending() {
            n = n.min((60000 - self.rtc.phase).div_ceil(17 * q))
        }
        for (i, g) in self.groups.iter().enumerate() {
            if gates & (1 << (13 + i * 2)) != 0 {
                if let Some(d) = g.alarm_remaining(apb, q) {
                    n = n.min(d);
                }
                if let Some(d) = g.wdt.remaining() {
                    n = n.min((d * 48 - g.apb_phase).div_ceil(apb))
                }
                if let Some(d) = g.cal_remaining(self.rtc.clk()) {
                    n = n.min(d.div_ceil(q))
                }
            }
        }
        n.max(1)
    }
    pub(in crate::chip::esp32s3) fn complete_nor(&mut self, mem: &mut Mmu) -> bool {
        let Some(f) = &mut self.flash else {
            return false;
        };
        let Some(ids) = f.nor.complete(self.system.tree.time) else {
            return false;
        };
        self.cache.publish(mem, &f.nor, ids);
        self.refresh_transport();
        self.mapping_generation += 1;
        true
    }
    #[inline]
    pub(in crate::chip::esp32s3) fn advance_quiet(&mut self, stalled: [bool; 2], n: u64) {
        self.advance(stalled, n, |_, _| ())
    }
    // Scalar begin_cycle increments the public sequence twice per bus edge,
    // even without a subscribed pad. Only the final round survives in the cursor.
    pub(in crate::chip::esp32s3) fn advance_grant(
        &mut self,
        stalled: [bool; 2],
        n: u64,
        mem: Option<&mut Mmu>,
    ) -> u64 {
        let last = self.system.tree.time + self.system.tree.delta() * (n - 1);
        let mut sequence = 0;
        self.advance_on_bus(stalled, n, mem, |_, now| sequence += u64::from(now > last));
        sequence
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn receive_byte(&mut self, b: u8) {
        self.uart[0].receive(b);
        self.refresh_uart_line(0);
    }
    fn port_sources(&self) -> u128 {
        self.i2c.iter().enumerate().fold(0, |m, (i, c)| {
            m | u128::from(c.irq()) << super::super::interrupt_matrix::I2C[i]
        }) | self.gp_spi.iter().enumerate().fold(0, |m, (i, s)| {
            m | u128::from(s.irq()) << super::super::interrupt_matrix::SPI[i]
        }) | if self.system.rst[1] & (1 << 6) == 0 {
            self.gdma.sources()
        } else {
            0
        } | (u128::from(self.uhci_irq) << super::super::interrupt_matrix::UHCI0)
            | (u128::from(self.sdmmc_irq)
                << super::super::interrupt_matrix::ETS_SDIO_HOST_INTR_SOURCE)
            | (u128::from(self.lcd_cam_irq) << 24)
            | (u128::from(self.rmt.irq()) << 40)
            | (u128::from(self.system.clocked(10) && self.pcnt.irq()) << 41)
            | (u128::from(self.system.clocked(11) && self.ledc.irq()) << 35)
            | (u128::from(self.clock_ports & TW_ON != 0 && self.twai.irq())
                << super::super::interrupt_matrix::TWAI)
            | (u128::from(self.pwm_ports.irq) << 31)
            | (u128::from(self.audio_irq) << 25)
            | (u128::from(self.adc_irq) << 65)
            | (u128::from(self.crypto_irq) << 76)
            | (u128::from(self.usb_otg_irq) << super::super::interrupt_matrix::ETS_USB_INTR_SOURCE)
            | (u128::from(self.usb_irq) << 96)
    }
    pub(super) fn sources(&self, ports: bool) -> u128 {
        (if ports { self.port_sources() } else { 0 })
            | u128::from(self.openeth.as_ref().is_some_and(|e| e.irq()))
            | self.cache.sources()
            | self.pms.sources()
            | (u128::from(self.timer.sources()) << 57)
            | (u128::from(self.rtc.irq()) << 39)
            | (u128::from(self.groups[0].irq()) << 50)
            | (u128::from(self.groups[1].irq()) << 53)
            | (u128::from(self.system.from_cpu) << 79)
            | (u128::from(self.uart_lines >> 3) << 27)
            | (u128::from(self.pads.irq()) << 16)
    }
    // A quiet-distance query checks both CPUs at the same instant.
    #[inline]
    pub(in crate::chip::esp32s3) fn runnable_levels(&self, runnable: [bool; 2]) -> [u32; 2] {
        if runnable == [false; 2] {
            return [0; 2];
        }
        let sources = self.sources(
            (runnable[0] && self.matrix.ports_routed(0))
                || (runnable[1] && self.matrix.ports_routed(1)),
        );
        std::array::from_fn(|i| {
            if runnable[i] {
                self.matrix.levels(i, sources)
            } else {
                0
            }
        })
    }
    #[inline]
    pub(in crate::chip::esp32s3) fn levels(&self, core: usize) -> u32 {
        self.matrix
            .levels(core, self.sources(self.matrix.ports_routed(core)))
    }
    #[inline]
    pub(super) fn uart_clocked(&self, i: usize) -> bool {
        let (bank, bit) = [(0, 2), (0, 5), (1, 9)][i];
        self.system.clk[bank] & !self.system.rst[bank] & (1 << bit) != 0
            && self.system.rst[0] & (1 << 24) == 0
    }
    #[inline]
    pub(in crate::chip::esp32s3) fn prepare_dma(&mut self, mem: &mut Mmu) -> Result<bool, String> {
        if self.allocation.stable()
            || self.clock_ports & (super::USB_OTG_TIMED | super::SDMMC_TIMED) == 0
                && (!self.system.gdma_clocked() || !self.gdma.active())
        {
            return Ok(false);
        }
        let changed = self.allocation.sync(mem)?;
        self.mapping_generation += u64::from(changed);
        Ok(changed)
    }
}
