//! Register decoding and CPU-visible memory accesses.
use super::super::pads::Pads;
use super::super::system::{I2C_GATE, SPI_GATE, TWAI_GATE};
use super::super::{
    assist, cache_sram, extmem, gdma, gp_spi, i2c, i2s, ledc, mcpwm, media, pcnt, rmt, spi0, twai,
};
use super::{Devices, Uart, AUDIO_ON, TW_ON};
use icicle_vm::cpu::mem::Mmu;

pub(super) const UART0: u64 = 0x60000000;
pub(super) const UART1: u64 = 0x60010000;
const UART2: u64 = 0x6002e000;
fn uart_address(addr: u64) -> Option<(usize, u32)> {
    [UART0, UART1, UART2]
        .iter()
        .enumerate()
        .find_map(|(i, &base)| {
            (base..base + 0x1000)
                .contains(&addr)
                .then(|| (i, (addr - base) as u32))
        })
}
pub(super) fn instance(bases: [u64; 2], addr: u64) -> Option<(usize, u32)> {
    bases.iter().enumerate().find_map(|(i, b)| {
        addr.checked_sub(*b)
            .filter(|&off| off < 4096)
            .map(|off| (i, off as u32))
    })
}
pub(super) const TIMER: u64 = 0x60023000;
pub(super) const MATRIX: u64 = 0x600c2000;
pub(super) const SYSTEM: u64 = 0x600c0000;
pub(super) const RTC: u64 = 0x60008000;
use super::super::usb_serial_jtag::BASE as USB_SERIAL;
pub(super) const EFUSE: u64 = 0x60007000;

impl Devices {
    // W0..W15 and MS_DLEN are staging only: USR snapshots the words and
    // UPDATE latches the length. Neither store drives a pin or arms a timer.
    // Do not suppress a pending input settlement or another port's handshake.
    pub(in crate::chip::esp32s3) fn spi_staging(&self, addr: u64) -> Option<(usize, u32)> {
        let (i, off) = instance(gp_spi::BASE, addr)?;

        (matches!(off, 0x1c | 0x98..=0xd4)
            && off & 3 == 0
            && self.system.clocked(SPI_GATE[i])
            && self.spi_fast_enabled
            && self.spi_fast_runtime_ok
            && !self.input_changed
            && !self.pads.watching_irqs()
            && self.only_spi_usb()
            && !self.gdma.active()
            && self.gp_spi.iter().all(|spi| spi.idle_pio()))
        .then_some((i, off))
    }

