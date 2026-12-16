use super::*;
const A: Access = Access {
    position: 0,
    width: Width::Word,
};
fn wr(d: &mut AesU5, o: u32, v: u32) {
    d.write(o, v, A).unwrap();
}
fn rd(d: &mut AesU5, o: u32) -> u32 {
    d.read(o, A).unwrap()
}
fn setup(key: &str, cr: u32, iv: u128) -> AesU5 {
    let mut d = AesU5::default();
    d.set_clock(true);
    wr(&mut d, 0, cr);
    for i in 0..key.len() / 8 {
        let reg = key.len() / 8 - 1 - i;
        wr(
            &mut d,
            if reg < 4 { 0x10 } else { 0x20 } + 4 * reg as u32,
            u32::from_str_radix(&key[8 * i..8 * i + 8], 16).unwrap(),
        );
    }
    for i in 0..4 {
        wr(&mut d, 32 + 4 * i, word(iv, i));
    }
    d
}
fn feed(d: &mut AesU5, x: u128) {
    for i in (0..4).rev() {
        wr(d, 8, word(x, i));
    }
}
fn take(d: &mut AesU5) -> u128 {
    assert_eq!(rd(d, 4) & 1, 1);
    (0..4).fold(0, |x, _| x << 32 | u128::from(rd(d, 12)))
}
#[test]
fn fips197_datatypes_keys_and_irq() {
    let plain = 0x00112233445566778899aabbccddeeff;
    for (key, size, expected) in [
        (
            "000102030405060708090a0b0c0d0e0f",
            0,
            0x69c4e0d86a7b0430d8cdb78070b4c55a,
        ),
        (
            "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
            1 << 18,
            0x8ea2b7ca516745bfeafc49904b496089,
        ),
    ] {
        for (swap, f) in [
            (0, (|x| x) as fn(u32) -> u32),
            (1, |x| x.rotate_left(16)),
            (2, u32::swap_bytes),
            (3, u32::reverse_bits),
        ] {
            let cfg = size | swap << 1;
            let mut d = setup(key, cfg, 0);
            assert_eq!(rd(&mut d, 4), 128);
            wr(&mut d, 0x300, 1);
            wr(&mut d, 0, cfg | 1);
            for i in (0..4).rev() {
                wr(&mut d, 8, f(word(plain, i)));
            }
            assert!(d.irq_level());
            // HAL can acknowledge before draining DOUTR.
            wr(&mut d, 0x308, 1);
            assert!(!d.irq_level());
            for i in (0..4).rev() {
                assert_eq!(f(rd(&mut d, 12)), word(expected, i));
            }
        }
    }
}
#[test]
fn key_valid_reset_errors_and_direct_decryption_key() {
    let mut d = setup("", 0, 0);
    assert_eq!(rd(&mut d, 4), 0);
    for i in 0..4 {
        wr(&mut d, 16 + 4 * i, i);
        assert_eq!(rd(&mut d, 4) >> 7, u32::from(i == 3));
        assert_eq!(rd(&mut d, 16 + 4 * i), 0);
    }
    wr(&mut d, 0, 1 << 18);
    assert_eq!(rd(&mut d, 4), 0);
    wr(&mut d, 0, 1 << 18 | 1);
    assert_eq!(rd(&mut d, 0x304), 4);
    wr(&mut d, 0x300, 2);
    wr(&mut d, 8, 1);
    rd(&mut d, 12);
    assert!(d.irq_level());
    assert_eq!(rd(&mut d, 4) & 6, 6);
    wr(&mut d, 0x308, 6);
    assert!(!d.irq_level());
    assert_eq!(rd(&mut d, 4), 0);
    wr(&mut d, 0x5c, 12);
    d.set_clock(false);
    wr(&mut d, 0x5c, 13);
    d.set_clock(true);
    assert_eq!(rd(&mut d, 0x5c), 12);
    wr(&mut d, 0, IPRST);
    wr(&mut d, 0x5c, 14);
    assert_eq!(rd(&mut d, 0), IPRST);
    assert_eq!(rd(&mut d, 0x5c), 0);
    wr(&mut d, 0, 0);
    wr(&mut d, 0x40, 5);
    d.reset(0);
    assert_eq!(rd(&mut d, 0x40), 0);
    // FIPS 197 A.1: the tenth round key, supplied directly in MODE=10.
    let mut d = setup("d014f9a8c9ee2589e13f0cc8b6630ca6", 16, 0);
    wr(&mut d, 0, 17);
    feed(&mut d, 0x3925841d02dc09fbdc118597196a0b32);
    assert_eq!(take(&mut d), 0x3243f6a8885a308d313198a2e0370734);
}
#[test]
fn sp800_38a_two_chained_blocks() {
    let plain = [
        0x6bc1bee22e409f96e93d7e117393172a,
        0xae2d8a571e03ac9c9eb76fac45af8e51,
    ];
    let iv = 0x000102030405060708090a0b0c0d0e0f;
    let ctr = 0xf0f1f2f3f4f5f6f7f8f9fafbfcfdfeff;
    for (key, size, chain, init, out) in [
        (
            "2b7e151628aed2a6abf7158809cf4f3c",
            0,
            1,
            iv,
            [
                0x7649abac8119b246cee98e9b12e9197d,
                0x5086cb9b507219ee95db113a917678b2,
            ],
        ),
        (
            "2b7e151628aed2a6abf7158809cf4f3c",
            0,
            2,
            ctr,
            [
                0x874d6191b620e3261bef6864990db6ce,
                0x9806f66b7970fdff8617187bb9fffdff,
            ],
        ),
        (
            "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4",
            1 << 18,
            1,
            iv,
            [
                0xf58c4c04d6e5f1ba779eabfb5f7bfbd6,
                0x9cfc4e967edb808d679f777bc6702c7d,
            ],
        ),
        (
            "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4",
            1 << 18,
            2,
            ctr,
            [
                0x601ec313775789a5b7a7f504bbf3d228,
                0xf443e3ca4d62b59aca84e990cacaf5c5,
            ],
        ),
    ] {
        let cfg = size | chain << 5;
        for dec in [false, true] {
            let mut d = setup(key, cfg, init);
            if dec && chain == 1 {
                wr(&mut d, 0, cfg | 9);
                assert_eq!(rd(&mut d, 0) & 1, 0);
                assert_eq!(rd(&mut d, 4) & 1, 1);
                wr(&mut d, 0x308, 1);
            }
            wr(&mut d, 0, cfg | 1 | if dec { 16 } else { 0 });
            for (p, c) in plain.into_iter().zip(out) {
                feed(&mut d, if dec { c } else { p });
                assert_eq!(take(&mut d), if dec { p } else { c });
            }
            assert_eq!(
                rd(&mut d, 32),
                if chain == 2 {
                    (ctr as u32) + 2
                } else {
                    out[1] as u32
                }
            );
        }
    }
}
#[test]
fn gcm_aad_partial_payload_and_tag_both_directions() {
    let plain = [
        0xd9313225f88406e5a55909c5aff5269a,
        0x86a7a9531534f7da2e4c303d8a318a72,
        0x1c3c0c95956809532fcf0e2449a6b525,
        0xb16aedf5aa0de657ba637b3900000000,
    ];
    let ct = [
        0x42831ec2217774244b7221b784d0d49c,
        0xe3aa212f2c02a4e035c17e2329aca12e,
        0x21d514b25466931c7d8f6a5aac84aa05,
        0x1ba30b396a0aac973d58e09100000000,
    ];
    for dec in [false, true] {
        let cr = 0x60 | if dec { 16 } else { 0 };
        let mut d = setup(
            "feffe9928665731c6d6a8f9467308308",
            cr,
            0xcafebabefacedbaddecaf88800000002,
        );
        wr(&mut d, 0, cr | 1);
        assert_eq!(rd(&mut d, 0) & 1, 0);
        wr(&mut d, 0x308, 1);
        wr(&mut d, 0, cr | 1 | 1 << 13);
        for aad in [
            0xfeedfacedeadbeeffeedfacedeadbeef,
            0xabaddad2000000000000000000000000,
        ] {
            feed(&mut d, aad);
            assert_eq!(rd(&mut d, 4) & 1, 1);
            wr(&mut d, 0x308, 1);
        }
        for i in 0..4 {
            let pad = if i == 3 { 4 } else { 0 };
            wr(&mut d, 0, cr | 1 | 2 << 13 | pad << 20);
            feed(&mut d, if dec { ct[i] } else { plain[i] });
            assert_eq!(
                take(&mut d) & (u128::MAX << (8 * pad)),
                if dec { plain[i] } else { ct[i] }
            );
        }
        wr(&mut d, 0, cr | 1 | 3 << 13);
        feed(&mut d, 160u128 << 64 | 480);
        assert_eq!(take(&mut d), 0x5bc94fbc3221a5db94fae95ae7121a47);
    }
}
#[test]
fn ccm_sp800_38c_example_one() {
    for dec in [false, true] {
        let cr = 1 << 16 | if dec { 16 } else { 0 };
        let mut d = setup(
            "404142434445464748494a4b4c4d4e4f",
            cr,
            0x4f101112131415160000000000000004,
        );
        wr(&mut d, 0, cr | 1);
        wr(&mut d, 0x308, 1);
        wr(&mut d, 0, cr | 1 | 1 << 13);
        feed(&mut d, 0x00080001020304050607000000000000);
        wr(&mut d, 0x308, 1);
        wr(&mut d, 0, cr | 1 | 2 << 13 | 12 << 20);
        feed(
            &mut d,
            (if dec { 0x7162015bu128 } else { 0x20212223 }) << 96,
        );
        assert_eq!(
            take(&mut d) >> 96,
            if dec { 0x20212223 } else { 0x7162015b }
        );
        wr(&mut d, 0, cr | 1 | 3 << 13);
        assert_eq!(take(&mut d) >> 96, 0x4dac255d);
    }
}

#[test]
fn key_word_bitmap_and_ctr_rollover_are_independent_of_high_iv() {
    let mut d = setup("", 1 << 18, 0x111122223333444455556666ffffffff);
    for o in [0x3c, 0x38, 0x34, 0x30, 0x1c, 0x18, 0x14, 0x14] {
        wr(&mut d, o, 0);
    }
    assert_eq!(rd(&mut d, 4) & 128, 0);
    wr(&mut d, 16, 0);
    assert_eq!(rd(&mut d, 4) & 128, 128);
    wr(&mut d, 0, (1 << 18) | 0x41);
    feed(&mut d, 0);
    take(&mut d);
    assert_eq!(rd(&mut d, 32), 0);
    assert_eq!(rd(&mut d, 36), 0x55556666);
    wr(&mut d, 0, IPRST);
    assert_eq!(rd(&mut d, 4), 0);
}
