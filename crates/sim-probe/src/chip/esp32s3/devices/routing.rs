//! Settle peripheral outputs, pad levels, and matrix inputs.
use super::super::gp_spi::GpSpi;
use super::super::i2c::I2cMaster;
use super::super::pads::Signals;
use super::super::system::{I2C_GATE, SPI_GATE, TWAI_GATE};
use super::super::{i2c, i2s, mcpwm};
use super::{Devices, AUDIO_ON, AUDIO_RX, AUDIO_TIMED, PWM_FLAGS, TW_ON, TW_RX, TW_TIMED};

#[derive(Clone, PartialEq, Default)]
pub(super) struct AudioInputs {
    pub(super) mask: [u64; 4],
    pub(super) last: Signals,
    pub(super) dirty: bool,
}

impl Devices {
    pub(in crate::chip::esp32s3) fn drive_pad(
        &mut self,
        pin: usize,
        drive: crate::fabric::digital::Drive,
    ) -> bool {
        self.drive_grouped(pin, drive, true)
    }
    pub(in crate::chip::esp32s3) fn drive_grouped(
        &mut self,
        pin: usize,
        drive: crate::fabric::digital::Drive,
        final_input: bool,
    ) -> bool {
        let ok = self.pads.drive(pin, drive);
        if ok {
            self.pad_input_changed(final_input);
        }
        ok
    }
    fn pad_input_changed(&mut self, final_input: bool) {
        self.cache_uart_inputs();
        if self.audio_listen != 0 {
            self.audio_inputs.dirty = true;
        }
        if self.clock_ports & super::CAM_LISTEN != 0 {
            self.lcd_cam.dirty()
        }
        if self.otg_owner() {
            self.otg_routes()
        }
        if self.sdmmc_wired {
            self.sd_routes()
        }
        self.input_changed = true;
        self.settle_lines(self.system.tree.time, final_input);
    }

