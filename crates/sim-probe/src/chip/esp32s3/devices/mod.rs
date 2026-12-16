//! S3 address decoder and clock/interrupt distribution. Device state lives in its owner.
use super::{
    adc, assist, cache_sram, extmem, gdma, i2s, ledc, mcpwm, media, pads::Pads, pcnt, rmt, sha,
    spi0, twai, uart::Uart,
};
use super::{gp_spi::GpSpi, i2c::I2cMaster};
use icicle_vm::cpu::mem::{IoMemory, MemError, MemResult, Mmu};
use std::{cell::RefCell, rc::Rc};

mod crypto;
mod lcd_cam;
mod mmio;
mod openeth;
mod routing;
mod sdmmc;
mod sleep;
mod tick;

pub(in crate::chip::esp32s3) use tick::TxBurst;
mod touch;
mod uhci;
mod usb_otg;
mod validation;

use mmio::instance;
use routing::AudioInputs;

pub(super) const ULP_SLEEP_TIMED: u32 = 1 << 24;
const TOUCH_TIMED: u32 = 1 << 23;
const HMAC_DS_TIMED: u32 = 1 << 22;
const USB_OTG_TIMED: u32 = 1 << 21;
const SDMMC_TIMED: u32 = 1 << 20;
const LCD_CAM_TIMED: u32 = 1 << 17;
const CAM_LISTEN: u32 = 1 << 18;
const LCD_ON: u32 = 1 << 19;
const UHCI_TIMED: u32 = 1 << 16;
const CRYPTO_TIMED: u32 = 1 << 15;
const TW_ON: u32 = 4;
const TW_RX: u32 = 8;
const TW_TIMED: u32 = 16;
const AUDIO_TIMED: u32 = 256;
const AUDIO_RX: u32 = 512;
const AUDIO_ON: u32 = 1024;
const USB_SERIAL_TIMED: u32 = 1 << 14;
const ADC_TIMED: u32 = 1 << 11;
const ADC_ARMED: u32 = 1 << 13;
const ADC_EXPORT: u32 = 1 << 12;
const PWM_FLAGS: u32 = mcpwm::ON | mcpwm::RX | mcpwm::TIMED;

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
pub(super) struct Devices {
    pub(super) rejected: Option<(super::Access, u32, usize)>,
    pub(super) reject_reason: Option<&'static str>,
    pub(super) i2c: [I2cMaster; 2],
    gp_spi: [GpSpi; 2],
    pub(super) pwm: Box<[mcpwm::Group; 2]>,
    pwm_ports: mcpwm::Summary,
    pub(super) twai: Box<twai::Twai>,
    pub(super) pcnt: Box<pcnt::Pcnt>,
    pub(super) ledc: Box<ledc::Ledc>,
    pub(super) rmt: rmt::Rmt,
    pub(super) gdma: gdma::Gdma,
    pub(super) board: Option<Box<super::p1_board::Board>>,
    pub(in crate::chip::esp32s3) openeth: Option<Box<openeth::OpenEth>>,
    usb_otg: Box<super::usb_otg::UsbOtg>,
    usb_otg_irq: bool,
    sdmmc: Box<super::sdmmc::Sdmmc>,
    sdmmc_irq: bool,
    sdmmc_wired: bool,
    sdmmc_priority: bool,
    lcd_cam: Box<super::lcd_cam::LcdCam>,
    lcd_cam_irq: bool,
    uhci: Box<super::uhci::Uhci0>,
    uhci_irq: bool,
    pub(in crate::chip::esp32s3) uhci_listen: u8,
    pub(super) keys: Option<Rc<super::efuse::Keys>>,
    hmac: Option<Box<super::hmac::Hmac>>,
    ds: Option<Box<super::ds::Ds>>,
    crypto: Box<crypto::Crypto>,
    legacy_sha_due: bool,
    crypto_irq: u8,
    crypto_stream: bool,
    pub(super) pms: super::memprot::Pms,
    allocation: cache_sram::Allocation,
    psram_core: usize,
    spi0: spi0::Spi0,
    flash_transport: [bool; 2],
    pub(super) flash: Option<media::FlashPort>,
    pub(super) assist: assist::Assist,
    pub(super) cache: extmem::Cache,
    uart: [Uart; 3],
    // Bits 0..2 are the physical TX levels, 3..5 are the UART IRQ levels.
    uart_lines: u8,
    pub(super) pads: Pads,
    // Derived only from writable configuration and SYSTEM reset/gate state.
    // Bit 0: a GP-SPI/I2C port can drive the matrix. Bit 1: a DMA/P8
    // owner can need a timed substep. UART, board and RMT are independent.
    ulp: Box<super::ulp::Ulp>,
    pub(super) ulp_fault: Option<&'static str>,
    touch: Box<super::touch::Touch>,
    clock_ports: u32,
    adc: Box<adc::Adc>,
    adc_irq: bool,
    audio: Box<[i2s::Unit; 2]>,
    audio_due: [Option<u64>; 2],
    audio_inputs: Box<AudioInputs>,
    audio_listen: u8,
    audio_irq: u8,
    slow_bus_config: bool,
    spi_private: [bool; 2],
    spi_fast_enabled: bool,
    spi_fast_runtime_ok: bool,
    spi_fast_targets: [Option<super::p1_board::S3FastSpiTarget>; 2],
    spi_fast_buf: Vec<u8>,
    uart_static: [Option<Option<bool>>; 3],
    pub(super) uart_pending: u8,
    input_changed: bool,
    pub(super) mapping_generation: u64,
    pub(super) usb: Box<super::usb_serial_jtag::UsbSerialJtag>,
    usb_irq: bool,
    pub(super) timer: super::systimer::Timer,
    pub(super) system: super::system::System,
    pub(super) matrix: super::interrupt_matrix::Matrix,
    entropy: super::entropy::Entropy,
    analog: super::regi2c::Bus,
    groups: [super::timg::Group; 2],
    pub(super) rtc: super::rtc_cntl::Rtc,
}
impl Default for Devices {
    fn default() -> Self {
        let mut d = Self {
            assist: Default::default(),
            rejected: None,
            reject_reason: None,
            i2c: Default::default(),
            gp_spi: Default::default(),
            pwm: Default::default(),
            pwm_ports: Default::default(),
            twai: Default::default(),
            pcnt: Default::default(),
            ledc: Default::default(),
            rmt: Default::default(),
            gdma: Default::default(),
            board: None,
            openeth: None,
            usb_otg: Default::default(),
            usb_otg_irq: false,
            sdmmc: Default::default(),
            sdmmc_irq: false,
            sdmmc_wired: false,
            sdmmc_priority: false,
            lcd_cam: Default::default(),
            lcd_cam_irq: false,
            uhci: Default::default(),
            uhci_irq: false,
            uhci_listen: 0,
            keys: None,
            ds: None,
            hmac: None,
            crypto: Default::default(),
            legacy_sha_due: false,
            crypto_irq: 0,
            crypto_stream: false,
            pms: Default::default(),
            allocation: Default::default(),
            psram_core: 0,
            flash: None,
            spi0: Default::default(),
            flash_transport: [false; 2],
            uart: Default::default(),
            uart_lines: 7,
            cache: extmem::Cache::default(),
            pads: Pads::default(),
            ulp: Default::default(),
            ulp_fault: None,
            touch: Default::default(),
            clock_ports: 0,
            adc: Default::default(),
            adc_irq: false,
            audio: Box::new(std::array::from_fn(i2s::Unit::new)),
            audio_due: [None; 2],
            audio_inputs: Default::default(),
            audio_listen: 0,
            audio_irq: 0,
            slow_bus_config: false,
            spi_private: [false; 2],
            spi_fast_enabled: true,
            spi_fast_runtime_ok: true,
            spi_fast_targets: [None; 2],
            spi_fast_buf: Vec::new(),
            uart_static: [Some(None); 3],
            uart_pending: 0,
            input_changed: false,
            mapping_generation: 0,
            usb: Default::default(),
            usb_irq: false,
            timer: Default::default(),
            system: Default::default(),
            matrix: Default::default(),
            entropy: Default::default(),
            analog: Default::default(),
            groups: std::array::from_fn(super::timg::Group::new),
            rtc: Default::default(),
        };
        for i in 0..3 {
            d.uart[i].initial_rx(d.pads.static_uart(12 + 3 * i as u8, 0).flatten());
        }
        d.slow_bus_config = d.slow_bus_configured();
        d.cache_uart_inputs();
        d
    }
}
impl Devices {
    pub(super) fn download_handoff(&mut self) {
        self.system.tree = super::clocks::Tree::download();
        self.usb.use_bulk_host();
        for group in &mut self.groups {
            group.wdt.download_handoff();
        }
        self.rtc.wdt.download_handoff();
        self.rtc.swd.download_handoff();
    }
    pub(super) fn reset(&mut self, reset: super::reset::Reset) {
        use super::reset::Reset;
        if reset.cpus() & 1 != 0 {
            let old = std::mem::take(&mut self.pms);
            if matches!(reset, Reset::Cpu { .. }) {
                self.pms.edma = old.edma;
            }
        }
        if !matches!(reset, Reset::Cpu { .. }) {
            let rtc = !matches!(reset, Reset::Core(_) | Reset::DeepWake);
            if rtc {
                self.rtc = Default::default();
                self.touch.reset();
                *self.ulp = Default::default();
                self.ulp_fault = None;
            }
            if reset == Reset::DeepWake || self.rtc.sleeping() {
                self.rtc.finish_sleep();
                self.touch
                    .leave_sleep(self.system.tree.time, self.rtc.phase as u32);
            }
            self.analog.reset(rtc);
            self.pads.reset(rtc);
            self.entropy.reset(rtc);
            self.adc.reset(rtc);
            self.adc_irq = false;
            self.cache.reset();
            self.allocation.reset();
            if let Some(f) = &mut self.flash {
                if reset == Reset::Chip {
                    f.nor.power_cycle();
                    if let Some(p) = f.psram.as_deref_mut() {
                        *p = super::psram::Psram::new(p.profile);
                    }
                }
                f.reset();
                f.ace = self.cache.ace.clone();
                f.sram_ace = Default::default();
            }
            self.spi0 = Default::default();
            self.clock_ports = 0;
            self.touch_summary();
            *self.audio = std::array::from_fn(i2s::Unit::new);
            self.audio_due = [None; 2];
            *self.audio_inputs = Default::default();
            self.audio_listen = 0;
            self.audio_irq = 0;
            self.i2c = Default::default();
            self.gp_spi = Default::default();
            *self.pwm = Default::default();
            self.pwm_ports = Default::default();
            self.twai.reset_peripheral();
            *self.pcnt = Default::default();
            *self.ledc = Default::default();
            self.rmt = Default::default();
            self.gdma = Default::default();
            if let Some(eth) = &mut self.openeth {
                eth.reset();
            }
            self.usb_otg.module_reset();
            self.sdmmc.module_reset();
            self.sdmmc_priority = false;
            *self.lcd_cam = Default::default();
            self.lcd_cam_irq = false;
            *self.uhci = Default::default();
            self.uhci_irq = false;
            self.uhci_listen = 0;
            self.ds = None;
            self.hmac = None;
            *self.crypto = Default::default();
            self.legacy_sha_due = false;
            self.crypto_irq = 0;
            self.crypto_stream = false;
            self.assist = Default::default();
            self.uart = Default::default();
            self.uart_lines = 7;
            self.usb.reset();
            self.timer = Default::default();
            self.matrix = Default::default();
            self.groups = std::array::from_fn(super::timg::Group::new);
            let time = self.system.tree.time;
            self.system = Default::default();
            self.system.tree = super::clocks::Tree::cold();
            self.system.tree.time = time;
            self.refresh_transport();
            self.slow_bus_config = self.slow_bus_configured();
            self.cache_uart_inputs();
            self.adc_summary();
            self.usb_summary();
            self.otg_routes();
            self.sd_routes();
            self.sleep_summary();
            self.input_changed = true;
        }
        self.rtc.record(reset);
        self.refresh_lines(self.system.tree.time);
    }
}

