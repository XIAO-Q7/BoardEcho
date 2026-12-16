use super::*;

fn a(position: u64) -> Access {
    Access {
        position,
        width: Width::Word,
    }
}
fn wr(d: &mut Adc, off: u32, v: u32) {
    d.write(off, v, a(0)).unwrap();
}
fn advance(d: &mut Adc, end: u64) {
    for _ in 0..10000 {
        match d.next_deadline() {
            Some(t) if t <= end => {
                d.on_deadline();
            }
            _ => return,
        }
    }
    panic!("unbounded");
}
#[test]
fn conversion_and_fifo_peek_have_real_timing_and_read_side_effects() {
    let mut d = Adc::new(AdcParams::default());
    d.set_input(1, AnalogValue::Volts(1.65));
    wr(&mut d, 8, 1 << 28);
    wr(&mut d, 8, (1 << 28) | 1);
    wr(&mut d, 0x30, 1 << 6);
    wr(&mut d, 4, 4);
    wr(&mut d, 8, (1 << 28) | 5);
    assert_eq!(d.next_deadline(), Some(5));
    advance(&mut d, 21);
    assert!(!d.irq_level());
    advance(&mut d, 22);
    assert!(d.irq_level());
    assert_eq!(d.peek(0x40, a(22)).unwrap(), 8192);
    assert!(d.irq_level());
    assert_eq!(d.read(0x40, a(22)).unwrap(), 8192);
    assert!(!d.irq_level());
}
