//! Chip assembly owns addresses, fixed clocks and the supported trigger matrix.
pub mod acquisition;
mod boards;
pub mod pack;
pub use pack::{BoardPack, ChipPack, Esp32S3Pack, Stm32Pack};
pub mod connections;
mod dma_f4;
pub mod esp32s3;
mod functions;
mod serial;
mod storage;
pub mod system;
mod target;
pub use target::Stm32;
pub use target::Target;
pub mod timer_banks;
use crate::{
    component::ComponentId,
    fabric::{
        address::{AddressMap, Region},
        irq::IrqRouter,
        trigger::TriggerRouter,
        *,
    },
    ip::{
        component::Component,
        exti::{Exti, ExtiParams, Syscfg, SyscfgParams},
        gpio::{Gpio, GpioParams},
        timer::{Timer, TimerParams},
        usart::{Usart, UsartParams},
    },
    ConfigError,
};
use std::collections::{BTreeMap, BTreeSet};

/// Phase-two subset, NOT a complete STM32F429: fixed 16 MHz, always-on TIM2, no RCC.
pub struct CortexM4Minimal;
impl CortexM4Minimal {
    pub const FLASH_BASE: u64 = 0x0800_0000;
    pub const RAM_BASE: u64 = 0x2000_0000;
    pub const TIM2_BASE: u64 = 0x4000_0000;
    pub const TIM2_IRQ: usize = 28;
    pub const CLOCK_HZ: u64 = 16_000_000;

    pub fn peripherals() -> ChipConfig {
        ChipConfig {
            connections: Default::default(),
            instances: vec![Instance {
                name: "tim2".into(),
                base: Self::TIM2_BASE,
                model: ModelConfig::Timer(TimerParams {
                    bits: 32,
                    clock_divider: 1,
                    updown: true,
                    rep_bits: 0,
                    channels: 0,
                    advanced: None,
                    v2: false,
                }),
            }],
            irq_lines: 32,
            digital: DigitalConfig::default(),
            allowed_triggers: vec![],
            routes: vec![Route {
                from: "tim2.irq".into(),
                to: "irq.28".into(),
            }],
        }
    }

    /// Fixed-clock I/O subset. F4 mappings are data here, never Runtime policy.
    pub fn io_peripherals() -> ChipConfig {
        let mut c = Self::peripherals();
        c.irq_lines = 64;
        for (name, base, model) in [
            (
                "gpioa",
                0x4002_0000,
                ModelConfig::Gpio(GpioParams {
                    port: 0,
                    moder_reset: 0xa800_0000,
                    pupdr_reset: 0x6400_0000,
                    speed_reset: 0x0c00_0000,
                    has_brr: false,
                }),
            ),
            (
                "gpiob",
                0x4002_0400,
                ModelConfig::Gpio(GpioParams {
                    port: 1,
                    moder_reset: 0x0000_0280,
                    pupdr_reset: 0x0000_0100,
                    speed_reset: 0x0000_00c0,
                    has_brr: false,
                }),
            ),
            (
                "syscfg",
                0x4001_3800,
                ModelConfig::Syscfg(SyscfgParams { valid_ports: 3 }),
            ),
            (
                "exti",
                0x4001_3c00,
                ModelConfig::Exti(ExtiParams {
                    latch_masked_edges: false,
                }),
            ),
            (
                "usart2",
                0x4000_4400,
                ModelConfig::Usart(UsartParams { clock_divider: 1 }),
            ),
        ] {
            c.instances.push(Instance {
                name: name.into(),
                base,
                model,
            });
        }
        for (port, line) in [6, 7, 8, 9, 10, 23, 40].into_iter().enumerate() {
            c.routes.push(Route {
                from: format!("exti.irq{port}"),
                to: format!("irq.{line}"),
            });
        }
        c.routes.push(Route {
            from: "usart2.irq".into(),
            to: "irq.38".into(),
        });
        c.digital.af = vec![
            AfBinding {
                pin: "gpioa.2".into(),
                af: 7,
                peripheral: "usart2".into(),
                signal: UsartSignal::Tx,
            },
            AfBinding {
                pin: "gpioa.3".into(),
                af: 7,
                peripheral: "usart2".into(),
                signal: UsartSignal::Rx,
            },
        ];
        c.digital.exti.push(ExtiBinding {
            exti: "exti".into(),
            syscfg: "syscfg".into(),
        });
        c
    }