#[derive(Clone)]
struct Port(
    Rc<RefCell<Devices>>,
    super::chunk::Shared,
    bool,
    Option<u64>,
);
impl Port {
    fn settle(&self) {
        if let Some(now) = self.3 {
            self.1.access(&mut self.0.borrow_mut(), now);
        }
    }

    fn psram(&mut self, addr: u64, buf: &mut [u8], write: bool) -> MemResult<()> {
        // Ordinary grants end before the next DMA beat. A private TX grant
        // settles in the pre-access bus guard before a possible dirty eviction.
        // Hits, fills and writebacks always go through the modeled cache.
        self.2 = self.0.borrow_mut().psram_access(addr, buf, write);
        if self.2 {
            Ok(())
        } else {
            self.settle();
            Err(if write {
                MemError::WriteViolation
            } else {
                MemError::ReadViolation
            })
        }
    }

    fn rejected(&self, addr: u64, bytes: &[u8], write: bool, error: MemError) -> MemError {
        let mut devices = self.0.borrow_mut();
        if (gdma::BASE..gdma::BASE + 4096).contains(&addr)
            && (!write || matches!(error, MemError::Unaligned))
        {
            devices.reject_reason = Some(if matches!(error, MemError::Unaligned) {
                "GDMA requires an aligned word"
            } else {
                "unknown, gated or unsupported GDMA register"
            });
        }
        if instance(mcpwm::BASE, addr).is_some() && (!write || matches!(error, MemError::Unaligned))
        {
            devices.reject_reason = Some(if matches!(error, MemError::Unaligned) {
                "MCPWM requires an aligned word"
            } else {
                "unknown or gated MCPWM register"
            });
        }
        if instance(i2s::BASE, addr).is_some() && (!write || matches!(error, MemError::Unaligned)) {
            devices.reject_reason = Some(if matches!(error, MemError::Unaligned) {
                "I2S requires an aligned word"
            } else {
                "unknown or gated I2S register"
            });
        }
        if super::adc::handles(addr & !3) && (!write || matches!(error, MemError::Unaligned)) {
            devices.reject_reason = Some(if matches!(error, MemError::Unaligned) {
                "ADC requires an aligned word"
            } else {
                "unknown or gated ADC register"
            });
        }
        if super::touch::handles(addr & !3) {
            devices.reject_reason =
                Some("touch requires a supported aligned word and writable fields");
        }
        devices.rejected = Some((
            if write {
                super::Access::Write
            } else {
                super::Access::Read
            },
            addr as u32,
            bytes.len(),
        ));
        error
    }
}
impl IoMemory for Port {
    fn set_time(&mut self, now: u64) {
        self.3 = self.1.active().then_some(now);
    }
    fn take_exit_request(&mut self) -> bool {
        let pure = std::mem::take(&mut self.2);
        self.1.active() && !pure
    }

