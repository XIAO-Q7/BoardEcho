use super::*;
use crate::component::Width::{Byte as Lane, Half, Word};

fn access(width: Width, position: u64) -> Access {
    Access { width, position }
}
fn put(d: &mut I2cV1, reg: u32, v: u32) {
    d.write(reg, v, access(Word, 0)).unwrap();
}
fn get(d: &I2cV1, reg: u32) -> u32 {
    d.peek(reg, access(Word, 0)).unwrap()
}

#[test]
fn register_masks_reset_hold_and_lane_w0c() {
    let mut d = I2cV1::default();
    assert_eq!(get(&d, 24), BUSY);
    for (o, mask) in [
        (4, 0x1f3f),
        (8, 0xc3ff),
        (12, 0xff),
        (16, 0xff),
        (28, 0xcfff),
        (32, 63),
        (36, 31),
        (0, 0x3ffb),
    ] {
        put(&mut d, o, 0x7fff | if o == 0 { 0 } else { 0x8000 });
        assert_eq!(get(&d, o), mask);
    }
    for (o, expected) in [(28, 0), (32, 0), (36, 31)] {
        put(&mut d, o, 0);
        assert_eq!(get(&d, o), expected);
    }
    d.sr1 = ERRORS | ADDR;
    put(&mut d, 20, !AF);
    assert_eq!(get(&d, 20), (ERRORS & !AF) | ADDR);
    d.write(20, 0, access(Lane, 0)).unwrap();
    assert_eq!(get(&d, 20), (ERRORS & !AF) | ADDR);
    d.write(21, 0, access(Lane, 0)).unwrap();
    assert_eq!(get(&d, 20), ADDR);
    put(&mut d, 0, SWRST);
    assert_eq!(get(&d, 0), SWRST);
    d.input(0, Some(true), 0);
    d.input(1, Some(true), 0);
    for o in [4, 8, 12, 16, 20, 24, 28, 36] {
        put(&mut d, o, !0);
        assert_eq!(get(&d, o), 0);
    }
    assert_eq!(
        (d.drive(0), d.drive(1), d.next_deadline()),
        (None, None, None)
    );
    put(&mut d, 0, 0);
    assert_eq!((get(&d, 24), get(&d, 32)), (0, 2));
}
#[test]
fn flags_gate_irqs_and_dma_independently() {
    let mut d = I2cV1::default();
    put(&mut d, 0, PE);
    for (flags, buffer) in [
        (SB, false),
        (ADDR, false),
        (8, false),
        (STOPF, false),
        (BTF, false),
        (RXNE, true),
        (TXE, true),
    ] {
        d.sr1 = flags;
        put(&mut d, 4, 1 << 9);
        assert_eq!(d.irq(0), !buffer);
        put(&mut d, 4, 0x0f00);
        assert!(d.irq(0));
        assert!(!d.irq(1));
        assert_eq!(d.dma_request(0), flags == RXNE);
        assert_eq!(d.dma_request(1), flags == TXE);
    }
    for bit in (8..16).filter(|b| ERRORS & (1 << b) != 0) {
        d.sr1 = 1 << bit;
        assert!(d.irq(1));
        assert!(!d.irq(0));
    }
    d.set_clock(false, 1, 2);
    assert!(!d.irq(1));
    assert!(!d.dma_request(1));
}
#[test]
fn ccr_deadlines_pause_and_resume_at_apb_rate() {
    for (ccr, low, high) in [(1, 4, 4), (50, 50, 50), (0x8005, 10, 5), (0xc003, 48, 27)] {
        let mut d = I2cV1::default();
        d.set_clock(true, 2, 0);
        put(&mut d, 28, ccr);
        put(&mut d, 0, PE | START);
        assert_eq!(d.next_deadline(), None); // wait for idle
        d.input(0, Some(true), 10);
        d.input(1, Some(true), 10);
        assert_eq!(d.next_deadline(), Some(10 + high * 2));
        d.set_clock(false, 2, 11);
        assert_eq!(d.next_deadline(), None);
        d.set_clock(true, 3, 100);
        let t = 100 + ((high * 2 - 1) * 3).div_ceil(2);
        assert_eq!(d.next_deadline(), Some(t));
        d.on_deadline();
        assert_eq!(get(&d, 20), SB);
        d.write(16, 0xa0, access(Half, t)).unwrap();
        assert_eq!(get(&d, 20), SB);
        d.read(20, access(Half, t)).unwrap();
        d.write(16, 0xa0, access(Half, t)).unwrap();
        assert_eq!(get(&d, 20), 0);
        d.input(0, Some(false), t);
        d.on_deadline();
        assert_eq!(d.next_deadline(), Some(t + low * 3));
        d.on_deadline();
        assert_eq!(d.next_deadline(), None);
        // Another controller drives SDA low while we send the first '1'.
        d.input(1, Some(false), t + low * 3);
        d.input(0, Some(true), t + low * 3 + 10);
        assert_eq!(get(&d, 20), ARLO);
        assert_eq!(get(&d, 24), BUSY);
        assert_eq!((d.drive(0), d.drive(1)), (None, None));
        d.input(1, Some(true), t + low * 3 + 12);
        assert_eq!(get(&d, 24), 0);
    }
}

#[test]
fn misplaced_stop_sets_bus_error_until_w0c() {
    let mut d = I2cV1::default();
    d.input(0, Some(true), 0);
    d.input(1, Some(true), 0);
    put(&mut d, 4, ITERREN);
    put(&mut d, 0, PE | ACK);
    for (t, (port, level)) in [
        (1, false),
        (0, false),
        (0, true),
        (0, false),
        (0, true),
        (1, true),
    ]
    .into_iter()
    .enumerate()
    {
        d.input(port, Some(level), t as u64 + 1);
    }
    assert_eq!(get(&d, 24), 0);
    assert_eq!(get(&d, 20), BERR);
    assert!(d.irq(1));
    put(&mut d, 20, !BERR);
    assert!(!d.irq(1));
}