    // A certified loop (including its preadvanced tail) can sample either
    // state. An ordinary grant yields on busy to discover the wait promptly.
    pub(in crate::chip::esp32s3) fn poll_sample(&self, addr: u64) -> Option<u32> {
        self.grant_status(addr, true)
    }
    pub(in crate::chip::esp32s3) fn grant_status(&self, addr: u64, certified: bool) -> Option<u32> {
        // USB SOF and ACK deadlines bound the grant. EP1 data pops RX; never sample it.
        if addr == USB_SERIAL + 4 {
            if !self.system.usb_clocked() {
                return None;
            }
            let value = self.usb.peek(4)?;
            return (certified || value & 2 != 0).then_some(value);
        }
        self.poll_status(addr)
    }
    pub(in crate::chip::esp32s3) fn poll_status(&self, addr: u64) -> Option<u32> {
        if matches!(
            addr,
            0x60024000 | 0x60025000 | 0x6002403c | 0x6002503c | 0x60024040 | 0x60025040
        ) {
            // GP-SPI CMD / DMA_INT_RAW / DMA_INT_ST status words have no read side effects.
            // event_bound fences any shifter or DMA handoff that could alter them.
            let i = usize::from(addr >= 0x60025000);
            if !self.system.clocked(SPI_GATE[i]) {
                return None;
            }
            return self.gp_spi[i].peek((addr - gp_spi::BASE[i]) as u32);
        }
        let i = match addr {
            0x6000001c => 0,
            0x6001001c => 1,
            0x6002e01c => 2,
            _ => return None,
        };
        // event_distance calls Uart::next on this same clock and pin. Nothing
        // admitted in the other trace can start a frame, pop, or change a pin.
        if !self.uart_clocked(i) {
            return None;
        }
        Some(self.uart[i].fifo_counts())
    }
    // Only called after a successful aligned 32-bit CPU read. Keep this list
    // narrower than peek(): a debugger peek does not imply a pure bus read.
    pub(super) fn continues_read(&self, addr: u64) -> bool {
        // GPIO_IN/IN1 have no read side effects, but reflect the actual pins.
        // Always settle to the read marker first (a private SPI edge can be
        // inside this grant). Never include these words in poll_sample.
        if matches!(addr, 0x6000403c | 0x60004040) {
            return true;
        }
        if let Some((i, off)) = uart_address(addr) {
            return matches!(off, 0x1c | 0x6c) && self.uart_clocked(i);
        }
        // A successful GP-SPI command/interrupt-status read has already settled
        // both the shifter and GDMA to this marker. It has no read-to-clear bits.
        if matches!(
            addr,
            0x60024000 | 0x60025000 | 0x6002403c | 0x6002503c | 0x60024040 | 0x60025040
        ) {
            return true;
        }
        // SPI0 FSM, latched SYSTIMER counter words, ASSIST's two recorded PCs.
        addr == spi0::BASE + 0x54
            || self.system.clocked(29)
                && matches!(addr.wrapping_sub(TIMER), 0x40 | 0x44 | 0x48 | 0x4c)
            || matches!(addr.wrapping_sub(assist::BASE), 0x5c | 0xec)
    }
    pub(in crate::chip::esp32s3) fn read(&mut self, addr: u64) -> Option<u32> {
        if super::super::usb_otg::handles(addr) {
            return self.otg_read(addr);
        }
        if addr == super::super::sdmmc::BASE + 512 {
            return self.sd_pop();
        }
        // The CPU can sample the EP status without a running USB clock.
        // No endpoint token, FIFO pop or frame is generated by this read.
        if addr == USB_SERIAL + 4 && self.system.rst[1] & 0x400 == 0 {
            return self.usb.peek(4);
        }
        // IDF gates the system clock before clearing I2S_CLK_EN in the
        // TX clock configuration. The APB clock-control latch remains accessible.
        if let Some((i, 0x34)) = instance(i2s::BASE, addr) {
            if self.system.rst[0] & (1 << i2s::GATE[i]) == 0 {
                return self.audio[i].peek(i, 0x34);
            }
        }
        if addr == USB_SERIAL {
            return self.system.usb_clocked().then(|| self.usb.pop());
        }
        if (twai::BASE..twai::BASE + 4096).contains(&addr) {
            return self
                .system
                .clocked(TWAI_GATE)
                .then(|| self.twai.read((addr - twai::BASE) as u32))
                .flatten();
        }
        if (rmt::BASE..rmt::BASE + 4096).contains(&addr) {
            let off = (addr - rmt::BASE) as u32;
            return self.system.clocked(9).then(|| self.rmt.read(off)).flatten();
        }
        if let Some((i, off)) = instance(i2c::BASE, addr) {
            return self
                .system
                .clocked(I2C_GATE[i])
                .then(|| self.i2c[i].read(off))
                .flatten();
        }
        if let Some((i, off)) = uart_address(addr) {
            if off == 0 && self.uhci_listen & (1 << i) != 0 && self.uart[i].rx_len() != 0 {
                self.uhci.cpu_pop();
                let v = self.uart[i].read(off);
                self.uhci_update();
                return v;
            }
            return self.uart[i].read(off);
        }
        self.peek(addr)
    }
    pub(in crate::chip::esp32s3) fn peek(&self, addr: u64) -> Option<u32> {
        if addr >> 12 == super::openeth::BASE >> 12 {
            return self.openeth.as_ref()?.peek((addr & 4095) as usize);
        }
        if super::super::usb_otg::handles(addr) {
            return self
                .system
                .clocked(23)
                .then(|| self.usb_otg.peek(addr))
                .flatten();
        }
        if addr >> 12 == super::super::sdmmc::BASE >> 12 {
            return self
                .system
                .sdmmc_clocked()
                .then(|| self.sd_peek((addr & 4095) as u32))
                .flatten();
        }
        if addr >> 12 == super::super::lcd_cam::BASE >> 12 {
            return self
                .system
                .lcd_cam_clocked()
                .then(|| self.lcd_cam.peek(addr & 4095))
                .flatten();
        }
        if (super::super::uhci::BASE..super::super::uhci::BASE + 4096).contains(&addr) {
            return self
                .system
                .clocked(8)
                .then(|| self.uhci.peek((addr & 4095) as u32))
                .flatten();
        }
        if (rmt::BASE..rmt::BASE + 4096).contains(&addr) {
            let off = (addr - rmt::BASE) as u32;
            return self.system.clocked(9).then(|| self.rmt.peek(off)).flatten();
        }
        if addr & 3 != 0 {
            return None;
        }
        if (twai::BASE..twai::BASE + 4096).contains(&addr) {
            return self
                .system
                .clocked(TWAI_GATE)
                .then(|| self.twai.peek((addr - twai::BASE) as u32))
                .flatten();
        }
        if let Some((i, off)) = instance(i2s::BASE, addr) {
            return self
                .system
                .clocked(i2s::GATE[i])
                .then(|| self.audio[i].peek(i, off))
                .flatten();
        }
        if let Some((i, off)) = instance(mcpwm::BASE, addr) {
            return self
                .system
                .clocked(mcpwm::GATE[i])
                .then(|| self.pwm[i].peek(off, self.system.tree.time))
                .flatten();
        }
        if (pcnt::BASE..pcnt::BASE + 4096).contains(&addr) {
            return self
                .system
                .clocked(10)
                .then(|| self.pcnt.peek((addr - pcnt::BASE) as u32))
                .flatten();
        }
        if (ledc::BASE..ledc::BASE + 4096).contains(&addr) {
            return self
                .system
                .clocked(11)
                .then(|| self.ledc.peek((addr - ledc::BASE) as u32))
                .flatten();
        }
        if (gdma::BASE..gdma::BASE + 4096).contains(&addr) {
            return self
                .system
                .gdma_clocked()
                .then(|| self.gdma.peek((addr - gdma::BASE) as u32))
                .flatten();
        }
        if let Some((i, off)) = instance(i2c::BASE, addr) {
            return self
                .system
                .clocked(I2C_GATE[i])
                .then(|| self.i2c[i].peek(off))
                .flatten();
        }
        if let Some((i, off)) = instance(gp_spi::BASE, addr) {
            if off == 0x30 && self.system.clocked(SPI_GATE[i]) {
                let clk = self.system.gdma_clocked();
                return Some(
                    self.gp_spi[i].peek(off)? | self.gp_spi[i].dma_status(i, &self.gdma, clk),
                );
            }
            return self
                .system
                .clocked(SPI_GATE[i])
                .then(|| self.gp_spi[i].peek(off))
                .flatten();
        }
        if (0x60026058..=0x60026084).contains(&addr) {
            return self.flash.as_ref()?.sram_ace.read(addr - 0x60026030);
        }
        if (0x60026020..=0x60026054).contains(&addr) {
            return self.cache.ace.read(addr - 0x60026000);
        }
        if super::super::entropy::Entropy::handles(addr) {
            return self.entropy.read(addr);
        }
        if matches!(
            addr,
            0x600080fc..=0x60008104 | 0x60008134 | 0x600088e4..=0x600088f8 | 0x6000890c | 0x60008910
        ) {
            return self.ulp.read(addr - RTC);
        }
        if addr == RTC + 0xd0 {
            return Some(self.rtc.low_power() | self.ulp.status() | self.touch.sleep_status());
        }
        if super::super::touch::handles(addr) {
            return self.touch.peek(addr);
        }
        if addr == RTC + 0x424 {
            return Some(self.rtc_gpio_input());
        }
        if super::adc::handles(addr) {
            return self.adc.peek(addr, &self.entropy, self.system.clocked(28));
        }
        if (super::super::regi2c::BASE..super::super::regi2c::BASE + 0x1000).contains(&addr) {
            return self.analog.read(addr - super::super::regi2c::BASE);
        }
        if (super::super::timg::BASE..super::super::timg::BASE + 0x2000).contains(&addr) {
            let off = addr - super::super::timg::BASE;
            return self.groups[off as usize / 0x1000].read(off % 0x1000);
        }

        if (super::super::aes::BASE..super::super::hmac::BASE + 4096).contains(&addr) {
            return self.crypto_read(addr);
        }
        if (cache_sram::BASE..cache_sram::BASE + 0x1000).contains(&addr) {
            return self
                .allocation
                .read(addr - cache_sram::BASE)
                .or_else(|| self.pms.read((addr - cache_sram::BASE) as usize));
        }
        if addr == SYSTEM + 0x48 {
            return Some(self.cache.system_control());
        }
        if (spi0::BASE..spi0::BASE + 0x1000).contains(&addr) {
            if !self.spi_clocked() {
                return None;
            }
            return self.spi0.read(addr - spi0::BASE);
        }
        if (media::SPI1..media::SPI1 + 0x1000).contains(&addr) {
            if !self.spi_clocked() {
                return None;
            }
            return self.flash.as_ref()?.read_reg(addr - media::SPI1);
        }
        if let Some(v) = self.assist.read(addr) {
            return Some(v);
        }
        if (USB_SERIAL..USB_SERIAL + 4096).contains(&addr) {
            let off = addr - USB_SERIAL;
            return (self.system.usb_clocked() || off == 0x18)
                .then(|| self.usb.peek(off))
                .flatten();
        }
        if let Some(v) = self.system.read(addr) {
            return Some(v);
        }
        if extmem::Cache::handles(addr) {
            return self.cache.read(addr);
        }
        if (EFUSE..EFUSE + 0x1000).contains(&addr) {
            return super::super::efuse::read(self.keys.as_deref(), addr - EFUSE);
        }
        if (RTC..RTC + 0x1000).contains(&addr) {
            return match addr - RTC {
                off @ (0xd8 | 0xdc) => Some(self.pads.hold_register(usize::from(off == 0xdc))),
                off => self.rtc.read(off),
            };
        }
        if let Some((i, off)) = uart_address(addr) {
            return self.uart[i].peek(off);
        }
        if Pads::handles(addr) {
            return self.pads.read(addr, &self.signals());
        }
        if (MATRIX..MATRIX + 0x1000).contains(&addr) {
            return self
                .matrix
                .read((addr - MATRIX) as usize, self.sources(true));
        }
        if !(TIMER..TIMER + 0x1000).contains(&addr) {
            return None;
        }
        self.timer.read((addr - TIMER) as usize)
    }
    pub(in crate::chip::esp32s3) fn flash_state(&self) -> String {
        format!("ctrl={:x?} shut={:x?} freeze={:x?} owners={:x?} mmu0/2={:x?} SRAM(connect/usage)={:x?}",
        [self.cache.read(extmem::CTRL),self.cache.read(extmem::CTRL+0x60)],
        [self.cache.read(extmem::CTRL+4),self.cache.read(extmem::CTRL+0x64)],
        [self.cache.read(extmem::CTRL+0x150),self.cache.read(extmem::CTRL+0x154)],self.cache.read(extmem::CTRL+0x148),
        [self.cache.read(extmem::TABLE),self.cache.read(extmem::TABLE+8)],[self.allocation.read(4),self.allocation.read(0x14)])
    }
    pub(super) fn sha_clocked(&self) -> bool {
        self.system.clk[1] & !self.system.rst[1] & 4 != 0
    }
    fn spi_clocked(&self) -> bool {
        self.system.clk[0] & !self.system.rst[0] & 2 != 0
    }
    fn flash_ready(&self, bus: usize) -> bool {
        self.spi_clocked()
            && self.spi0.ready()
            && self.flash.as_ref().is_some_and(media::FlashPort::awake)
            && self.allocation.supplies(bus)
    }
    pub(in crate::chip::esp32s3) fn refresh_transport(&mut self) {
        self.flash_transport = std::array::from_fn(|b| self.flash_ready(b));
    }
    pub(super) fn valid_transport(&self) -> bool {
        self.flash_transport == std::array::from_fn(|b| self.flash_ready(b))
    }
    pub(in crate::chip::esp32s3) fn peek_flash(
        &self,
        core: usize,
        bus: usize,
        start: usize,
        dst: &mut [u8],
    ) -> Option<()> {
        let flash = self.flash.as_ref()?;
        for (i, b) in dst.iter_mut().enumerate() {
            let (target, pa) = self.cache.translate(start + i)?;
            *b = match target {
                extmem::Target::Flash
                    if self.cache.available(core, bus, self.flash_ready(bus))
                        && self.cache.ace.allows(pa as u64, 1 - bus as u32) =>
                {
                    flash.byte(pa)?
                }
                extmem::Target::Psram
                    if bus == 0
                        && self.cache.available(core, 0, self.allocation.supplies(0))
                        && flash.sram_ace.allows(pa as u64, 1) =>
                {
                    flash.psram.as_ref()?.peek(
                        self.cache.geometry()?,
                        pa,
                        [self.psram_ready(false), self.psram_ready(true)],
                        self.psram_bounds().region(&flash.sram_ace),
                    )?
                }
                _ => return None,
            }
        }
        Some(())
    }
    pub(super) fn psram_bounds(&self) -> super::super::psram::Bounds {
        super::super::psram::Bounds::new(
            self.cache.psram_capacity,
            self.spi0.psram_cs_timing,
            self.system.spi_mem_ecc_ctrl,
        )
    }
    pub(in crate::chip::esp32s3) fn access_fault(
        &mut self,
        core: usize,
        addr: u64,
        write: bool,
    ) -> bool {
        let bounds = self.psram_bounds();
        let region = self.flash.as_ref().map(|f| bounds.region(&f.sram_ace));
        self.cache.access_fault(core, addr, write, region)
    }
    fn drop_psram_lines(&mut self) {
        if let Some(p) = self.flash.as_mut().and_then(|f| f.psram.as_mut()) {
            p.lines.clear();
        }
    }
    pub(super) fn psram_ready(&self, write: bool) -> bool {
        self.spi_clocked()
            && self.pads.cs1_connected()
            && self
                .flash
                .as_ref()
                .and_then(|f| f.psram.as_ref())
                .is_some_and(|p| (p.profile.is_octal() || p.qpi) && self.spi0.psram_ready(write, p))
    }
    fn psram_location(
        &self,
        core: usize,
        addr: u64,
    ) -> Option<(super::super::psram::Geometry, usize)> {
        let (target, pa) = self
            .cache
            .translate(addr.checked_sub(extmem::D)? as usize)?;
        if target != extmem::Target::Psram
            || !self.cache.available(core, 0, self.allocation.supplies(0))
        {
            return None;
        }
        Some((self.cache.geometry()?, pa))
    }
    // A leader may stop before a cache miss. The peer never speculates on a
    // resident line: a leader access could evict it before the peer executes.
    pub(in crate::chip::esp32s3) fn resident_psram(
        &self,
        core: usize,
        addr: u64,
        n: usize,
        write: bool,
    ) -> bool {
        self.psram_location(core, addr).is_some_and(|(g, pa)| {
            self.flash.as_ref().is_some_and(|f| {
                f.psram.as_ref().is_some_and(|p| {
                    p.resident(g, pa, n, write, self.psram_bounds().region(&f.sram_ace))
                })
            })
        })
    }
    pub(super) fn psram_access(&mut self, addr: u64, buf: &mut [u8], write: bool) -> bool {
        let Some((g, pa)) = self.psram_location(self.psram_core, addr) else {
            return false;
        };
        let bounds = self.psram_bounds();
        let clocked = self.spi_clocked();
        self.flash.as_mut().is_some_and(|f| {
            f.psram.as_mut().is_some_and(|p| {
                p.access(
                    g,
                    pa,
                    buf,
                    write,
                    |p| {
                        let on =
                            clocked && self.pads.cs1_connected() && (p.profile.is_octal() || p.qpi);
                        [false, true].map(|w| on && self.spi0.psram_ready(w, p))
                    },
                    bounds.region(&f.sram_ace),
                )
            })
        })
    }
    #[inline]
    pub(in crate::chip::esp32s3) fn stable_mapping(&self, cores: [bool; 2]) -> bool {
        self.allocation.stable()
            && (self.flash.is_none() || self.cache.stable_view(cores, self.flash_transport))
    }
    #[inline]
    pub(in crate::chip::esp32s3) fn select_initiator(&mut self, core: usize) -> usize {
        let old = self.psram_core;
        if self.cache.psram_capacity != 0 {
            self.psram_core = core;
        }
        old
    }
    pub(in crate::chip::esp32s3) fn sync_flash(
        &mut self,
        mem: &mut Mmu,
        core: usize,
    ) -> Result<bool, String> {
        // stable_view also proves that no enabled cache has pending maintenance.
        // PSRAM still needs the initiating core even when its mappings are stable.
        self.select_initiator(core);
        if self.stable_mapping([core == 0, core == 1]) {
            return Ok(false);
        }
        let sram_changed = self.allocation.sync(mem)?;
        if self.cache.psram_capacity != 0 && self.cache.read(extmem::CTRL + 0x28) != Some(8) {
            let bounds = self.psram_bounds();
            let wr = self.psram_ready(true);
            let f = self.flash.as_mut().ok_or("missing PSRAM port")?;
            self.cache
                .maintain_ram(f.psram.as_mut().unwrap(), wr, bounds.region(&f.sram_ace))?;
        }
        let flash_changed = if self.flash.is_some() {
            self.cache.sync(mem, core, self.flash_transport)?
        } else {
            false
        };
        let changed = flash_changed || sram_changed;
        self.mapping_generation += u64::from(changed);
        Ok(changed)
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, addr: u64, v: u32) -> bool {
        let accepted = self.write_inner(addr, v);

        accepted
    }
    fn write_inner(&mut self, addr: u64, v: u32) -> bool {
        if self.audio_listen != 0
            && (0x60004154..=0x60004550).contains(&addr)
            && self.peek(addr) != Some(v)
        {
            let sig = ((addr - 0x60004154) / 4) as u8;
            for (i, unit) in self.audio.iter_mut().enumerate() {
                unit.rebind(i, sig);
            }
        }
        let crypto_gate_change = match addr {
            0x600c001c => (self.system.clk[1] ^ v) & 0x4e != 0,
            0x600c0024 => (self.system.rst[1] ^ v) & 0x7e != 0,
            0x600c0040 => self.system.rsa_pd != v & 7,
            _ => false,
        };
        let hmac_ds_gate_change = match addr {
            0x600c001c => (self.system.clk[1] ^ v) & 0x34 != 0,
            0x600c0024 => (self.system.rst[1] ^ v) & 0x34 != 0,
            _ => false,
        };
        let lcd_gate_change = match addr {
            0x600c001c => (self.system.clk[1] ^ v) & 256 != 0,
            0x600c0024 => (self.system.rst[1] ^ v) & 256 != 0,
            _ => false,
        };
        let was_on = self.clock_ports & super::LCD_ON != 0;
        let cam_mux = self.clock_ports & super::CAM_LISTEN != 0
            && (0x60004368..=0x600043b4).contains(&addr)
            && self.peek(addr) != Some(v);
        let otg_gate = match addr {
            0x600c0018 => (self.system.clk[0] ^ v) & (1 << 23) != 0,
            0x600c0020 => (self.system.rst[0] ^ v) & (1 << 23) != 0,
            _ => false,
        };
        let ok = self.write_register(addr, v);
        if ok
            && (otg_gate
                || addr == 0x60008120
                || (matches!(addr, 0x60008000 | 0x6000423c..=0x6000424c)
                    || Pads::handles(addr) && self.pads.wired())
                    && self.otg_owner())
        {
            self.otg_routes()
        }
        if ok
            && (matches!(addr, 0x600c001c | 0x600c0024 | 0x60008000)
                || (self.sdmmc_wired || self.system.sdmmc_clocked())
                    && (Pads::handles(addr) || matches!(addr, 0x600080d8 | 0x600080dc)))
        {
            self.sd_routes()
        }
        if ok && lcd_gate_change {
            let on = self.system.lcd_cam_clocked();
            if was_on != on {
                self.lcd_cam.gate(self.system.tree.time, on)
            }
            self.lcd_configure();
        } else if ok
            && was_on
            && (Pads::handles(addr)
                || matches!(
                    addr,
                    0x600080d8 | 0x600080dc | 0x600c0010 | 0x600c0060 | 0x600c001c | 0x600c0024
                ))
        {
            if cam_mux {
                self.lcd_cam.rebind()
            }
            self.lcd_configure()
        }
        if matches!(addr, 0x600c0018 | 0x600c0020 | 0x600c1004 | 0x600c1014)
            || (spi0::BASE..spi0::BASE + 4096).contains(&addr)
            || addr == media::SPI1
        {
            self.refresh_transport();
        }
        if ok
            && (self.uhci_listen != 0 || self.uhci_irq || matches!(addr, 0x600c0018 | 0x600c0020))
            && (matches!(addr, 0x600c0018 | 0x600c0020 | 0x600c001c | 0x600c0024)
                || (gdma::BASE..gdma::BASE + 4096).contains(&addr)
                || uart_address(addr).is_some())
        {
            self.uhci_update();
        }
        if ok
            && hmac_ds_gate_change
            && (self.hmac.is_some()
                || self.ds.is_some()
                || self.clock_ports & super::HMAC_DS_TIMED != 0)
        {
            self.hmac_ds_update();
        }
        if ok && crypto_gate_change {
            self.crypto_update();
        }
        if Pads::handles(addr) || matches!(addr, 0x600080d8 | 0x600080dc) {
            self.cache_uart_inputs()
        }
        // An I2C update can publish the pin configuration before rejecting
        // a simultaneous START. Derive the cache even on a rejected write.
        if self.system.clocked(TWAI_GATE)
            && (self.clock_ports & TW_ON == 0
                || Pads::handles(addr)
                || matches!(addr, 0x600080d8 | 0x600080dc)
                || addr == twai::BASE + 0x7c)
        {
            if self.clock_ports & TW_ON == 0 {
                self.twai.gate_on(self.system.tree.time)
            }
            self.twai.route(
                self.pads.exposes(118),
                self.system.tree.time,
                self.system.tree.apb_period(),
            );
        }
        if (self.clock_ports & AUDIO_ON != 0
            || (matches!(addr, 0x600c0018 | 0x600c0020)
                && self.system.clk[0] & !self.system.rst[0] & 0x200010 != 0))
            && (instance(i2s::BASE, addr).is_some()
                || Pads::handles(addr)
                || matches!(
                    addr,
                    0x600080d8
                        | 0x600080dc
                        | 0x600c0018
                        | 0x600c0020
                        | 0x600c0010
                        | 0x600c0060
                        | 0x600c001c
                        | 0x600c0024
                )
                || (gdma::BASE..gdma::BASE + 4096).contains(&addr))
        {
            self.audio_configure(self.system.tree.time);
        }
        if uart_address(addr).is_some()
            || matches!(addr, 0x600c0018 | 0x600c001c | 0x600c0020 | 0x600c0024)
        {
            self.uart_pending = self.pending_uarts();
        }
        if ok
            && self.clock_ports & super::ADC_ARMED != 0
            && matches!(
                addr,
                0x600c0018 | 0x600c0020 | 0x60008074 | 0x60008088 | 0x600c0060 | 0x600c0010
            )
        {
            self.adc_summary();
        }
        if ok
            && self.clock_ports & super::ADC_EXPORT != 0
            && self.system.gdma_clocked()
            && (matches!(addr, 0x600c001c | 0x600c0024)
                || (gdma::BASE..gdma::BASE + 4096).contains(&addr))
        {
            self.adc.service(&mut self.gdma);
            self.adc_summary();
        }
        if ok
            && matches!(
                addr,
                0x600c0010
                    | 0x600c0060
                    | 0x600c001c
                    | 0x600c0024
                    | 0x60008000
                    | 0x60008120
                    | 0x60038000
                    | 0x60038004
                    | 0x60038010..=0x6003801c | 0x60038048
            )
        {
            self.usb_summary();
        }
        self.slow_bus_config = self.slow_bus_configured();
        self.clock_ports = self.configured_ports();
        if ok {
            self.spi_handshakes();
        }
        self.refresh_lines(self.system.tree.time);
        ok
    }
    fn write_register(&mut self, addr: u64, v: u32) -> bool {
        if addr >> 12 == super::openeth::BASE >> 12 {
            return self
                .openeth
                .as_mut()
                .is_some_and(|e| e.write((addr & 4095) as usize, v));
        }
        if super::super::usb_otg::handles(addr) {
            return self.otg_write(addr, v);
        }
        if addr >> 12 == super::super::sdmmc::BASE >> 12 {
            return self.sd_write((addr & 4095) as u32, v);
        }
        if addr >> 12 == super::super::lcd_cam::BASE >> 12 {
            return self.lcd_write(addr, v);
        }
        if (super::super::uhci::BASE..super::super::uhci::BASE + 4096).contains(&addr) {
            if !self.system.clocked(8) || !self.uhci.write((addr & 4095) as u32, v) {
                return false;
            }
            self.uhci_update();
            return true;
        }
        if (rmt::BASE..rmt::BASE + 4096).contains(&addr) {
            let off = (addr - rmt::BASE) as u32;
            self.reject_reason = if self.system.clocked(9) {
                self.rmt.write(off, v).err()
            } else {
                Some("RMT clock/reset inactive")
            };
            return self.reject_reason.is_none();
        }
        self.reject_reason = None;
        if (twai::BASE..twai::BASE + 4096).contains(&addr) {
            self.reject_reason = if !self.system.clocked(TWAI_GATE) {
                Some("TWAI clock/reset inactive")
            } else if self.twai.write(
                (addr - twai::BASE) as u32,
                v,
                self.system.tree.time,
                self.system.tree.apb_period(),
            ) {
                None
            } else {
                Some("unknown TWAI register")
            };
            return self.reject_reason.is_none();
        }
        if let Some((i, off)) = instance(i2s::BASE, addr) {
            let clocked = self.system.clocked(i2s::GATE[i]);
            self.reject_reason =
                if clocked || off == 0x34 && self.system.rst[0] & (1 << i2s::GATE[i]) == 0 {
                    let mut next = self.audio[i].clone();
                    let now = self.system.tree.time;
                    let pll = self.system.tree.pll_d2_period();
                    next.write(i, off, v, now, pll)
                        .and_then(|_| {
                            next.configure(
                                clocked,
                                self.pads.exposes(i2s::MCLK[i].into()),
                                now,
                                pll,
                                self.system.tree.apb_period(),
                            )
                        })
                        .map(|_| self.audio[i] = next)
                        .err()
                } else {
                    Some("I2S clock/reset inactive")
                };
            self.input_changed |= self.reject_reason.is_none();
            return self.reject_reason.is_none();
        }
        if let Some((i, off)) = instance(mcpwm::BASE, addr) {
            self.reject_reason = if self.system.clocked(mcpwm::GATE[i]) {
                self.pwm[i]
                    .write(off, v, self.system.tree.time, self.system.tree.apb_period())
                    .err()
            } else {
                Some("MCPWM clock/reset inactive")
            };
            if self.reject_reason.is_none() {
                self.pwm_update(i);
                self.input_changed = true;
            }
            return self.reject_reason.is_none();
        }
        if (pcnt::BASE..pcnt::BASE + 4096).contains(&addr) {
            self.reject_reason = if self.system.clocked(10) {
                self.pcnt.write((addr - pcnt::BASE) as u32, v).err()
            } else {
                Some("PCNT clock/reset inactive")
            };
            return self.reject_reason.is_none();
        }
        if (ledc::BASE..ledc::BASE + 4096).contains(&addr) {
            self.reject_reason = if self.system.clocked(11) {
                self.ledc
                    .write((addr - ledc::BASE) as u32, v, self.system.tree.time)
                    .err()
            } else {
                Some("LEDC clock/reset inactive")
            };
            self.input_changed |= self.reject_reason.is_none();
            return self.reject_reason.is_none();
        }
        if (gdma::BASE..gdma::BASE + 4096).contains(&addr) {
            self.reject_reason = if self.system.gdma_clocked() {
                {
                    let off = (addr - gdma::BASE) as u32;
                    let disrupt = self.gdma.disrupts_adc(off, v);
                    let broken = self.gdma.disrupts_crypto(off, v);
                    let lcd_cancel = self.gdma.disrupts_lcd(off, v);
                    let cancel = self.gdma.disrupts_uhci(off, v);
                    let err = self.gdma.write(off, v).err();
                    if err.is_none() && (lcd_cancel != 0 || self.gdma.lcd_routed()) {
                        self.lcd_cam.cancel(lcd_cancel);
                        if self.system.lcd_cam_clocked() {
                            self.lcd_dma(self.system.tree.time);
                            self.lcd_summary()
                        }
                    }
                    if err.is_none() && cancel != 0 {
                        self.uhci.cancel(cancel)
                    }
                    if err.is_none() && (self.crypto_stream || broken != 0) {
                        if broken & 1 != 0 {
                            self.crypto.aes.abort();
                        }
                        if broken & 2 != 0 {
                            self.crypto.sha.abort();
                        }
                        self.crypto_update();
                    }
                    if err.is_none() && disrupt {
                        self.adc.break_export();
                        self.adc_summary();
                    }
                    err
                }
            } else {
                Some("GDMA clock or reset inactive")
            };
            return self.reject_reason.is_none();
        }
        if let Some((i, off)) = instance(i2c::BASE, addr) {
            if !self.system.clocked(I2C_GATE[i]) {
                return false;
            }
            self.reject_reason = self.i2c[i].write(off, v).err();
            self.input_changed = true;
            return self.reject_reason.is_none();
        }
        if let Some((i, off)) = instance(gp_spi::BASE, addr) {
            if !self.system.clocked(SPI_GATE[i]) {
                return false;
            }
            self.reject_reason = self.gp_spi[i].write(off, v).err();
            self.input_changed = true;
            return self.reject_reason.is_none();
        }
        if (USB_SERIAL..USB_SERIAL + 4096).contains(&addr) {
            let off = addr - USB_SERIAL;
            // Without a clock the endpoint cannot latch payload or WR_DONE.
            if !self.system.usb_clocked() && matches!(off, 0 | 4) {
                return self.system.rst[1] & 0x400 == 0 && (off == 0 || v & !1 == 0);
            }
            let ok = (self.system.usb_clocked() || off == 0x18 && self.system.rst[1] & 0x400 == 0)
                && self.usb.write(off, v);
            self.input_changed |= ok;
            return ok;
        }
        // A register write can change the next GPIO/UART sample or release a reset.
        self.input_changed = true;
        if (0x60026058..=0x60026084).contains(&addr) {
            return self
                .flash
                .as_mut()
                .is_some_and(|f| f.sram_ace.write_attrs(addr - 0x60026030, v, true));
        }
        if (0x60026020..=0x60026054).contains(&addr) {
            let ok = self.cache.write_ace(addr - 0x60026000, v);
            if ok {
                if let Some(f) = &mut self.flash {
                    if addr == 0x60026020 {
                        f.sram_ace.write(0x20, v);
                    }
                    f.ace = self.cache.ace.clone()
                }
            }
            return ok;
        }
        if super::super::entropy::Entropy::handles(addr) {
            return self.entropy.write(addr, v);
        }
        if matches!(
            addr,
            0x600080fc..=0x60008104 | 0x60008134 | 0x600088e4..=0x600088f8 | 0x6000890c | 0x60008910
        ) {
            self.reject_reason = self.ulp.write(addr - RTC, v).err();
            self.sleep_summary();
            return self.reject_reason.is_none();
        }
        if super::super::touch::handles(addr) {
            return self.touch_write(addr, v);
        }
        if super::adc::handles(addr) {
            let env = self.adc_env();
            self.reject_reason = self
                .adc
                .write(addr, v, &mut self.entropy, self.analog.sar(), env)
                .err();
            self.adc_summary();
            return self.reject_reason.is_none();
        }
        if (super::super::regi2c::BASE..super::super::regi2c::BASE + 0x1000).contains(&addr) {
            if addr - super::super::regi2c::BASE <= 4
                && v as u8 == 0x69
                && (v >> 8) & 255 < 7
                && self.rtc.read(0x34).unwrap() & (1 << 22) == 0
            {
                self.reject_reason = Some("SAR analog configuration interface unpowered");
                return false;
            }
            return self
                .analog
                .write(addr - super::super::regi2c::BASE, v, self.rtc.pll_power());
        }
        if (super::super::timg::BASE..super::super::timg::BASE + 0x2000).contains(&addr) {
            let off = addr - super::super::timg::BASE;
            let i = off as usize / 0x1000;
            return self.system.rst[0] & (1 << (13 + i * 2)) == 0
                && self.groups[i].write(off % 0x1000, v);
        }

        if (super::super::aes::BASE..super::super::hmac::BASE + 4096).contains(&addr) {
            return self.crypto_write(addr, v);
        }
        if (cache_sram::BASE..cache_sram::BASE + 0x1000).contains(&addr) {
            return self.allocation.write(addr - cache_sram::BASE, v)
                || self.pms.write((addr - cache_sram::BASE) as usize, v);
        }
        if addr == SYSTEM + 0x48 {
            if v & 8 != 0 {
                self.drop_psram_lines();
            }
            self.cache.set_system_control(v);
            return true;
        }
        if (spi0::BASE..spi0::BASE + 0x1000).contains(&addr) {
            return self.spi_clocked() && self.spi0.write(addr - spi0::BASE, v);
        }
        if (media::SPI1..media::SPI1 + 0x1000).contains(&addr) {
            if !self.spi_clocked() {
                return false;
            }
            let bounds = self.psram_bounds();
            let Some(p) = &mut self.flash else {
                return false;
            };
            if addr == media::SPI1 {
                self.reject_reason = p.ro_error(v);
                if self.reject_reason.is_some() {
                    return false;
                }
            }
            return p.write_connected(
                addr - media::SPI1,
                v,
                self.system.tree.time,
                self.pads.cs1_connected(),
                bounds,
            );
        }
        if self.assist.write(addr, v) {
            return true;
        }
        if matches!(addr, 0x600c0020 | 0x600c0024) {
            let bank = ((addr - SYSTEM - 0x20) / 4) as usize;
            let asserted = v & !self.system.rst[bank];
            if bank == 0 {
                if asserted & (1 << 8) != 0 {
                    *self.uhci = Default::default()
                }
                for (i, b) in i2s::GATE.into_iter().enumerate() {
                    if asserted & (1 << b) != 0 {
                        self.audio[i] = i2s::Unit::new(i);
                    }
                }
                if asserted & (1 << TWAI_GATE) != 0 {
                    self.twai.reset_peripheral()
                }
                if asserted & (1 << 10) != 0 {
                    *self.pcnt = Default::default();
                }
                if asserted & (1 << 11) != 0 {
                    *self.ledc = Default::default();
                }
                if asserted & (1 << 9) != 0 {
                    self.rmt = Default::default();
                }
                for (i, b) in I2C_GATE.into_iter().enumerate() {
                    if asserted & (1 << b) != 0 {
                        self.i2c[i] = Default::default();
                    }
                }
                for (i, b) in SPI_GATE.into_iter().enumerate() {
                    if asserted & (1 << b) != 0 {
                        self.gp_spi[i] = Default::default();
                        self.gdma.reset_spi(i);
                    }
                }
                if asserted & (1 << 28) != 0 {
                    self.entropy.reset_adc();
                    self.adc.reset_digital();
                    self.adc_summary();
                }
                for (i, g) in self.groups.iter_mut().enumerate() {
                    if asserted & (1 << (13 + i * 2)) != 0 {
                        *g = super::super::timg::Group::new(i)
                    }
                }
            }
            if bank == 0 && asserted & (1 << 23) != 0 {
                self.usb_otg.module_reset()
            }
            if bank == 1 && asserted & 128 != 0 {
                self.sdmmc.module_reset();
                self.sdmmc_priority = false
            }
            if bank == 1 && asserted & 256 != 0 {
                *self.lcd_cam = Default::default()
            }
            if bank == 1 && asserted & (1 << 6) != 0 {
                if self.gdma.lcd_routed() {
                    self.lcd_cam.cancel(3)
                }
                if self.gdma.adc_routed() {
                    self.adc.break_export();
                    self.adc_summary();
                }
                if self.gdma.uhci_routed() {
                    self.uhci.cancel(3)
                }
                self.gdma = Default::default();
                for s in &mut self.gp_spi {
                    s.reset_dma_port();
                }
            }
            if bank == 1 {
                self.crypto_reset(self.system.rst[1], v);
            }
            if bank == 0 && asserted & 2 != 0 {
                self.spi0 = Default::default();
                if let Some(flash) = &mut self.flash {
                    flash.reset();
                }
            }
            if bank == 1 && asserted & (1 << 10) != 0 {
                self.usb.reset();
            }
            for (i, (b, n)) in [(0, 2), (0, 5), (1, 9)].into_iter().enumerate() {
                if bank == b && asserted & (1 << n) != 0 {
                    if self.uhci_listen & (1 << i) != 0 {
                        self.uhci.cancel(3)
                    }
                    self.uart[i] = Uart::default();
                    self.refresh_uart_line(i);
                }
            }
            if bank == 0 && asserted & (1 << 29) != 0 {
                self.timer = Default::default();
            }
        }
        if matches!(addr, 0x600c0060 | 0x600c0010) {
            let period = self.system.tree.apb_period();
            if !self.system.write(addr, v) {
                return false;
            }
            if self.system.tree.apb_period() != period {
                for (i, bit) in mcpwm::GATE.into_iter().enumerate() {
                    if self.system.clocked(bit) {
                        self.pwm[i].advance(self.system.tree.time, period);
                    }
                    self.pwm[i].apb_changed();
                    self.pwm_update(i);
                }
            }
            if self.system.tree.apb_period() != period && self.system.rst[0] & (1 << TWAI_GATE) == 0
            {
                self.twai
                    .epoch_change(period, self.system.tree.apb_period(), self.system.tree.time)
            }
            if self.system.tree.apb_period() != period && self.pcnt.distance().is_some() {
                self.pcnt.epoch(period, self.system.tree.apb_period());
            }
            if self.system.tree.apb_period() != period && self.ledc.source() == 1 {
                self.ledc.epoch(self.system.tree.time, true);
            }
            if self.system.tree.apb_period() != period && self.rmt.apb_clock() {
                self.rmt.epoch()
            }
            return true;
        }
        if addr == SYSTEM + 0x18
            && (self.system.clk[0] ^ v) & (1 << 11) != 0
            && self.ledc.source() != 0
        {
            self.ledc.epoch(self.system.tree.time, false);
        }
        if addr == SYSTEM + 0x18 && (self.system.clk[0] ^ v) & 0x400 != 0 {
            self.pcnt.clock(v & !self.system.rst[0] & 0x400 != 0);
        }
        if matches!(addr, 0x600c0018 | 0x600c0020) {
            let before = mcpwm::GATE.map(|b| self.system.clocked(b));
            self.system.write(addr, v);
            for (i, b) in mcpwm::GATE.into_iter().enumerate() {
                if self.system.rst[0] & (1 << b) != 0 {
                    self.pwm[i] = Default::default();
                } else if self.system.clocked(b) != before[i] {
                    if before[i] {
                        self.pwm[i].advance(self.system.tree.time, self.system.tree.apb_period())
                    } else {
                        self.pwm[i].resume(self.system.tree.time)
                    }
                } else {
                    continue;
                }
                self.pwm_update(i);
            }
            return true;
        }
        if (SYSTEM + 0x30..=SYSTEM + 0x3c).contains(&addr) {
            let old = self.system.from_cpu;
            let ok = self.system.write(addr, v);
            self.matrix.ipc_change(old, self.system.from_cpu);
            return ok;
        }
        if self.system.write(addr, v) {
            return true;
        }
        if extmem::Cache::handles(addr) {
            if addr == extmem::CTRL
                && v & 0x18 != 0x18
                && self
                    .cache
                    .read(addr)
                    .is_some_and(|old| (old ^ v) & 0x1c != 0)
            {
                self.drop_psram_lines();
            }
            return self.cache.write(addr, v);
        }
        if (RTC..RTC + 0x1000).contains(&addr) {
            if matches!(addr - RTC, 0xd8 | 0xdc) {
                if addr == RTC + 0xd8 {
                    self.adc.hold_pads(v & !self.pads.hold_register(0));
                }
                self.pads
                    .set_hold(usize::from(addr == RTC + 0xdc), v, &self.signals());
                return true;
            }
            let rc = self.rtc.clk() & 0x440 == 0x400;
            if addr == RTC + 0x18 && v >> 31 != 0 && !self.rtc.sleeping() {
                if !self.rtc.deep_power_down() && !self.rtc.supports_light_sleep() {
                    self.reject_reason = Some("light sleep unsupported");
                    return false;
                }
                if self.rtc.deep_power_down() && self.rtc.read(0x38).unwrap() & (1 << 13) == 0 {
                    self.reject_reason = Some("alternate RTC boot vector unsupported");
                    return false;
                }
                if self.rtc.wake_mask() & 3 != 0 && self.rtc.read(0x64).unwrap() & (1 << 29) != 0 {
                    self.reject_reason = Some("filtered EXT wake unsupported");
                    return false;
                }
                if self.rtc.wake_mask() & (1 << 8) != 0 {
                    if let Err(e) = self.touch.enter_sleep(
                        self.system.tree.time,
                        self.rtc.phase as u32,
                        self.rtc.read(0x88).unwrap() & (1 << 20) != 0,
                    ) {
                        self.reject_reason = Some(e);
                        return false;
                    }
                    self.touch_summary();
                }
            }
            let ok = self.rtc.write(addr - RTC, v);
            if matches!(addr, 0x60008008 | 0x60008018) {
                self.sleep_summary();
            }
            if ok && self.ledc.source() == 2 && rc != (self.rtc.clk() & 0x440 == 0x400) {
                self.ledc.epoch(self.system.tree.time, true);
            }
            return ok;
        }
        if let Some((i, off)) = uart_address(addr) {
            let ok = self.uart[i].write(off, v);
            if ok {
                self.refresh_uart_line(i)
            }
            if ok && self.uhci_listen & (1 << i) != 0 && off == 32 {
                self.uhci.cancel(((v >> 17) & 3) as u8)
            }
            return ok;
        }
        if Pads::handles(addr) {
            return self.pads.write(addr, v);
        }
        if (MATRIX..MATRIX + 0x1000).contains(&addr) {
            return self.matrix.write((addr - MATRIX) as usize, v);
        }
        let Some(off) = addr.checked_sub(TIMER) else {
            return false;
        };
        let off = off as usize;
        self.timer.write(off, v)
    }
}
