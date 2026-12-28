//! Target-specific serial buses, independent of board nets. USART v2 retains
//! the legacy byte-level interface; it has no physical pin transceiver.
use super::{
    connections::{ClockBinding, DmaBinding, KernelClock},
    target::Stm32 as Target,
    AfBinding, ChipConfig, I2cAfBinding, Instance, ModelConfig, Route, SpiAfBinding, UsartSignal,
};
use crate::ip::{rcc::ClockSource, spi_v1::SpiSignal, usart::UsartParams};
mod tables;
#[derive(Clone, Copy)]
enum Kind {
    Spi1,
    Spi2(usize),
    I2c1,
    I2c2,
    Uart1,
    Uart2,
    Lpuart,
}
struct Serial {
    name: &'static str,
    kind: Kind,
    base: u64,
    enable: u32,
    bus: u8,
    bit: u8,
    irqs: &'static [usize],
    kernel: Option<(u32, u8, bool)>,
}
#[derive(Clone, Copy)]
enum Wire {
    Tx,
    Rx,
    Scl,
    Sda,
    Mosi,
    Miso,
    Sck,
    Nss,
}
struct PinRoute(&'static str, u8, &'static str, Wire);
pub(super) fn connect(c: &mut ChipConfig, target: Target) {
    let (parts, pins, dma) = match target {
        Target::Stm32f429zi => (tables::F4, tables::F4_PINS, tables::F4_DMA),
        Target::Stm32h563zi => return,
        Target::Stm32u585ci => (tables::U5, tables::U5_PINS, tables::U5_DMA),
    };
    let (extra, extra_pins) = match target {
        Target::Stm32f429zi => (F4_I2C, F4_I2C_PINS),
        _ => (&[][..], &[][..]),
    };
    for p in parts.iter().chain(extra) {
        let model = match p.kind {
            Kind::Spi1 => ModelConfig::SpiV1,
            Kind::Spi2(fifo_bytes) => ModelConfig::SpiV2 { fifo_bytes },
            Kind::I2c1 => ModelConfig::I2cV1,
            Kind::I2c2 => ModelConfig::I2c,
            Kind::Uart1 => ModelConfig::Usart(UsartParams { clock_divider: 1 }),
            Kind::Lpuart => ModelConfig::Lpuart,
            Kind::Uart2 => ModelConfig::UsartV2,
        };
        c.instances.push(Instance {
            name: p.name.into(),
            base: p.base,
            model,
        });
        for (i, line) in p.irqs.iter().enumerate() {
            let port = if matches!(p.kind, Kind::I2c1 | Kind::I2c2) {
                format!("irq{i}")
            } else {
                "irq".into()
            };
            c.routes.push(Route {
                from: format!("{}.{port}", p.name),
                to: format!("irq.{line}"),
            });
        }
        c.connections.clocks.push(ClockBinding {
            rcc: "rcc".into(),
            target: p.name.into(),
            enable: p.enable,
            bus: p.bus,
            bit: p.bit,
            kernel: p.kernel.map(|(offset, shift, lse)| {
                let mut sources = vec![
                    ClockSource::Bus(p.bus),
                    ClockSource::Sysclk,
                    ClockSource::Hsi,
                    if lse {
                        ClockSource::Lse
                    } else {
                        ClockSource::Msik
                    },
                ];
                let width = if matches!(p.kind, Kind::Lpuart) {
                    sources.push(ClockSource::Msik);
                    3
                } else {
                    2
                };
                KernelClock {
                    offset,
                    shift,
                    width,
                    sources,
                }
            }),
        });
    }
    for &PinRoute(pin, af, name, wire) in pins.iter().chain(extra_pins) {
        match wire {
            Wire::Tx | Wire::Rx => {
                if target == Target::Stm32f429zi {
                    c.digital.af.push(AfBinding {
                        pin: pin.into(),
                        af,
                        peripheral: name.into(),
                        signal: if matches!(wire, Wire::Tx) {
                            UsartSignal::Tx
                        } else {
                            UsartSignal::Rx
                        },
                    });
                }
            }
            Wire::Scl | Wire::Sda => c.digital.i2c_af.push(I2cAfBinding {
                pin: pin.into(),
                af,
                peripheral: name.into(),
                port: u8::from(matches!(wire, Wire::Sda)),
            }),
            _ => c.digital.spi_af.push(SpiAfBinding {
                pin: pin.into(),
                af,
                peripheral: name.into(),
                signal: match wire {
                    Wire::Miso => SpiSignal::Miso,
                    Wire::Mosi => SpiSignal::Mosi,
                    Wire::Nss => SpiSignal::Nss,
                    Wire::Sck => SpiSignal::Sck,
                    _ => unreachable!(),
                },
            }),
        }
    }
    for &(request, source, port) in dma {
        c.connections.dma.push(DmaBinding {
            controller: "gpdma1".into(),
            request,
            source: source.into(),
            port,
        });
    }
}

// F429 additions to the serial tables derived from the legacy target.
const F4_I2C: &[Serial] = &[
    Serial {
        name: "i2c1",
        kind: Kind::I2c1,
        base: 0x40005400,
        enable: 0x40,
        bus: 1,
        bit: 21,
        irqs: &[31, 32],
        kernel: None,
    },
    Serial {
        name: "i2c2",
        kind: Kind::I2c1,
        base: 0x40005800,
        enable: 0x40,
        bus: 1,
        bit: 22,
        irqs: &[33, 34],
        kernel: None,
    },
    Serial {
        name: "i2c3",
        kind: Kind::I2c1,
        base: 0x40005c00,
        enable: 0x40,
        bus: 1,
        bit: 23,
        irqs: &[72, 73],
        kernel: None,
    },
];
const F4_I2C_PINS: &[PinRoute] = &[
    PinRoute("gpiob.6", 4, "i2c1", Wire::Scl),
    PinRoute("gpiob.8", 4, "i2c1", Wire::Scl),
    PinRoute("gpiob.7", 4, "i2c1", Wire::Sda),
    PinRoute("gpiob.9", 4, "i2c1", Wire::Sda),
    PinRoute("gpiob.10", 4, "i2c2", Wire::Scl),
    PinRoute("gpiof.1", 4, "i2c2", Wire::Scl),
    PinRoute("gpioh.4", 4, "i2c2", Wire::Scl),
    PinRoute("gpiob.11", 4, "i2c2", Wire::Sda),
    PinRoute("gpiof.0", 4, "i2c2", Wire::Sda),
    PinRoute("gpioh.5", 4, "i2c2", Wire::Sda),
    PinRoute("gpioa.8", 4, "i2c3", Wire::Scl),
    PinRoute("gpioh.7", 4, "i2c3", Wire::Scl),
    PinRoute("gpioc.9", 4, "i2c3", Wire::Sda),
    PinRoute("gpioh.8", 4, "i2c3", Wire::Sda),
];