    pub(in crate::chip::esp32s3) fn pad_level(
        &self,
        pin: usize,
    ) -> Option<crate::fabric::digital::Level> {
        self.pads.resolve_pad(pin, &self.signals(), |i| {
            self.adc.rtc_pad(i, self.pads.hold_register(0))
        })
    }
    pub(super) fn rtc_gpio_input(&self) -> u32 {
        let hold = self.pads.hold_register(0);
        let sig = self.signals();
        let pad = |i| self.adc.rtc_pad(i, hold);
        (0..22).fold(0, |v, pin| {
            let enabled = pad(pin).is_some_and(|(cfg, _)| {
                cfg & (1 << if cfg & (1 << 16) != 0 { 15 } else { 13 }) != 0
            });
            let high = enabled
                && self
                    .pads
                    .resolve_pad(pin, &sig, pad)
                    .and_then(|l| l.as_bool())
                    == Some(true);
            v | u32::from(high) << (10 + pin)
        })
    }
    pub(super) fn uart_line_bits(&self, i: usize) -> u8 {
        (u8::from(self.uart[i].tx_level()) | u8::from(self.uart[i].irq()) << 3) << i
    }
    pub(super) fn refresh_uart_line(&mut self, i: usize) {
        self.uart_lines = (self.uart_lines & !(9 << i)) | self.uart_line_bits(i);
    }
    pub(in crate::chip::esp32s3) fn tx_levels(&self) -> u8 {
        self.uart_lines & 7
    }
    pub(super) fn uart_inputs(&self) -> [Option<bool>; 3] {
        let mut signals = None;
        std::array::from_fn(|i| {
            self.uart_static[i].unwrap_or_else(|| {
                self.pads
                    .input_level(
                        12 + 3 * i as u8,
                        signals.get_or_insert_with(|| self.signals()),
                    )
                    .as_bool()
            })
        })
    }
    pub(super) fn signals(&self) -> Signals {
        let mut signals = Signals::default();
        for i in 0..3 {
            signals.set(12 + 3 * i as u8, self.uart_lines & (1 << i) != 0, true);
        }
        if self.clock_ports & 1 != 0 {
            for (i, s) in self.gp_spi.iter().enumerate() {
                s.outputs(i, &mut signals);
            }
            for (i, c) in self.i2c.iter().enumerate() {
                c.outputs(i, &mut signals);
            }
        }
        signals.twai(if self.clock_ports & TW_ON != 0 {
            self.twai.outputs()
        } else {
            (true, true, true)
        });
        if self.clock_ports & AUDIO_ON != 0 {
            for (i, b) in i2s::GATE.into_iter().enumerate() {
                if self.system.clocked(b) {
                    self.audio[i].outputs(i, &mut signals);
                }
            }
        }
        if self.clock_ports & super::LCD_ON != 0 {
            self.lcd_cam.outputs(&mut signals)
        }
        signals.mcpwm(self.pwm_ports.data);
        signals.ledc(self.ledc.data);
        self.rmt.outputs(&mut signals);
        signals
    }
    pub(super) fn spi_handshakes(&mut self) {
        for (i, s) in self.gp_spi.iter_mut().enumerate() {
            if s.dma_enabled() {
                let clock = self.system.gdma_clocked() && self.system.clocked(SPI_GATE[i]);
                s.handshake(i, &mut self.gdma, clock);
            }
        }
    }
    pub(in crate::chip::esp32s3) fn refresh_lines(&mut self, now: u64) {
        self.settle_lines(now, true)
    }
    fn settle_lines(&mut self, now: u64, final_input: bool) {
        if self.other_buses_idle()
            && self.clock_ports & (TW_RX | mcpwm::RX | AUDIO_RX | super::CAM_LISTEN) == 0
        {
            return;
        }
        let pcnt = final_input && self.system.clocked(10) && self.pcnt.listening();
        let listen = self.rmt.listening() && self.system.clocked(9);
        let tw = final_input && self.clock_ports & TW_RX != 0;
        let pwm = final_input && self.clock_ports & mcpwm::RX != 0;
        let audio = final_input && self.clock_ports & AUDIO_RX != 0;
        let cam = final_input && self.clock_ports & super::CAM_LISTEN != 0;
        if !cam
            && !audio
            && !tw
            && !pwm
            && !pcnt
            && !listen
            && self.board.is_none()
            && !self.i2c.iter().any(I2cMaster::clocked)
        {
            return;
        }
        let mut s = self.signals();
        if let Some(board) = &mut self.board {
            board.settle(&mut self.pads, &s, now);
        }
        if pwm {
            let mut seen = Vec::new();
            loop {
                let before = self.pwm_ports.data;
                for i in 0..2 {
                    if self.pwm_ports.rx & (1 << i) != 0 {
                        let levels = self.pwm_inputs(i, &s);
                        #[cfg(test)]
                        super::super::p8_idle_controls::work(10 + i * 4);
                        if self.pwm[i].sample(levels, now, self.system.tree.apb_period()) {
                            self.pwm_update(i)
                        }
                    }
                }
                if self.pwm_ports.data == before {
                    break;
                }
                // Only allocate for actual zero-time feedback, never a steady input.
                let key = (before, self.pwm.clone());
                if seen.contains(&key) {
                    self.reject_reason = Some("oscillating MCPWM GPIO sync topology");
                    self.rejected = Some((super::super::Access::Write, mcpwm::BASE[0] as u32, 4));
                    break;
                }
                seen.push(key);
                s = self.signals();
                if let Some(board) = &mut self.board {
                    board.settle(&mut self.pads, &s, now);
                }
            }
        }
        if audio
            && (self.audio_inputs.dirty
                || self.board.is_some()
                || s.masked(self.audio_inputs.mask) != self.audio_inputs.last)
        {
            self.audio_inputs.dirty = false;
            let apb = self.system.tree.apb_period();
            // External MCLK edges can themselves launch another controller's
            // clock. Publish all newly derived drives before recognizing BCK.
            let mut seen = 0u16;
            loop {
                let mut key = 0;
                let mut edge = false;
                for (i, sig) in i2s::MCLK.into_iter().enumerate() {
                    if self.audio_listen & (1 << i) != 0 && self.audio[i].external_clock() {
                        let level = self.pads.matrix_input(sig, &s);
                        key |= level.map_or(0, |v| if v { 2 } else { 1 }) << (2 * i);
                        edge |= self.audio[i].external(i, level, now, apb);
                    }
                }
                if !edge {
                    break;
                }
                if seen & (1 << key) != 0 {
                    self.reject_reason = Some("oscillating I2S external clock routes");
                    self.rejected =
                        Some((super::super::Access::Read, i2s::BASE[0] as u32 + 0x30, 4));
                    break;
                }
                seen |= 1 << key;
                s = self.signals();
                if let Some(board) = &mut self.board {
                    board.settle(&mut self.pads, &s, now);
                }
            }
            for j in [1, 0] {
                for (i, lines) in i2s::LINES.iter().enumerate() {
                    if self.audio_listen & (1 << i) == 0 {
                        continue;
                    }
                    if !self.audio[i].listens(j) {
                        continue;
                    }
                    #[cfg(test)]
                    super::super::p8_idle_controls::work(15 + 12 * i + 6 * j + 5);
                    let pins = lines.map(|sig| self.pads.matrix_input(sig, &s));
                    #[cfg(test)]
                    super::super::p8_idle_controls::work(15 + 12 * i + 6 * j + 3);
                    if let Err(e) = self.audio[i].sample(j, pins, now, apb) {
                        self.reject_reason = Some(e);
                        self.rejected =
                            Some((super::super::Access::Read, i2s::BASE[i] as u32 + 0x20, 4));
                    }
                }
                s = self.signals();
                if let Some(board) = &mut self.board {
                    board.settle(&mut self.pads, &s, now);
                }
            }
            self.audio_inputs.last = s.masked(self.audio_inputs.mask);
            self.audio_service(now);
            self.audio_summary(now);
        }
        if cam && (self.lcd_cam.changed(&s, now) || self.board.is_some()) {
            #[cfg(test)]
            super::super::p8_idle_controls::work(54);
            self.lcd_cam
                .sample(&self.pads, &s, now, self.system.tree.pll_d2_period());
            self.lcd_dma(now);
            self.lcd_summary()
        }
        if tw {
            self.twai
                .input(self.pads.twai_rx(&s), now, self.system.tree.apb_period());
            self.tw_work();
        }
        if pcnt {
            self.pcnt.sample(self.system.tree.apb_period(), |sig| {
                self.pads.input_level(sig, &s).as_bool()
            });
        }
        if listen {
            self.rmt.inputs(std::array::from_fn(|i| {
                self.pads.input_level(81 + i as u8, &s).as_bool()
            }));
        }
        for (i, c) in self.i2c.iter_mut().enumerate() {
            if c.clocked() && self.system.clocked(I2C_GATE[i]) {
                c.inputs(i2c::LINES[i].map(|sig| self.pads.input_level(sig, &s)));
            }
        }
    }
    pub(super) fn audio_summary(&mut self, now: u64) {
        let old = self.audio_listen;
        self.audio_irq = 0;
        self.audio_listen = 0;
        for (i, b) in i2s::GATE.into_iter().enumerate() {
            let on = self.system.clocked(b);
            self.audio_due[i] = on.then(|| self.audio[i].due(i, now)).flatten();
            self.audio_irq |= u8::from(on && self.audio[i].irq()) << i;
            self.audio_listen |= u8::from(on && self.audio[i].listening()) << i;
        }
        if old != self.audio_listen {
            if self.audio_listen == 0 {
                *self.audio_inputs = Default::default();
            } else {
                self.audio_inputs.mask = self.audio_mask();
                self.audio_inputs.dirty = true;
            }
        }
        self.clock_ports = (self.clock_ports & !(AUDIO_RX | AUDIO_TIMED | AUDIO_ON))
            | if self.audio_due != [None; 2] {
                AUDIO_TIMED
            } else {
                0
            }
            | if self.audio_listen != 0 { AUDIO_RX } else { 0 }
            | if i2s::GATE.iter().any(|&b| self.system.clocked(b)) {
                AUDIO_ON
            } else {
                0
            };
    }
    pub(super) fn audio_service(&mut self, now: u64) {
        if self.gdma.audio_routes() {
            for (i, b) in i2s::GATE.into_iter().enumerate() {
                self.audio[i].service(
                    i,
                    &mut self.gdma,
                    self.system.clocked(b) && self.system.gdma_clocked(),
                    now,
                );
            }
            self.clock_ports = (self.clock_ports & !2)
                | u32::from(
                    self.gdma.has_routes() || self.ledc.source() != 0 || self.pcnt.listening(),
                ) << 1;
        }
    }
    pub(super) fn audio_configure(&mut self, now: u64) {
        for (i, b) in i2s::GATE.into_iter().enumerate() {
            if let Err(e) = self.audio[i].configure(
                self.system.clocked(b),
                self.pads.exposes(i2s::MCLK[i].into()),
                now,
                self.system.tree.pll_d2_period(),
                self.system.tree.apb_period(),
            ) {
                self.reject_reason = Some(e);
                self.rejected = Some((super::super::Access::Write, i2s::BASE[i] as u32, 4));
            }
        }
        if !self.gdma.audio_routes() {
            for u in &mut *self.audio {
                u.cancel_credit();
            }
        }
        self.audio_service(now);
        self.audio_summary(now);
        if self.audio_listen != 0 {
            self.audio_inputs.mask = self.audio_mask();
            self.audio_inputs.dirty = true;
        } else {
            *self.audio_inputs = Default::default();
        }
    }
    pub(super) fn audio_mask(&self) -> [u64; 4] {
        let mut mask = [0; 4];
        for (i, lines) in i2s::LINES.into_iter().enumerate() {
            if self.audio_listen & (1 << i) == 0 {
                continue;
            }
            for sig in lines.into_iter().chain([i2s::MCLK[i]]) {
                self.pads.input_drivers(sig, &mut mask);
                // Internal loopback and RX-master clocks have no pad route.
                mask[usize::from(sig / 64)] |= 1 << (sig % 64);
            }
        }
        mask
    }
    pub(super) fn pwm_inputs(&self, i: usize, s: &Signals) -> [Option<bool>; 9] {
        std::array::from_fn(|j| self.pads.matrix_input((160 + 9 * i + j) as u8, s))
    }
    pub(super) fn pwm_update(&mut self, i: usize) {
        if self.pwm[i].take_invalid_phase() {
            self.reject_reason = Some("invalid applied MCPWM sync phase");
            self.rejected = Some((super::super::Access::Write, mcpwm::BASE[i] as u32, 4));
        }
        self.pwm_ports.update(
            i,
            &self.pwm[i],
            self.system.clocked(mcpwm::GATE[i]),
            self.system.tree.apb_period(),
        );
        self.clock_ports = (self.clock_ports & !PWM_FLAGS) | self.pwm_ports.flags();
    }
    pub(super) fn tw_work(&mut self) {
        self.clock_ports =
            (self.clock_ports & !TW_TIMED) | if self.twai.ticking() { TW_TIMED } else { 0 };
    }
    pub(super) fn usb_eligible(&self) -> bool {
        self.usb.attached
            && self.system.usb_clocked()
            && self.usb.phy_ready()
            && self.rtc.pll_power()
            && self.system.tree.apb_period() <= 12
            && !self.otg_owner()
    }
    pub(in crate::chip::esp32s3) fn usb_summary(&mut self) {
        let eligible = self.usb_eligible();
        if self.system.tree.apb_period() > 12 {
            self.usb.clock_gap();
        }
        self.usb.arm(self.system.tree.time, eligible);
        self.clock_ports = (self.clock_ports & !super::USB_SERIAL_TIMED)
            | if eligible { super::USB_SERIAL_TIMED } else { 0 };
        self.usb_irq = self.system.usb_clocked() && self.usb.irq();
    }
    pub(super) fn configured_ports(&self) -> u32 {
        let pins = self.gp_spi.iter().any(GpSpi::drives_matrix)
            || self.i2c.iter().any(I2cMaster::drives_matrix);
        (self.clock_ports & !31)
            | u32::from(pins)
            | u32::from(self.gdma.has_routes() || self.ledc.source() != 0 || self.pcnt.listening())
                << 1
            | if self.system.clocked(TWAI_GATE) {
                TW_ON
                    | if self.twai.listening() { TW_RX } else { 0 }
                    | if self.twai.ticking() { TW_TIMED } else { 0 }
            } else {
                0
            }
    }
}

