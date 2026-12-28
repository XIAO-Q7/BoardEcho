//! Backup domain and LPTIM kernel clocks, STM32H563ZI.
use super::*;
use crate::{
    chip::{
        connections::{KernelClock, RtcBinding, TiClockBinding},
        TimerAfBinding,
    },
    ip::rcc::ClockSource::*,
};
pub(super) fn install(c: &mut ChipConfig) {
    for (name, base, model, bit, irq, read) in [
        ("cordic", 0x40023800, ModelConfig::Cordic, 14, 111, 114),
        ("fmac", 0x40023c00, ModelConfig::Fmac, 15, 112, 116),
    ] {
        c.instances.push(Instance {
            name: name.into(),
            base,
            model,
        });
        c.connections.clocks.push(ClockBinding {
            rcc: "rcc".into(),
            target: name.into(),
            enable: 0x88,
            bit,
            bus: 0,
            kernel: None,
        });
        c.routes.push(Route {
            from: format!("{name}.irq"),
            to: format!("irq.{irq}"),
        });
        request(c, name, read, 0);
        request(c, name, read + 1, 1);
    }
    for (name, base, ram, irq) in [
        ("fdcan1", 0x4000a400, 0x4000ac00, 39),
        ("fdcan2", 0x4000a800, 0x4000af50, 109),
    ] {
        c.instances.push(Instance {
            name: name.into(),
            base,
            model: ModelConfig::FdCan,
        });
        c.connections.window_sizes.insert(name.into(), 0x400);
        c.connections.fdcan_ram.insert(name.into(), ram);
        c.connections.clocks.push(ClockBinding {
            rcc: "rcc".into(),
            target: name.into(),
            enable: 0xa0,
            bit: 9,
            bus: 1,
            kernel: Some(KernelClock {
                offset: 0xe8,
                shift: 8,
                width: 2,
                sources: vec![Hse, Pll(1, 1), Pll(2, 1)],
            }),
        });
        for n in 0..2 {
            c.routes.push(Route {
                from: format!("{name}.irq{n}"),
                to: format!("irq.{}", irq + n),
            });
        }
    }
    c.instances.push(Instance {
        name: "rng".into(),
        base: 0x420c0800,
        model: ModelConfig::Rng(Default::default()),
    });
    c.routes.push(Route {
        from: "rng.irq".into(),
        to: "irq.114".into(),
    });
    c.connections.clocks.push(ClockBinding {
        rcc: "rcc".into(),
        target: "rng".into(),
        enable: 0x8c,
        bit: 18,
        bus: 0,
        kernel: Some(KernelClock {
            offset: 0xe8,
            shift: 4,
            width: 2,
            sources: vec![Hsi48, Pll(1, 1), Lse, Lsi],
        }),
    });
    for (name, base, model, irq) in [
        ("rtc", 0x44007800, ModelConfig::RtcH5, 2),
        ("tamp", 0x44007c00, ModelConfig::Tamp, 4),
    ] {
        c.instances.push(Instance {
            name: name.into(),
            base,
            model,
        });
        c.routes.push(Route {
            from: format!("{name}.irq"),
            to: format!("irq.{irq}"),
        });
        c.connections.clocks.push(ClockBinding {
            target: name.into(),
            rcc: "rcc".into(),
            enable: 0xa8,
            bit: 21,
            bus: 3,
            kernel: None,
        });
        c.connections.rtc.push(RtcBinding {
            rcc: "rcc".into(),
            pwr: "pwr".into(),
            rtc: name.into(),
        });
    }
    c.connections.ti_clocks.push(TiClockBinding {
        rcc: "rcc".into(),
        timer: "tim16".into(),
        selection: 1,
        source: Lsi,
        gate: None,
    });
    for (n, base, irq, bit, dma) in [
        (1u8, 0x44004400, 64, 11, 104),
        (2, 0x40009400, 70, 5, 107),
        (3, 0x44004800, 127, 12, 129),
        (4, 0x44004c00, 128, 13, 0),
        (5, 0x44005000, 129, 14, 132),
        (6, 0x44005400, 130, 15, 135),
    ] {
        let name = format!("lptim{n}");
        let (bus, enable) = if n == 2 { (1, 0xa0) } else { (3, 0xa8) };
        c.instances.push(Instance {
            name: name.clone(),
            base,
            model: ModelConfig::Lptim,
        });
        c.routes.push(Route {
            from: format!("{name}.irq"),
            to: format!("irq.{irq}"),
        });
        c.connections.clocks.push(ClockBinding {
            target: name.clone(),
            rcc: "rcc".into(),
            enable,
            bit,
            bus,
            kernel: Some(KernelClock {
                offset: 0xdc,
                shift: 4 + 4 * n,
                width: 3,
                sources: vec![Bus(bus), Pll(2, 0), Pll(3, 2), Lse, Lsi, Peripheral],
            }),
        });
        if dma != 0 {
            request(c, &name, dma, 0);
        }
    }
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.2".into(),
        af: 5,
        peripheral: "lptim1".into(),
        channel: 0,
        complementary: false,
    });
}
