use super::*;

fn wr(r: &mut Rcc, o: u32, v: u32, n: u64) {
    r.write(
        o,
        v,
        Access {
            position: n,
            width: Width::Word,
        },
    )
    .unwrap();
}
#[test]
fn u5_clock_tree_kernel_gates_and_reset_lines_are_independent() {
    let mut r = Rcc::new(RccParams::u585());
    assert_eq!(r.hclk_hz(), 4_000_000);
    wr(&mut r, 0, 0x35 | (1 << 16) | (1 << 24), 0);
    wr(&mut r, 0x28, 3 | (3 << 8) | (7 << 16), 0);
    wr(&mut r, 0x34, 39 | (1 << 9) | (3 << 16), 0);
    wr(&mut r, 0x1c, 3, 0);
    assert_eq!(r.hclk_hz(), 160_000_000);
    wr(&mut r, 0x20, 4 << 8, 0);
    assert_eq!(r.pclk_div(2), 2);
    assert_eq!(r.source_hz(ClockSource::Pll(1, 1)), 40_000_000.0);
    assert!(!r.gate(0xa4, 11));
    wr(&mut r, 0xa4, 1 << 11, 0);
    assert!(r.gate(0xa4, 11));
    wr(&mut r, 0x7c, 1 << 11, 0);
    assert!(r.in_reset(0xa4, 11));
}
#[test]
fn f4_ready_delays_and_reset_flags_preserve_backup() {
    let mut p = RccParams::f429();
    p.hse_startup = 64;
    p.pll_lock = 169;
    let mut r = Rcc::new(p);
    wr(&mut r, 4, (1 << 22) | 8 | (336 << 6), 0);
    wr(&mut r, 0, 0x83 | (1 << 16) | (1 << 24) | (1 << 18), 0);
    assert_eq!(
        r.peek(
            0,
            Access {
                position: 63,
                width: Width::Word
            }
        )
        .unwrap()
            & (1 << 17),
        0
    );
    assert_ne!(
        r.peek(
            0,
            Access {
                position: 64,
                width: Width::Word
            }
        )
        .unwrap()
            & (1 << 17),
        0
    );
    wr(&mut r, 0x70, 0x8101, 64);
    r.software_reset();
    assert_eq!(
        r.peek(
            0x70,
            Access {
                position: 64,
                width: Width::Word
            }
        )
        .unwrap()
            & 0x8101,
        0x8101
    );
    assert_ne!(
        r.peek(
            0x74,
            Access {
                position: 64,
                width: Width::Word
            }
        )
        .unwrap()
            & (1 << 28),
        0
    );
}
