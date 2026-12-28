//! Static typed acquisition and clock-domain connections, resolved at assembly.
use crate::component::ComponentId;
use crate::ip::rcc::ClockSource;
#[derive(Clone, Debug, Default)]
pub struct Connections {
    pub octo_pads: &'static [(&'static str, u8, u8)],
    /// Timer clock cycles from software UG to basic-timer UIF visibility.
    pub basic_uif_ticks: u8,
    /// Core clocks between exception acceptance and first handler issue.
    pub exception_entry: u8,
    /// Minimum issue interval per controller. Zero selects the one-HCLK minimum.
    pub dma_grant_interval: u32,
    /// Measured extra half HCLK per single-beat SRAM word copy (same/other bank).
    pub dma_word_extra: [u8; 2],
    /// Independent SRAM targets for contention, not additional memory mappings.
    pub dma_ram: Vec<std::ops::Range<u64>>,
    pub dma_flash: Option<std::ops::Range<u64>>,
    /// Optional address-decode aperture per instance; otherwise use the model default.
    pub window_sizes: std::collections::BTreeMap<String, u64>,
    /// Non-contiguous M_CAN message RAM aperture per controller.
    pub fdcan_ram: std::collections::BTreeMap<String, u64>,
    pub adc_pair: Option<[String; 3]>,
    pub adc_f4_group: Option<AdcF4GroupBinding>,
    pub can_pairs: Vec<CanPairBinding>,
    pub rmii: Vec<RmiiBinding>,
    pub rtc: Vec<RtcBinding>,
    pub ti_clocks: Vec<TiClockBinding>,
    pub supplies: Vec<SupplyBinding>,
    pub dac: Vec<DacBinding>,
    pub dma: Vec<DmaBinding>,
    pub clocks: Vec<ClockBinding>,
    pub analog: Vec<AnalogBinding>,
}
#[derive(Clone, Debug)]
pub struct AdcF4GroupBinding {
    pub common: String,
    pub adcs: [String; 3],
}
#[derive(Clone, Debug)]
pub struct CanPairBinding {
    pub master: String,
    pub slave: String,
}
#[derive(Clone, Debug)]
pub struct RmiiBinding {
    pub eth: String,
    pub syscfg: String,
    /// None only for an explicitly always-on fixture.
    pub rcc: Option<String>,
}
#[derive(Clone, Debug)]
pub struct DmaBinding {
    pub controller: String,
    pub request: u8,
    pub source: String,
    pub port: u8,
}
#[derive(Clone, Debug)]
pub struct ClockBinding {
    pub rcc: String,
    pub target: String,
    pub enable: u32,
    pub bit: u8,
    pub bus: u8,
    pub kernel: Option<KernelClock>,
}
#[derive(Clone, Debug)]
pub struct KernelClock {
    pub offset: u32,
    pub shift: u8,
    pub width: u8,
    pub sources: Vec<ClockSource>,
}
#[derive(Clone, Debug)]
pub struct AnalogBinding {
    pub adc: String,
    pub channel: u8,
    pub pin: String,
}
#[derive(Clone, Debug)]
pub struct SupplyBinding {
    pub source: String,
    pub target: String,
    pub offset: u32,
    pub bit: u8,
}
#[derive(Clone, Debug)]
pub struct DacBinding {
    pub dac: String,
    pub channel: u8,
    pub pin: String,
}
#[derive(Clone, Debug)]
pub struct TiClockBinding {
    pub rcc: String,
    pub timer: String,
    pub selection: u8,
    pub source: ClockSource,
    pub gate: Option<(u32, u8)>,
}
#[derive(Clone, Debug)]
pub(crate) struct Domains {
    pub adc_pair: Option<[ComponentId; 3]>,
    pub adc_f4_group: Option<(ComponentId, [ComponentId; 3])>,
    pub can_pairs: Vec<(ComponentId, ComponentId)>,
    pub rmii: Vec<(ComponentId, ComponentId, Option<ComponentId>)>,
    pub rtc: Vec<(ComponentId, ComponentId, ComponentId)>,
    pub controllers: Vec<ComponentId>,
    pub ti_clocks: Vec<(ComponentId, ComponentId, TiClockBinding)>,
    pub supplies: Vec<(ComponentId, ComponentId, u32, u8)>,
    pub dac: Vec<(ComponentId, u8, crate::fabric::pinmux::PinId)>,
    pub dma: Vec<(ComponentId, u8, ComponentId, u8)>,
    pub clocks: Vec<(ComponentId, ComponentId, ClockBinding)>,
    pub analog: Vec<(ComponentId, u8, crate::fabric::pinmux::PinId)>,
    pub held: Vec<bool>,
    pub enabled: Vec<bool>,
    pub frequency: u64,
    pub epoch: u64,
    pub seconds: f64,
}
#[derive(Clone, Debug)]
pub struct RtcBinding {
    pub rcc: String,
    pub pwr: String,
    pub rtc: String,
}
impl Domains {
    pub fn assemble(
        instances: &[super::Instance],
        c: &Connections,
        pins: &crate::fabric::pinmux::PinMux,
    ) -> Result<Self, crate::ConfigError> {
        use super::ModelConfig;
        use crate::ConfigError;
        use std::collections::BTreeSet;
        let id = |name: &str| {
            instances
                .iter()
                .position(|i| i.name == name)
                .map(ComponentId)
                .ok_or_else(|| ConfigError::new("connections", format!("unknown component {name}")))
        };
        let adc_f4_group = if let Some(b) = &c.adc_f4_group {
            let common = id(&b.common)?;
            let [adc1, adc2, adc3] = &b.adcs;
            let adcs = [id(adc1)?, id(adc2)?, id(adc3)?];
            let ordered = adcs.iter().enumerate().all(|(i, id)| {
                matches!(instances[id.0].model, ModelConfig::AdcF4 { index } if usize::from(index) == i)
            });
            if !matches!(instances[common.0].model, ModelConfig::AdcF4Common) || !ordered {
                return Err(ConfigError::new(
                    "connections.adc_f4_group",
                    "expected a common block and ADCs in index order",
                ));
            }
            Some((common, adcs))
        } else {
            None
        };
        let adc_pair = if let Some([common, first, second]) = &c.adc_pair {
            let ids = [id(common)?, id(first)?, id(second)?];
            use crate::ip::adc::Sar;
            if !matches!(instances[ids[0].0].model, ModelConfig::AdcCommon)
                || !matches!(instances[ids[1].0].model,ModelConfig::Adc(p) if p.sar==Sar::Master12)
                || !matches!(instances[ids[2].0].model,ModelConfig::Adc(p) if p.sar==Sar::Slave12)
            {
                return Err(ConfigError::new(
                    "connections.adc_pair",
                    "expected common and ordered SAR pair",
                ));
            }
            Some(ids)
        } else {
            None
        };
        let mut d = Self {
            adc_pair,
            adc_f4_group,
            can_pairs: vec![],
            rmii: vec![],
            rtc: vec![],
            controllers: instances
                .iter()
                .enumerate()
                .filter_map(|(i, x)| {
                    matches!(
                        x.model,
                        ModelConfig::Gpdma { .. }
                            | ModelConfig::DmaF4
                            | ModelConfig::Dma2d
                            | ModelConfig::Eth(_)
                            | ModelConfig::EthQos
                    )
                    .then_some(ComponentId(i))
                })
                .collect(),
            ti_clocks: vec![],
            supplies: vec![],
            dac: vec![],
            dma: vec![],
            clocks: vec![],
            analog: vec![],
            held: vec![false; instances.len()],
            enabled: vec![true; instances.len()],
            frequency: 16_000_000,
            epoch: 0,
            seconds: 0.0,
        };
        let mut paired = BTreeSet::new();
        for b in &c.can_pairs {
            let master = id(&b.master)?;
            let slave = id(&b.slave)?;
            if !matches!(
                instances[master.0].model,
                ModelConfig::BxCan { master: true }
            ) || !matches!(
                instances[slave.0].model,
                ModelConfig::BxCan { master: false }
            ) || !paired.insert(master)
                || !paired.insert(slave)
            {
                return Err(ConfigError::new(
                    "connections.can_pairs",
                    "requires unique bxCAN master and slave endpoints",
                ));
            }
            d.can_pairs.push((master, slave));
        }
        let mut rmii_seen = BTreeSet::new();
        for b in &c.rmii {
            let eth = id(&b.eth)?;
            let syscfg = id(&b.syscfg)?;
            let rcc = b.rcc.as_deref().map(id).transpose()?;
            use crate::ip::rcc::Layout;
            let valid = match (
                &instances[eth.0].model,
                &instances[syscfg.0].model,
                rcc.map(|r| &instances[r.0].model),
            ) {
                (
                    ModelConfig::Eth(crate::ip::eth_f4::PhyMode::Pins),
                    ModelConfig::Syscfg(_),
                    clock,
                ) => clock.is_none_or(|m| matches!(m,ModelConfig::Rcc(p) if p.layout==Layout::F4)),
                (
                    ModelConfig::EthQos,
                    ModelConfig::H5Control(crate::ip::h5_control::Kind::Sbs),
                    Some(ModelConfig::Rcc(p)),
                ) => p.layout == Layout::H5,
                _ => false,
            };
            if !valid || !rmii_seen.insert(eth) {
                return Err(ConfigError::new(
                    "connections.rmii",
                    "requires matching Ethernet, system and clock endpoints",
                ));
            }
            d.rmii.push((eth, syscfg, rcc));
        }
        let mut seen = BTreeSet::new();
        for b in &c.dma {
            let ctl = id(&b.controller)?;
            let src = id(&b.source)?;
            let requests = match instances[ctl.0].model {
                ModelConfig::Gpdma { .. } => 136,
                ModelConfig::DmaF4 => 64,
                _ => 0,
            };
            if b.request >= requests
                || !seen.insert((ctl, b.request))
                || !matches!(instances[src.0].model,ModelConfig::Adc(_) | ModelConfig::AdcF4 {..} | ModelConfig::Lptim | ModelConfig::OctoSpi{..} | ModelConfig::HashU5 if b.port==0)
                    && !matches!(instances[src.0].model,ModelConfig::Timer(_) if matches!(b.port,0..=4|6))
                    && !matches!(instances[src.0].model,ModelConfig::Cordic|ModelConfig::Fmac|ModelConfig::Usart(_) | ModelConfig::AesU5 | ModelConfig::Dac{v1:false,..} if b.port<=1)
                    && !matches!(instances[src.0].model,ModelConfig::SpiV1|ModelConfig::SpiV2{..} if b.port<=1)
                    && !matches!(instances[src.0].model,ModelConfig::I2c | ModelConfig::I2cV1 if b.port<=1)
                    && !matches!(instances[src.0].model,ModelConfig::UsartV2 | ModelConfig::Lpuart if b.port<=1)
            {
                return Err(ConfigError::new(
                    "connections.dma",
                    "invalid or duplicate endpoint",
                ));
            }
            d.dma.push((ctl, b.request, src, b.port));
        }
        let mut targets = BTreeSet::new();
        for b in &c.clocks {
            let rcc = id(&b.rcc)?;
            let target = id(&b.target)?;
            if !matches!(instances[rcc.0].model, ModelConfig::Rcc(_))
                || rcc == target
                || b.enable < 0x28
                || b.enable >= 0x400
                || b.enable % 4 != 0
                || b.bit >= 32
                || b.bus > 3
                || !targets.insert(target)
            {
                return Err(ConfigError::new(
                    "connections.clocks",
                    "invalid or duplicate clock binding",
                ));
            }
            if let Some(k) = &b.kernel {
                if !matches!(
                    instances[target.0].model,
                    ModelConfig::Adc(_)
                        | ModelConfig::OtgFsU5
                        | ModelConfig::SpiV2 { .. }
                        | ModelConfig::I2c
                        | ModelConfig::OctoSpi { .. }
                        | ModelConfig::UsbDrd
                        | ModelConfig::Rng(_)
                        | ModelConfig::Lptim
                        | ModelConfig::Lpuart
                        | ModelConfig::UsartV2
                        | ModelConfig::FdCan
                ) {
                    return Err(ConfigError::new(
                        "connections.clocks",
                        "target does not support kernel clock selection",
                    ));
                }
                if k.width == 0
                    || k.width > 5
                    || u32::from(k.shift) + u32::from(k.width) > 32
                    || k.offset >= 0x400
                    || k.offset % 4 != 0
                    || k.sources.len() > 1 << k.width
                    || k.sources.iter().any(|s| {
                        matches!(s,ClockSource::Bus(b) if *b>3)
                            || matches!(s,ClockSource::Pll(n,o) if !(1..=3).contains(n)||*o>=3)
                    })
                {
                    return Err(ConfigError::new(
                        "connections.clocks",
                        "invalid kernel selection",
                    ));
                }
            }
            d.clocks.push((rcc, target, b.clone()));
        }
        let mut channels = BTreeSet::new();
        for b in &c.analog {
            let adc = id(&b.adc)?;
            if b.channel >= 20
                || !matches!(instances[adc.0].model, ModelConfig::Adc(_))
                    && !matches!(instances[adc.0].model, ModelConfig::AdcF4 {..} if b.channel < 16)
                || !channels.insert((adc, b.channel))
            {
                return Err(ConfigError::new(
                    "connections.analog",
                    "invalid ADC channel",
                ));
            }
            let pin = pins
                .pin_id(&b.pin)
                .ok_or_else(|| ConfigError::new("connections.analog", "unknown pin"))?;
            d.analog.push((adc, b.channel, pin));
        }
        for b in &c.supplies {
            let src = id(&b.source)?;
            let dst = id(&b.target)?;
            if b.bit >= 32
                || b.offset >= 0x400
                || !matches!(instances[src.0].model, ModelConfig::Pwr { .. })
                || !matches!(
                    instances[dst.0].model,
                    ModelConfig::Adc(_) | ModelConfig::OtgFsU5
                )
            {
                return Err(ConfigError::new("connections.supplies", "invalid supply"));
            }
            d.supplies.push((src, dst, b.offset, b.bit));
        }
        for b in &c.dac {
            let dac = id(&b.dac)?;
            let pin = pins
                .pin_id(&b.pin)
                .ok_or_else(|| ConfigError::new("connections.dac", "unknown pin"))?;
            if b.channel >= 2 || !matches!(instances[dac.0].model, ModelConfig::Dac { .. }) {
                return Err(ConfigError::new("connections.dac", "invalid output"));
            }
            d.dac.push((dac, b.channel, pin));
        }
        for b in &c.ti_clocks {
            let rcc = id(&b.rcc)?;
            let t = id(&b.timer)?;
            if !matches!(instances[rcc.0].model, ModelConfig::Rcc(_))
                || !matches!(instances[t.0].model, ModelConfig::Timer(_))
                || b.selection == 0
                || b.selection > 15
                || b.gate
                    .is_some_and(|(o, b)| o >= 0x400 || o % 4 != 0 || b >= 32)
            {
                return Err(ConfigError::new("connections.ti_clocks", "invalid source"));
            }
            d.ti_clocks.push((rcc, t, b.clone()));
        }
        for b in &c.rtc {
            let rcc = id(&b.rcc)?;
            let pwr = id(&b.pwr)?;
            let rtc = id(&b.rtc)?;
            use crate::ip::{rcc::Layout, sysblock::SysKind};
            let valid = match (
                &instances[rcc.0].model,
                &instances[pwr.0].model,
                &instances[rtc.0].model,
            ) {
                (
                    ModelConfig::Rcc(p),
                    ModelConfig::System(s),
                    ModelConfig::RtcH5 | ModelConfig::Tamp,
                ) => p.layout == Layout::H5 && s.kind == SysKind::PwrH5,
                (
                    ModelConfig::Rcc(p),
                    ModelConfig::Pwr { u5: true, .. },
                    ModelConfig::RtcU5 | ModelConfig::Tamp,
                ) => p.layout == Layout::U5,
                (ModelConfig::Rcc(p), ModelConfig::Pwr { u5: false, .. }, ModelConfig::Rtc) => {
                    p.layout == Layout::F4
                }
                _ => false,
            };
            if !valid {
                return Err(ConfigError::new(
                    "connections.rtc",
                    "matching RCC, PWR and backup-domain endpoints required",
                ));
            }
            d.rtc.push((rcc, pwr, rtc));
        }
        Ok(d)
    }
}
