//! Legacy project target tables, no legacy Bus/YAML runtime dependency.
//! Peripheral banks only: external chip controller must drive RCC clock inputs.
use super::*;
#[derive(Clone, Debug)]
pub struct TimerBank {
    pub config: ChipConfig,
    pub clock_controls: Vec<(&'static str, &'static str)>,
    pub internal_sources: Vec<InternalSource>,
    pub dma_requests: Vec<(&'static str, u32, &'static str, u8)>,
}
#[derive(Clone, Debug)]
pub struct InternalSource {
    pub timer: &'static str,
    pub selection: u8,
    pub source: &'static str,
    pub gate: Option<(u32, u8)>,
}

// stm32f429zi-nucleo.yaml SHA256 2574d5045fd3e6910946e4f37148d26c812f22046f4362c8ff45645410fbe8a1
// stm32f429zi-reset.json SHA256 63b7ceb32388e66a90c8f1b57d475ea26fb84ca2b7d0eb298b89ca618da4b3db
// stm32f429zi-af.json SHA256 673043a74a0eebe0117837dc69cd996b8f364a6f166d10ba10ea4c881943e6b5
pub fn stm32f429() -> TimerBank {
    let mut c = ChipConfig {
        connections: Default::default(),
        instances: vec![],
        digital: Default::default(),
        irq_lines: 160,
        allowed_triggers: vec![],
        routes: vec![],
    };
    c.instances.push(Instance {
        name: "tim2".into(),
        base: 0x40000000,
        model: ModelConfig::Timer(TimerParams {
            bits: 32,
            clock_divider: 1,
            updown: true,
            rep_bits: 0,
            channels: 4,
            advanced: None,
            v2: false,
        }),
    });
    c.routes.push(Route {
        from: "tim2.irq".into(),
        to: "irq.28".into(),
    });
    c.allowed_triggers
        .push(("tim1.trgo".into(), "tim2.itr0".into()));
    c.routes.push(Route {
        from: "tim1.trgo".into(),
        to: "tim2.itr0".into(),
    });
    c.allowed_triggers
        .push(("tim8.trgo".into(), "tim2.itr1".into()));
    c.routes.push(Route {
        from: "tim8.trgo".into(),
        to: "tim2.itr1".into(),
    });
    c.allowed_triggers
        .push(("tim3.trgo".into(), "tim2.itr2".into()));
    c.routes.push(Route {
        from: "tim3.trgo".into(),
        to: "tim2.itr2".into(),
    });
    c.allowed_triggers
        .push(("tim4.trgo".into(), "tim2.itr3".into()));
    c.routes.push(Route {
        from: "tim4.trgo".into(),
        to: "tim2.itr3".into(),
    });
    c.instances.push(Instance {
        name: "tim3".into(),
        base: 0x40000400,
        model: ModelConfig::Timer(TimerParams {
            bits: 16,
            clock_divider: 1,
            updown: true,
            rep_bits: 0,
            channels: 4,
            advanced: None,
            v2: false,
        }),
    });
    c.routes.push(Route {
        from: "tim3.irq".into(),
        to: "irq.29".into(),
    });
    c.allowed_triggers
        .push(("tim1.trgo".into(), "tim3.itr0".into()));
    c.routes.push(Route {
        from: "tim1.trgo".into(),
        to: "tim3.itr0".into(),
    });
    c.allowed_triggers
        .push(("tim2.trgo".into(), "tim3.itr1".into()));
    c.routes.push(Route {
        from: "tim2.trgo".into(),
        to: "tim3.itr1".into(),
    });
    c.allowed_triggers
        .push(("tim5.trgo".into(), "tim3.itr2".into()));
    c.routes.push(Route {
        from: "tim5.trgo".into(),
        to: "tim3.itr2".into(),
    });
    c.allowed_triggers
        .push(("tim4.trgo".into(), "tim3.itr3".into()));
    c.routes.push(Route {
        from: "tim4.trgo".into(),
        to: "tim3.itr3".into(),
    });
    c.instances.push(Instance {
        name: "tim4".into(),
        base: 0x40000800,
        model: ModelConfig::Timer(TimerParams {
            bits: 16,
            clock_divider: 1,
            updown: true,
            rep_bits: 0,
            channels: 4,
            advanced: None,
            v2: false,
        }),
    });
    c.routes.push(Route {
        from: "tim4.irq".into(),
        to: "irq.30".into(),
    });
    c.allowed_triggers
        .push(("tim1.trgo".into(), "tim4.itr0".into()));
    c.routes.push(Route {
        from: "tim1.trgo".into(),
        to: "tim4.itr0".into(),
    });
    c.allowed_triggers
        .push(("tim2.trgo".into(), "tim4.itr1".into()));
    c.routes.push(Route {
        from: "tim2.trgo".into(),
        to: "tim4.itr1".into(),
    });
    c.allowed_triggers
        .push(("tim3.trgo".into(), "tim4.itr2".into()));
    c.routes.push(Route {
        from: "tim3.trgo".into(),
        to: "tim4.itr2".into(),
    });
    c.allowed_triggers
        .push(("tim8.trgo".into(), "tim4.itr3".into()));
    c.routes.push(Route {
        from: "tim8.trgo".into(),
        to: "tim4.itr3".into(),
    });
    c.instances.push(Instance {
        name: "tim5".into(),
        base: 0x40000c00,
        model: ModelConfig::Timer(TimerParams {
            bits: 32,
            clock_divider: 1,
            updown: true,
            rep_bits: 0,
            channels: 4,
            advanced: None,
            v2: false,
        }),
    });
    c.routes.push(Route {
        from: "tim5.irq".into(),
        to: "irq.50".into(),
    });
    c.allowed_triggers
        .push(("tim2.trgo".into(), "tim5.itr0".into()));
    c.routes.push(Route {
        from: "tim2.trgo".into(),
        to: "tim5.itr0".into(),
    });
    c.allowed_triggers
        .push(("tim3.trgo".into(), "tim5.itr1".into()));
    c.routes.push(Route {
        from: "tim3.trgo".into(),
        to: "tim5.itr1".into(),
    });
    c.allowed_triggers
        .push(("tim4.trgo".into(), "tim5.itr2".into()));
    c.routes.push(Route {
        from: "tim4.trgo".into(),
        to: "tim5.itr2".into(),
    });
    c.allowed_triggers
        .push(("tim8.trgo".into(), "tim5.itr3".into()));
    c.routes.push(Route {
        from: "tim8.trgo".into(),
        to: "tim5.itr3".into(),
    });
    c.instances.push(Instance {
        name: "tim6".into(),
        base: 0x40001000,
        model: ModelConfig::Timer(TimerParams {
            bits: 16,
            clock_divider: 1,
            updown: false,
            rep_bits: 0,
            channels: 0,
            advanced: None,
            v2: false,
        }),
    });
    c.routes.push(Route {
        from: "tim6.irq".into(),
        to: "irq.54".into(),
    });
    c.instances.push(Instance {
        name: "tim7".into(),
        base: 0x40001400,
        model: ModelConfig::Timer(TimerParams {
            bits: 16,
            clock_divider: 1,
            updown: false,
            rep_bits: 0,
            channels: 0,
            advanced: None,
            v2: false,
        }),
    });
    c.routes.push(Route {
        from: "tim7.irq".into(),
        to: "irq.55".into(),
    });
    c.instances.push(Instance {
        name: "tim12".into(),
        base: 0x40001800,
        model: ModelConfig::Timer(TimerParams {
            bits: 16,
            clock_divider: 1,
            updown: false,
            rep_bits: 0,
            channels: 2,
            advanced: None,
            v2: false,
        }),
    });
    c.routes.push(Route {
        from: "tim12.irq".into(),
        to: "irq.43".into(),
    });
    c.allowed_triggers
        .push(("tim4.trgo".into(), "tim12.itr0".into()));
    c.routes.push(Route {
        from: "tim4.trgo".into(),
        to: "tim12.itr0".into(),
    });
    c.allowed_triggers
        .push(("tim5.trgo".into(), "tim12.itr1".into()));
    c.routes.push(Route {
        from: "tim5.trgo".into(),
        to: "tim12.itr1".into(),
    });
    c.allowed_triggers
        .push(("tim13.oc1".into(), "tim12.itr2".into()));
    c.routes.push(Route {
        from: "tim13.oc1".into(),
        to: "tim12.itr2".into(),
    });
    c.allowed_triggers
        .push(("tim14.oc1".into(), "tim12.itr3".into()));
    c.routes.push(Route {
        from: "tim14.oc1".into(),
        to: "tim12.itr3".into(),
    });
    c.instances.push(Instance {
        name: "tim13".into(),
        base: 0x40001c00,
        model: ModelConfig::Timer(TimerParams {
            bits: 16,
            clock_divider: 1,
            updown: false,
            rep_bits: 0,
            channels: 1,
            advanced: None,
            v2: false,
        }),
    });
    c.routes.push(Route {
        from: "tim13.irq".into(),
        to: "irq.44".into(),
    });
    c.instances.push(Instance {
        name: "tim14".into(),
        base: 0x40002000,
        model: ModelConfig::Timer(TimerParams {
            bits: 16,
            clock_divider: 1,
            updown: false,
            rep_bits: 0,
            channels: 1,
            advanced: None,
            v2: false,
        }),
    });
    c.routes.push(Route {
        from: "tim14.irq".into(),
        to: "irq.45".into(),
    });
    c.instances.push(Instance {
        name: "tim1".into(),
        base: 0x40010000,
        model: ModelConfig::Timer(TimerParams {
            bits: 16,
            clock_divider: 1,
            updown: true,
            rep_bits: 8,
            channels: 4,
            advanced: Some(7),
            v2: false,
        }),
    });
    c.routes.push(Route {
        from: "tim1.irq_brk".into(),
        to: "irq.24".into(),
    });
    c.routes.push(Route {
        from: "tim1.irq_up".into(),
        to: "irq.25".into(),
    });
    c.routes.push(Route {
        from: "tim1.irq_trg".into(),
        to: "irq.26".into(),
    });
    c.routes.push(Route {
        from: "tim1.irq_cc".into(),
        to: "irq.27".into(),
    });
    c.allowed_triggers
        .push(("tim5.trgo".into(), "tim1.itr0".into()));
    c.routes.push(Route {
        from: "tim5.trgo".into(),
        to: "tim1.itr0".into(),
    });
    c.allowed_triggers
        .push(("tim2.trgo".into(), "tim1.itr1".into()));
    c.routes.push(Route {
        from: "tim2.trgo".into(),
        to: "tim1.itr1".into(),
    });
    c.allowed_triggers
        .push(("tim3.trgo".into(), "tim1.itr2".into()));
    c.routes.push(Route {
        from: "tim3.trgo".into(),
        to: "tim1.itr2".into(),
    });
    c.allowed_triggers
        .push(("tim4.trgo".into(), "tim1.itr3".into()));
    c.routes.push(Route {
        from: "tim4.trgo".into(),
        to: "tim1.itr3".into(),
    });
    c.instances.push(Instance {
        name: "tim8".into(),
        base: 0x40010400,
        model: ModelConfig::Timer(TimerParams {
            bits: 16,
            clock_divider: 1,
            updown: true,
            rep_bits: 8,
            channels: 4,
            advanced: Some(7),
            v2: false,
        }),
    });
    c.routes.push(Route {
        from: "tim8.irq_brk".into(),
        to: "irq.43".into(),
    });
    c.routes.push(Route {
        from: "tim8.irq_up".into(),
        to: "irq.44".into(),
    });
    c.routes.push(Route {
        from: "tim8.irq_trg".into(),
        to: "irq.45".into(),
    });
    c.routes.push(Route {
        from: "tim8.irq_cc".into(),
        to: "irq.46".into(),
    });
    c.allowed_triggers
        .push(("tim1.trgo".into(), "tim8.itr0".into()));
    c.routes.push(Route {
        from: "tim1.trgo".into(),
        to: "tim8.itr0".into(),
    });
    c.allowed_triggers
        .push(("tim2.trgo".into(), "tim8.itr1".into()));
    c.routes.push(Route {
        from: "tim2.trgo".into(),
        to: "tim8.itr1".into(),
    });
    c.allowed_triggers
        .push(("tim4.trgo".into(), "tim8.itr2".into()));
    c.routes.push(Route {
        from: "tim4.trgo".into(),
        to: "tim8.itr2".into(),
    });
    c.allowed_triggers
        .push(("tim5.trgo".into(), "tim8.itr3".into()));
    c.routes.push(Route {
        from: "tim5.trgo".into(),
        to: "tim8.itr3".into(),
    });
    c.instances.push(Instance {
        name: "tim9".into(),
        base: 0x40014000,
        model: ModelConfig::Timer(TimerParams {
            bits: 16,
            clock_divider: 1,
            updown: false,
            rep_bits: 0,
            channels: 2,
            advanced: None,
            v2: false,
        }),
    });
    c.routes.push(Route {
        from: "tim9.irq".into(),
        to: "irq.24".into(),
    });
    c.allowed_triggers
        .push(("tim2.trgo".into(), "tim9.itr0".into()));
    c.routes.push(Route {
        from: "tim2.trgo".into(),
        to: "tim9.itr0".into(),
    });
    c.allowed_triggers
        .push(("tim3.trgo".into(), "tim9.itr1".into()));
    c.routes.push(Route {
        from: "tim3.trgo".into(),
        to: "tim9.itr1".into(),
    });
    c.allowed_triggers
        .push(("tim10.oc1".into(), "tim9.itr2".into()));
    c.routes.push(Route {
        from: "tim10.oc1".into(),
        to: "tim9.itr2".into(),
    });
    c.allowed_triggers
        .push(("tim11.oc1".into(), "tim9.itr3".into()));
    c.routes.push(Route {
        from: "tim11.oc1".into(),
        to: "tim9.itr3".into(),
    });
    c.instances.push(Instance {
        name: "tim10".into(),
        base: 0x40014400,
        model: ModelConfig::Timer(TimerParams {
            bits: 16,
            clock_divider: 1,
            updown: false,
            rep_bits: 0,
            channels: 1,
            advanced: None,
            v2: false,
        }),
    });
    c.routes.push(Route {
        from: "tim10.irq".into(),
        to: "irq.25".into(),
    });
    c.instances.push(Instance {
        name: "tim11".into(),
        base: 0x40014800,
        model: ModelConfig::Timer(TimerParams {
            bits: 16,
            clock_divider: 1,
            updown: false,
            rep_bits: 0,
            channels: 1,
            advanced: None,
            v2: false,
        }),
    });
    c.routes.push(Route {
        from: "tim11.irq".into(),
        to: "irq.26".into(),
    });
    c.instances.push(Instance {
        name: "gpioa".into(),
        base: 0x40020000,
        model: ModelConfig::Gpio(GpioParams {
            port: 0,
            moder_reset: 0xa8000000,
            pupdr_reset: 0x64000000,
            speed_reset: 0xc000000,
            has_brr: false,
        }),
    });
    c.instances.push(Instance {
        name: "gpiob".into(),
        base: 0x40020400,
        model: ModelConfig::Gpio(GpioParams {
            port: 1,
            moder_reset: 0x280,
            pupdr_reset: 0x100,
            speed_reset: 0xc0,
            has_brr: false,
        }),
    });
    c.instances.push(Instance {
        name: "gpioc".into(),
        base: 0x40020800,
        model: ModelConfig::Gpio(GpioParams {
            port: 2,
            moder_reset: 0x0,
            pupdr_reset: 0x0,
            speed_reset: 0x0,
            has_brr: false,
        }),
    });
    c.instances.push(Instance {
        name: "gpiod".into(),
        base: 0x40020c00,
        model: ModelConfig::Gpio(GpioParams {
            port: 3,
            moder_reset: 0x0,
            pupdr_reset: 0x0,
            speed_reset: 0x0,
            has_brr: false,
        }),
    });
    c.instances.push(Instance {
        name: "gpioe".into(),
        base: 0x40021000,
        model: ModelConfig::Gpio(GpioParams {
            port: 4,
            moder_reset: 0x0,
            pupdr_reset: 0x0,
            speed_reset: 0x0,
            has_brr: false,
        }),
    });
    c.instances.push(Instance {
        name: "gpiof".into(),
        base: 0x40021400,
        model: ModelConfig::Gpio(GpioParams {
            port: 5,
            moder_reset: 0x0,
            pupdr_reset: 0x0,
            speed_reset: 0x0,
            has_brr: false,
        }),
    });
    c.instances.push(Instance {
        name: "gpiog".into(),
        base: 0x40021800,
        model: ModelConfig::Gpio(GpioParams {
            port: 6,
            moder_reset: 0x0,
            pupdr_reset: 0x0,
            speed_reset: 0x0,
            has_brr: false,
        }),
    });
    c.instances.push(Instance {
        name: "gpioh".into(),
        base: 0x40021c00,
        model: ModelConfig::Gpio(GpioParams {
            port: 7,
            moder_reset: 0x0,
            pupdr_reset: 0x0,
            speed_reset: 0x0,
            has_brr: false,
        }),
    });
    c.instances.push(Instance {
        name: "gpioi".into(),
        base: 0x40022000,
        model: ModelConfig::Gpio(GpioParams {
            port: 8,
            moder_reset: 0x0,
            pupdr_reset: 0x0,
            speed_reset: 0x0,
            has_brr: false,
        }),
    });
    c.instances.push(Instance {
        name: "gpioj".into(),
        base: 0x40022400,
        model: ModelConfig::Gpio(GpioParams {
            port: 9,
            moder_reset: 0x0,
            pupdr_reset: 0x0,
            speed_reset: 0x0,
            has_brr: false,
        }),
    });
    c.instances.push(Instance {
        name: "gpiok".into(),
        base: 0x40022800,
        model: ModelConfig::Gpio(GpioParams {
            port: 10,
            moder_reset: 0x0,
            pupdr_reset: 0x0,
            speed_reset: 0x0,
            has_brr: false,
        }),
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.0".into(),
        af: 1,
        peripheral: "tim2".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.0".into(),
        af: 2,
        peripheral: "tim5".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.1".into(),
        af: 1,
        peripheral: "tim2".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.1".into(),
        af: 2,
        peripheral: "tim5".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.10".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 2,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.11".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 3,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.15".into(),
        af: 1,
        peripheral: "tim2".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.2".into(),
        af: 1,
        peripheral: "tim2".into(),
        channel: 2,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.2".into(),
        af: 2,
        peripheral: "tim5".into(),
        channel: 2,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.2".into(),
        af: 3,
        peripheral: "tim9".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.3".into(),
        af: 1,
        peripheral: "tim2".into(),
        channel: 3,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.3".into(),
        af: 2,
        peripheral: "tim5".into(),
        channel: 3,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.3".into(),
        af: 3,
        peripheral: "tim9".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.5".into(),
        af: 1,
        peripheral: "tim2".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.5".into(),
        af: 3,
        peripheral: "tim8".into(),
        channel: 0,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.6".into(),
        af: 2,
        peripheral: "tim3".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.6".into(),
        af: 9,
        peripheral: "tim13".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.7".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 0,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.7".into(),
        af: 2,
        peripheral: "tim3".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.7".into(),
        af: 3,
        peripheral: "tim8".into(),
        channel: 0,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.7".into(),
        af: 9,
        peripheral: "tim14".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.8".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.9".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.0".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 1,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.0".into(),
        af: 2,
        peripheral: "tim3".into(),
        channel: 2,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.0".into(),
        af: 3,
        peripheral: "tim8".into(),
        channel: 1,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.1".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 2,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.1".into(),
        af: 2,
        peripheral: "tim3".into(),
        channel: 3,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.1".into(),
        af: 3,
        peripheral: "tim8".into(),
        channel: 2,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.10".into(),
        af: 1,
        peripheral: "tim2".into(),
        channel: 2,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.11".into(),
        af: 1,
        peripheral: "tim2".into(),
        channel: 3,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.13".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 0,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.14".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 1,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.14".into(),
        af: 3,
        peripheral: "tim8".into(),
        channel: 1,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.14".into(),
        af: 9,
        peripheral: "tim12".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.15".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 2,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.15".into(),
        af: 3,
        peripheral: "tim8".into(),
        channel: 2,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.15".into(),
        af: 9,
        peripheral: "tim12".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.3".into(),
        af: 1,
        peripheral: "tim2".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.4".into(),
        af: 2,
        peripheral: "tim3".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.5".into(),
        af: 2,
        peripheral: "tim3".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.6".into(),
        af: 2,
        peripheral: "tim4".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.7".into(),
        af: 2,
        peripheral: "tim4".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.8".into(),
        af: 2,
        peripheral: "tim4".into(),
        channel: 2,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.8".into(),
        af: 3,
        peripheral: "tim10".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.9".into(),
        af: 2,
        peripheral: "tim4".into(),
        channel: 3,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.9".into(),
        af: 3,
        peripheral: "tim11".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioc.6".into(),
        af: 2,
        peripheral: "tim3".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioc.6".into(),
        af: 3,
        peripheral: "tim8".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioc.7".into(),
        af: 2,
        peripheral: "tim3".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioc.7".into(),
        af: 3,
        peripheral: "tim8".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioc.8".into(),
        af: 2,
        peripheral: "tim3".into(),
        channel: 2,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioc.8".into(),
        af: 3,
        peripheral: "tim8".into(),
        channel: 2,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioc.9".into(),
        af: 2,
        peripheral: "tim3".into(),
        channel: 3,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioc.9".into(),
        af: 3,
        peripheral: "tim8".into(),
        channel: 3,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiod.12".into(),
        af: 2,
        peripheral: "tim4".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiod.13".into(),
        af: 2,
        peripheral: "tim4".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiod.14".into(),
        af: 2,
        peripheral: "tim4".into(),
        channel: 2,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiod.15".into(),
        af: 2,
        peripheral: "tim4".into(),
        channel: 3,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioe.10".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 1,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioe.11".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioe.12".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 2,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioe.13".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 2,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioe.14".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 3,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioe.5".into(),
        af: 3,
        peripheral: "tim9".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioe.6".into(),
        af: 3,
        peripheral: "tim9".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioe.8".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 0,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioe.9".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiof.6".into(),
        af: 3,
        peripheral: "tim10".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiof.7".into(),
        af: 3,
        peripheral: "tim11".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiof.8".into(),
        af: 9,
        peripheral: "tim13".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiof.9".into(),
        af: 9,
        peripheral: "tim14".into(),
        channel: 0,
        complementary: false,
    });
    TimerBank {
        config: c,
        clock_controls: vec![
            ("tim2", "APB1ENR.0"),
            ("tim3", "APB1ENR.1"),
            ("tim4", "APB1ENR.2"),
            ("tim5", "APB1ENR.3"),
            ("tim6", "APB1ENR.4"),
            ("tim7", "APB1ENR.5"),
            ("tim12", "APB1ENR.6"),
            ("tim13", "APB1ENR.7"),
            ("tim14", "APB1ENR.8"),
            ("tim1", "APB2ENR.0"),
            ("tim8", "APB2ENR.1"),
            ("tim9", "APB2ENR.16"),
            ("tim10", "APB2ENR.17"),
            ("tim11", "APB2ENR.18"),
        ],
        internal_sources: vec![],
        dma_requests: vec![],
    }
}

