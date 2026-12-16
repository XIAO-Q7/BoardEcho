//! U585 acquisition subset using real target addresses and selector maps.
//! Thumb integer execution only; this does not declare full M33/TrustZone support.
use super::connections::*;
use super::*;
use crate::ip::{
    adc::AdcParams,
    rcc::{ClockSource, RccParams},
};
pub fn u585() -> ChipConfig {
    let bank = timer_banks::stm32u585();
    let mut c = bank.config;
    c.instances.extend([
        Instance {
            name: "adc1".into(),
            base: 0x42028000,
            model: ModelConfig::Adc(AdcParams {
                vbat: 3.2,
                ..Default::default()
            }),
        },
        Instance {
            name: "gpdma1".into(),
            base: 0x40020000,
            model: ModelConfig::Gpdma {
                channels: 16,
                two_d_from: 12,
            },
        },
        Instance {
            name: "rcc".into(),
            base: 0x46020c00,
            model: ModelConfig::Rcc(RccParams {
                hse_hz: 25_000_000,
                ..RccParams::u585()
            }),
        },
        Instance {
            name: "pwr".into(),
            base: 0x46020800,
            model: ModelConfig::Pwr {
                u5: true,
                smps: false,
            },
        },
        Instance {
            name: "dac1".into(),
            base: 0x46021800,
            model: ModelConfig::Dac {
                v1: false,
                vref: 3.3,
                otrim: [13, 18],
            },
        },
    ]);
    for (name, line) in [("adc1.irq", 37), ("dac1.irq", 38)] {
        c.routes.push(Route {
            from: name.into(),
            to: format!("irq.{line}"),
        });
    }
    for ch in 0..16 {
        c.routes.push(Route {
            from: format!("gpdma1.irq{ch}"),
            to: format!("irq.{}", if ch < 8 { 29 + ch } else { 80 + ch - 8 }),
        });
    }
    for (name, spec) in bank.clock_controls {
        let (reg, bit) = spec.split_once('.').unwrap();
        let (enable, bus) = match reg {
            "APB1ENR1" => (0x9c, 1),
            "APB2ENR" => (0xa4, 2),
            _ => unreachable!(),
        };
        c.connections.clocks.push(ClockBinding {
            rcc: "rcc".into(),
            target: name.into(),
            enable,
            bit: bit.parse().unwrap(),
            bus,
            kernel: None,
        });
    }
    for (name, en, bit, bus) in [
        ("gpioa", 0x8c, 0, 0),
        ("gpiob", 0x8c, 1, 0),
        ("gpioc", 0x8c, 2, 0),
        ("gpioh", 0x8c, 7, 0),
        ("gpdma1", 0x88, 0, 0),
        ("dac1", 0x94, 6, 0),
    ] {
        c.connections.clocks.push(ClockBinding {
            rcc: "rcc".into(),
            target: name.into(),
            enable: en,
            bit,
            bus,
            kernel: None,
        });
    }
    c.connections.clocks.push(ClockBinding {
        rcc: "rcc".into(),
        target: "adc1".into(),
        enable: 0x8c,
        bit: 10,
        bus: 0,
        kernel: Some(KernelClock {
            offset: 0xe8,
            shift: 12,
            width: 3,
            sources: vec![
                ClockSource::Hclk,
                ClockSource::Sysclk,
                ClockSource::Pll(2, 2),
                ClockSource::Hse,
                ClockSource::Hsi,
                ClockSource::Msik,
            ],
        }),
    });
    c.connections.supplies.push(SupplyBinding {
        source: "pwr".into(),
        target: "adc1".into(),
        offset: 0x10,
        bit: 30,
    });
    c.connections.dma.push(DmaBinding {
        controller: "gpdma1".into(),
        request: 0,
        source: "adc1".into(),
        port: 0,
    });
    for s in bank.internal_sources {
        let source = match s.source {
            "MCO" => ClockSource::Mco,
            "HSE/32" => ClockSource::Hse32,
            "LSE" => ClockSource::Lse,
            "LSI" => ClockSource::Lsi,
            "MSI/1024" => ClockSource::Msi1024,
            "MSI/4" => ClockSource::Msi4,
            "HSI/256" => ClockSource::Hsi256,
            _ => continue,
        };
        c.connections.ti_clocks.push(TiClockBinding {
            rcc: "rcc".into(),
            timer: s.timer.into(),
            selection: s.selection,
            source,
            gate: s.gate,
        });
    }
    for (controller, request, source, port) in bank.dma_requests {
        c.connections.dma.push(DmaBinding {
            controller: controller.into(),
            request: request as u8,
            source: source.into(),
            port,
        });
    }
    c.allowed_triggers
        .push(("tim1.oc1".into(), "adc1.ext0".into()));
    c.routes.push(Route {
        from: "tim1.oc1".into(),
        to: "adc1.ext0".into(),
    });
    c.allowed_triggers
        .push(("tim1.oc2".into(), "adc1.ext1".into()));
    c.routes.push(Route {
        from: "tim1.oc2".into(),
        to: "adc1.ext1".into(),
    });
    c.allowed_triggers
        .push(("tim1.oc3".into(), "adc1.ext2".into()));
    c.routes.push(Route {
        from: "tim1.oc3".into(),
        to: "adc1.ext2".into(),
    });
    c.allowed_triggers
        .push(("tim2.oc2".into(), "adc1.ext3".into()));
    c.routes.push(Route {
        from: "tim2.oc2".into(),
        to: "adc1.ext3".into(),
    });
    c.allowed_triggers
        .push(("tim3.trgo".into(), "adc1.ext4".into()));
    c.routes.push(Route {
        from: "tim3.trgo".into(),
        to: "adc1.ext4".into(),
    });
    c.allowed_triggers
        .push(("tim4.oc4".into(), "adc1.ext5".into()));
    c.routes.push(Route {
        from: "tim4.oc4".into(),
        to: "adc1.ext5".into(),
    });
    c.allowed_triggers
        .push(("tim8.trgo".into(), "adc1.ext7".into()));
    c.routes.push(Route {
        from: "tim8.trgo".into(),
        to: "adc1.ext7".into(),
    });
    c.allowed_triggers
        .push(("tim8.trgo2".into(), "adc1.ext8".into()));
    c.routes.push(Route {
        from: "tim8.trgo2".into(),
        to: "adc1.ext8".into(),
    });
    c.allowed_triggers
        .push(("tim1.trgo".into(), "adc1.ext9".into()));
    c.routes.push(Route {
        from: "tim1.trgo".into(),
        to: "adc1.ext9".into(),
    });
    c.allowed_triggers
        .push(("tim1.trgo2".into(), "adc1.ext10".into()));
    c.routes.push(Route {
        from: "tim1.trgo2".into(),
        to: "adc1.ext10".into(),
    });
    c.allowed_triggers
        .push(("tim2.trgo".into(), "adc1.ext11".into()));
    c.routes.push(Route {
        from: "tim2.trgo".into(),
        to: "adc1.ext11".into(),
    });
    c.allowed_triggers
        .push(("tim4.trgo".into(), "adc1.ext12".into()));
    c.routes.push(Route {
        from: "tim4.trgo".into(),
        to: "adc1.ext12".into(),
    });
    c.allowed_triggers
        .push(("tim6.trgo".into(), "adc1.ext13".into()));
    c.routes.push(Route {
        from: "tim6.trgo".into(),
        to: "adc1.ext13".into(),
    });
    c.allowed_triggers
        .push(("tim15.trgo".into(), "adc1.ext14".into()));
    c.routes.push(Route {
        from: "tim15.trgo".into(),
        to: "adc1.ext14".into(),
    });
    c.allowed_triggers
        .push(("tim3.oc4".into(), "adc1.ext15".into()));
    c.routes.push(Route {
        from: "tim3.oc4".into(),
        to: "adc1.ext15".into(),
    });
    c.allowed_triggers
        .push(("tim1.trgo".into(), "adc1.jext0".into()));
    c.routes.push(Route {
        from: "tim1.trgo".into(),
        to: "adc1.jext0".into(),
    });
    c.allowed_triggers
        .push(("tim1.oc4".into(), "adc1.jext1".into()));
    c.routes.push(Route {
        from: "tim1.oc4".into(),
        to: "adc1.jext1".into(),
    });
    c.allowed_triggers
        .push(("tim2.trgo".into(), "adc1.jext2".into()));
    c.routes.push(Route {
        from: "tim2.trgo".into(),
        to: "adc1.jext2".into(),
    });
    c.allowed_triggers
        .push(("tim2.oc1".into(), "adc1.jext3".into()));
    c.routes.push(Route {
        from: "tim2.oc1".into(),
        to: "adc1.jext3".into(),
    });
    c.allowed_triggers
        .push(("tim3.oc4".into(), "adc1.jext4".into()));
    c.routes.push(Route {
        from: "tim3.oc4".into(),
        to: "adc1.jext4".into(),
    });
    c.allowed_triggers
        .push(("tim4.trgo".into(), "adc1.jext5".into()));
    c.routes.push(Route {
        from: "tim4.trgo".into(),
        to: "adc1.jext5".into(),
    });
    c.allowed_triggers
        .push(("tim8.oc4".into(), "adc1.jext7".into()));
    c.routes.push(Route {
        from: "tim8.oc4".into(),
        to: "adc1.jext7".into(),
    });
    c.allowed_triggers
        .push(("tim1.trgo2".into(), "adc1.jext8".into()));
    c.routes.push(Route {
        from: "tim1.trgo2".into(),
        to: "adc1.jext8".into(),
    });
    c.allowed_triggers
        .push(("tim8.trgo".into(), "adc1.jext9".into()));
    c.routes.push(Route {
        from: "tim8.trgo".into(),
        to: "adc1.jext9".into(),
    });
    c.allowed_triggers
        .push(("tim8.trgo2".into(), "adc1.jext10".into()));
    c.routes.push(Route {
        from: "tim8.trgo2".into(),
        to: "adc1.jext10".into(),
    });
    c.allowed_triggers
        .push(("tim3.oc3".into(), "adc1.jext11".into()));
    c.routes.push(Route {
        from: "tim3.oc3".into(),
        to: "adc1.jext11".into(),
    });
    c.allowed_triggers
        .push(("tim3.trgo".into(), "adc1.jext12".into()));
    c.routes.push(Route {
        from: "tim3.trgo".into(),
        to: "adc1.jext12".into(),
    });
    c.allowed_triggers
        .push(("tim3.oc1".into(), "adc1.jext13".into()));
    c.routes.push(Route {
        from: "tim3.oc1".into(),
        to: "adc1.jext13".into(),
    });
    c.allowed_triggers
        .push(("tim6.trgo".into(), "adc1.jext14".into()));
    c.routes.push(Route {
        from: "tim6.trgo".into(),
        to: "adc1.jext14".into(),
    });
    c.allowed_triggers
        .push(("tim15.trgo".into(), "adc1.jext15".into()));
    c.routes.push(Route {
        from: "tim15.trgo".into(),
        to: "adc1.jext15".into(),
    });
    c.connections.analog.push(AnalogBinding {
        adc: "adc1".into(),
        channel: 5,
        pin: "gpioa.0".into(),
    });
    c.connections.analog.push(AnalogBinding {
        adc: "adc1".into(),
        channel: 6,
        pin: "gpioa.1".into(),
    });
    c.connections.analog.push(AnalogBinding {
        adc: "adc1".into(),
        channel: 7,
        pin: "gpioa.2".into(),
    });
    c.connections.analog.push(AnalogBinding {
        adc: "adc1".into(),
        channel: 8,
        pin: "gpioa.3".into(),
    });
    c.connections.analog.push(AnalogBinding {
        adc: "adc1".into(),
        channel: 9,
        pin: "gpioa.4".into(),
    });
    c.connections.dac.push(DacBinding {
        dac: "dac1".into(),
        channel: 0,
        pin: "gpioa.4".into(),
    });
    c.connections.analog.push(AnalogBinding {
        adc: "adc1".into(),
        channel: 10,
        pin: "gpioa.5".into(),
    });
    c.connections.dac.push(DacBinding {
        dac: "dac1".into(),
        channel: 1,
        pin: "gpioa.5".into(),
    });
    c.connections.analog.push(AnalogBinding {
        adc: "adc1".into(),
        channel: 11,
        pin: "gpioa.6".into(),
    });
    c.connections.analog.push(AnalogBinding {
        adc: "adc1".into(),
        channel: 12,
        pin: "gpioa.7".into(),
    });
    c.connections.analog.push(AnalogBinding {
        adc: "adc1".into(),
        channel: 15,
        pin: "gpiob.0".into(),
    });
    c.connections.analog.push(AnalogBinding {
        adc: "adc1".into(),
        channel: 16,
        pin: "gpiob.1".into(),
    });
    c.connections.analog.push(AnalogBinding {
        adc: "adc1".into(),
        channel: 17,
        pin: "gpiob.2".into(),
    });
    c
}
