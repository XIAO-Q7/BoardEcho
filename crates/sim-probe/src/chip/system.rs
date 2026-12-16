//! System-clock peripheral banks, not complete MCU descriptions.
use super::*;
use crate::ip::rcc::RccParams;
use connections::{ClockBinding, RtcBinding};
pub fn f429() -> ChipConfig {
    let bank = timer_banks::stm32f429();
    let mut c = bank.config;
    c.instances.extend([
        Instance {
            name: "rcc".into(),
            base: 0x40023800,
            model: ModelConfig::Rcc(RccParams::f429()),
        },
        Instance {
            name: "pwr".into(),
            base: 0x40007000,
            model: ModelConfig::Pwr {
                u5: false,
                smps: false,
            },
        },
        Instance {
            name: "iwdg".into(),
            base: 0x40003000,
            model: ModelConfig::Iwdg {
                v1: true,
                lsi_hz: 32000.0,
            },
        },
        Instance {
            name: "rtc".into(),
            base: 0x40002800,
            model: ModelConfig::Rtc,
        },
    ]);
    c.connections.rtc.push(RtcBinding {
        rcc: "rcc".into(),
        pwr: "pwr".into(),
        rtc: "rtc".into(),
    });
    for (port, line) in [(0, 41), (1, 3), (2, 2)] {
        c.routes.push(Route {
            from: format!("rtc.irq{port}"),
            to: format!("irq.{line}"),
        });
    }
    for (name, spec) in bank.clock_controls {
        let (reg, bit) = spec.split_once('.').unwrap();
        let (enable, bus) = match reg {
            "APB1ENR" => (0x40, 1),
            "APB2ENR" => (0x44, 2),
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
    c.connections.clocks.push(ClockBinding {
        rcc: "rcc".into(),
        target: "pwr".into(),
        enable: 0x40,
        bit: 28,
        bus: 1,
        kernel: None,
    });
    c
}
pub fn u585() -> ChipConfig {
    let mut c = acquisition::u585();
    c.instances.extend([
        Instance {
            name: "iwdg".into(),
            base: 0x40003000,
            model: ModelConfig::Iwdg {
                v1: false,
                lsi_hz: 32000.0,
            },
        },
        Instance {
            name: "wwdg".into(),
            base: 0x40002c00,
            model: ModelConfig::Wwdg { v1: false },
        },
    ]);
    c.routes.extend([
        Route {
            from: "iwdg.irq".into(),
            to: "irq.27".into(),
        },
        Route {
            from: "wwdg.irq".into(),
            to: "irq.0".into(),
        },
    ]);
    c.connections.clocks.push(ClockBinding {
        rcc: "rcc".into(),
        target: "wwdg".into(),
        enable: 0x9c,
        bit: 11,
        bus: 1,
        kernel: None,
    });
    c
}