impl Devices {
    pub(in crate::chip::esp32s3) fn set_adc_pad_mv(
        &mut self,
        gpio: usize,
        mv: Option<u32>,
    ) -> Result<(), String> {
        self.adc.set_pad(gpio, mv)
    }
    pub(in crate::chip::esp32s3) fn set_die_temperature_mc(
        &mut self,
        mc: i32,
    ) -> Result<(), String> {
        self.adc.set_die(mc)
    }
    pub(super) fn adc_env(&self) -> super::adc::Env {
        super::adc::Env {
            apb_on: self.system.clocked(28),
            apb: self.system.tree.apb_period(),
            pll: self.system.tree.pll_d2_period(),
            rtc_clk: self.rtc.clk(),
            awake: self.rtc.read(0x88).unwrap() & (1 << 18) == 0,
        }
    }
    pub(super) fn adc_summary(&mut self) {
        let env = self.adc_env();
        self.adc.configure(&self.entropy, env);
        self.clock_ports = (self.clock_ports & !super::ADC_ARMED)
            | if self.adc.armed(&self.entropy) {
                super::ADC_ARMED
            } else {
                0
            };
        self.clock_ports = (self.clock_ports & !super::ADC_EXPORT)
            | if self.adc.pending_export() {
                super::ADC_EXPORT
            } else {
                0
            };
        let irq = env.apb_on && self.adc.irq();
        #[cfg(test)]
        if irq != self.adc_irq {
            super::super::p8_idle_controls::work(42);
        }
        self.adc_irq = irq;
        self.clock_ports = (self.clock_ports & !super::ADC_TIMED)
            | if self.adc.distance(&self.entropy, env).is_some() {
                super::ADC_TIMED
            } else {
                0
            };
    }
}
