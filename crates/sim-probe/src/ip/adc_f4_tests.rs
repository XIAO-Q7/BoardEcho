use super::*;

const A: Access = Access {
    position: 0,
    width: Width::Word,
};
const START: u32 = (1 << 30) | 1;
fn write(a: &mut AdcF4, off: u32, value: u32) {
    a.write(off, value, A).unwrap();
}

#[test]
fn masks_lanes_readonly_and_self_clearing_starts() {
    let mut a = AdcF4::new(0);
    for (off, mask) in [
        (0, 0),
        (4, 0x07c0_ffff),
        (8, 0x3f3f_0f83),
        (12, 0x07ff_ffff),
        (16, 0x3fff_ffff),
        (0x14, 0xfff),
        (0x18, 0xfff),
        (0x1c, 0xfff),
        (0x20, 0xfff),
        (0x24, 0xfff),
        (0x28, 0xfff),
        (0x2c, 0xff_ffff),
        (0x30, 0x3fff_ffff),
        (0x34, 0x3fff_ffff),
        (0x38, 0x3f_ffff),
        (0x3c, 0),
        (0x40, 0),
        (0x44, 0),
        (0x48, 0),
        (0x4c, 0),
    ] {
        assert_eq!(a.peek(off, A), Ok(if off == 0x24 { 0xfff } else { 0 }));
        write(&mut a, off, !0);
        assert_eq!(a.peek(off, A), Ok(mask));
    }
    a.write(
        5,
        0x56,
        Access {
            width: Width::Byte,
            ..A
        },
    )
    .unwrap();
    assert_eq!(a.peek(4, A), Ok(0x07c0_56ff));
    a.reset(0);
    write(&mut a, 8, 1 << 30);
    assert_eq!(a.next_deadline(), None);
}

#[test]
fn discontinuous_scan_timing_watchdog_and_automatic_injected_offsets() {
    let mut a = AdcF4::new(0);
    a.set_clock(true, 2, 0);
    a.ccr = 2 << 16; // PCLK2 / 6
    for (ch, v) in [(0, 0.0), (1, 1.65), (2, 3.3)] {
        a.set_input(ch, AnalogValue::Volts(v));
    }
    // Three regular channels, two per trigger. Only channel 1 is watched.
    write(
        &mut a,
        4,
        (1 << 24)
            | (1 << 23)
            | (1 << 13)
            | (1 << 11)
            | (1 << 10)
            | (1 << 9)
            | (1 << 8)
            | (1 << 6)
            | 1,
    );
    write(&mut a, 0x24, 511);
    write(&mut a, 0x2c, 2 << 20);
    write(&mut a, 0x34, (2 << 10) | (1 << 5));
    write(&mut a, 16, 1 << 3); // CH1 samples for 15 cycles
    write(&mut a, 0x38, (1 << 20) | (2 << 15)); // JSQ3=0, JSQ4=2
    write(&mut a, 0x14, 10);
    write(&mut a, 0x18, 1);
    write(&mut a, 8, START);
    assert_eq!(a.next_deadline(), Some(156));
    a.on_deadline();
    assert_eq!(a.next_deadline(), Some(456));
    assert_eq!(a.peek(0, A), Ok(STRT));
    a.on_deadline();
    assert_eq!(a.next_deadline(), None);
    assert_eq!(a.peek(0x4c, A), Ok(512));
    assert!(a.irq_level());
    write(&mut a, 0, !AWD);
    a.write(8, START, Access { position: 500, ..A }).unwrap();
    assert_eq!(a.next_deadline(), Some(656));
    a.on_deadline();
    assert_eq!(a.peek(0, A), Ok(STRT | JSTRT | EOC));
    assert_eq!(a.read(0x4c, A), Ok(1023));
    assert!(!a.irq_level());
    a.on_deadline();
    a.on_deadline();
    assert_eq!(a.peek(0x3c, A), Ok(0xfff6));
    assert_eq!(a.peek(0x40, A), Ok(1022));
    assert_eq!(a.peek(0, A), Ok(STRT | JSTRT | JEOC));
}

#[test]
fn internal_channels_enable_mux_and_alignment() {
    for (index, channel, ccr, expected) in [
        (0, 17, 0, 0),
        (0, 17, 1 << 23, 1502),
        (0, 18, 1 << 22, 1024),
        (0, 18, 3 << 22, 1024),
        (0, 18, 1 << 23, 943),
        (0, 16, 1 << 23, 943),
        (1, 17, 1 << 23, 0),
        (2, 18, 3 << 22, 0),
    ] {
        let mut a = AdcF4::new(index);
        a.ccr = ccr;
        write(&mut a, 0x34, channel);
        write(&mut a, 8, START);
        a.on_deadline();
        assert_eq!(a.read(0x4c, A), Ok(expected));
    }
    let mut a = AdcF4::new(0);
    a.set_input(0, AnalogValue::Volts(3.3));
    for (res, result) in [(0, 0xfff0), (1, 0xffc0), (2, 0xff00), (3, 0xfc)] {
        write(&mut a, 4, res << 24);
        write(&mut a, 8, START | (1 << 11));
        a.on_deadline();
        assert_eq!(a.read(0x4c, A), Ok(result));
    }
}

#[test]
fn dma_last_request_and_continuous_overrun() {
    for dds in [0, 1 << 9] {
        let mut a = AdcF4::new(0);
        a.set_input(0, AnalogValue::Volts(1.65));
        write(&mut a, 4, 1 << 26);
        write(&mut a, 8, START | 2 | (1 << 8) | dds);
        a.on_deadline();
        assert!(a.dma_request());
        assert_eq!(a.read(0x4c, A), Ok(2048));
        assert!(!a.dma_request());
        a.on_deadline();
        assert_eq!(a.dma_request(), dds != 0);
        a.on_deadline();
        assert_eq!(a.peek(0, A), Ok(OVR | STRT | EOC));
        assert_eq!(a.next_deadline(), None);
        assert!(a.irq_level());
        write(&mut a, 0, !OVR);
        assert!(!a.irq_level());
    }
}
