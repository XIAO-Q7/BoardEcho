use super::*;
use crate::{
    dma::DmaMemory,
    fabric::digital::{Drive, Level},
    EventKind,
};
const W: Width = Width::Word;
const R: u64 = 0x44020c00;
const TIM2: u64 = 0x40000000;
const G: u64 = 0x40020000;
fn wr(m: &mut Machine, a: u64, v: u32) {
    m.write(a, v, W).unwrap();
    m.advance_to(m.position(), 4096).unwrap();
}
fn setup() -> Machine {
    let mut m = Machine::new(Target::Stm32h563zi.peripherals()).unwrap();
    m.advance_to(0, 4096).unwrap();
    wr(&mut m, R + 0x9c, 0x11);
    wr(&mut m, R + 0x88, 3);
    m
}
#[derive(Default)]
struct Memory(Vec<u32>);
impl DmaMemory for Memory {
    fn read(&mut self, a: u32, w: u8) -> Option<u32> {
        assert_eq!(w, 4);
        Some(a)
    }
    fn write(&mut self, a: u32, w: u8, v: u32) -> bool {
        assert_eq!(w, 4);
        assert_eq!(a, 0x20040000 + self.0.len() as u32 * 4);
        self.0.push(v);
        true
    }
}
fn arm(m: &mut Machine, base: u64, tr2: u32) {
    for (o, v) in [
        (0x90, 0xa000a),
        (0x94, tr2),
        (0x98, 12),
        (0x9c, 0x20000000),
        (0xa0, 0x20040000),
        (0x64, 0x4101),
    ] {
        wr(m, base + o, v);
    }
}
#[test]
fn h563_tim2_trigger_modes() {
    for (controller, mode) in [(G, 0), (G + 4096, 3)] {
        let mut m = setup();
        let mut mem = Memory::default();
        wr(&mut m, TIM2 + 4, 2 << 4);
        wr(&mut m, TIM2 + 0x2c, 15);
        arm(
            &mut m,
            controller,
            (1 << 24) | (34 << 16) | (mode << 14) | 512,
        );
        m.advance_with_memory(40, 4096, &mut mem).unwrap();
        assert!(mem.0.is_empty());
        wr(&mut m, TIM2, 1);
        m.advance_with_memory(55, 4096, &mut mem).unwrap();
        assert!(mem.0.is_empty());
        m.advance_with_memory(65, 4096, &mut mem).unwrap();
        // At t=56 the first trigger releases either the whole block or one
        // burst. A cross-bank word uses four HCLK positions on this profile.
        assert_eq!(mem.0.len(), if mode == 0 { 2 } else { 1 });
        m.advance_with_memory(67, 4096, &mut mem).unwrap();
        assert_eq!(mem.0.len(), if mode == 0 { 3 } else { 1 });
        m.advance_with_memory(92, 4096, &mut mem).unwrap();
        assert_eq!(mem.0, [0x20000000, 0x20000004, 0x20000008]);
        assert_eq!(
            m.irq_level(if controller == G { 27 } else { 90 }),
            Some(true)
        );
    }
}
#[test]
fn h563_tim6_request_and_divider() {
    let mut m = setup();
    let mut mem = Memory::default();
    let t = 0x40001000;
    wr(&mut m, R + 0x20, 5 << 4); // PCLK1=HCLK/4, TIMPRE=0 => timer clock HCLK/2
    wr(&mut m, t + 0x2c, 9);
    wr(&mut m, t + 12, 257);
    arm(&mut m, G, 4);
    wr(&mut m, t, 1);
    for (at, n) in [(19, 0), (21, 1), (39, 1), (41, 2), (61, 3)] {
        m.advance_with_memory(at, 4096, &mut mem).unwrap();
        assert_eq!(mem.0.len(), n);
    }
    assert_eq!(m.irq_level(49), Some(true));
    wr(&mut m, t + 16, 0);
    assert_eq!(m.irq_level(49), Some(false));
    wr(&mut m, R + 0x74, 16);
    wr(&mut m, R + 0x74, 0);
    assert_eq!(m.peek(t, W).unwrap() & 1, 0);
}
#[test]
#[ignore = "CubeH5"]
fn h563_cube_pwm() {
    let mut r = fixture("TIM_PWMOutput", "elf", true);
    advance(&mut r, 70000);
    let events = r.take_trace();
    for (pin, high) in [
        ("gpioe.9", 5000),
        ("gpioe.11", 3750),
        ("gpioe.13", 2500),
        ("gpioe.14", 1250),
    ] {
        let id = r.pin_id(pin).unwrap();
        let edges: Vec<_> = events
            .iter()
            .filter_map(|e| match e.kind {
                EventKind::Pin { pin, level } if pin == id => Some((e.position, level)),
                _ => None,
            })
            .collect();
        let mut periods = 0;
        for v in edges
            .windows(3)
            .filter(|v| v[0].1 == Level::High && v[0].0 > 15000)
        {
            assert_eq!(v[1].1, Level::Low);
            assert_eq!(v[1].0 - v[0].0, high);
            assert_eq!(v[2].0 - v[0].0, 10000);
            periods += 1;
        }
        assert!(periods >= 3, "{pin} {edges:?}");
    }
}
#[test]
#[ignore = "CubeH5"]
fn h563_cube_capture() {
    let mut r = fixture("TIM_InputCapture", "elf", true);
    for (at, d) in [
        (1, Drive::Low),
        (50000, Drive::High),
        (51000, Drive::Low),
        (60000, Drive::High),
    ] {
        r.schedule_pin(at, "gpioe.11", d).unwrap();
    }
    advance(&mut r, 69000);
    assert_eq!(variable(&mut r, "uwDiffCapture", 4), 10000u32.to_le_bytes());
    assert_eq!(variable(&mut r, "uwFrequency", 4), 25000u32.to_le_bytes());
}

