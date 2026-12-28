//! STM32H563 timer capabilities: CMSIS IS_TIM_* and ZITx GPIO modes.
use super::*;
use crate::{chip::TimerAfBinding, ip::timer::TimerParams};

pub(super) fn connect(c: &mut ChipConfig) {
    // Number, base, APB, ENR bit, first IRQ, capture channels, update request.
    for (number, base, bus, bit, irq, channels, up) in [
        (1, 0x40012c00, 2, 11, 41, 4, Some(62)),
        (2, 0x40000000, 1, 0, 45, 4, Some(76)),
        (3, 0x40000400, 1, 1, 46, 4, Some(81)),
        (4, 0x40000800, 1, 2, 47, 4, Some(87)),
        (5, 0x40000c00, 1, 3, 48, 4, Some(92)),
        (6, 0x40001000, 1, 4, 49, 0, Some(4)),
        (7, 0x40001400, 1, 5, 50, 0, Some(5)),
        (8, 0x40013400, 2, 13, 65, 4, Some(69)),
        (12, 0x40001800, 1, 6, 120, 2, None),
        (13, 0x40001c00, 1, 7, 121, 1, None),
        (14, 0x40002000, 1, 8, 122, 1, None),
        (15, 0x40014000, 2, 16, 71, 2, Some(95)),
        (16, 0x40014400, 2, 17, 72, 1, Some(99)),
        (17, 0x40014800, 2, 18, 73, 1, Some(101)),
    ] {
        let name = format!("tim{number}");
        let advanced = match number {
            1 | 8 => Some(15),
            15..=17 => Some(1),
            _ => None,
        };
        c.instances.push(Instance {
            name: name.clone(),
            base,
            model: ModelConfig::Timer(TimerParams {
                bits: if matches!(number, 2 | 5) { 32 } else { 16 },
                updown: matches!(number, 1..=5 | 8),
                clock_divider: 1,
                channels,
                advanced,
                v2: true,
                rep_bits: match advanced {
                    Some(15) => 16,
                    Some(_) => 8,
                    _ => 0,
                },
            }),
        });
        c.connections.clocks.push(ClockBinding {
            target: name.clone(),
            rcc: "rcc".into(),
            bus,
            bit,
            enable: if bus == 1 { 0x9c } else { 0xa4 },
            kernel: None,
        });
        let ports: &[&str] = if matches!(number, 1 | 8) {
            &["irq_brk", "irq_up", "irq_trg", "irq_cc"]
        } else {
            &["irq"]
        };
        for (k, s) in ports.iter().enumerate() {
            c.routes.push(Route {
                from: format!("{name}.{s}"),
                to: format!("irq.{}", irq + k),
            });
        }
        if let Some(up) = up {
            request(c, &name, up, 0);
            let cc = if number >= 15 { 1 } else { channels };
            for i in 0..cc {
                request(c, &name, up - cc + i, i + 1);
            }
            if matches!(number, 1 | 3 | 5 | 8 | 15) {
                request(c, &name, up + 1, 6);
            }
        }
    }
    for (timer, sel) in [(2, 34), (15, 35), (12, 36)] {
        for ctl in 1..=2 {
            pulse(
                c,
                format!("tim{timer}.trgo"),
                format!("gpdma{ctl}.trig{sel}"),
            );
        }
    }
    for &(peripheral, pin, af, channel, complementary) in PINS {
        c.digital.timer_af.push(TimerAfBinding {
            pin: pin.into(),
            af,
            peripheral: peripheral.into(),
            channel,
            complementary,
        });
    }
}
// (timer, pad, AF, zero-based channel, complementary)
const PINS: &[(&str, &str, u8, u8, bool)] = &[
    ("tim12", "gpiob.14", 2, 0, false),
    ("tim12", "gpiob.15", 2, 1, false),
    ("tim13", "gpioa.6", 9, 0, false),
    ("tim13", "gpiof.8", 9, 0, false),
    ("tim14", "gpioa.7", 9, 0, false),
    ("tim14", "gpiof.9", 9, 0, false),
    ("tim15", "gpioa.2", 4, 0, false),
    ("tim15", "gpioc.12", 2, 0, false),
    ("tim15", "gpioe.5", 4, 0, false),
    ("tim15", "gpioa.1", 4, 0, true),
    ("tim15", "gpioe.4", 4, 0, true),
    ("tim15", "gpioa.3", 4, 1, false),
    ("tim15", "gpioe.6", 4, 1, false),
    ("tim16", "gpiob.8", 1, 0, false),
    ("tim16", "gpiof.6", 1, 0, false),
    ("tim16", "gpiob.6", 1, 0, true),
    ("tim16", "gpiof.8", 1, 0, true),
    ("tim17", "gpiob.9", 1, 0, false),
    ("tim17", "gpioc.2", 1, 0, false),
    ("tim17", "gpiof.7", 1, 0, false),
    ("tim17", "gpiob.7", 1, 0, true),
    ("tim17", "gpiof.9", 1, 0, true),
    ("tim1", "gpioa.8", 1, 0, false),
    ("tim1", "gpioe.9", 1, 0, false),
    ("tim1", "gpioa.7", 1, 0, true),
    ("tim1", "gpiob.13", 1, 0, true),
    ("tim1", "gpioe.8", 1, 0, true),
    ("tim1", "gpioa.9", 1, 1, false),
    ("tim1", "gpioe.11", 1, 1, false),
    ("tim1", "gpiob.0", 1, 1, true),
    ("tim1", "gpiob.14", 1, 1, true),
    ("tim1", "gpioe.10", 1, 1, true),
    ("tim1", "gpioa.10", 1, 2, false),
    ("tim1", "gpioe.13", 1, 2, false),
    ("tim1", "gpiob.1", 1, 2, true),
    ("tim1", "gpiob.15", 1, 2, true),
    ("tim1", "gpioe.12", 1, 2, true),
    ("tim1", "gpioa.11", 1, 3, false),
    ("tim1", "gpioe.14", 1, 3, false),
    ("tim1", "gpioc.5", 1, 3, true),
    ("tim1", "gpiod.5", 1, 3, true),
    ("tim1", "gpioe.15", 3, 3, true),
    ("tim2", "gpioa.0", 1, 0, false),
    ("tim2", "gpioa.15", 1, 0, false),
    ("tim2", "gpioa.5", 1, 0, false),
    ("tim2", "gpioa.1", 1, 1, false),
    ("tim2", "gpiob.3", 1, 1, false),
    ("tim2", "gpioa.2", 1, 2, false),
    ("tim2", "gpiob.10", 1, 2, false),
    ("tim2", "gpioa.3", 1, 3, false),
    ("tim2", "gpioc.4", 1, 3, false),
    ("tim3", "gpioa.6", 2, 0, false),
    ("tim3", "gpiob.4", 2, 0, false),
    ("tim3", "gpioc.6", 2, 0, false),
    ("tim3", "gpioa.7", 2, 1, false),
    ("tim3", "gpiob.5", 2, 1, false),
    ("tim3", "gpioc.7", 2, 1, false),
    ("tim3", "gpiob.0", 2, 2, false),
    ("tim3", "gpioc.8", 2, 2, false),
    ("tim3", "gpiob.1", 2, 3, false),
    ("tim3", "gpioc.9", 2, 3, false),
    ("tim4", "gpiob.6", 2, 0, false),
    ("tim4", "gpiod.12", 2, 0, false),
    ("tim4", "gpiob.7", 2, 1, false),
    ("tim4", "gpiod.13", 2, 1, false),
    ("tim4", "gpiob.8", 2, 2, false),
    ("tim4", "gpiod.14", 2, 2, false),
    ("tim4", "gpiob.9", 2, 3, false),
    ("tim4", "gpioc.2", 2, 3, false),
    ("tim4", "gpiod.15", 2, 3, false),
    ("tim5", "gpioa.0", 2, 0, false),
    ("tim5", "gpioa.1", 2, 1, false),
    ("tim5", "gpioa.2", 2, 2, false),
    ("tim5", "gpioa.3", 2, 3, false),
    ("tim8", "gpioc.6", 3, 0, false),
    ("tim8", "gpioa.5", 3, 0, true),
    ("tim8", "gpioa.7", 3, 0, true),
    ("tim8", "gpioc.7", 3, 1, false),
    ("tim8", "gpiob.0", 3, 1, true),
    ("tim8", "gpiob.14", 3, 1, true),
    ("tim8", "gpioc.8", 3, 2, false),
    ("tim8", "gpiob.1", 3, 2, true),
    ("tim8", "gpiob.15", 3, 2, true),
    ("tim8", "gpioc.9", 3, 3, false),
    ("tim8", "gpiob.2", 3, 3, true),
    ("tim8", "gpiod.0", 3, 3, true),
];