    fn read(&mut self, addr: u64, buf: &mut [u8]) -> MemResult<()> {
        self.2 = false;
        if (extmem::D..extmem::D + 0x2000000).contains(&addr) {
            return self.psram(addr, buf, false);
        }
        // Fast grants stop strictly before the first peripheral edge. FIFO
        // counts therefore cannot change during a grant until a side-effecting
        // access ends it. Settle elapsed device time once at the next other
        // access, control fence or chunk exit. ASSIST reads always settle.
        if self.3.is_some() && buf.len() == 4 {
            let d = self.0.borrow();
            // A preadvanced polling suffix must finish its entire grant;
            // the same status read in an ordinary block can yield for batching.
            if let Some(status) = d.grant_status(addr, self.1.preadvanced()) {
                self.2 = true;
                buf.copy_from_slice(&status.to_le_bytes());
                return Ok(());
            }
        }
        self.settle();
        if (openeth::BASE + 0x400..openeth::BASE + 0x800).contains(&addr)
            && matches!(buf.len(), 1 | 2)
            && addr.is_multiple_of(buf.len() as u64)
        {
            if let Some(eth) = self.0.borrow_mut().openeth.as_mut() {
                let off = (addr - openeth::BASE) as usize;
                let lane = off % 4;
                let word = eth.peek(off & !3).unwrap().to_le_bytes();
                buf.copy_from_slice(&word[lane..lane + buf.len()]);
                return Ok(());
            }
        }
        if addr & 3 != 0 || buf.len() != 4 {
            return Err(self.rejected(addr, buf, false, MemError::Unaligned));
        }
        let value = self.0.borrow_mut().read(addr);
        let x = value.ok_or_else(|| self.rejected(addr, buf, false, MemError::UnmappedRegister))?;
        self.2 = self.1.active() && self.0.borrow().continues_read(addr);
        buf.copy_from_slice(&x.to_le_bytes());
        Ok(())
    }
    fn write(&mut self, addr: u64, buf: &[u8]) -> MemResult<()> {
        self.2 = false;
        if (extmem::D..extmem::D + 0x2000000).contains(&addr) {
            let mut data = [0; 16];
            let dst = data.get_mut(..buf.len()).ok_or(MemError::WriteViolation)?;
            dst.copy_from_slice(buf);
            return self.psram(addr, dst, true);
        }
        // Commit each staging word in program order, including the final
        // instruction of a short grant. CMD and W1C still settle and exit.
        if buf.len() == 4 && !self.1.preadvanced() {
            let mut d = self.0.borrow_mut();
            if let Some((i, off)) = d.spi_staging(addr) {
                let value = u32::from_le_bytes(buf.try_into().unwrap());
                if d.gp_spi[i].write(off, value).is_ok() {
                    self.2 = true;
                    return Ok(());
                }
            }
        }
        self.settle();
        if (openeth::BASE + 0x400..openeth::BASE + 0x800).contains(&addr)
            && matches!(buf.len(), 1 | 2)
            && addr.is_multiple_of(buf.len() as u64)
        {
            if let Some(eth) = self.0.borrow_mut().openeth.as_mut() {
                let off = (addr - openeth::BASE) as usize;
                let lane = off % 4;
                let mut word = eth.peek(off & !3).unwrap().to_le_bytes();
                word[lane..lane + buf.len()].copy_from_slice(buf);
                eth.write(off & !3, u32::from_le_bytes(word));
                return Ok(());
            }
        }
        if addr & 3 != 0 || buf.len() != 4 {
            return Err(self.rejected(addr, buf, true, MemError::Unaligned));
        }
        if addr == extmem::CTRL + 0x28 && u32::from_le_bytes(buf.try_into().unwrap()) & 7 == 2 {
            let d = self.0.borrow();
            if let Some((f, p)) = d.flash.as_ref().and_then(|f| Some((f, f.psram.as_ref()?))) {
                let selected = d.cache.maintenance_range();
                if p.lines.values().any(|l| {
                    l.dirty
                        && selected(l.tag)
                        && (!d.psram_ready(true)
                            || !d.psram_bounds().region(&f.sram_ace).writable(l.tag))
                }) {
                    return Err(MemError::WriteViolation);
                }
            }
        }
        if !self
            .0
            .borrow_mut()
            .write(addr, u32::from_le_bytes(buf.try_into().unwrap()))
        {
            return Err(self.rejected(addr, buf, true, MemError::UnmappedRegister));
        }
        Ok(())
    }
}
pub(super) fn install(
    mem: &mut Mmu,
    chunk: super::chunk::Shared,
) -> Result<Rc<RefCell<Devices>>, String> {
    let d = Rc::new(RefCell::new(Devices::default()));
    let h = mem.register_io_handler(Port(d.clone(), chunk, false, None));
    // Decode the complete peripheral aperture, including holes. An unknown
    // register then reports the original access and width through the port.
    if !mem.map_memory_len(0x60000000, 0xfe000, h) {
        return Err("overlapping S3 peripheral aperture".into());
    }
    Ok(d)
}

#[cfg(test)]
use super::gp_spi;
#[cfg(test)]
#[path = "../tests/gp_spi_tests.rs"]
mod gp_spi_tests;
#[cfg(test)]
use mmio::{MATRIX, SYSTEM};
