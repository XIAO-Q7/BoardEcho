//! H563ZIT6 positive inputs (CubeMX non-Q LQFP144), RM0481 ADC12 and DAC1.
use super::*;
use crate::{
    chip::connections::{AnalogBinding, DacBinding, KernelClock},
    ip::{
        adc::{AdcParams, Sar},
        rcc::ClockSource::*,
    },
};

pub(super) fn install(c: &mut ChipConfig) {
    let clock = |name: &str, bit, kernel| ClockBinding {
        target: name.into(),
        rcc: "rcc".into(),
        enable: 0x8c,
        bit,
        bus: 0,
        kernel,
    };
    for (index, irq) in [(0u8, 37), (1, 69)] {
        let name = format!("adc{}", index + 1);
        c.instances.push(Instance {
            name: name.clone(),
            base: 0x42028000 + u64::from(index) * 0x100,
            model: ModelConfig::Adc(AdcParams {
                sar: if index == 0 {
                    Sar::Master12
                } else {
                    Sar::Slave12
                },
                vrefint: 1.21,
                vsense: 0.76,
                ..Default::default()
            }),
        });
        c.connections.clocks.push(clock(
            &name,
            10,
            Some(KernelClock {
                offset: 0xe8,
                shift: 0,
                width: 3,
                sources: vec![Hclk, Sysclk, Pll(2, 2), Hse, Hsi, Csi],
            }),
        ));
        c.routes.push(Route {
            from: format!("{name}.irq"),
            to: format!("irq.{irq}"),
        });
        request(c, &name, index, 0);
        let (p2, p6) = if index == 0 {
            ("f.11", "f.12")
        } else {
            ("f.13", "f.14")
        };
        for (ch, pad) in [
            "a.0", "a.1", p2, "a.6", "c.4", "b.1", p6, "a.7", "c.5", "b.0", "c.0", "c.1", "c.2",
            "c.3", "a.2", "a.3", "", "", "a.4", "a.5",
        ]
        .iter()
        .enumerate()
        {
            if !pad.is_empty() {
                c.connections.analog.push(AnalogBinding {
                    adc: name.clone(),
                    channel: ch as u8,
                    pin: format!("gpio{pad}"),
                });
            }
        }
        // LL_ADC_{REG,INJ}_TRIG_EXT_TIM*: holes are not aliases.
        for (prefix, ports) in [
            (
                "ext",
                [
                    "1.oc1", "1.oc2", "1.oc3", "2.oc2", "3.trgo", "4.oc4", "", "8.trgo", "8.trgo2",
                    "1.trgo", "1.trgo2", "2.trgo", "4.trgo", "6.trgo", "15.trgo", "3.oc4", "",
                    "7.trgo",
                ],
            ),
            (
                "jext",
                [
                    "1.trgo", "1.oc4", "2.trgo", "2.oc1", "3.oc4", "4.trgo", "", "8.oc4",
                    "1.trgo2", "8.trgo", "8.trgo2", "3.oc3", "3.trgo", "3.oc1", "6.trgo",
                    "15.trgo", "", "7.trgo",
                ],
            ),
        ] {
            for (sel, port) in ports.iter().enumerate() {
                if !port.is_empty() {
                    pulse(c, format!("tim{port}"), format!("{name}.{prefix}{sel}"));
                }
            }
        }
    }
    c.instances.push(Instance {
        name: "adc12".into(),
        base: 0x42028300,
        model: ModelConfig::AdcCommon,
    });
    c.connections.adc_pair = Some(["adc12".into(), "adc1".into(), "adc2".into()]);
    c.connections.clocks.push(clock("adc12", 10, None));
    c.instances.push(Instance {
        name: "dac1".into(),
        base: 0x42028400,
        model: ModelConfig::Dac {
            v1: false,
            vref: 3.3,
            otrim: [0; 2],
        },
    });
    c.connections.clocks.push(clock("dac1", 11, None));
    c.routes.push(Route {
        from: "dac1.irq".into(),
        to: "irq.38".into(),
    });
    for ch in 0..2 {
        request(c, "dac1", 2 + ch, ch);
        c.connections.dac.push(DacBinding {
            dac: "dac1".into(),
            channel: ch,
            pin: format!("gpioa.{}", 4 + ch),
        });
    }
    for (sel, tim) in [1, 2, 4, 5, 6, 7, 8, 15, 3].into_iter().enumerate() {
        pulse(c, format!("tim{tim}.trgo"), format!("dac1.ext{}", sel + 1));
    }
}
