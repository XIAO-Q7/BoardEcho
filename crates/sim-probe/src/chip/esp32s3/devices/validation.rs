//! Validate derived device state before restoring a checkpoint.
use super::super::gp_spi::GpSpi;
use super::super::system::TWAI_GATE;
use super::super::{i2s, mcpwm};
use super::{AudioInputs, Devices, PWM_FLAGS};

impl Devices {
    pub(in crate::chip::esp32s3) fn valid_pcnt(&self) -> bool {
        let s = self.signals();
        self.pcnt.valid(
            self.system.tree.apb_period(),
            self.system.clocked(10),
            self.system.rst[0] & 0x400 != 0,
            |sig| self.pads.input_level(sig, &s).as_bool(),
        )
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt_audio(&mut self, k: usize) {
        if k < 12 {
            self.audio[1].corrupt(k);
        } else if k == 12 {
            self.audio_due[0] = Some(1);
        } else if k == 13 {
            self.audio_inputs.mask[1] = 3;
        } else {
            self.audio_irq ^= 1;
        }
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn test_audio_mut(&mut self, i: usize) -> &mut i2s::Unit {
        &mut self.audio[i]
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn test_audio(&self, i: usize) -> &i2s::Unit {
        &self.audio[i]
    }
    pub(in crate::chip::esp32s3) fn valid_audio(&self) -> bool {
        let now = self.system.tree.time;
        for (i, b) in i2s::GATE.into_iter().enumerate() {
            if !self.audio[i].valid_service(
                i,
                &self.gdma,
                self.system.clocked(b) && self.system.gdma_clocked(),
                now,
            ) || !self.audio[i].valid(
                i,
                now,
                self.system.clocked(b),
                self.system.rst[0] & (1 << b) != 0,
                self.system.tree.pll_d2_period(),
                self.pads.exposes(i2s::MCLK[i].into()),
            ) {
                return false;
            }
        }
        let signals = self.signals();
        if self.audio_listen == 0 && *self.audio_inputs != AudioInputs::default() {
            return false;
        }
        if self.audio_listen != 0
            && (self.audio_inputs.mask != self.audio_mask()
                || !self.audio_inputs.dirty
                    && self.audio_inputs.last != signals.masked(self.audio_inputs.mask))
        {
            return false;
        }
        for (i, lines) in i2s::LINES.iter().enumerate() {
            if self.audio_listen & (1 << i) != 0
                && !self.audio_inputs.dirty
                && !self.audio[i].settled(lines.map(|sig| self.pads.matrix_input(sig, &signals)))
            {
                return false;
            }
        }
        let mut d = self.clone();
        d.audio_summary(now);
        d.clock_ports == self.clock_ports
            && d.audio_due == self.audio_due
            && d.audio_irq == self.audio_irq
            && d.audio_listen == self.audio_listen
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt_pwm_summary(&mut self, which: usize) {
        match which {
            0 => self.pwm_ports.data ^= 1 << 11,
            1 => self.pwm_ports.irq ^= 2,
            2 => self.pwm_ports.rx ^= 1,
            3 => self.pwm_ports.due[0] = Some(self.system.tree.time),
            _ => self.clock_ports ^= mcpwm::ON,
        }
    }
    pub(in crate::chip::esp32s3) fn valid_mcpwm(&self) -> bool {
        let mut summary = mcpwm::Summary::default();
        for (i, b) in mcpwm::GATE.into_iter().enumerate() {
            let on = self.system.clocked(b);
            let apb = self.system.tree.apb_period();
            if !self.pwm[i].valid(
                self.system.tree.time,
                apb,
                on,
                self.system.rst[0] & (1 << b) != 0,
            ) {
                return false;
            }
            summary.update(i, &self.pwm[i], on, apb);
            if on
                && self.pwm[i].listening()
                && !self.pwm[i].settled(self.pwm_inputs(i, &self.signals()))
            {
                return false;
            }
        }
        summary == self.pwm_ports && summary.flags() == self.clock_ports & PWM_FLAGS
    }
    pub(in crate::chip::esp32s3) fn valid_twai(&self) -> bool {
        self.twai.valid(
            self.system.tree.time,
            self.system.tree.apb_period(),
            self.system.rst[0] & (1 << TWAI_GATE) != 0,
        ) && self.twai.settled(
            self.system.clocked(TWAI_GATE),
            self.pads.exposes(118),
            self.pads.twai_rx(&self.signals()),
            self.system.tree.time,
            self.system.tree.apb_period(),
        )
    }
    pub(in crate::chip::esp32s3) fn valid_clock_ports(&self) -> bool {
        self.slow_bus_config == self.slow_bus_configured()
            && self.spi_private == self.private_spi_routes()
            && self.clock_ports == self.configured_ports()
            && self.uart_pending == self.pending_uarts()
            && self.uart_static == self.static_uart_routes()
    }
    pub(in crate::chip::esp32s3) fn valid_dma_ports(&self) -> bool {
        self.gp_spi.iter().all(GpSpi::valid)
    }
}

impl Devices {
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt_adc(&mut self, k: usize) {
        match k {
            16..=18 => self.analog.corrupt_adc(k),
            11 => self.adc_irq = !self.adc_irq,
            12 => self.clock_ports ^= super::ADC_TIMED,
            _ => self.adc.corrupt(k),
        }
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt_usb(&mut self, n: usize) {
        match n {
            18 => self.usb_irq = !self.usb_irq,
            19 => self.clock_ports ^= super::USB_SERIAL_TIMED,
            20 => {
                self.usb.write(0, 0);
                self.system.rst[1] |= 0x400;
            }
            _ => self.usb.corrupt(n, self.system.tree.time),
        }
    }
    pub(in crate::chip::esp32s3) fn valid_usb_serial(&self) -> bool {
        let eligible = self.usb_eligible();
        self.usb
            .valid(self.system.tree.time, self.system.rst[1] & 0x400 != 0)
            && self.rtc.read(0x120).is_some_and(|v| v & !0x180000 == 0)
            && self.usb.due.is_some() == eligible
            && (self.clock_ports & super::USB_SERIAL_TIMED != 0) == eligible
            && self.usb_irq == (self.system.usb_clocked() && self.usb.irq())
    }
    pub(in crate::chip::esp32s3) fn valid_adc(&self) -> bool {
        let env = self.adc_env();
        (self.clock_ports & super::ADC_ARMED != 0) == self.adc.armed(&self.entropy)
            && (self.clock_ports & super::ADC_EXPORT != 0) == self.adc.pending_export()
            && (!self.adc.pending_export()
                || !self.system.gdma_clocked()
                || matches!(
                    self.gdma.available(8, false),
                    super::gdma::Availability::Waiting
                ))
            && self.entropy.valid()
            && self.analog.valid()
            && self
                .adc
                .valid(&self.entropy, env, self.system.rst[0] & (1 << 28) != 0)
            && self.adc_irq == (env.apb_on && self.adc.irq())
            && (self.clock_ports & super::ADC_TIMED != 0)
                == self.adc.distance(&self.entropy, env).is_some()
            && self.pms.read(0x80).is_some_and(|x| x <= 1)
            && self.pms.read(0x84).is_some_and(|x| x <= 0xfff)
    }
}

#[cfg(test)]
impl Devices {
    pub(in crate::chip::esp32s3) fn adc_scan_errors(&self) -> [u32; 2] {
        self.adc.scan_errors()
    }
}

impl Devices {
    pub(in crate::chip::esp32s3) fn valid_lcd_cam(&self) -> bool {
        let on = self.system.lcd_cam_clocked();
        let mask = super::LCD_ON | super::CAM_LISTEN | super::LCD_CAM_TIMED;
        self.clock_ports & mask == self.lcd_flags()
            && self.lcd_cam_irq == (on && self.lcd_cam.irq())
            && self
                .lcd_cam
                .valid(self.system.tree.time, on, self.system.tree.pll_d2_period())
            && (!on || self.lcd_cam.route_valid(&self.pads))
            && self.pms.read(0x90).is_some_and(|v| v <= 1)
            && self.pms.read(0x94).is_some_and(|v| v <= 0xfff)
    }
    pub(in crate::chip::esp32s3) fn valid_uhci(&self) -> bool {
        let sel = self.uhci.selected();
        let n = if sel.count_ones() == 1 {
            self.uart[sel.trailing_zeros() as usize].rx_len()
        } else {
            0
        };
        self.uart_lines
            == (self.uart_line_bits(0) | self.uart_line_bits(1) | self.uart_line_bits(2))
            && self.uhci.valid(n)
            && self.pms.valid_uhci()
            && self.uart.iter().all(|u| u.valid_setup())
            && (self.system.rst[0] & (1 << 8) == 0 || *self.uhci == Default::default())
            && self.uhci_flags()
                == (
                    self.uhci_listen,
                    self.uhci_irq,
                    self.clock_ports & super::UHCI_TIMED != 0,
                )
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt_uhci(&mut self, k: usize) {
        match k {
            8 => self.uhci_listen ^= 1,
            9 => self.uhci_irq ^= true,
            10 => self.clock_ports ^= super::UHCI_TIMED,
            11 => self.uart_lines ^= 1,
            _ => self.uhci.corrupt(k),
        }
    }
    pub(in crate::chip::esp32s3) fn valid_hmac_ds(&self) -> bool {
        self.hmac.as_ref().is_none_or(|h| {
            self.system.rst[1] & 32 == 0
                && (!h.active() || self.system.rst[1] & 20 == 0)
                && h.valid(self.keys.as_deref(), self.system.tree.time)
        }) && self.ds.as_ref().is_none_or(|d| {
            self.system.rst[1] & 16 == 0
                && (!d.computing() || self.system.rst[1] & 4 == 0)
                && !(d.waiting()
                    && self.crypto_on(16, 0)
                    && self.hmac.as_ref().is_some_and(|h| h.ds.is_some()))
                && d.valid(self.keys.as_deref())
        }) && self.hmac_ds_deadline().is_some() == (self.clock_ports & super::HMAC_DS_TIMED != 0)
            && self.valid_hmac_ds_owners()
    }
    pub(in crate::chip::esp32s3) fn valid_crypto(&self) -> bool {
        self.system.rsa_pd < 8
            && self.pms.valid_pms_cache()
            && self.cache.valid_views()
            && self.valid_transport()
            && !(self.crypto_stream
                && self.crypto_on(2, 16)
                && self.crypto.aes.transferring()
                && self.gdma.passive_aes_rx())
            && self.crypto.aes.valid()
            && self.crypto.sha.valid()
            && self.crypto.rsa.valid()
            && [0x70, 0x78].iter().all(|&a| {
                self.pms.read(a).is_some_and(|x| x <= 1)
                    && self.pms.read(a + 4).is_some_and(|x| x <= 0xfff)
            })
            && (self.system.rst[1] & 18 == 0 || self.crypto.aes == Default::default())
            && (self.system.rst[1] & 24 == 0 || self.crypto.rsa == Default::default())
            && (self.system.rst[1] & 4 == 0 || self.crypto.sha == Default::default())
            && (self.system.rst[1] & 48 == 0
                || !self.crypto.sha.transferring() && self.crypto.sha.distance().is_none())
            && self.crypto_flags()
                == (
                    self.legacy_sha_due,
                    self.crypto_irq,
                    self.crypto_stream,
                    self.clock_ports & super::CRYPTO_TIMED != 0,
                )
    }
}
#[cfg(test)]
impl Devices {
    pub(in crate::chip::esp32s3) fn corrupt_crypto(&mut self, which: usize) {
        match which {
            0 => self.legacy_sha_due ^= true,
            1 => self.crypto_irq ^= 1,
            2 => self.clock_ports ^= super::CRYPTO_TIMED,
            3 => self.crypto_stream ^= true,
            4 => self.system.rsa_pd = 8,
            5..=7 => self.crypto.sha.corrupt(which - 5),
            8..=10 => self.crypto.aes.corrupt(which - 8),
            11..=18 => self.crypto.rsa.corrupt(which - 11),
            19..=21 => self.crypto.sha.corrupt(which - 16),
            22..=27 => self.gdma.corrupt_crypto_route(which - 22),
            28..=29 => self.pms.corrupt_crypto_field(which - 28),
            _ => self.flash_transport[0] ^= true,
        }
    }
}
