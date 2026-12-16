//! STM32F429 fixed DMA request multiplexers (RM0090, DMA1/DMA2 request
//! mapping tables) and stream IRQs. A request ID encodes (stream, channel).
use super::{
    connections::{ClockBinding, DmaBinding},
    ChipConfig, Instance, ModelConfig, Route,
};

type Mapping = (&'static str, u8, &'static [(u8, u8)]);
// Model request ports: USART and I2Cv1 RX/TX = 0/1; SPI RX/TX = 1/0.
const DMA1: &[Mapping] = &[
    ("spi2", 1, &[(3, 0)]),
    ("spi2", 0, &[(4, 0)]),
    ("spi3", 1, &[(0, 0), (2, 0)]),
    ("spi3", 0, &[(5, 0), (7, 0)]),
    ("i2c1", 0, &[(0, 1), (5, 1)]),
    ("i2c1", 1, &[(6, 1), (7, 1)]),
    ("i2c2", 0, &[(2, 7), (3, 7)]),
    ("i2c2", 1, &[(7, 7)]),
    ("i2c3", 0, &[(2, 3)]),
    ("i2c3", 1, &[(4, 3)]),
    ("usart2", 0, &[(5, 4)]),
    ("usart2", 1, &[(6, 4)]),
    ("usart3", 0, &[(1, 4)]),
    ("usart3", 1, &[(3, 4), (4, 7)]),
    ("uart4", 0, &[(2, 4)]),
    ("uart4", 1, &[(4, 4)]),
    ("uart5", 0, &[(0, 4)]),
    ("uart5", 1, &[(7, 4)]),
    ("uart7", 0, &[(3, 5)]),
    ("uart7", 1, &[(1, 5)]),
    ("uart8", 0, &[(6, 5)]),
    ("uart8", 1, &[(0, 5)]),
];
const DMA2: &[Mapping] = &[
    ("adc1", 0, &[(0, 0), (4, 0)]),
    ("adc2", 0, &[(2, 1), (3, 1)]),
    ("adc3", 0, &[(0, 2), (1, 2)]),
    ("spi1", 1, &[(0, 3), (2, 3)]),
    ("spi1", 0, &[(3, 3), (5, 3)]),
    ("spi4", 1, &[(0, 4), (3, 5)]),
    ("spi4", 0, &[(1, 4), (4, 5)]),
    ("spi5", 1, &[(3, 2), (5, 7)]),
    ("spi5", 0, &[(4, 2), (6, 7)]),
    ("spi6", 1, &[(6, 1)]),
    ("spi6", 0, &[(5, 1)]),
    ("usart1", 0, &[(2, 4), (5, 4)]),
    ("usart1", 1, &[(7, 4)]),
    ("usart6", 0, &[(1, 5), (2, 5)]),
    ("usart6", 1, &[(6, 5), (7, 5)]),
];
pub(super) fn connect(c: &mut ChipConfig) {
    for (name, base, bit, lines, mappings) in [
        (
            "dma1",
            0x4002_6000,
            21,
            [11, 12, 13, 14, 15, 16, 17, 47],
            DMA1,
        ),
        (
            "dma2",
            0x4002_6400,
            22,
            [56, 57, 58, 59, 60, 68, 69, 70],
            DMA2,
        ),
    ] {
        c.instances.push(Instance {
            name: name.into(),
            base,
            model: ModelConfig::DmaF4,
        });
        c.connections.clocks.push(ClockBinding {
            rcc: "rcc".into(),
            target: name.into(),
            enable: 0x30,
            bit,
            bus: 0,
            kernel: None,
        });
        for (s, line) in lines.into_iter().enumerate() {
            c.routes.push(Route {
                from: format!("{name}.irq{s}"),
                to: format!("irq.{line}"),
            });
        }
        for &(source, port, pairs) in mappings {
            for &(stream, chsel) in pairs {
                c.connections.dma.push(DmaBinding {
                    controller: name.into(),
                    request: stream * 8 + chsel,
                    source: source.into(),
                    port,
                });
            }
        }
    }
}