// stm32u585-weact.yaml SHA256 49b3d391dabae6b4575ddb869217143dc3d519cfa9408757dcdddcf10ec58dba
// stm32u585-reset.json SHA256 d4b63be33173ba1523cfdeddc65e5b1a10f561ab84fa84ffda1239a94b6a05d4
// stm32u585-af.json SHA256 be7e0d6a390a6c4826dc5384dd1fc5a70359088b8fbaad9ee0de120061aa1437
pub fn stm32u585() -> TimerBank {
    let mut c = ChipConfig {
        connections: Default::default(),
        instances: vec![],
        digital: Default::default(),
        irq_lines: 160,
        allowed_triggers: vec![],
        routes: vec![],
    };
    c.instances.push(Instance {
        name: "tim2".into(),
        base: 0x40000000,
        model: ModelConfig::Timer(TimerParams {
            bits: 32,
            clock_divider: 1,
            updown: true,
            rep_bits: 0,
            channels: 4,
            advanced: None,
            v2: true,
        }),
    });
    c.routes.push(Route {
        from: "tim2.irq".into(),
        to: "irq.45".into(),
    });
    c.allowed_triggers
        .push(("tim1.trgo".into(), "tim2.itr0".into()));
    c.routes.push(Route {
        from: "tim1.trgo".into(),
        to: "tim2.itr0".into(),
    });
    c.allowed_triggers
        .push(("tim3.trgo".into(), "tim2.itr2".into()));
    c.routes.push(Route {
        from: "tim3.trgo".into(),
        to: "tim2.itr2".into(),
    });
    c.allowed_triggers
        .push(("tim4.trgo".into(), "tim2.itr3".into()));
    c.routes.push(Route {
        from: "tim4.trgo".into(),
        to: "tim2.itr3".into(),
    });
    c.allowed_triggers
        .push(("tim5.trgo".into(), "tim2.itr4".into()));
    c.routes.push(Route {
        from: "tim5.trgo".into(),
        to: "tim2.itr4".into(),
    });
    c.allowed_triggers
        .push(("tim8.trgo".into(), "tim2.itr5".into()));
    c.routes.push(Route {
        from: "tim8.trgo".into(),
        to: "tim2.itr5".into(),
    });
    c.allowed_triggers
        .push(("tim15.trgo".into(), "tim2.itr6".into()));
    c.routes.push(Route {
        from: "tim15.trgo".into(),
        to: "tim2.itr6".into(),
    });
    c.allowed_triggers
        .push(("tim16.oc1".into(), "tim2.itr7".into()));
    c.routes.push(Route {
        from: "tim16.oc1".into(),
        to: "tim2.itr7".into(),
    });
    c.allowed_triggers
        .push(("tim17.oc1".into(), "tim2.itr8".into()));
    c.routes.push(Route {
        from: "tim17.oc1".into(),
        to: "tim2.itr8".into(),
    });
    c.instances.push(Instance {
        name: "tim3".into(),
        base: 0x40000400,
        model: ModelConfig::Timer(TimerParams {
            bits: 32,
            clock_divider: 1,
            updown: true,
            rep_bits: 0,
            channels: 4,
            advanced: None,
            v2: true,
        }),
    });
    c.routes.push(Route {
        from: "tim3.irq".into(),
        to: "irq.46".into(),
    });
    c.allowed_triggers
        .push(("tim1.trgo".into(), "tim3.itr0".into()));
    c.routes.push(Route {
        from: "tim1.trgo".into(),
        to: "tim3.itr0".into(),
    });
    c.allowed_triggers
        .push(("tim2.trgo".into(), "tim3.itr1".into()));
    c.routes.push(Route {
        from: "tim2.trgo".into(),
        to: "tim3.itr1".into(),
    });
    c.allowed_triggers
        .push(("tim4.trgo".into(), "tim3.itr3".into()));
    c.routes.push(Route {
        from: "tim4.trgo".into(),
        to: "tim3.itr3".into(),
    });
    c.allowed_triggers
        .push(("tim5.trgo".into(), "tim3.itr4".into()));
    c.routes.push(Route {
        from: "tim5.trgo".into(),
        to: "tim3.itr4".into(),
    });
    c.allowed_triggers
        .push(("tim8.trgo".into(), "tim3.itr5".into()));
    c.routes.push(Route {
        from: "tim8.trgo".into(),
        to: "tim3.itr5".into(),
    });
    c.allowed_triggers
        .push(("tim15.trgo".into(), "tim3.itr6".into()));
    c.routes.push(Route {
        from: "tim15.trgo".into(),
        to: "tim3.itr6".into(),
    });
    c.allowed_triggers
        .push(("tim16.oc1".into(), "tim3.itr7".into()));
    c.routes.push(Route {
        from: "tim16.oc1".into(),
        to: "tim3.itr7".into(),
    });
    c.allowed_triggers
        .push(("tim17.oc1".into(), "tim3.itr8".into()));
    c.routes.push(Route {
        from: "tim17.oc1".into(),
        to: "tim3.itr8".into(),
    });
    c.instances.push(Instance {
        name: "tim6".into(),
        base: 0x40001000,
        model: ModelConfig::Timer(TimerParams {
            bits: 16,
            clock_divider: 1,
            updown: false,
            rep_bits: 0,
            channels: 0,
            advanced: None,
            v2: true,
        }),
    });
    c.routes.push(Route {
        from: "tim6.irq".into(),
        to: "irq.49".into(),
    });
    c.instances.push(Instance {
        name: "tim7".into(),
        base: 0x40001400,
        model: ModelConfig::Timer(TimerParams {
            bits: 16,
            clock_divider: 1,
            updown: false,
            rep_bits: 0,
            channels: 0,
            advanced: None,
            v2: true,
        }),
    });
    c.routes.push(Route {
        from: "tim7.irq".into(),
        to: "irq.50".into(),
    });
    c.instances.push(Instance {
        name: "tim1".into(),
        base: 0x40012c00,
        model: ModelConfig::Timer(TimerParams {
            bits: 16,
            clock_divider: 1,
            updown: true,
            rep_bits: 16,
            channels: 4,
            advanced: Some(15),
            v2: true,
        }),
    });
    c.routes.push(Route {
        from: "tim1.irq_brk".into(),
        to: "irq.41".into(),
    });
    c.routes.push(Route {
        from: "tim1.irq_up".into(),
        to: "irq.42".into(),
    });
    c.routes.push(Route {
        from: "tim1.irq_trg".into(),
        to: "irq.43".into(),
    });
    c.routes.push(Route {
        from: "tim1.irq_cc".into(),
        to: "irq.44".into(),
    });
    c.allowed_triggers
        .push(("tim2.trgo".into(), "tim1.itr1".into()));
    c.routes.push(Route {
        from: "tim2.trgo".into(),
        to: "tim1.itr1".into(),
    });
    c.allowed_triggers
        .push(("tim3.trgo".into(), "tim1.itr2".into()));
    c.routes.push(Route {
        from: "tim3.trgo".into(),
        to: "tim1.itr2".into(),
    });
    c.allowed_triggers
        .push(("tim4.trgo".into(), "tim1.itr3".into()));
    c.routes.push(Route {
        from: "tim4.trgo".into(),
        to: "tim1.itr3".into(),
    });
    c.allowed_triggers
        .push(("tim5.trgo".into(), "tim1.itr4".into()));
    c.routes.push(Route {
        from: "tim5.trgo".into(),
        to: "tim1.itr4".into(),
    });
    c.allowed_triggers
        .push(("tim8.trgo".into(), "tim1.itr5".into()));
    c.routes.push(Route {
        from: "tim8.trgo".into(),
        to: "tim1.itr5".into(),
    });
    c.allowed_triggers
        .push(("tim15.trgo".into(), "tim1.itr6".into()));
    c.routes.push(Route {
        from: "tim15.trgo".into(),
        to: "tim1.itr6".into(),
    });
    c.allowed_triggers
        .push(("tim16.oc1".into(), "tim1.itr7".into()));
    c.routes.push(Route {
        from: "tim16.oc1".into(),
        to: "tim1.itr7".into(),
    });
    c.allowed_triggers
        .push(("tim17.oc1".into(), "tim1.itr8".into()));
    c.routes.push(Route {
        from: "tim17.oc1".into(),
        to: "tim1.itr8".into(),
    });
    c.instances.push(Instance {
        name: "tim15".into(),
        base: 0x40014000,
        model: ModelConfig::Timer(TimerParams {
            bits: 16,
            clock_divider: 1,
            updown: false,
            rep_bits: 8,
            channels: 2,
            advanced: Some(1),
            v2: true,
        }),
    });
    c.routes.push(Route {
        from: "tim15.irq".into(),
        to: "irq.69".into(),
    });
    c.allowed_triggers
        .push(("tim1.trgo".into(), "tim15.itr0".into()));
    c.routes.push(Route {
        from: "tim1.trgo".into(),
        to: "tim15.itr0".into(),
    });
    c.allowed_triggers
        .push(("tim2.trgo".into(), "tim15.itr1".into()));
    c.routes.push(Route {
        from: "tim2.trgo".into(),
        to: "tim15.itr1".into(),
    });
    c.allowed_triggers
        .push(("tim3.trgo".into(), "tim15.itr2".into()));
    c.routes.push(Route {
        from: "tim3.trgo".into(),
        to: "tim15.itr2".into(),
    });
    c.allowed_triggers
        .push(("tim4.trgo".into(), "tim15.itr3".into()));
    c.routes.push(Route {
        from: "tim4.trgo".into(),
        to: "tim15.itr3".into(),
    });
    c.allowed_triggers
        .push(("tim5.trgo".into(), "tim15.itr4".into()));
    c.routes.push(Route {
        from: "tim5.trgo".into(),
        to: "tim15.itr4".into(),
    });
    c.allowed_triggers
        .push(("tim8.trgo".into(), "tim15.itr5".into()));
    c.routes.push(Route {
        from: "tim8.trgo".into(),
        to: "tim15.itr5".into(),
    });
    c.allowed_triggers
        .push(("tim16.oc1".into(), "tim15.itr7".into()));
    c.routes.push(Route {
        from: "tim16.oc1".into(),
        to: "tim15.itr7".into(),
    });
    c.allowed_triggers
        .push(("tim17.oc1".into(), "tim15.itr8".into()));
    c.routes.push(Route {
        from: "tim17.oc1".into(),
        to: "tim15.itr8".into(),
    });
    c.instances.push(Instance {
        name: "tim4".into(),
        base: 0x40000800,
        model: ModelConfig::Timer(TimerParams {
            bits: 32,
            clock_divider: 1,
            updown: true,
            rep_bits: 0,
            channels: 4,
            advanced: None,
            v2: true,
        }),
    });
    c.routes.push(Route {
        from: "tim4.irq".into(),
        to: "irq.47".into(),
    });
    c.allowed_triggers
        .push(("tim1.trgo".into(), "tim4.itr0".into()));
    c.routes.push(Route {
        from: "tim1.trgo".into(),
        to: "tim4.itr0".into(),
    });
    c.allowed_triggers
        .push(("tim2.trgo".into(), "tim4.itr1".into()));
    c.routes.push(Route {
        from: "tim2.trgo".into(),
        to: "tim4.itr1".into(),
    });
    c.allowed_triggers
        .push(("tim3.trgo".into(), "tim4.itr2".into()));
    c.routes.push(Route {
        from: "tim3.trgo".into(),
        to: "tim4.itr2".into(),
    });
    c.allowed_triggers
        .push(("tim5.trgo".into(), "tim4.itr4".into()));
    c.routes.push(Route {
        from: "tim5.trgo".into(),
        to: "tim4.itr4".into(),
    });
    c.allowed_triggers
        .push(("tim8.trgo".into(), "tim4.itr5".into()));
    c.routes.push(Route {
        from: "tim8.trgo".into(),
        to: "tim4.itr5".into(),
    });
    c.allowed_triggers
        .push(("tim15.trgo".into(), "tim4.itr6".into()));
    c.routes.push(Route {
        from: "tim15.trgo".into(),
        to: "tim4.itr6".into(),
    });
    c.allowed_triggers
        .push(("tim16.oc1".into(), "tim4.itr7".into()));
    c.routes.push(Route {
        from: "tim16.oc1".into(),
        to: "tim4.itr7".into(),
    });
    c.allowed_triggers
        .push(("tim17.oc1".into(), "tim4.itr8".into()));
    c.routes.push(Route {
        from: "tim17.oc1".into(),
        to: "tim4.itr8".into(),
    });
    c.instances.push(Instance {
        name: "tim5".into(),
        base: 0x40000c00,
        model: ModelConfig::Timer(TimerParams {
            bits: 32,
            clock_divider: 1,
            updown: true,
            rep_bits: 0,
            channels: 4,
            advanced: None,
            v2: true,
        }),
    });
    c.routes.push(Route {
        from: "tim5.irq".into(),
        to: "irq.48".into(),
    });
    c.allowed_triggers
        .push(("tim1.trgo".into(), "tim5.itr0".into()));
    c.routes.push(Route {
        from: "tim1.trgo".into(),
        to: "tim5.itr0".into(),
    });
    c.allowed_triggers
        .push(("tim2.trgo".into(), "tim5.itr1".into()));
    c.routes.push(Route {
        from: "tim2.trgo".into(),
        to: "tim5.itr1".into(),
    });
    c.allowed_triggers
        .push(("tim3.trgo".into(), "tim5.itr2".into()));
    c.routes.push(Route {
        from: "tim3.trgo".into(),
        to: "tim5.itr2".into(),
    });
    c.allowed_triggers
        .push(("tim4.trgo".into(), "tim5.itr3".into()));
    c.routes.push(Route {
        from: "tim4.trgo".into(),
        to: "tim5.itr3".into(),
    });
    c.allowed_triggers
        .push(("tim8.trgo".into(), "tim5.itr5".into()));
    c.routes.push(Route {
        from: "tim8.trgo".into(),
        to: "tim5.itr5".into(),
    });
    c.allowed_triggers
        .push(("tim15.trgo".into(), "tim5.itr6".into()));
    c.routes.push(Route {
        from: "tim15.trgo".into(),
        to: "tim5.itr6".into(),
    });
    c.allowed_triggers
        .push(("tim16.oc1".into(), "tim5.itr7".into()));
    c.routes.push(Route {
        from: "tim16.oc1".into(),
        to: "tim5.itr7".into(),
    });
    c.allowed_triggers
        .push(("tim17.oc1".into(), "tim5.itr8".into()));
    c.routes.push(Route {
        from: "tim17.oc1".into(),
        to: "tim5.itr8".into(),
    });
    c.instances.push(Instance {
        name: "tim8".into(),
        base: 0x40013400,
        model: ModelConfig::Timer(TimerParams {
            bits: 16,
            clock_divider: 1,
            updown: true,
            rep_bits: 16,
            channels: 4,
            advanced: Some(15),
            v2: true,
        }),
    });
    c.routes.push(Route {
        from: "tim8.irq_brk".into(),
        to: "irq.51".into(),
    });
    c.routes.push(Route {
        from: "tim8.irq_up".into(),
        to: "irq.52".into(),
    });
    c.routes.push(Route {
        from: "tim8.irq_trg".into(),
        to: "irq.53".into(),
    });
    c.routes.push(Route {
        from: "tim8.irq_cc".into(),
        to: "irq.54".into(),
    });
    c.allowed_triggers
        .push(("tim1.trgo".into(), "tim8.itr0".into()));
    c.routes.push(Route {
        from: "tim1.trgo".into(),
        to: "tim8.itr0".into(),
    });
    c.allowed_triggers
        .push(("tim2.trgo".into(), "tim8.itr1".into()));
    c.routes.push(Route {
        from: "tim2.trgo".into(),
        to: "tim8.itr1".into(),
    });
    c.allowed_triggers
        .push(("tim3.trgo".into(), "tim8.itr2".into()));
    c.routes.push(Route {
        from: "tim3.trgo".into(),
        to: "tim8.itr2".into(),
    });
    c.allowed_triggers
        .push(("tim4.trgo".into(), "tim8.itr3".into()));
    c.routes.push(Route {
        from: "tim4.trgo".into(),
        to: "tim8.itr3".into(),
    });
    c.allowed_triggers
        .push(("tim5.trgo".into(), "tim8.itr4".into()));
    c.routes.push(Route {
        from: "tim5.trgo".into(),
        to: "tim8.itr4".into(),
    });
    c.allowed_triggers
        .push(("tim15.trgo".into(), "tim8.itr6".into()));
    c.routes.push(Route {
        from: "tim15.trgo".into(),
        to: "tim8.itr6".into(),
    });
    c.allowed_triggers
        .push(("tim16.oc1".into(), "tim8.itr7".into()));
    c.routes.push(Route {
        from: "tim16.oc1".into(),
        to: "tim8.itr7".into(),
    });
    c.allowed_triggers
        .push(("tim17.oc1".into(), "tim8.itr8".into()));
    c.routes.push(Route {
        from: "tim17.oc1".into(),
        to: "tim8.itr8".into(),
    });
    c.instances.push(Instance {
        name: "tim16".into(),
        base: 0x40014400,
        model: ModelConfig::Timer(TimerParams {
            bits: 16,
            clock_divider: 1,
            updown: false,
            rep_bits: 8,
            channels: 1,
            advanced: Some(1),
            v2: true,
        }),
    });
    c.routes.push(Route {
        from: "tim16.irq".into(),
        to: "irq.70".into(),
    });
    c.instances.push(Instance {
        name: "tim17".into(),
        base: 0x40014800,
        model: ModelConfig::Timer(TimerParams {
            bits: 16,
            clock_divider: 1,
            updown: false,
            rep_bits: 8,
            channels: 1,
            advanced: Some(1),
            v2: true,
        }),
    });
    c.routes.push(Route {
        from: "tim17.irq".into(),
        to: "irq.71".into(),
    });
    c.instances.push(Instance {
        name: "gpioa".into(),
        base: 0x42020000,
        model: ModelConfig::Gpio(GpioParams {
            port: 0,
            moder_reset: 0xabffffff,
            pupdr_reset: 0x64000000,
            speed_reset: 0xc000000,
            has_brr: true,
        }),
    });
    c.instances.push(Instance {
        name: "gpiob".into(),
        base: 0x42020400,
        model: ModelConfig::Gpio(GpioParams {
            port: 1,
            moder_reset: 0xfffffebf,
            pupdr_reset: 0x100,
            speed_reset: 0xc0,
            has_brr: true,
        }),
    });
    c.instances.push(Instance {
        name: "gpioc".into(),
        base: 0x42020800,
        model: ModelConfig::Gpio(GpioParams {
            port: 2,
            moder_reset: 0xffffffff,
            pupdr_reset: 0x0,
            speed_reset: 0x0,
            has_brr: true,
        }),
    });
    c.instances.push(Instance {
        name: "gpioh".into(),
        base: 0x42021c00,
        model: ModelConfig::Gpio(GpioParams {
            port: 7,
            moder_reset: 0xffffffff,
            pupdr_reset: 0x0,
            speed_reset: 0x0,
            has_brr: true,
        }),
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.0".into(),
        af: 1,
        peripheral: "tim2".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.0".into(),
        af: 2,
        peripheral: "tim5".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.1".into(),
        af: 1,
        peripheral: "tim2".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.1".into(),
        af: 14,
        peripheral: "tim15".into(),
        channel: 0,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.1".into(),
        af: 2,
        peripheral: "tim5".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.10".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 2,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.11".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 3,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.15".into(),
        af: 1,
        peripheral: "tim2".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.2".into(),
        af: 1,
        peripheral: "tim2".into(),
        channel: 2,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.2".into(),
        af: 14,
        peripheral: "tim15".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.2".into(),
        af: 2,
        peripheral: "tim5".into(),
        channel: 2,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.3".into(),
        af: 1,
        peripheral: "tim2".into(),
        channel: 3,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.3".into(),
        af: 14,
        peripheral: "tim15".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.3".into(),
        af: 2,
        peripheral: "tim5".into(),
        channel: 3,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.5".into(),
        af: 1,
        peripheral: "tim2".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.5".into(),
        af: 3,
        peripheral: "tim8".into(),
        channel: 0,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.6".into(),
        af: 14,
        peripheral: "tim16".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.6".into(),
        af: 2,
        peripheral: "tim3".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.7".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 0,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.7".into(),
        af: 14,
        peripheral: "tim17".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.7".into(),
        af: 2,
        peripheral: "tim3".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.7".into(),
        af: 3,
        peripheral: "tim8".into(),
        channel: 0,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.8".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpioa.9".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.0".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 1,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.0".into(),
        af: 2,
        peripheral: "tim3".into(),
        channel: 2,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.0".into(),
        af: 3,
        peripheral: "tim8".into(),
        channel: 1,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.1".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 2,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.1".into(),
        af: 2,
        peripheral: "tim3".into(),
        channel: 3,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.1".into(),
        af: 3,
        peripheral: "tim8".into(),
        channel: 2,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.10".into(),
        af: 1,
        peripheral: "tim2".into(),
        channel: 2,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.13".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 0,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.13".into(),
        af: 14,
        peripheral: "tim15".into(),
        channel: 0,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.14".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 1,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.14".into(),
        af: 14,
        peripheral: "tim15".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.14".into(),
        af: 3,
        peripheral: "tim8".into(),
        channel: 1,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.15".into(),
        af: 1,
        peripheral: "tim1".into(),
        channel: 2,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.15".into(),
        af: 14,
        peripheral: "tim15".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.15".into(),
        af: 3,
        peripheral: "tim8".into(),
        channel: 2,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.2".into(),
        af: 3,
        peripheral: "tim8".into(),
        channel: 3,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.3".into(),
        af: 1,
        peripheral: "tim2".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.4".into(),
        af: 2,
        peripheral: "tim3".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.5".into(),
        af: 2,
        peripheral: "tim3".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.6".into(),
        af: 14,
        peripheral: "tim16".into(),
        channel: 0,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.6".into(),
        af: 2,
        peripheral: "tim4".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.7".into(),
        af: 14,
        peripheral: "tim17".into(),
        channel: 0,
        complementary: true,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.7".into(),
        af: 2,
        peripheral: "tim4".into(),
        channel: 1,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.8".into(),
        af: 14,
        peripheral: "tim16".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.8".into(),
        af: 2,
        peripheral: "tim4".into(),
        channel: 2,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.9".into(),
        af: 14,
        peripheral: "tim17".into(),
        channel: 0,
        complementary: false,
    });
    c.digital.timer_af.push(TimerAfBinding {
        pin: "gpiob.9".into(),
        af: 2,
        peripheral: "tim4".into(),
        channel: 3,
        complementary: false,
    });
    TimerBank {
        config: c,
        clock_controls: vec![
            ("tim2", "APB1ENR1.0"),
            ("tim3", "APB1ENR1.1"),
            ("tim6", "APB1ENR1.4"),
            ("tim7", "APB1ENR1.5"),
            ("tim1", "APB2ENR.11"),
            ("tim15", "APB2ENR.16"),
            ("tim4", "APB1ENR1.2"),
            ("tim5", "APB1ENR1.3"),
            ("tim8", "APB2ENR.13"),
            ("tim16", "APB2ENR.17"),
            ("tim17", "APB2ENR.18"),
        ],
        internal_sources: vec![
            InternalSource {
                timer: "tim16",
                selection: 2,
                source: "MCO",
                gate: None,
            },
            InternalSource {
                timer: "tim16",
                selection: 3,
                source: "HSE/32",
                gate: Some((104, 1)),
            },
            InternalSource {
                timer: "tim16",
                selection: 5,
                source: "LSE",
                gate: None,
            },
            InternalSource {
                timer: "tim16",
                selection: 6,
                source: "LSI",
                gate: None,
            },
            InternalSource {
                timer: "tim16",
                selection: 7,
                source: "MSI/1024",
                gate: None,
            },
            InternalSource {
                timer: "tim16",
                selection: 8,
                source: "MSI/4",
                gate: None,
            },
            InternalSource {
                timer: "tim16",
                selection: 9,
                source: "HSI/256",
                gate: None,
            },
            InternalSource {
                timer: "tim17",
                selection: 2,
                source: "MCO",
                gate: None,
            },
            InternalSource {
                timer: "tim17",
                selection: 3,
                source: "HSE/32",
                gate: Some((104, 1)),
            },
            InternalSource {
                timer: "tim17",
                selection: 5,
                source: "LSE",
                gate: None,
            },
            InternalSource {
                timer: "tim17",
                selection: 6,
                source: "LSI",
                gate: None,
            },
            InternalSource {
                timer: "tim17",
                selection: 7,
                source: "MSI/1024",
                gate: None,
            },
            InternalSource {
                timer: "tim17",
                selection: 8,
                source: "MSI/4",
                gate: None,
            },
            InternalSource {
                timer: "tim17",
                selection: 9,
                source: "HSI/256",
                gate: None,
            },
        ],
        dma_requests: vec![
            ("gpdma1", 4, "tim6", 0),
            ("gpdma1", 5, "tim7", 0),
            ("gpdma1", 42, "tim1", 1),
            ("gpdma1", 43, "tim1", 2),
            ("gpdma1", 44, "tim1", 3),
            ("gpdma1", 45, "tim1", 4),
            ("gpdma1", 46, "tim1", 0),
            ("gpdma1", 47, "tim1", 6),
            ("gpdma1", 49, "tim8", 1),
            ("gpdma1", 50, "tim8", 2),
            ("gpdma1", 51, "tim8", 3),
            ("gpdma1", 52, "tim8", 4),
            ("gpdma1", 53, "tim8", 0),
            ("gpdma1", 54, "tim8", 6),
            ("gpdma1", 56, "tim2", 1),
            ("gpdma1", 57, "tim2", 2),
            ("gpdma1", 58, "tim2", 3),
            ("gpdma1", 59, "tim2", 4),
            ("gpdma1", 60, "tim2", 0),
            ("gpdma1", 61, "tim3", 1),
            ("gpdma1", 62, "tim3", 2),
            ("gpdma1", 63, "tim3", 3),
            ("gpdma1", 64, "tim3", 4),
            ("gpdma1", 65, "tim3", 0),
            ("gpdma1", 66, "tim3", 6),
            ("gpdma1", 67, "tim4", 1),
            ("gpdma1", 68, "tim4", 2),
            ("gpdma1", 69, "tim4", 3),
            ("gpdma1", 70, "tim4", 4),
            ("gpdma1", 71, "tim4", 0),
            ("gpdma1", 72, "tim5", 1),
            ("gpdma1", 73, "tim5", 2),
            ("gpdma1", 74, "tim5", 3),
            ("gpdma1", 75, "tim5", 4),
            ("gpdma1", 76, "tim5", 0),
            ("gpdma1", 77, "tim5", 6),
            ("gpdma1", 78, "tim15", 1),
            ("gpdma1", 79, "tim15", 0),
            ("gpdma1", 80, "tim15", 6),
            ("gpdma1", 82, "tim16", 1),
            ("gpdma1", 83, "tim16", 0),
            ("gpdma1", 84, "tim17", 1),
            ("gpdma1", 85, "tim17", 0),
        ],
    }
}
