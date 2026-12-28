//! STM32H563ZIT6 (nonsecure, LQFP144). Not derived from an unrelated acquisition board.
use super::{connections::ClockBinding, ChipConfig, ExtiBinding, Instance, ModelConfig, Route};
use crate::ip::{
    gpio::GpioParams,
    rcc::RccParams,
    sysblock::{SysKind, SysParams},
};

mod analog;
mod ospi;
mod retained;
mod serial;
mod timers;
fn pulse(c: &mut ChipConfig, from: String, to: String) {
    c.allowed_triggers.push((from.clone(), to.clone()));
    c.routes.push(Route { from, to });
}
fn request(c: &mut ChipConfig, source: &str, request: u8, port: u8) {
    for controller in ["gpdma1", "gpdma2"] {
        c.connections.dma.push(super::connections::DmaBinding {
            controller: controller.into(),
            request,
            source: source.into(),
            port,
        });
    }
}
pub(super) fn peripherals() -> ChipConfig {
    let mut c = ChipConfig {
        irq_lines: 131,
        ..Default::default()
    };
    // Basic timer APB write visibility, measured on Rev X at PCLK=HCLK.
    c.connections.octo_pads = ospi::PADS;
    c.connections.basic_uif_ticks = 4;
    // Nominal M-profile basic frame; bus stalls and late arrival are not included.
    c.connections.exception_entry = 12;
    // Rev X 3x3 SRAM sweep: 2.5 / 4 clocks including the read and write.
    c.connections.dma_word_extra = [1, 4];
    c.instances.push(Instance {
        name: "rcc".into(),
        base: 0x44020c00,
        model: ModelConfig::Rcc(RccParams::h5()),
    });
    c.routes.push(Route {
        from: "rcc.irq".into(),
        to: "irq.9".into(),
    });
    // The 144-pin non-Q part has no PB11/PE1, and only PH0/PH1.
    c.digital.bonded.extend([(1, 0xf7ff), (4, 0xfffd), (7, 3)]);
    for port in 0..8 {
        let name = format!("gpio{}", char::from(b'a' + port));
        let (moder_reset, pupdr_reset, speed_reset) = match port {
            0 => (0xabffffff, 0x64000000, 0x0c000000),
            1 => (0xfffffebf, 0x100, 0xc0),
            _ => (u32::MAX, 0, 0),
        };
        c.instances.push(Instance {
            name: name.clone(),
            base: 0x42020000 + u64::from(port) * 0x400,
            model: ModelConfig::Gpio(GpioParams {
                port,
                moder_reset,
                pupdr_reset,
                speed_reset,
                has_brr: true,
            }),
        });
        c.connections.clocks.push(ClockBinding {
            rcc: "rcc".into(),
            target: name,
            enable: 0x8c,
            bit: port,
            bus: 0,
            kernel: None,
        });
    }
    c.instances.push(Instance {
        name: "exti".into(),
        base: 0x44022000,
        model: ModelConfig::ExtiV2,
    });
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
    c.instances.push(Instance {
        name: "icache".into(),
        base: 0x40030400,
        model: ModelConfig::System(SysParams::new(SysKind::Icache)),
    });
    c.instances.extend([
        Instance {
            name: "pwr".into(),
            base: 0x44020800,
            model: ModelConfig::System(SysParams::new(SysKind::PwrH5)),
        },
        Instance {
            name: "flash".into(),
            base: 0x40022000,
            model: ModelConfig::FlashH5 {
                flash_base: 0x08000000,
            },
        },
    ]);
    c.routes.push(Route {
        from: "flash.irq".into(),
        to: "irq.6".into(),
    });
    for (index, first_irq) in [(0u8, 27), (1, 90)] {
        let name = format!("gpdma{}", index + 1);
        c.instances.push(Instance {
            name: name.clone(),
            base: 0x40020000 + u64::from(index) * 0x1000,
            model: ModelConfig::Gpdma {
                channels: 8,
                two_d_from: 6,
            },
        });
        c.connections.clocks.push(ClockBinding {
            rcc: "rcc".into(),
            target: name.clone(),
            enable: 0x88,
            bit: index,
            bus: 0,
            kernel: None,
        });
        for ch in 0..8 {
            c.routes.push(Route {
                from: format!("{name}.irq{ch}"),
                to: format!("irq.{}", first_irq + ch),
            });
        }
    }
    // HAL DMA trigger table: TC flag transitions are independent of TCIE.
    for src in 1..=2 {
        for dst in 1..=2 {
            for ch in 0..8 {
                pulse(
                    &mut c,
                    format!("gpdma{src}.tc{ch}"),
                    format!("gpdma{dst}.trig{}", 18 + (src - 1) * 8 + ch),
                );
            }
        }
    }
    c.instances.extend([
        Instance {
            name: "crc".into(),
            base: 0x40023000,
            model: ModelConfig::Crc { programmable: true },
        },
        Instance {
            name: "wwdg".into(),
            base: 0x40002c00,
            model: ModelConfig::Wwdg { v1: false },
        },
        Instance {
            name: "iwdg".into(),
            base: 0x40003000,
            model: ModelConfig::IwdgSync {
                lsi_hz: RccParams::h5().lsi_hz,
            },
        },
    ]);
    for (target, enable, bit, bus) in [("crc", 0x88, 12, 0), ("wwdg", 0x9c, 11, 1)] {
        c.connections.clocks.push(ClockBinding {
            rcc: "rcc".into(),
            target: target.into(),
            enable,
            bit,
            bus,
            kernel: None,
        });
    }
    for (name, line) in [("wwdg", 0), ("iwdg", 35)] {
        c.routes.push(Route {
            from: format!("{name}.irq"),
            to: format!("irq.{line}"),
        });
    }
    c.connections
        .ti_clocks
        .push(super::connections::TiClockBinding {
            rcc: "rcc".into(),
            timer: "tim15".into(),
            selection: 6,
            source: crate::ip::rcc::ClockSource::Mco,
            gate: None,
        });
    use crate::ip::h5_control::Kind::*;
    for (kind, name, base, en, bit, bus, irq) in [
        (Sbs, "sbs", 0x44000400, 0xa8, 1, 3, None),
        (Vref, "vrefbuf", 0x44007400, 0xa8, 20, 3, None),
        (Dts, "dts", 0x40008c00, 0xa0, 3, 1, Some(113)),
        (Crs, "crs", 0x40006000, 0x9c, 24, 1, Some(75)),
        (Dcache, "dcache1", 0x40031400, 0x88, 30, 0, Some(105)),
        (Ramcfg, "ramcfg", 0x40026000, 0x88, 17, 0, Some(5)),
    ] {
        c.instances.push(Instance {
            name: name.into(),
            base,
            model: ModelConfig::H5Control(kind),
        });
        c.connections.clocks.push(ClockBinding {
            rcc: "rcc".into(),
            target: name.into(),
            enable: en,
            bit,
            bus,
            kernel: None,
        });
        if let Some(line) = irq {
            c.routes.push(Route {
                from: format!("{name}.irq"),
                to: format!("irq.{line}"),
            });
        }
    }
    use crate::ip::rcc::ClockSource::{ExternalAudio, Hsi48, Pll};
    c.instances.push(Instance {
        name: "usb".into(),
        base: 0x40016000,
        model: ModelConfig::UsbDrd,
    });
    c.connections.clocks.push(ClockBinding {
        rcc: "rcc".into(),
        target: "usb".into(),
        bus: 2,
        enable: 0xa4,
        bit: 24,
        kernel: Some(super::connections::KernelClock {
            offset: 0xe4,
            shift: 4,
            width: 2,
            sources: vec![ExternalAudio, Pll(1, 1), Pll(3, 1), Hsi48],
        }),
    });
    c.routes.push(Route {
        from: "usb.irq".into(),
        to: "irq.74".into(),
    });
    analog::install(&mut c);
    retained::install(&mut c);
    usarts(&mut c);
    c.instances.push(Instance {
        name: "octospi1".into(),
        base: 0x47001400,
        model: ModelConfig::OctoSpi {
            delay_base: 0x4600f000,
        },
    });
    c.connections.clocks.push(ClockBinding {
        target: "octospi1".into(),
        rcc: "rcc".into(),
        enable: 0x94,
        bit: 20,
        bus: 0,
        kernel: Some(super::connections::KernelClock {
            offset: 0xe4,
            shift: 0,
            width: 2,
            sources: vec![
                crate::ip::rcc::ClockSource::Hclk,
                Pll(1, 1),
                Pll(2, 2),
                crate::ip::rcc::ClockSource::Peripheral,
            ],
        }),
    });
    c.routes.push(Route {
        from: "octospi1.irq".into(),
        to: "irq.78".into(),
    });
    request(&mut c, "octospi1", 57, 0);
    timers::connect(&mut c);
    serial::connect(&mut c);
    c
}

