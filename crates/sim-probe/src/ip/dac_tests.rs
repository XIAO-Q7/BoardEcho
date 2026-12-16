use super::*;
#[test]
fn dac_dual_data_delay_triangle_and_peek() {
    let mut d = Dac::new(false, 3.3, [13, 18]);
    let a = Access {
        position: 0,
        width: Width::Word,
    };
    d.write(0, 1, a).unwrap();
    d.write(8, 2048, a).unwrap();
    assert_eq!(d.peek(0x2c, a).unwrap(), 0);
    assert_eq!(d.next_deadline(), Some(2));
    d.on_deadline();
    assert_eq!(d.peek(0x2c, a).unwrap(), 2048);
    assert_eq!(d.output(0), Some(1.65));
    d.write(0, 3 | (2 << 6), a).unwrap();
    d.write(4, 1, a).unwrap();
    assert_eq!(d.peek(0x2c, a).unwrap(), 2048);
    d.write(4, 1, a).unwrap();
    assert_eq!(d.peek(0x2c, a).unwrap(), 2049);
}

#[test]
fn f4_masks_dual_channels_and_measured_waveforms() {
    let mut d = Dac::new(true, 3.3, [0; 2]);
    let a = Access {
        position: 0,
        width: Width::Word,
    };
    d.write(0, !0, a).unwrap();
    assert_eq!(d.peek(0, a), Ok(0x3fff_3fff));
    for o in [0x34, 0x38, 0x3c] {
        d.write(o, !0, a).unwrap();
        assert_eq!(d.peek(o, a), Ok(0));
    }
    d.write(0, 0x10001, a).unwrap();
    d.write(0x20, 0x0abc_0555, a).unwrap();
    d.on_deadline();
    assert_eq!((d.peek(0x30, a), d.peek(0x2c, a)), (Ok(0xabc), Ok(0x555)));
    // A halfword write to the upper DHR lane must not replace CH1's code.
    d.write(
        0x22,
        0x456,
        Access {
            width: Width::Half,
            ..a
        },
    )
    .unwrap();
    d.on_deadline();
    assert_eq!(d.peek(0x20, a), Ok(0x0456_0555));
    // CH2 triangle, CH1 noise. Only the triggered channel should step.
    let cr = 0x00bd_0b7d;
    d.write(0, cr, a).unwrap();
    d.write(0x20, 0x0100_0000, a).unwrap();
    assert_eq!(d.access_limitation(0, Some(cr), a), None);
    for sample in [
        0xaaa, 0xd55, 0xeaa, 0xf55, 0xfaa, 0xfd5, 0xfea, 0x7f5, 0xbfa, 0xdfd,
    ] {
        d.write(4, 1, a).unwrap();
        assert_eq!(d.peek(0x2c, a), Ok(sample));
    }
    for sample in [0x100, 0x101, 0x100, 0x101] {
        d.write(4, 2, a).unwrap();
        assert_eq!(d.peek(0x30, a), Ok(sample));
    }
}
