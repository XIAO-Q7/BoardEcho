use super::*;
#[test]
fn window_watchdog_ewi_precedes_reset_and_early_feed_resets() {
    let mut w = Wwdg::new();
    w.set_clock(true, 1, 0);
    for (o, v) in [(4, 0x27f), (0, 0xc1)] {
        w.write(
            o,
            v,
            Access {
                position: 0,
                width: Width::Word,
            },
        )
        .unwrap();
    }
    assert_eq!(w.next_deadline(), Some(4096));
    w.on_deadline();
    assert!(w.irq_level());
    w.on_deadline();
    assert_eq!(w.take_reset(), Some(ResetCause::WindowWatchdog));
    w.reset(0);
    w.set_clock(true, 1, 0);
    for (o, v) in [(4, 0x40), (0, 0xff), (0, 0xff)] {
        w.write(
            o,
            v,
            Access {
                position: 0,
                width: Width::Word,
            },
        )
        .unwrap();
    }
    assert_eq!(w.take_reset(), Some(ResetCause::WindowWatchdog));
}

#[test]
fn f4_prescaler_sets_ewi_and_underflow_deadlines() {
    let mut w = Wwdg::with_version(true);
    for (prescaler, ticks) in [(0, 1), (1, 2), (2, 4), (3, 8)] {
        w.reset(0);
        w.set_clock(true, 2, 0);
        let a = Access {
            position: 0,
            width: Width::Word,
        };
        assert_eq!(w.read(0, a), Ok(0x7f));
        assert_eq!(w.read(4, a), Ok(0x7f));
        assert_eq!(w.read(8, a), Ok(0));
        w.write(4, !0, a).unwrap();
        assert_eq!(w.read(4, a), Ok(0x3ff));
        w.write(4, 0x240 | (prescaler << 7), a).unwrap();
        w.write(0, 0xc1, a).unwrap();
        let ewi = 2 * 4096 * ticks;
        assert_eq!(w.next_deadline(), Some(ewi));
        let mut early = w.clone();
        early
            .write(
                0,
                0x7f,
                Access {
                    position: ewi - 1,
                    ..a
                },
            )
            .unwrap();
        assert_eq!(early.take_reset(), Some(ResetCause::WindowWatchdog));
        w.on_deadline();
        assert!(w.irq_level());
        w.write(8, 1, a).unwrap();
        assert!(w.irq_level());
        w.write(8, 0, a).unwrap();
        assert!(!w.irq_level());
        assert_eq!(w.next_deadline(), Some(2 * ewi));
        w.on_deadline();
        assert_eq!(w.take_reset(), Some(ResetCause::WindowWatchdog));
    }
}
