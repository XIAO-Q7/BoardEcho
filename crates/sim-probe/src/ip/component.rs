//! Closed set of IP implementations; capability dispatch never consults instance names.
use super::{
    exti::{Exti, Syscfg},
    gpio::Gpio,
    timer::Timer,
    usart::Usart,
};
use crate::component::*;

#[derive(Clone, Debug)]
pub enum Component {
    AesU5(Box<super::aes_u5::AesU5>),
    HashU5(Box<super::hash_u5::HashU5>),
    H5Control(Box<super::h5_control::Control>),
    FdCan(Box<super::fdcan::FdCan>),
    BxCan(Box<super::bxcan::BxCan>),
    Eth(Box<super::eth_f4::Eth>),
    OctoSpi(Box<super::octospi::OctoSpi>),
    UsbDrd(Box<super::usb_drd::UsbDrd>),
    OtgFs(Box<super::otgfs_f4::OtgFs>),
    FlashH5(Box<super::flash_h5::FlashH5>),
    FlashU5(Box<super::flash_u5::FlashU5>),
    Lptim(Box<super::lptim::Lptim>),
    Tamp(Box<super::tamp::Tamp>),
    RtcU5(Box<super::rtc_u5::RtcU5>),
    FlashF4(Box<super::flash_f4::FlashF4>),
    System(super::sysblock::SysBlock),
    Crc(super::crc::Crc),
    Rng(super::rng::Rng),
    Cordic(super::cordic::Cordic),
    Fmac(Box<super::fmac::Fmac>),
    UsartV2(Box<super::usart_v2::Usart>),
    I2cV1(Box<super::i2c_v1::I2cV1>),
    I2c(Box<super::i2c::I2c>),
    SpiV2(super::spi_v2::Spi),
    SpiV1(super::spi_v1::Spi),
    Iwdg(Box<super::iwdg::Iwdg>),
    Wwdg(super::wwdg::Wwdg),
    Rtc(Box<super::rtc::Rtc>),
    Dac(Box<super::dac::Dac>),
    Pwr(super::pwr::Pwr),
    Dma2d(Box<super::dma2d::Dma2d>),
    DmaF4(Box<super::dma_f4::DmaF4>),
    Gpdma(Box<super::gpdma::Gpdma>),
    Rcc(Box<super::rcc::Rcc>),
    AdcF4(Box<super::adc_f4::AdcF4>),
    AdcCommon(super::adc::Common),
    AdcF4Common(super::adc_f4::AdcF4Common),
    Adc(Box<super::adc::Adc>),
    Timer(Box<Timer>),
    Gpio(Gpio),
    Exti(Exti),
    Syscfg(Syscfg),
    Usart(Usart),
}
macro_rules! dispatch {
    ($self:expr, $model:ident => $body:expr) => {
        match $self {
            Component::AesU5($model) => $body,
            Component::HashU5($model) => $body,
            Component::H5Control($model) => $body,
            Component::FdCan($model) => $body,
            Component::BxCan($model) => $body,
            Component::Eth($model) => $body,
            Component::OctoSpi($model) => $body,
            Component::UsbDrd($model) => $body,
            Component::OtgFs($model) => $body,
            Component::FlashH5($model) => $body,
            Component::FlashU5($model) => $body,
            Component::Lptim($model) => $body,
            Component::Tamp($model) => $body,
            Component::RtcU5($model) => $body,
            Component::FlashF4($model) => $body,
            Component::System($model) => $body,
            Component::Crc($model) => $body,
            Component::Rng($model) => $body,
            Component::Cordic($model) => $body,
            Component::Fmac($model) => $body,
            Component::UsartV2($model) => $body,
            Component::I2c($model) => $body,
            Component::I2cV1($model) => $body,
            Component::SpiV2($model) => $body,
            Component::SpiV1($model) => $body,
            Component::Iwdg($model) => $body,
            Component::Wwdg($model) => $body,
            Component::Rtc($model) => $body,
            Component::Dac($model) => $body,
            Component::Pwr($model) => $body,
            Component::Dma2d($model) => $body,
            Component::DmaF4($model) => $body,
            Component::Gpdma($model) => $body,
            Component::Rcc($model) => $body,
            Component::AdcF4($model) => $body,
            Component::AdcCommon($model) => $body,
            Component::AdcF4Common($model) => $body,
            Component::Adc($model) => $body,
            Component::Timer($model) => $body,
            Component::Gpio($model) => $body,
            Component::Exti($model) => $body,
            Component::Syscfg($model) => $body,
            Component::Usart($model) => $body,
        }
    };
}
impl MmioDevice for Component {
    fn dma_effect_phase(&self) -> DmaEffectPhase {
        dispatch!(self, m => m.dma_effect_phase())
    }
    fn access_limitation(
        &self,
        offset: u32,
        value: Option<u32>,
        access: Access,
    ) -> Option<AccessLimitation> {
        dispatch!(self, m => m.access_limitation(offset, value, access))
    }
    fn digital_effect_phase(&self) -> DigitalEffectPhase {
        dispatch!(self, m => m.digital_effect_phase())
    }
    fn read(&mut self, offset: u32, access: Access) -> Result<u32, AccessError> {
        dispatch!(self, m => m.read(offset,access))
    }
    fn peek(&self, offset: u32, access: Access) -> Result<u32, AccessError> {
        dispatch!(self, m => m.peek(offset,access))
    }
    fn write(&mut self, offset: u32, value: u32, access: Access) -> Result<Effects, AccessError> {
        dispatch!(self, m => m.write(offset,value,access))
    }
}
impl Resettable for Component {
    fn reset(&mut self, position: u64) {
        dispatch!(self, m => m.reset(position))
    }
}
impl Timed for Component {
    fn next_deadline(&self) -> Option<u64> {
        match self {
            Self::BxCan(m) => m.next_deadline(),
            Self::H5Control(c) => c.next_deadline(),
            Self::FdCan(m) => m.next_deadline(),
            Self::Dma2d(m) => m.next_deadline(),
            Self::Eth(m) => m.next_deadline(),
            Self::FlashH5(m) => m.next_deadline(),
            Self::FlashU5(m) => m.next_deadline(),
            Self::OctoSpi(m) => m.next_deadline(),
            Self::UsbDrd(m) => m.next_deadline(),
            Self::Rng(m) => m.next_deadline(),
            Self::Cordic(m) => m.next_deadline(),
            Self::Fmac(m) => m.next_deadline(),
            Self::Lptim(m) => m.next_deadline(),
            Self::RtcU5(m) => m.next_deadline(),
            Self::FlashF4(m) => m.next_deadline(),
            Self::UsartV2(m) => m.next_deadline(),
            Self::I2c(m) => m.next_deadline(),
            Self::I2cV1(m) => m.next_deadline(),
            Self::SpiV1(s) => s.next_deadline(),
            Self::SpiV2(s) => s.next_deadline(),
            Self::Timer(t) => t.next_deadline(),
            Self::Adc(a) => a.next_deadline(),
            Self::AdcF4(a) => a.next_deadline(),
            Self::Dac(d) => d.next_deadline(),
            Self::System(s) => s.next_deadline(),
            Self::Rcc(r) => r.next_deadline(),
            Self::Iwdg(w) => w.next_deadline(),
            Self::Wwdg(w) => w.next_deadline(),
            Self::Rtc(r) => r.next_deadline(),
            Self::Usart(u) => u.next_deadline(),
            _ => None,
        }
    }
    fn on_deadline(&mut self) -> Effects {
        match self {
            Self::BxCan(m) => m.on_deadline(),
            Self::H5Control(c) => c.on_deadline(),
            Self::FdCan(m) => m.on_deadline(),
            Self::Dma2d(m) => m.on_deadline(),
            Self::Eth(m) => m.on_deadline(),
            Self::FlashH5(m) => m.on_deadline(),
            Self::FlashU5(m) => m.on_deadline(),
            Self::OctoSpi(m) => m.on_deadline(),
            Self::UsbDrd(m) => m.on_deadline(),
            Self::Rng(m) => m.on_deadline(),
            Self::Cordic(m) => m.on_deadline(),
            Self::Fmac(m) => m.on_deadline(),
            Self::Lptim(m) => m.on_deadline(),
            Self::RtcU5(m) => m.on_deadline(),
            Self::FlashF4(m) => m.on_deadline(),
            Self::UsartV2(m) => m.on_deadline(),
            Self::I2c(m) => m.on_deadline(),
            Self::I2cV1(m) => m.on_deadline(),
            Self::SpiV1(s) => s.on_deadline(),
            Self::SpiV2(s) => s.on_deadline(),
            Self::Timer(t) => t.on_deadline(),
            Self::Adc(a) => a.on_deadline(),
            Self::AdcF4(a) => a.on_deadline(),
            Self::Dac(d) => d.on_deadline(),
            Self::System(s) => s.on_deadline(),
            Self::Rcc(r) => r.on_deadline(),
            Self::Iwdg(w) => w.on_deadline(),
            Self::Wwdg(w) => w.on_deadline(),
            Self::Rtc(r) => r.on_deadline(),
            Self::Usart(u) => u.on_deadline(),
            _ => Effects::default(),
        }
    }
}
impl Component {
    pub(crate) fn spi_consumes_input(&self, signal: super::spi_v1::SpiSignal) -> bool {
        match self {
            Self::SpiV1(m) => m.consumes_input(signal),
            Self::SpiV2(m) => m.consumes_input(signal),
            _ => false,
        }
    }
    pub(crate) fn spi_drive(&self, s: super::spi_v1::SpiSignal) -> Option<bool> {
        match self {
            Self::SpiV1(m) => m.drive(s),
            Self::SpiV2(m) => m.drive(s),
            _ => None,
        }
    }
    pub(crate) fn spi_input(&mut self, s: super::spi_v1::SpiSignal, v: Option<bool>, now: u64) {
        match self {
            Self::SpiV1(m) => {
                m.input(s, v, now);
            }
            Self::SpiV2(m) => {
                m.input(s, v, now);
            }
            _ => {}
        }
    }
    pub(crate) fn irq_ports(&self) -> u8 {
        match self {
            Self::Rcc(r) => u8::from(r.params.layout == super::rcc::Layout::H5),
            Self::H5Control(c) => u8::from(c.has_irq()),
            Self::FdCan(_) => 2,
            Self::BxCan(m) => m.irq_ports(),
            Self::Eth(_) | Self::Dma2d(_) | Self::OctoSpi(_) => 1,
            Self::UsbDrd(_) | Self::OtgFs(_) | Self::AesU5(_) | Self::HashU5(_) => 1,
            Self::FlashF4(_)
            | Self::FlashH5(_)
            | Self::FlashU5(_)
            | Self::Lptim(_)
            | Self::Tamp(_)
            | Self::RtcU5(_) => 1,
            Self::Rng(_) | Self::Cordic(_) | Self::Fmac(_) => 1,
            Self::UsartV2(_) => 1,
            Self::I2c(_) | Self::I2cV1(_) => 2,
            Self::SpiV1(_) => 1,
            Self::SpiV2(_) => 1,
            Self::Iwdg(w) => u8::from(!w.v1),
            Self::Wwdg(_) => 1,
            Self::Rtc(_) => 3,
            Self::DmaF4(_) => 8,
            Self::Gpdma(d) => d.channels(),
            Self::Timer(_) => 5,
            Self::Usart(_) => 1,
            Self::Adc(_) | Self::AdcF4(_) => 1,
            Self::Dac(_) => 1,
            Self::Exti(e) => e.port_count(),
            _ => 0,
        }
    }
    pub(crate) fn irq_level(&self, port: u8) -> bool {
        match self {
            Self::OctoSpi(m) => m.irq_level(),
            Self::UsbDrd(u) => u.irq_level(),
            Self::Rcc(r) => r.ready_irq(),
            Self::BxCan(m) => m.irq_port(port),
            Self::H5Control(c) => c.irq_level(),
            Self::FdCan(m) => m.irq_port(port),
            Self::Eth(m) => m.irq_level(),
            Self::AesU5(m) => m.irq_level(),
            Self::HashU5(m) => m.irq_level(),
            Self::OtgFs(m) => m.irq_level(),
            Self::FlashH5(m) => m.irq_level(),
            Self::FlashU5(m) => m.irq_level(),
            Self::Lptim(m) => m.irq_level(),
            Self::Tamp(m) => m.irq_level(),
            Self::RtcU5(m) => m.irq_level(),
            Self::FlashF4(m) => m.irq_level(),
            Self::Rng(m) => m.irq_level(),
            Self::Cordic(m) => m.irq_level(),
            Self::Fmac(m) => m.irq_level(),
            Self::UsartV2(m) => m.irq_level(),
            Self::I2cV1(m) => m.irq(port),
            Self::I2c(m) => {
                if port == 0 {
                    m.irq_ev_level()
                } else {
                    m.irq_er_level()
                }
            }
            Self::SpiV1(s) => s.irq_level(),
            Self::SpiV2(s) => s.irq_level(),
            Self::Iwdg(w) => w.irq_level(),
            Self::Wwdg(w) => w.irq_level(),
            Self::Rtc(r) => r.irq_port(port),
            Self::Dma2d(d) if port == 0 => d.irq_level(),
            Self::DmaF4(d) => d.irq(port),
            Self::Gpdma(d) => d.irq(port),
            Self::Timer(t) => t.irq_port(port),
            Self::Usart(u) if port == 0 => u.irq_level(),
            Self::AdcF4(a) if port == 0 => a.irq_level(),
            Self::Adc(a) if port == 0 => a.irq_level(),
            Self::Dac(d) if port == 0 => d.irq_level(),
            Self::Exti(e) => e.irq_level(port),
            _ => false,
        }
    }
    pub(crate) fn trigger(&mut self, port: u8, position: u64, rising: Option<bool>) -> Effects {
        match self {
            Self::Timer(t) => t.itr(port, position),
            Self::Gpdma(d) => {
                d.trigger_edge(port, rising);
                Effects::default()
            }
            Self::Dac(d) => {
                d.trigger(port, position);
                Effects::default()
            }
            Self::Adc(a) => {
                a.trigger(port, position);
                Effects::default()
            }
            _ => Effects::default(),
        }
    }
    pub(crate) fn is_spi(&self) -> bool {
        matches!(self, Self::SpiV1(_) | Self::SpiV2(_))
    }
    pub(crate) fn spi_step_due_lazy(&self) -> Option<u64> {
        match self {
            Self::SpiV1(s) => s.step_due_lazy(),
            Self::SpiV2(s) => s.step_due_lazy(),
            _ => self.next_deadline(),
        }
    }
    pub(crate) fn spi_dma_request_due(&self, port: u8) -> Option<u64> {
        match self {
            Self::SpiV1(s) => s.dma_request_due(port),
            Self::SpiV2(s) => s.dma_request_due(port),
            _ => None,
        }
    }
    pub(crate) fn spi_fast_tx_ready(&self) -> Option<super::spi_v1::FastSpiFrameInfo> {
        match self {
            Self::SpiV1(s) => s.fast_tx_ready(),
            Self::SpiV2(s) => s.fast_tx_ready(),
            _ => None,
        }
    }
}