    pub const fn memory() -> crate::core::MemoryLayout {
        crate::core::MemoryLayout {
            flash_base: Self::FLASH_BASE,
            flash_size: 2 * 1024 * 1024,
            ram_base: Self::RAM_BASE,
            ram_size: 192 * 1024,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Instance {
    pub name: String,
    pub base: u64,
    pub model: ModelConfig,
}
#[derive(Clone, Debug)]
pub enum ModelConfig {
    Eth(crate::ip::eth_f4::PhyMode),
    FdCan,
    BxCan {
        master: bool,
    },
    OtgFs,
    OtgFsU5,
    AesU5,
    HashU5,
    FlashU5 {
        flash_base: u32,
    },
    FlashF4 {
        flash_base: u32,
    },
    System(crate::ip::sysblock::SysParams),
    Crc {
        programmable: bool,
    },
    Rng(crate::ip::rng::RngParams),
    UsartV2,
    Lpuart,
    RtcU5,
    Tamp,
    Lptim,
    I2c,
    I2cV1,
    SpiV2 {
        fifo_bytes: usize,
    },
    SpiV1,
    Iwdg {
        v1: bool,
        lsi_hz: f64,
    },
    Wwdg {
        v1: bool,
    },
    Rtc,
    Dac {
        v1: bool,
        vref: f64,
        otrim: [u32; 2],
    },
    Pwr {
        u5: bool,
        smps: bool,
    },
    Dma2d,
    DmaF4,
    Gpdma {
        channels: u8,
        two_d_from: u8,
    },
    Rcc(crate::ip::rcc::RccParams),
    AdcF4 {
        index: u8,
    },
    AdcF4Common,
    Adc(crate::ip::adc::AdcParams),
    Timer(TimerParams),
    Gpio(GpioParams),
    Exti(ExtiParams),
    ExtiV2,
    Syscfg(SyscfgParams),
    Usart(UsartParams),
}
impl ModelConfig {
    pub fn region_size(&self) -> u64 {
        if matches!(self, Self::Eth(_)) {
            0x1400
        } else if matches!(self, Self::FdCan | Self::Dma2d) {
            0xc00
        } else if matches!(self, Self::OtgFs | Self::OtgFsU5) {
            0x40000
        } else if matches!(self, Self::AdcF4 { .. } | Self::AdcF4Common) {
            0x100
        } else if let Self::System(params) = self {
            u64::from(params.size)
        } else if matches!(self, Self::Gpdma { .. }) {
            0x1000
        } else {
            0x400
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct DigitalConfig {
    pub gpio_afr: BTreeMap<String, [u32; 2]>,
    pub eth_af: Vec<EthAfBinding>,
    pub i2c_af: Vec<I2cAfBinding>,
    pub spi_af: Vec<SpiAfBinding>,
    pub nets: Vec<Vec<String>>,
    pub af: Vec<AfBinding>,
    pub timer_af: Vec<TimerAfBinding>,
    pub exti: Vec<ExtiBinding>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum UsartSignal {
    Tx,
    Rx,
}
#[derive(Clone, Debug)]
pub struct AfBinding {
    pub pin: String,
    pub af: u8,
    pub peripheral: String,
    pub signal: UsartSignal,
}
#[derive(Clone, Debug)]
pub struct SpiAfBinding {
    pub pin: String,
    pub af: u8,
    pub peripheral: String,
    pub signal: crate::ip::spi_v1::SpiSignal,
}
#[derive(Clone, Debug)]
pub struct EthAfBinding {
    pub pin: String,
    pub af: u8,
    pub peripheral: String,
    pub signal: crate::ip::eth_f4::EthSignal,
}
#[derive(Clone, Debug)]
pub struct I2cAfBinding {
    pub pin: String,
    pub af: u8,
    pub peripheral: String,
    pub port: u8,
}
#[derive(Clone, Debug)]
pub struct ExtiBinding {
    pub exti: String,
    pub syscfg: String,
}
#[derive(Clone, Debug)]
pub struct TimerAfBinding {
    pub pin: String,
    pub af: u8,
    pub peripheral: String,
    /// Zero-based CH index. Main channel is bidirectional (OC or TI by CCxS).
    pub channel: u8,
    pub complementary: bool,
}
#[derive(Clone, Debug)]
pub struct Route {
    pub from: String,
    pub to: String,
}
#[derive(Clone, Debug, Default)]
pub struct ChipConfig {
    pub connections: connections::Connections,
    pub instances: Vec<Instance>,
    pub digital: DigitalConfig,
    pub irq_lines: usize,
    /// Physical trigger matrix declared by the chip, independently of requested routes.
    pub allowed_triggers: Vec<(String, String)>,
    pub routes: Vec<Route>,
}
pub(crate) struct Assembly {
    pub domains: connections::Domains,
    pub components: Vec<Component>,
    pub pins: pinmux::PinMux,
    pub addresses: AddressMap,
    pub irqs: IrqRouter,
    pub triggers: TriggerRouter,
}

impl ChipConfig {
    pub fn window(&self, i: &Instance) -> u64 {
        self.connections
            .window_sizes
            .get(&i.name)
            .copied()
            .unwrap_or_else(|| i.model.region_size())
    }
    pub(crate) fn assemble(self) -> Result<Assembly, ConfigError> {
        if self
            .instances
            .iter()
            .filter(|i| matches!(i.model, ModelConfig::Rcc(_)))
            .count()
            > 1
        {
            return Err(ConfigError::new(
                "instances",
                "one RCC clock tree per Machine",
            ));
        }
        if self.instances.is_empty() {
            return Err(ConfigError::new(
                "instances",
                "at least one component required",
            ));
        }
        if !(1..=240).contains(&self.irq_lines) {
            return Err(ConfigError::new("irq_lines", "must be 1..=240"));
        }
        let mut endpoints = BTreeMap::new();
        let mut names = BTreeSet::new();
        let mut regions = Vec::new();
        let mut components = Vec::with_capacity(self.instances.len());
        for (i, instance) in self.instances.iter().enumerate() {
            let path = format!("instances[{i}]");
            if instance.name.is_empty()
                || instance.name == "irq"
                || !instance
                    .name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
                || !names.insert(instance.name.clone())
            {
                return Err(ConfigError::new(
                    format!("{path}.name"),
                    "invalid or duplicate name",
                ));
            }
            let id = ComponentId(i);
            let model = match instance.model {
                ModelConfig::Eth(mode) => {
                    Component::Eth(Box::new(crate::ip::eth_f4::Eth::new(mode)))
                }
                ModelConfig::BxCan { master } => {
                    Component::BxCan(Box::new(crate::ip::bxcan::BxCan::new(master)))
                }
                ModelConfig::FdCan => Component::FdCan(Box::default()),
                ModelConfig::AesU5 => Component::AesU5(Box::default()),
                ModelConfig::HashU5 => Component::HashU5(Box::default()),
                ModelConfig::OtgFsU5 => {
                    Component::OtgFs(Box::new(crate::ip::otgfs_f4::OtgFs::new_u5()))
                }
                ModelConfig::OtgFs => Component::OtgFs(Box::default()),
                ModelConfig::FlashF4 { flash_base } | ModelConfig::FlashU5 { flash_base } => {
                    if u64::from(flash_base) + 0x200000 > 1u64 << 32 {
                        return Err(ConfigError::new(&path, "Flash range exceeds address space"));
                    }
                    if matches!(instance.model, ModelConfig::FlashU5 { .. }) {
                        Component::FlashU5(Box::new(crate::ip::flash_u5::FlashU5::new(flash_base)))
                    } else {
                        Component::FlashF4(Box::new(crate::ip::flash_f4::FlashF4::new(flash_base)))
                    }
                }
                ModelConfig::System(ref params) => {
                    if params.size == 0
                        || params.size > 0x40000
                        || (!params.kind.register_storage() && !params.size.is_multiple_of(4))
                        || params
                            .reset
                            .keys()
                            .any(|o| !o.is_multiple_of(4) || *o >= params.size)
                    {
                        return Err(ConfigError::new(
                            &path,
                            "invalid system register window/reset map",
                        ));
                    }
                    Component::System(crate::ip::sysblock::SysBlock::new(params.clone()))
                }
                ModelConfig::Crc { programmable } => {
                    Component::Crc(crate::ip::crc::Crc::with_programmable(programmable))
                }
                ModelConfig::Rng(params) => Component::Rng(crate::ip::rng::Rng::new(params)),
                ModelConfig::RtcU5 => Component::RtcU5(Box::default()),
                ModelConfig::Tamp => Component::Tamp(Box::default()),
                ModelConfig::Lptim => Component::Lptim(Box::default()),
                ModelConfig::Lpuart => {
                    Component::UsartV2(Box::new(crate::ip::usart_v2::Usart::new_lpuart()))
                }
                ModelConfig::UsartV2 => {
                    Component::UsartV2(Box::new(crate::ip::usart_v2::Usart::new()))
                }
                ModelConfig::I2cV1 => Component::I2cV1(Box::default()),
                ModelConfig::I2c => {
                    let mut m = crate::ip::i2c::I2c::new();
                    m.set_clock_at(true, 1, None, 0);
                    Component::I2c(Box::new(m))
                }
                ModelConfig::SpiV2 { fifo_bytes } => {
                    if !matches!(fifo_bytes, 8 | 16) {
                        return Err(ConfigError::new(&path, "SPI FIFO must be 8 or 16 bytes"));
                    }
                    let mut s = crate::ip::spi_v2::Spi::new(fifo_bytes);
                    s.set_clock(true, 1, None, 0);
                    Component::SpiV2(s)
                }
                ModelConfig::SpiV1 => {
                    let mut s = crate::ip::spi_v1::Spi::new();
                    s.set_clock(true, 1);
                    Component::SpiV1(s)
                }
                ModelConfig::Iwdg { v1, lsi_hz } => {
                    if !lsi_hz.is_finite() || lsi_hz <= 0.0 {
                        return Err(ConfigError::new(&path, "invalid LSI frequency"));
                    }
                    Component::Iwdg(Box::new(crate::ip::iwdg::Iwdg::new(v1, lsi_hz)))
                }
                ModelConfig::Wwdg { v1 } => {
                    Component::Wwdg(crate::ip::wwdg::Wwdg::with_version(v1))
                }
                ModelConfig::Rtc => Component::Rtc(Box::default()),
                ModelConfig::Dac { v1, vref, otrim } => {
                    if !vref.is_finite() || vref <= 0.0 {
                        return Err(ConfigError::new(&path, "invalid DAC reference"));
                    }
                    Component::Dac(Box::new(crate::ip::dac::Dac::new(v1, vref, otrim)))
                }
                ModelConfig::Pwr { u5, smps } => Component::Pwr(crate::ip::pwr::Pwr::new(u5, smps)),
                ModelConfig::Dma2d => Component::Dma2d(Box::default()),
                ModelConfig::DmaF4 => Component::DmaF4(Box::default()),
                ModelConfig::Gpdma {
                    channels,
                    two_d_from,
                } => {
                    if channels == 0 || channels > 16 || two_d_from > channels {
                        return Err(ConfigError::new(&path, "invalid DMA channels"));
                    }
                    Component::Gpdma(Box::new(crate::ip::gpdma::Gpdma::new(channels, two_d_from)))
                }
                ModelConfig::Rcc(p) => {
                    if !(1..=1_000_000_000).contains(&p.hse_hz)
                        || ![p.lsi_hz, p.lse_hz]
                            .iter()
                            .all(|x| x.is_finite() && *x >= 0.0 && *x <= 1e9)
                    {
                        return Err(ConfigError::new(&path, "invalid oscillator frequency"));
                    }
                    Component::Rcc(Box::new(crate::ip::rcc::Rcc::new(p)))
                }
                ModelConfig::AdcF4 { index } => {
                    if index >= 3 {
                        return Err(ConfigError::new(&path, "invalid F4 ADC index"));
                    }
                    Component::AdcF4(Box::new(crate::ip::adc_f4::AdcF4::new(index)))
                }
                ModelConfig::AdcF4Common => Component::AdcF4Common(Default::default()),
                ModelConfig::Adc(p) => {
                    if ![p.vdda, p.vrefint, p.vbat, p.vsense]
                        .iter()
                        .all(|v| v.is_finite())
                        || p.vdda <= 0.0
                    {
                        return Err(ConfigError::new(&path, "invalid analog references"));
                    }
                    Component::Adc(Box::new(crate::ip::adc::Adc::new(p)))
                }
                ModelConfig::Timer(p) => {
                    if !matches!(p.bits, 16 | 32)
                        || p.clock_divider == 0
                        || p.rep_bits > 16
                        || p.channels > 4
                    {
                        return Err(ConfigError::new(
                            format!("{path}.timer"),
                            "bits must be 16/32, clock divider nonzero, rep_bits 0..=16",
                        ));
                    }
                    Component::Timer(Box::new(Timer::new(p)))
                }
                ModelConfig::Gpio(p) => {
                    if p.port >= 16 {
                        return Err(ConfigError::new(
                            format!("{path}.gpio.port"),
                            "must be 0..15",
                        ));
                    }
                    Component::Gpio(Gpio::with_afr(
                        p,
                        self.digital
                            .gpio_afr
                            .get(&instance.name)
                            .copied()
                            .unwrap_or_default(),
                    ))
                }
                ModelConfig::Exti(p) => Component::Exti(Exti::new(p)),
                ModelConfig::ExtiV2 => Component::Exti(Exti::v2()),
                ModelConfig::Syscfg(p) => Component::Syscfg(Syscfg::new(p)),
                ModelConfig::Usart(p) => {
                    if p.clock_divider == 0 {
                        return Err(ConfigError::new(
                            format!("{path}.usart"),
                            "clock divider must be nonzero",
                        ));
                    }
                    Component::Usart(Usart::new(p))
                }
            };
            let mut ports = Vec::new();
            if matches!(model, Component::Timer(_)) {
                ports.push((
                    "update".to_owned(),
                    Port::Update,
                    Signal::Pulse,
                    Direction::Output,
                ));
                ports.push((
                    "trigger".to_owned(),
                    Port::Trigger,
                    Signal::Pulse,
                    Direction::Input,
                ));
                for (port, name) in ["trgo", "trgo2", "oc1", "oc2", "oc3", "oc4"]
                    .into_iter()
                    .enumerate()
                {
                    ports.push((
                        name.into(),
                        Port::TimerOutput(port as u8),
                        Signal::Pulse,
                        Direction::Output,
                    ));
                }
                for port in 0..16 {
                    ports.push((
                        format!("itr{port}"),
                        Port::TimerInput(port),
                        Signal::Pulse,
                        Direction::Input,
                    ));
                }
            }
            for port in 0..model.irq_ports() {
                let name = if matches!(
                    model,
                    Component::Exti(_)
                        | Component::DmaF4(_)
                        | Component::Gpdma(_)
                        | Component::Rtc(_)
                        | Component::I2cV1(_)
                        | Component::I2c(_)
                        | Component::BxCan(_)
                        | Component::FdCan(_)
                ) {
                    format!("irq{port}")
                } else if matches!(model, Component::Timer(_)) && port > 0 {
                    ["irq", "irq_up", "irq_cc", "irq_trg", "irq_brk"][port as usize].into()
                } else {
                    "irq".into()
                };
                ports.push((name, Port::Irq(port), Signal::Level, Direction::Output));
            }
            for (name, port, signal, direction) in ports {
                endpoints.insert(
                    format!("{}.{name}", instance.name),
                    Endpoint {
                        component: Some(id),
                        port,
                        signal,
                        direction,
                    },
                );
            }
            regions.push(Region {
                base: instance.base,
                size: self.window(instance),
                component: id,
            });
            if matches!(model, Component::Adc(_)) {
                for p in 0..64 {
                    endpoints.insert(
                        format!(
                            "{}.{}{sel}",
                            instance.name,
                            if p < 32 { "ext" } else { "jext" },
                            sel = p % 32
                        ),
                        Endpoint {
                            component: Some(id),
                            port: Port::TimerInput(p),
                            signal: Signal::Pulse,
                            direction: Direction::Input,
                        },
                    );
                }
            }
            components.push(model);
        }
        for line in 0..self.irq_lines {
            endpoints.insert(
                format!("irq.{line}"),
                Endpoint {
                    component: None,
                    port: Port::Line(line),
                    signal: Signal::Level,
                    direction: Direction::Input,
                },
            );
        }
        let mut allowed = BTreeSet::new();
        for (i, (from, to)) in self.allowed_triggers.iter().enumerate() {
            let valid = endpoints
                .get(from)
                .zip(endpoints.get(to))
                .is_some_and(|(f, t)| {
                    f.port.pulse_output().is_some() && t.port.pulse_input().is_some()
                });
            if !valid {
                return Err(ConfigError::new(
                    format!("allowed_triggers[{i}]"),
                    "unknown or invalid trigger endpoints",
                ));
            }
            allowed.insert((from.clone(), to.clone()));
        }
        let addresses = AddressMap::new(regions)?;
        let mut irqs = IrqRouter::new(components.iter().map(Component::irq_ports), self.irq_lines);
        let mut triggers = TriggerRouter::new(components.len());
        let mut seen = BTreeSet::new();
        let mut pulse_edges = BTreeSet::new();
        for (i, route) in self.routes.iter().enumerate() {
            let path = format!("routes[{i}]");
            let from = endpoints
                .get(&route.from)
                .ok_or_else(|| ConfigError::new(format!("{path}.from"), "unknown endpoint"))?;
            let to = endpoints
                .get(&route.to)
                .ok_or_else(|| ConfigError::new(format!("{path}.to"), "unknown endpoint"))?;
            if from.direction != Direction::Output || to.direction != Direction::Input {
                return Err(ConfigError::new(
                    &path,
                    "route direction must be output to input",
                ));
            }
            if from.signal != to.signal {
                return Err(ConfigError::new(&path, "signal types do not match"));
            }
            if !seen.insert((route.from.clone(), route.to.clone())) {
                return Err(ConfigError::new(
                    &path,
                    "duplicate route would duplicate a delivery",
                ));
            }
            match (from.port, to.port) {
                (Port::Irq(port), Port::Line(line)) => {
                    irqs.connect(from.component.unwrap(), port, line)
                }
                (f, t) if f.pulse_output().is_some() && t.pulse_input().is_some() => {
                    if !pulse_edges.insert((
                        from.component,
                        f.pulse_output(),
                        to.component,
                        t.pulse_input(),
                    )) {
                        return Err(ConfigError::new(
                            &path,
                            "duplicate physical trigger route through aliases",
                        ));
                    }
                    if !allowed.contains(&(route.from.clone(), route.to.clone())) {
                        return Err(ConfigError::new(
                            &path,
                            "trigger mapping not supported by chip",
                        ));
                    }
                    triggers.connect(
                        from.component.unwrap(),
                        f.pulse_output().unwrap(),
                        to.component.unwrap(),
                        t.pulse_input().unwrap(),
                    );
                    if let Component::Timer(timer) = &mut components[to.component.unwrap().0] {
                        timer.connect_itr(t.pulse_input().unwrap());
                    }
                    if let Component::Adc(adc) = &mut components[to.component.unwrap().0] {
                        adc.connect_trigger(t.pulse_input().unwrap());
                    }
                }
                _ => return Err(ConfigError::new(&path, "unsupported connection")),
            }
        }
        let pins = pinmux::PinMux::new(&self.instances, &self.digital)?;
        let domains = connections::Domains::assemble(&self.instances, &self.connections, &pins)?;
        for &(controller, request, _, _) in &domains.dma {
            if let Component::Gpdma(d) = &mut components[controller.0] {
                d.connect_request(request);
            }
        }
        Ok(Assembly {
            domains,
            pins,
            components,
            addresses,
            irqs,
            triggers,
        })
    }
}
