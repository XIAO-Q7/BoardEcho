//! Functional IPs outside the clock/serial/timer banks. External PHY remains a board part.
use super::{
    connections::{
        AdcF4GroupBinding, AnalogBinding, CanPairBinding, ClockBinding, DacBinding, KernelClock,
        RmiiBinding,
    },
    target::Stm32 as Target,
    ChipConfig, EthAfBinding, ExtiBinding, Instance, ModelConfig, Route,
};
use crate::ip::{
    eth_f4::{EthSignal, PhyMode},
    exti::{ExtiParams, SyscfgParams},
    rcc::ClockSource,
    rng::RngParams,
    sysblock::{SysKind, SysParams},
};
fn part(
    c: &mut ChipConfig,
    name: &str,
    base: u64,
    model: ModelConfig,
    irq: Option<usize>,
    clock: Option<(u32, u8, u8)>,
) {
    c.instances.push(Instance {
        name: name.into(),
        base,
        model,
    });
    if let Some(line) = irq {
        c.routes.push(Route {
            from: format!("{name}.irq"),
            to: format!("irq.{line}"),
        });
    }
    if let Some((enable, bit, bus)) = clock {
        c.connections.clocks.push(ClockBinding {
            rcc: "rcc".into(),
            target: name.into(),
            enable,
            bit,
            bus,
            kernel: None,
        });
    }
}
fn f429_analog(c: &mut ChipConfig) {
    part(
        c,
        "dac",
        0x4000_7400,
        ModelConfig::Dac {
            v1: true,
            vref: 3.3,
            otrim: [0; 2],
        },
        Some(54),
        Some((0x40, 29, 1)),
    );
    for channel in 0..2 {
        c.connections.dac.push(DacBinding {
            dac: "dac".into(),
            channel,
            pin: format!("gpioa.{}", channel + 4),
        });
    }
    let adcs = ["adc1", "adc2", "adc3"];
    for (i, name) in adcs.into_iter().enumerate() {
        let index = i as u8;
        part(
            c,
            name,
            0x4001_2000 + i as u64 * 0x100,
            ModelConfig::AdcF4 { index },
            Some(18),
            Some((0x44, 8 + index, 2)),
        );
        for channel in 0..16 {
            let (port, pin) = match (index, channel) {
                (2, 4..=8) => ('f', channel + 2),
                (2, 9) => ('f', 3),
                (2, 14..=15) => ('f', channel - 10),
                (_, 0..=7) => ('a', channel),
                (0 | 1, 8..=9) => ('b', channel - 8),
                _ => ('c', channel - 10),
            };
            c.connections.analog.push(AnalogBinding {
                adc: name.into(),
                channel,
                pin: format!("gpio{port}.{pin}"),
            });
        }
    }
    part(
        c,
        "c_adc",
        0x4001_2300,
        ModelConfig::AdcF4Common,
        None,
        Some((0x44, 8, 2)),
    );
    c.connections.adc_f4_group = Some(AdcF4GroupBinding {
        common: "c_adc".into(),
        adcs: adcs.map(String::from),
    });
}
pub(super) fn connect(c: &mut ChipConfig, t: Target) {
    match t {
        Target::Stm32f429zi => {
            f429_analog(c);
            part(
                c,
                "dma2d",
                0x4002_b000,
                ModelConfig::Dma2d,
                Some(90),
                Some((0x30, 23, 0)),
            );
            for (name, base, master, bit, irq) in [
                ("can1", 0x4000_6400, true, 25, 19),
                ("can2", 0x4000_6800, false, 26, 63),
            ] {
                part(
                    c,
                    name,
                    base,
                    ModelConfig::BxCan { master },
                    None,
                    Some((0x40, bit, 1)),
                );
                for port in 0..4 {
                    c.routes.push(Route {
                        from: format!("{name}.irq{port}"),
                        to: format!("irq.{}", irq + port),
                    });
                }
            }
            c.connections.can_pairs.push(CanPairBinding {
                master: "can1".into(),
                slave: "can2".into(),
            });
            part(
                c,
                "crc",
                0x4002_3000,
                ModelConfig::Crc {
                    programmable: false,
                },
                None,
                Some((0x30, 12, 0)),
            );
            part(
                c,
                "wwdg",
                0x4000_2c00,
                ModelConfig::Wwdg { v1: true },
                Some(0),
                Some((0x40, 11, 1)),
            );
            part(
                c,
                "rng",
                0x5006_0800,
                ModelConfig::Rng(RngParams {
                    v1: true,
                    ..Default::default()
                }),
                Some(80),
                Some((0x34, 6, 0)),
            );
            part(
                c,
                "syscfg",
                0x40013800,
                ModelConfig::Syscfg(SyscfgParams { valid_ports: 0x7ff }),
                None,
                Some((0x44, 14, 2)),
            );
            part(
                c,
                "exti",
                0x40013c00,
                ModelConfig::Exti(ExtiParams::default()),
                None,
                None,
            );
            c.digital.exti.push(ExtiBinding {
                exti: "exti".into(),
                syscfg: "syscfg".into(),
            });
            for (port, irq) in [6, 7, 8, 9, 10, 23, 40].into_iter().enumerate() {
                c.routes.push(Route {
                    from: format!("exti.irq{port}"),
                    to: format!("irq.{irq}"),
                });
            }
            part(
                c,
                "flash",
                0x40023c00,
                ModelConfig::FlashF4 {
                    flash_base: 0x08000000,
                },
                Some(4),
                None,
            );
            part(
                c,
                "otg_fs",
                0x50000000,
                ModelConfig::OtgFs,
                Some(67),
                Some((0x34, 7, 0)),
            );
            part(
                c,
                "eth",
                0x40028000,
                ModelConfig::Eth(PhyMode::Pins),
                Some(61),
                Some((0x30, 25, 0)),
            );
            c.connections.rmii.push(RmiiBinding {
                eth: "eth".into(),
                syscfg: "syscfg".into(),
                rcc: Some("rcc".into()),
            });
            for (signal, pin) in [
                (EthSignal::Mdc, "gpioc.1"),
                (EthSignal::Mdio, "gpioa.2"),
                (EthSignal::RefClk, "gpioa.1"),
                (EthSignal::CrsDv, "gpioa.7"),
                (EthSignal::Rxd0, "gpioc.4"),
                (EthSignal::Rxd1, "gpioc.5"),
                (EthSignal::TxEn, "gpiog.11"),
                (EthSignal::Txd0, "gpiog.13"),
                (EthSignal::Txd1, "gpiob.13"),
                (EthSignal::TxEn, "gpiob.11"),
                (EthSignal::Txd0, "gpiob.12"),
            ] {
                c.digital.eth_af.push(EthAfBinding {
                    pin: pin.into(),
                    af: 11,
                    peripheral: "eth".into(),
                    signal,
                });
            }
        }
        Target::Stm32h563zi => {
            part(
                c,
                "eth",
                0x40028000,
                ModelConfig::EthQos,
                Some(106),
                Some((0x88, 19, 0)),
            );
            c.connections.rmii.push(RmiiBinding {
                eth: "eth".into(),
                syscfg: "sbs".into(),
                rcc: Some("rcc".into()),
            });
            for (signal, pin) in [
                (EthSignal::Mdc, "gpioc.1"),
                (EthSignal::Mdio, "gpioa.2"),
                (EthSignal::RefClk, "gpioa.1"),
                (EthSignal::CrsDv, "gpioa.7"),
                (EthSignal::Rxd0, "gpioc.4"),
                (EthSignal::Rxd1, "gpioc.5"),
                (EthSignal::TxEn, "gpiog.11"),
                (EthSignal::Txd0, "gpiog.13"),
                (EthSignal::Txd1, "gpiob.15"),
            ] {
                c.digital.eth_af.push(EthAfBinding {
                    pin: pin.into(),
                    af: 11,
                    peripheral: "eth".into(),
                    signal,
                });
            }
        }
        Target::Stm32u585ci => {
            for (name, base, model, bit, irq) in [
                ("aes", 0x420c_0000, ModelConfig::AesU5, 16, 93),
                ("hash", 0x420c_0400, ModelConfig::HashU5, 17, 96),
            ] {
                part(c, name, base, model, Some(irq), Some((0x8c, bit, 0)));
            }
            for (source, port, request) in [("aes", 0, 87), ("aes", 1, 88), ("hash", 0, 89)] {
                c.connections.dma.push(super::connections::DmaBinding {
                    controller: "gpdma1".into(),
                    request,
                    source: source.into(),
                    port,
                });
            }
            part(
                c,
                "otg_fs",
                0x4204_0000,
                ModelConfig::OtgFsU5,
                Some(73),
                None,
            );
            c.connections.clocks.push(ClockBinding {
                rcc: "rcc".into(),
                target: "otg_fs".into(),
                enable: 0x8c,
                bit: 14,
                bus: 0,
                kernel: Some(KernelClock {
                    offset: 0xe0,
                    shift: 26,
                    width: 2,
                    sources: vec![
                        ClockSource::Hsi48,
                        ClockSource::Pll(2, 1),
                        ClockSource::Pll(1, 1),
                        ClockSource::Msik,
                    ],
                }),
            });
            c.connections
                .supplies
                .push(super::connections::SupplyBinding {
                    source: "pwr".into(),
                    target: "otg_fs".into(),
                    offset: 0x10,
                    bit: 28,
                });
            part(
                c,
                "flash",
                0x4002_2000,
                ModelConfig::FlashU5 {
                    flash_base: 0x0800_0000,
                },
                Some(6),
                None,
            );
            for (name, base, model, irq) in [
                ("rtc", 0x4600_7800, ModelConfig::RtcU5, 2),
                ("tamp", 0x4600_7c00, ModelConfig::Tamp, 4),
            ] {
                part(c, name, base, model, Some(irq), Some((0xa8, 21, 3)));
                c.connections.rtc.push(super::connections::RtcBinding {
                    rcc: "rcc".into(),
                    pwr: "pwr".into(),
                    rtc: name.into(),
                });
            }
            for (name, base, irq, en, bit, bus, mux, shift, request) in [
                ("lptim1", 0x4600_4400, 67, 0xa8, 11, 3, 0xe8, 10, Some(107)),
                ("lptim2", 0x4000_9400, 68, 0xa0, 5, 1, 0xe0, 18, Some(110)),
                ("lptim3", 0x4600_4800, 98, 0xa8, 12, 3, 0xe8, 8, Some(113)),
                ("lptim4", 0x4600_4c00, 110, 0xa8, 13, 3, 0xe8, 8, None),
            ] {
                part(c, name, base, ModelConfig::Lptim, Some(irq), None);
                c.connections.clocks.push(ClockBinding {
                    rcc: "rcc".into(),
                    target: name.into(),
                    enable: en,
                    bit,
                    bus,
                    kernel: Some(KernelClock {
                        offset: mux,
                        shift,
                        width: 2,
                        sources: vec![
                            if bus == 1 {
                                ClockSource::Bus(1)
                            } else {
                                ClockSource::Msik
                            },
                            ClockSource::Lsi,
                            ClockSource::Hsi,
                            ClockSource::Lse,
                        ],
                    }),
                });
                if let Some(request) = request {
                    c.connections.dma.push(super::connections::DmaBinding {
                        controller: "gpdma1".into(),
                        request,
                        source: name.into(),
                        port: 0,
                    });
                }
            }
            part(c, "fdcan1", 0x4000_a400, ModelConfig::FdCan, None, None);
            c.connections.clocks.push(ClockBinding {
                rcc: "rcc".into(),
                target: "fdcan1".into(),
                enable: 0xa0,
                bit: 9,
                bus: 1,
                kernel: Some(KernelClock {
                    offset: 0xe0,
                    shift: 24,
                    width: 2,
                    sources: vec![
                        ClockSource::Hse,
                        ClockSource::Pll(1, 1),
                        ClockSource::Pll(2, 0),
                    ],
                }),
            });
            for port in 0..2 {
                c.routes.push(Route {
                    from: format!("fdcan1.irq{port}"),
                    to: format!("irq.{}", 39 + port),
                });
            }
            part(c, "exti", 0x46022000, ModelConfig::ExtiV2, None, None);
            c.digital.exti.push(ExtiBinding {
                exti: "exti".into(),
                syscfg: "exti".into(),
            });
            for line in 0..16 {
                c.routes.push(Route {
                    from: format!("exti.irq{line}"),
                    to: format!("irq.{}", 11 + line),
                });
            }
            for (name, base, kind, clock) in [
                ("icache", 0x40030400, SysKind::Icache, None),
                ("dcache1", 0x40031400, SysKind::Dcache, Some((0x88, 30, 0))),
                ("syscfg", 0x46000400, SysKind::SyscfgU5, Some((0xa8, 1, 3))),
                ("ramcfg", 0x40026000, SysKind::Ramcfg, Some((0x88, 17, 0))),
                ("vrefbuf", 0x46007400, SysKind::Vrefbuf, Some((0xa8, 20, 3))),
            ] {
                let mut p = SysParams::new(kind);
                if kind == SysKind::Vrefbuf {
                    p.vref_pin = false;
                }
                part(c, name, base, ModelConfig::System(p), None, clock);
            }
            part(
                c,
                "crc",
                0x40023000,
                ModelConfig::Crc { programmable: true },
                None,
                Some((0x88, 12, 0)),
            );
            part(
                c,
                "rng",
                0x420c0800,
                ModelConfig::Rng(Default::default()),
                Some(94),
                Some((0x8c, 18, 0)),
            );
        }
    }
}
