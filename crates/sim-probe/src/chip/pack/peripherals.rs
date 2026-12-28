use super::*;
use crate::chip::{
    connections::{ClockBinding, DmaBinding},
    Instance,
};
use crate::ip::sysblock::SysKind;
pub fn model_kind(m: &M) -> &'static str {
    match m {
        M::Eth(_) | M::EthQos => "eth",
        M::OctoSpi { .. } => "octospi",
        M::H5Control(k) => {
            use crate::ip::h5_control::Kind::*;
            match k {
                Sbs => "sbs",
                Dts => "dts",
                Crs => "crs",
                Vref => "vrefbuf",
                Dcache => "dcache",
                Ramcfg => "ramcfg",
            }
        }
        M::FdCan | M::BxCan { .. } => "can",
        M::UsbDrd => "usb_drd_fs",
        M::OtgFs | M::OtgFsU5 => "otg_fs",
        M::AesU5 => "aes",
        M::HashU5 => "hash",
        M::FlashH5 { .. } | M::FlashU5 { .. } | M::FlashF4 { .. } => "flash",
        M::System(p) => match p.kind {
            SysKind::DbgmcuH5 | SysKind::DbgmcuF4 | SysKind::DbgmcuU5 => "dbgmcu",
            SysKind::SyscfgU5 => "syscfg",
            SysKind::Registers => "registers",
            SysKind::Icache => "icache",
            SysKind::PwrH5 => "pwr",
            SysKind::Dcache => "dcache",
            SysKind::Ramcfg => "ramcfg",
            SysKind::Vrefbuf => "vrefbuf",
        },
        M::Crc { .. } => "crc",
        M::Rng(_) => "rng",
        M::Cordic => "cordic",
        M::Fmac => "fmac",
        M::UsartV2 | M::Usart(_) => "usart",
        M::Lpuart => "lpuart",
        M::RtcU5 | M::RtcH5 | M::Rtc => "rtc",
        M::Tamp => "tamp",
        M::Lptim => "lptim",
        M::I2c | M::I2cV1 => "i2c",
        M::SpiV2 { .. } | M::SpiV1 => "spi",
        M::Iwdg { .. } | M::IwdgSync { .. } => "iwdg",
        M::Wwdg { .. } => "wwdg",
        M::Dac { .. } => "dac",
        M::Pwr { .. } => "pwr",
        M::Dma2d => "dma2d",
        M::DmaF4 | M::Gpdma { .. } => "dma",
        M::Rcc(_) => "rcc",
        M::AdcF4 { .. } | M::Adc(_) => "adc",
        M::AdcCommon | M::AdcF4Common => "adc_common",
        M::Timer(_) => "tim",
        M::Gpio(_) => "gpio",
        M::Exti(_) | M::ExtiV2 => "exti",
        M::Syscfg(_) => "syscfg",
    }
}
pub(super) fn install(templates: &[Instance], chip: &mut ChipConfig, mut m: Map) -> R<()> {
    let name = string(&mut m, "name")?;
    let k = string(&mut m, "kind")?;
    let k = match k.as_str() {
        "uart" => "usart",
        "timer" => "tim",
        k => k,
    };
    let base = number(&m.remove("base").ok_or("missing ip.base")?, "base")?;
    let source = m
        .remove("template")
        .map(|v| match v {
            V::String(s) => Ok(s),
            _ => Err("expected string template"),
        })
        .transpose()?;
    let template = templates
        .iter()
        .filter(|i| model_kind(&i.model) == k && source.as_ref().is_none_or(|s| *s == i.name))
        .min_by_key(|i| i.name != name)
        .ok_or_else(|| format!("unknown IP kind {k} in this family"))?;
    let mut model = template.model.clone();
    if let Some(params) = m.remove("params") {
        let V::Object(params) = params else {
            return Err("expected inline params table".into());
        };
        for (key, v) in params {
            if m.insert(key.clone(), v).is_some() {
                return Err(format!("duplicate IP parameter {key}"));
            }
        }
    }

    macro_rules! field {($v:expr,$($k:ident),+)=>{$($v.$k=num(&mut m,stringify!($k),$v.$k)?;)+}}
    macro_rules! boolean {($v:expr,$($k:ident),+)=>{$($v.$k=flag(&mut m,stringify!($k),$v.$k)?;)+}}
    match &mut model {
        M::Eth(mode) if m.contains_key("phy_mode") => {
            use crate::ip::eth_f4::PhyMode;
            *mode = match string(&mut m, "phy_mode")?.as_str() {
                "none" => PhyMode::None,
                "pins" => PhyMode::Pins,
                "internal" => {
                    let address = num(&mut m, "phy_addr", 0u8)?;
                    if address > 31 {
                        return Err("invalid phy_addr".into());
                    }
                    PhyMode::Internal {
                        address,
                        link_up: flag(&mut m, "link_up", true)?,
                    }
                }
                _ => return Err("invalid phy_mode".into()),
            }
        }
        M::System(p) => {
            field!(p, trim, ccvr);
            boolean!(p, vref_pin);
        }
        M::Adc(p) => {
            for (k, dst) in [
                ("vdda_mv", &mut p.vdda),
                ("vrefint_mv", &mut p.vrefint),
                ("vbat_mv", &mut p.vbat),
                ("vsense_mv", &mut p.vsense),
            ] {
                if let Some(v) = m.remove(k) {
                    *dst = f64::from(number::<u32>(&v, k)?) / 1000.0
                }
            }
        }
        M::Dac { vref, otrim, .. } => {
            if let Some(v) = m.remove("vref_mv") {
                *vref = f64::from(number::<u32>(&v, "vref_mv")?) / 1000.0
            }
            if let Some(v) = m.remove("otrim") {
                let a = v
                    .as_array()
                    .filter(|a| a.len() == 2)
                    .ok_or("expected two otrim words")?;
                *otrim = [number(&a[0], "otrim")?, number(&a[1], "otrim")?];
            }
        }
        M::Iwdg { lsi_hz, .. } | M::IwdgSync { lsi_hz } => {
            if let Some(v) = m.remove("lsi_hz") {
                *lsi_hz = f64::from(number::<u32>(&v, "lsi_hz")?)
            }
        }
        M::Gpio(p) => {
            field!(p, port, moder_reset, pupdr_reset);
            p.speed_reset = num(&mut m, "ospeedr_reset", p.speed_reset)?;
            boolean!(p, has_brr);
            if let Some(v) = m.remove("afr") {
                let a = v
                    .as_array()
                    .filter(|a| a.len() == 2)
                    .ok_or("afr requires two words")?;
                chip.digital
                    .gpio_afr
                    .insert(name.clone(), [number(&a[0], "afr")?, number(&a[1], "afr")?]);
            }
        }
        M::Timer(p) => {
            field!(p, bits, clock_divider, channels, rep_bits);
            boolean!(p, updown, v2);
            if let Some(v) = m.remove("advanced") {
                p.advanced = if v == V::Bool(false) {
                    None
                } else {
                    let mask = number::<u8>(&v, "advanced")?;
                    if mask > 15 {
                        return Err("invalid complementary channel mask".into());
                    }
                    Some(mask)
                }
            }
        }
        M::Usart(p) => {
            field!(p, clock_divider);
        }
        M::AdcF4 { index } => *index = num(&mut m, "index", *index)?,
        M::Gpdma {
            channels,
            two_d_from,
        } => {
            *channels = num(&mut m, "channels", *channels)?;
            *two_d_from = num(&mut m, "two_d_from", *two_d_from)?
        }
        M::BxCan { master } => *master = flag(&mut m, "master", *master)?,
        M::SpiV2 { fifo_bytes } => *fifo_bytes = num(&mut m, "fifo_bytes", *fifo_bytes)?,
        M::Rng(p) => {
            field!(p, seed);
            if m.contains_key("fault") {
                use crate::ip::rng::RngFault;
                p.fault = match string(&mut m, "fault")?.as_str() {
                    "none" => None,
                    "seed" => Some(RngFault::Seed),
                    "clock" => Some(RngFault::Clock),
                    _ => return Err("invalid RNG fault".into()),
                }
            }
        }
        M::Exti(p) => {
            boolean!(p, latch_masked_edges);
        }
        M::Syscfg(p) => {
            field!(p, valid_ports);
        }
        M::Pwr { smps, .. } => *smps = flag(&mut m, "smps", *smps)?,
        M::Crc { programmable } => *programmable = flag(&mut m, "programmable", *programmable)?,
        M::Rcc(p) => {
            field!(p, hse_startup, pll_lock, lsi_startup);
        }
        _ => (),
    }
    let size = num(&mut m, "size", model.region_size())?;
    if size == 0 || size > 0x40000 || !size.is_multiple_of(4) {
        return Err("invalid IP size".into());
    }
    if let M::System(p) = &mut model {
        p.size = size as u32;
    }
    finish(m)?;
    chip.connections.window_sizes.insert(name.clone(), size);
    let inst = Instance { name, base, model };
    if let Some(i) = chip.instances.iter_mut().find(|i| i.name == inst.name) {
        *i = inst
    } else {
        chip.instances.push(inst)
    }
    Ok(())
}
pub(super) fn connect(c: &mut ChipConfig, m: &mut Map) -> R<()> {
    fn req<T: TryFrom<u64>>(m: &mut Map, k: &str) -> R<T> {
        number(&m.remove(k).ok_or_else(|| format!("missing {k}"))?, k)
    }
    match string(m, "kind")?.as_str() {
        "clock" => {
            let target = string(m, "target")?;
            c.connections.clocks.retain(|b| b.target != target);
            c.connections.clocks.push(ClockBinding {
                rcc: string(m, "rcc")?,
                target,
                enable: req(m, "enable")?,
                bit: req(m, "bit")?,
                bus: req(m, "bus")?,
                kernel: None,
            })
        }
        "usart_af" => {
            let pin = string(m, "pin")?;
            let af = req(m, "af")?;
            let peripheral = string(m, "peripheral")?;
            let signal = match string(m, "signal")?.as_str() {
                "tx" => crate::chip::UsartSignal::Tx,
                "rx" => crate::chip::UsartSignal::Rx,
                _ => return Err("invalid USART signal".into()),
            };
            c.digital.af.retain(|b| b.pin != pin || b.af != af);
            c.digital.af.push(crate::chip::AfBinding {
                pin,
                af,
                peripheral,
                signal,
            });
        }
        "spi_af" => {
            use crate::ip::spi_v1::SpiSignal::*;
            let pin = string(m, "pin")?;
            let af = req(m, "af")?;
            let peripheral = string(m, "peripheral")?;
            let signal = match string(m, "signal")?.as_str() {
                "mosi" => Mosi,
                "miso" => Miso,
                "nss" => Nss,
                "sck" => Sck,
                _ => return Err("invalid SPI signal".into()),
            };
            c.digital.spi_af.retain(|b| b.pin != pin || b.af != af);
            c.digital.spi_af.push(crate::chip::SpiAfBinding {
                pin,
                af,
                peripheral,
                signal,
            });
        }
        "i2c_af" => {
            let pin = string(m, "pin")?;
            let af = req(m, "af")?;
            let peripheral = string(m, "peripheral")?;
            let port = match string(m, "signal")?.as_str() {
                "scl" => 0,
                "sda" => 1,
                _ => return Err("invalid I2C signal".into()),
            };
            c.digital.i2c_af.retain(|b| b.pin != pin || b.af != af);
            c.digital.i2c_af.push(crate::chip::I2cAfBinding {
                pin,
                af,
                peripheral,
                port,
            });
        }
        "timer_af" => {
            let pin = string(m, "pin")?;
            let af = req(m, "af")?;
            let peripheral = string(m, "peripheral")?;
            let channel = req(m, "channel")?;
            let complementary = flag(m, "complementary", false)?;
            c.digital.timer_af.retain(|b| b.pin != pin || b.af != af);
            c.digital.timer_af.push(crate::chip::TimerAfBinding {
                pin,
                af,
                peripheral,
                channel,
                complementary,
            });
        }
        "dma" => c.connections.dma.push(DmaBinding {
            controller: string(m, "controller")?,
            source: string(m, "source")?,
            port: req(m, "port")?,
            request: req(m, "request")?,
        }),
        _ => return Err("unknown connection kind".into()),
    }
    Ok(())
}