fn usarts(c: &mut ChipConfig) {
    use super::{
        connections::KernelClock,
        AfBinding,
        UsartSignal::{Rx, Tx},
    };
    use crate::ip::rcc::ClockSource::*;
    // APB enable/reset group and kernel selector are independent. In particular
    // UART9/12 use APB1HENR but still consume PCLK1 when the mux is zero.
    for (name, base, irq, bus, enable, bit, offset, shift, rx) in [
        ("usart1", 0x40013800, 58, 2, 0xa4, 14, 0xd8, 0, 21),
        ("usart2", 0x40004400, 59, 1, 0x9c, 17, 0xd8, 3, 23),
        ("usart3", 0x40004800, 60, 1, 0x9c, 18, 0xd8, 6, 25),
        ("uart4", 0x40004c00, 61, 1, 0x9c, 19, 0xd8, 9, 27),
        ("uart5", 0x40005000, 62, 1, 0x9c, 20, 0xd8, 12, 29),
        ("usart6", 0x40006400, 85, 1, 0x9c, 25, 0xd8, 15, 31),
        ("uart7", 0x40007800, 98, 1, 0x9c, 30, 0xd8, 18, 33),
        ("uart8", 0x40007c00, 99, 1, 0x9c, 31, 0xd8, 21, 35),
        ("uart9", 0x40008000, 100, 1, 0xa0, 0, 0xd8, 24, 37),
        ("usart10", 0x40006800, 86, 1, 0x9c, 26, 0xd8, 27, 39),
        ("usart11", 0x40006c00, 87, 1, 0x9c, 27, 0xdc, 0, 41),
        ("uart12", 0x40008400, 101, 1, 0xa0, 1, 0xdc, 4, 43),
        ("lpuart1", 0x44002400, 63, 3, 0xa8, 6, 0xe0, 24, 45),
    ] {
        c.instances.push(Instance {
            name: name.into(),
            base,
            model: if bus == 3 {
                ModelConfig::Lpuart
            } else {
                ModelConfig::UsartV2
            },
        });
        c.routes.push(Route {
            from: format!("{name}.irq"),
            to: format!("irq.{irq}"),
        });
        c.connections.clocks.push(ClockBinding {
            target: name.into(),
            rcc: "rcc".into(),
            enable,
            bit,
            bus,
            kernel: Some(KernelClock {
                offset,
                shift,
                width: 3,
                sources: vec![Bus(bus), Pll(2, 1), Pll(3, 1), Hsi, Csi, Lse],
            }),
        });
        request(c, name, rx, 1);
        request(c, name, rx + 1, 0);
    }
    for (peripheral, pin, af, signal) in [
        ("lpuart1", "gpioa.9", 3, Tx),
        ("lpuart1", "gpioa.10", 3, Rx),
        ("lpuart1", "gpiob.6", 8, Tx),
        ("lpuart1", "gpiob.7", 8, Rx),
        ("uart12", "gpioe.9", 6, Rx),
        ("uart12", "gpiof.5", 6, Rx),
        ("uart12", "gpiog.2", 7, Rx),
        ("uart12", "gpioe.10", 6, Tx),
        ("uart12", "gpiof.2", 6, Tx),
        ("uart12", "gpiog.3", 7, Tx),
        ("uart4", "gpioa.1", 8, Rx),
        ("uart4", "gpioa.11", 6, Rx),
        ("uart4", "gpiob.8", 8, Rx),
        ("uart4", "gpioc.11", 8, Rx),
        ("uart4", "gpiod.0", 8, Rx),
        ("uart4", "gpiod.11", 8, Rx),
        ("uart4", "gpioa.0", 8, Tx),
        ("uart4", "gpioa.12", 6, Tx),
        ("uart4", "gpiob.9", 8, Tx),
        ("uart4", "gpioc.10", 8, Tx),
        ("uart4", "gpiod.1", 8, Tx),
        ("uart4", "gpiod.12", 8, Tx),
        ("uart5", "gpiob.12", 14, Rx),
        ("uart5", "gpiob.15", 14, Rx),
        ("uart5", "gpiob.5", 14, Rx),
        ("uart5", "gpiod.2", 8, Rx),
        ("uart5", "gpiob.13", 14, Tx),
        ("uart5", "gpiob.6", 14, Tx),
        ("uart5", "gpioc.12", 8, Tx),
        ("uart7", "gpioa.8", 11, Rx),
        ("uart7", "gpiob.3", 11, Rx),
        ("uart7", "gpioe.7", 7, Rx),
        ("uart7", "gpiof.6", 7, Rx),
        ("uart7", "gpioa.15", 11, Tx),
        ("uart7", "gpiob.4", 11, Tx),
        ("uart7", "gpioe.8", 7, Tx),
        ("uart7", "gpiof.7", 7, Tx),
        ("uart8", "gpioe.0", 8, Rx),
        ("uart8", "gpioe.2", 8, Tx),
        ("uart9", "gpiod.14", 11, Rx),
        ("uart9", "gpiog.0", 11, Rx),
        ("uart9", "gpiod.15", 11, Tx),
        ("uart9", "gpiog.1", 11, Tx),
        ("usart10", "gpioe.2", 7, Rx),
        ("usart10", "gpiog.11", 6, Rx),
        ("usart10", "gpioe.3", 7, Tx),
        ("usart10", "gpiog.12", 6, Tx),
        ("usart11", "gpioa.7", 7, Rx),
        ("usart11", "gpiof.4", 7, Rx),
        ("usart11", "gpioa.6", 7, Tx),
        ("usart11", "gpiof.3", 7, Tx),
        ("usart1", "gpioa.10", 7, Rx),
        ("usart1", "gpiob.15", 4, Rx),
        ("usart1", "gpiob.7", 7, Rx),
        ("usart1", "gpioa.9", 7, Tx),
        ("usart1", "gpiob.14", 4, Tx),
        ("usart1", "gpiob.6", 7, Tx),
        ("usart2", "gpioa.3", 7, Rx),
        ("usart2", "gpiod.6", 7, Rx),
        ("usart2", "gpioa.2", 7, Tx),
        ("usart2", "gpiod.5", 7, Tx),
        ("usart3", "gpioc.11", 7, Rx),
        ("usart3", "gpioc.4", 7, Rx),
        ("usart3", "gpiod.9", 7, Rx),
        ("usart3", "gpiob.10", 7, Tx),
        ("usart3", "gpioc.10", 7, Tx),
        ("usart3", "gpiod.8", 7, Tx),
        ("usart6", "gpioc.7", 7, Rx),
        ("usart6", "gpiog.9", 7, Rx),
        ("usart6", "gpioc.6", 7, Tx),
        ("usart6", "gpiog.14", 7, Tx),
    ] {
        c.digital.af.push(AfBinding {
            pin: pin.into(),
            af,
            peripheral: peripheral.into(),
            signal,
        });
    }
}
