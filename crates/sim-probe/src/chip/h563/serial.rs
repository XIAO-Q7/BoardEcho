//! H563 peripheral kernel clocks, interrupt lines and LQFP144 routes.
use super::*;
use crate::{
    chip::{connections::KernelClock, I2cAfBinding, SpiAfBinding},
    ip::{
        rcc::ClockSource::*,
        spi_v1::SpiSignal::{Miso, Mosi, Nss, Sck},
    },
};

pub(super) fn connect(c: &mut ChipConfig) {
    // SPI1/2/3 full IP, SPI4/5/6 limited IP (CMSIS IS_SPI_*; HAL FIFO sizes).
    for (n, base, bus, bit, irq, rx) in [
        (1, 0x40013000, 2, 12, 55, 6),
        (2, 0x40003800, 1, 14, 56, 8),
        (3, 0x40003c00, 1, 15, 57, 10),
        (4, 0x40014c00, 2, 19, 82, 47),
        (5, 0x44002000, 3, 5, 83, 49),
        (6, 0x40015000, 2, 20, 84, 51),
    ] {
        let name = format!("spi{n}");
        let full = n <= 3;
        let sources = if full {
            vec![Pll(1, 1), Pll(2, 0), Pll(3, 0), ExternalAudio, Peripheral]
        } else {
            vec![Bus(bus), Pll(2, 1), Pll(3, 1), Hsi, Csi, Hse]
        };
        c.instances.push(Instance {
            name: name.clone(),
            base,
            model: ModelConfig::SpiV2 {
                fifo_bytes: if full { 16 } else { 8 },
            },
        });
        c.routes.push(Route {
            from: format!("{name}.irq"),
            to: format!("irq.{irq}"),
        });
        bind(
            c,
            &name,
            bus,
            bit,
            rx,
            KernelClock {
                offset: 0xe0,
                shift: (n - 1) * 3,
                width: 3,
                sources,
            },
        );
    }
    for (n, base, bus, bit, irq, rx) in [
        (1, 0x40005400, 1, 21, 51, 12),
        (2, 0x40005800, 1, 22, 53, 15),
        (3, 0x44002800, 3, 7, 80, 18),
        (4, 0x44002c00, 3, 8, 125, 124),
    ] {
        let name = format!("i2c{n}");
        c.instances.push(Instance {
            name: name.clone(),
            base,
            model: ModelConfig::I2c,
        });
        for k in 0..2 {
            c.routes.push(Route {
                from: format!("{name}.irq{k}"),
                to: format!("irq.{}", irq + k),
            });
        }
        bind(
            c,
            &name,
            bus,
            bit,
            rx,
            KernelClock {
                offset: 0xe4,
                shift: 16 + (n - 1) * 2,
                width: 2,
                sources: vec![Bus(bus), Pll(3, 2), Hsi, Csi],
            },
        );
    }
    for (peripheral, pin, af, signal) in [
        ("spi1", "gpioa.6", 5, Miso),
        ("spi1", "gpiob.4", 5, Miso),
        ("spi1", "gpiog.9", 5, Miso),
        ("spi1", "gpioa.7", 5, Mosi),
        ("spi1", "gpiob.5", 5, Mosi),
        ("spi1", "gpiod.7", 5, Mosi),
        ("spi1", "gpioa.15", 5, Nss),
        ("spi1", "gpioa.4", 5, Nss),
        ("spi1", "gpiog.10", 5, Nss),
        ("spi1", "gpioa.5", 5, Sck),
        ("spi1", "gpiob.3", 5, Sck),
        ("spi1", "gpiog.11", 5, Sck),
        ("spi2", "gpiob.14", 5, Miso),
        ("spi2", "gpioc.2", 5, Miso),
        ("spi2", "gpiob.15", 5, Mosi),
        ("spi2", "gpioc.1", 5, Mosi),
        ("spi2", "gpioc.3", 5, Mosi),
        ("spi2", "gpiog.1", 7, Mosi),
        ("spi2", "gpioa.11", 5, Nss),
        ("spi2", "gpioa.3", 5, Nss),
        ("spi2", "gpiob.12", 5, Nss),
        ("spi2", "gpiob.4", 7, Nss),
        ("spi2", "gpiob.9", 5, Nss),
        ("spi2", "gpioa.12", 5, Sck),
        ("spi2", "gpioa.9", 5, Sck),
        ("spi2", "gpiob.10", 5, Sck),
        ("spi2", "gpiob.13", 5, Sck),
        ("spi2", "gpiod.3", 5, Sck),
        ("spi3", "gpiob.4", 6, Miso),
        ("spi3", "gpioc.11", 6, Miso),
        ("spi3", "gpiob.2", 7, Mosi),
        ("spi3", "gpiob.5", 7, Mosi),
        ("spi3", "gpioc.12", 6, Mosi),
        ("spi3", "gpiod.6", 5, Mosi),
        ("spi3", "gpioa.15", 6, Nss),
        ("spi3", "gpioa.4", 6, Nss),
        ("spi3", "gpiob.3", 6, Sck),
        ("spi3", "gpioc.10", 6, Sck),
        ("spi4", "gpioe.13", 5, Miso),
        ("spi4", "gpioe.5", 5, Miso),
        ("spi4", "gpioe.14", 5, Mosi),
        ("spi4", "gpioe.6", 5, Mosi),
        ("spi4", "gpioe.11", 5, Nss),
        ("spi4", "gpioe.4", 5, Nss),
        ("spi4", "gpioe.12", 5, Sck),
        ("spi4", "gpioe.2", 5, Sck),
        ("spi5", "gpiof.8", 5, Miso),
        ("spi5", "gpiof.11", 5, Mosi),
        ("spi5", "gpiof.9", 5, Mosi),
        ("spi5", "gpiof.6", 5, Nss),
        ("spi5", "gpiof.7", 5, Sck),
        ("spi6", "gpioa.6", 8, Miso),
        ("spi6", "gpiob.4", 8, Miso),
        ("spi6", "gpiog.12", 5, Miso),
        ("spi6", "gpioa.7", 8, Mosi),
        ("spi6", "gpiob.5", 8, Mosi),
        ("spi6", "gpiog.14", 5, Mosi),
        ("spi6", "gpioa.0", 5, Nss),
        ("spi6", "gpioa.15", 7, Nss),
        ("spi6", "gpioa.4", 8, Nss),
        ("spi6", "gpiog.8", 5, Nss),
        ("spi6", "gpioa.5", 8, Sck),
        ("spi6", "gpiob.3", 8, Sck),
        ("spi6", "gpioc.12", 5, Sck),
        ("spi6", "gpiog.13", 5, Sck),
    ] {
        c.digital.spi_af.push(SpiAfBinding {
            pin: pin.into(),
            af,
            peripheral: peripheral.into(),
            signal,
        });
    }
    for (peripheral, pin, af, port) in [
        ("i2c1", "gpiob.6", 4, 0),
        ("i2c1", "gpiob.8", 4, 0),
        ("i2c1", "gpiob.7", 4, 1),
        ("i2c1", "gpiob.9", 4, 1),
        ("i2c2", "gpiob.10", 4, 0),
        ("i2c2", "gpiof.1", 4, 0),
        ("i2c2", "gpiob.12", 4, 1),
        ("i2c2", "gpiob.3", 4, 1),
        ("i2c2", "gpiof.0", 4, 1),
        ("i2c3", "gpioa.8", 4, 0),
        ("i2c3", "gpioc.9", 4, 1),
        ("i2c4", "gpiob.6", 6, 0),
        ("i2c4", "gpiob.8", 6, 0),
        ("i2c4", "gpiod.12", 4, 0),
        ("i2c4", "gpiof.5", 4, 0),
        ("i2c4", "gpiog.7", 4, 0),
        ("i2c4", "gpiob.7", 6, 1),
        ("i2c4", "gpiob.9", 6, 1),
        ("i2c4", "gpiod.13", 4, 1),
        ("i2c4", "gpiof.15", 4, 1),
        ("i2c4", "gpiog.6", 4, 1),
    ] {
        c.digital.i2c_af.push(I2cAfBinding {
            pin: pin.into(),
            af,
            peripheral: peripheral.into(),
            port,
        });
    }
}
fn bind(c: &mut ChipConfig, name: &str, bus: u8, bit: u8, rx: u8, kernel: KernelClock) {
    let enable = match bus {
        1 => 0x9c,
        2 => 0xa4,
        3 => 0xa8,
        _ => unreachable!(),
    };
    c.connections.clocks.push(ClockBinding {
        target: name.into(),
        rcc: "rcc".into(),
        bus,
        bit,
        enable,
        kernel: Some(kernel),
    });
    request(c, name, rx, 1);
    request(c, name, rx + 1, 0);
}