#[test]
fn h563_pwm_to_input_capture_net() {
    for connected in [false, true] {
        let mut c = Target::Stm32h563zi.peripherals();
        if connected {
            c.digital
                .nets
                .push(vec!["gpioa.0".into(), "gpioe.11".into()]);
        }
        let mut m = Machine::new(c).unwrap();
        m.advance_to(0, 4096).unwrap();
        let t1 = 0x40012c00;
        for (a, v) in [
            (R + 0x8c, 17),
            (R + 0x9c, 1),
            (R + 0xa4, 1 << 11),
            (0x42020020, 1),
            (0x42020000, 2),
            (0x42021024, 1 << 12),
            (0x42021000, 2 << 22),
            (t1 + 24, 1 << 8),
            (t1 + 32, 1 << 4),
            (t1 + 12, 4),
            (t1, 1),
            (TIM2 + 44, 99),
            (TIM2 + 52, 30),
            (TIM2 + 24, 6 << 4),
            (TIM2 + 32, 1),
            (TIM2, 1),
        ] {
            wr(&mut m, a, v);
        }
        m.advance_to(215, 8192).unwrap();
        assert_eq!(m.irq_level(44), Some(connected));
        if connected {
            assert_eq!(m.peek(t1 + 0x38, W).unwrap(), 200);
            assert_ne!(m.peek(t1 + 16, W).unwrap() & 4, 0);
            m.read(t1 + 0x38, W).unwrap();
            m.advance_to(215, 4096).unwrap();
            assert_eq!(m.irq_level(44), Some(false));
        }
    }
}
#[test]
fn h563_trigger_overrun_gated_reset_and_clear() {
    let mut m = setup();
    let t = TIM2 + 20;
    arm(&mut m, G, 512 | 34 << 16 | 1 << 24);
    wr(&mut m, TIM2 + 4, 2 << 4);
    wr(&mut m, t, 1);
    wr(&mut m, t, 1);
    assert_ne!(m.peek(G + 0x60, W).unwrap() & (1 << 14), 0);
    assert_eq!(m.irq_level(27), Some(true));
    wr(&mut m, G + 0x5c, 1 << 14);
    assert_eq!(m.irq_level(27), Some(false));
    wr(&mut m, R + 0x60, 1);
    wr(&mut m, R + 0x60, 0);
    arm(&mut m, G, 512 | 34 << 16 | 1 << 24);
    let mut ram = Memory::default();
    m.advance_with_memory(100, 4096, &mut ram).unwrap();
    assert!(ram.0.is_empty());
    wr(&mut m, t, 1);
    m.advance_with_memory(120, 4096, &mut ram).unwrap();
    assert_eq!(ram.0.len(), 3);
}

#[test]
fn h563_gpdma_completion_triggers_other_controller_without_irq() {
    for polarity in [1, 2] {
        let mut m = setup();
        let mut out = Memory::default();
        // GPDMA2 waits for the GPDMA1 channel 0 TC flag, not its IRQ line.
        arm(&mut m, G + 4096, 512 | (18 << 16) | (polarity << 24));
        for (o, v) in [
            (0x90, 0xa000a),
            (0x94, 512),
            (0x98, 4),
            (0x9c, 0x20000040),
            (0xa0, 0x20040000),
            (0x64, 1),
        ] {
            wr(&mut m, G + o, v);
        }
        // Move the second destination behind the first without modifying a running channel.
        wr(&mut m, G + 4096 + 0x64, 6);
        wr(&mut m, G + 4096 + 0xa0, 0x20040004);
        wr(&mut m, G + 4096 + 0x64, 257);
        m.advance_with_memory(20, 4096, &mut out).unwrap();
        assert_eq!(m.irq_level(27), Some(false));
        assert_eq!(out.0.len(), if polarity == 1 { 4 } else { 1 });
        wr(&mut m, G + 0x5c, 256);
        m.advance_with_memory(40, 4096, &mut out).unwrap();
        assert_eq!(out.0, [0x20000040, 0x20000000, 0x20000004, 0x20000008]);
        assert_eq!(m.irq_level(90), Some(true));
    }
}
#[test]
fn h563_ug_freezes_and_reset_cancels() {
    let mut m = setup();
    let t = 0x40001000;
    wr(&mut m, t + 12, 1);
    wr(&mut m, t + 20, 1);
    m.advance_to(1, 4096).unwrap();
    wr(&mut m, t + 16, 0);
    wr(&mut m, R + 0x9c, 1);
    m.advance_to(99, 4096).unwrap();
    assert_eq!(m.irq_level(49), Some(false));
    wr(&mut m, R + 0x9c, 17);
    m.advance_to(101, 4096).unwrap();
    assert_eq!(m.irq_level(49), Some(false));
    m.advance_to(102, 4096).unwrap();
    assert_eq!(m.irq_level(49), Some(true));
    wr(&mut m, t + 16, 0);
    wr(&mut m, t + 20, 1);
    wr(&mut m, R + 0x74, 16);
    wr(&mut m, R + 0x74, 0);
    wr(&mut m, t + 12, 1);
    m.advance_to(120, 4096).unwrap();
    assert_eq!(m.irq_level(49), Some(false));
    assert_eq!(m.peek(t + 16, W).unwrap() & 1, 0);
}
