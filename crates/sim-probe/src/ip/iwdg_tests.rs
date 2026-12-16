use super::*;
#[test]
fn fractional_seconds_preserve_legacy_ceil_deadline_after_ewi() {
    let mut w = Iwdg::new(false, 32000.0);
    w.set_time(0, 0.0, 1000000);
    for (o, v) in [(0, 0x5555), (8, 17), (20, 0x8001), (0, 0xcccc)] {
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
    assert_eq!(w.next_deadline(), Some(2000));
    w.on_deadline();
    assert_eq!(w.next_deadline(), Some(2126));
}
#[test]
fn iwdg_independent_seconds_survive_hclk_change() {
    let mut w = Iwdg::new(false, 32000.0);
    w.set_time(0, 0.0, 16_000_000);
    for (o, v) in [(0, 0x5555), (8, 8), (0, 0xcccc)] {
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
    assert_eq!(w.next_deadline(), Some(16000));
    w.set_time(8000, 0.0005, 8_000_000);
    assert_eq!(w.next_deadline(), Some(12000));
    w.on_deadline();
    assert_eq!(w.take_reset(), Some(ResetCause::IndependentWatchdog));
}
#[test]
fn iwdg_v1_delayed_reload_register_stays_old_until_six_lsi_ticks() {
    let mut w = Iwdg::new(true, 32000.0);
    w.set_time(0, 0.0, 16_000_000);
    for (o, v) in [(0, 0x5555), (8, 9), (0, 0xcccc)] {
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
    assert_eq!(
        w.peek(
            8,
            Access {
                position: 0,
                width: Width::Word
            }
        )
        .unwrap(),
        4095
    );
    assert_eq!(w.next_deadline(), Some(3000));
    w.on_deadline();
    assert_eq!(
        w.peek(
            8,
            Access {
                position: 3000,
                width: Width::Word
            }
        )
        .unwrap(),
        9
    );
}
