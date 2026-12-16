use super::*;
use crate::ip::rcc::{Rcc, RccParams};
fn a(position: u64) -> Access {
    Access {
        position,
        width: Width::Word,
    }
}
fn wr(r: &mut RtcU5, o: u32, v: u32, p: u64) {
    r.write(o, v, a(p)).unwrap();
}
fn unlock(r: &mut RtcU5) {
    r.set_supply(true);
    wr(r, 0x24, 0xca, 0);
    wr(r, 0x24, 0x53, 0);
}
fn start(mode: u32) -> RtcU5 {
    let mut r = RtcU5::default();
    r.set_time(0, 0.0, 32768);
    r.set_clock(true, 32768.0, 0.0);
    unlock(&mut r);
    wr(&mut r, 12, 128, 0);
    assert_eq!(r.read(12, a(1)).unwrap() & 64, 0);
    assert_ne!(r.read(12, a(2)).unwrap() & 64, 0);
    for (reg, v) in [(0, 0x235959), (4, 0x244228), (16, 7), (12, mode)] {
        wr(&mut r, reg, v, 2);
    }
    r
}
#[test]
fn calendar_shadows_lock_date_and_sync_across_leap_day() {
    let mut r = start(0);
    assert_eq!(r.read(0, a(2)), Ok(0));
    assert_eq!(r.read(4, a(2)), Ok(0x2101));
    assert_eq!(r.read(0, a(8)), Ok(0x235959));
    assert_eq!(r.read(4, a(14)), Ok(0x244228));
    assert_eq!(r.read(4, a(14)), Ok(0x246229));
    assert_eq!(r.read(0, a(14)), Ok(0));
    wr(&mut r, 0x18, BYPSHAD, 14);
    assert_eq!(r.read(8, a(17)), Ok(4));
    assert_eq!(r.read(0, a(22)), Ok(1));
    r.system_reset(22);
    wr(&mut r, 0x18, 0, 22);
    assert_eq!(r.read(0x18, a(22)), Ok(BYPSHAD));
    r.reset(22);
    assert_eq!(r.peek(12, a(22)), Ok(7));
    assert_eq!(r.peek(16, a(22)), Ok(PRER_RESET));
}
#[test]
fn both_alarm_comparators_use_masked_subseconds_and_one_irq() {
    let mut r = start(0);
    // Day/hour/minute masked. A matches 23:59:59 at SSR=2, B midnight at SSR=7.
    for (o, v) in [
        (0x40, 0x80808059),
        (0x48, 0x80808000),
        (0x44, 3 << 24 | 2),
        (0x4c, 3 << 24 | 7),
        (0x18, ALRAE | ALRBE | ALRAIE),
        (0x24, 0xff),
    ] {
        wr(&mut r, o, v, 2);
    }
    assert_eq!(r.read(0x50, a(10)), Ok(0));
    assert_eq!(r.read(0x54, a(11)), Ok(1));
    assert!(r.irq_level());
    assert_eq!(r.read(0x50, a(14)), Ok(3));
    assert_eq!(r.read(0x54, a(14)), Ok(1));
    wr(&mut r, 0x5c, 1, 14);
    assert!(!r.irq_level());
    assert_eq!(r.read(0x50, a(15)), Ok(2));
    r.set_supply(false);
    wr(&mut r, 0x5c, 2, 15);
    assert_eq!(r.read(0x50, a(15)), Ok(2));
}
#[test]
fn all_wakeup_divisors_and_status_survive_system_reset() {
    for (sel, period) in [
        (0, 64),
        (1, 32),
        (2, 16),
        (3, 8),
        (4, 32),
        (6, (65536 + 4) * 8),
    ] {
        let mut r = start(0);
        wr(&mut r, 0x14, 3, 2);
        wr(&mut r, 0x18, WUTE | WUTIE | sel, 2);
        assert_eq!(r.read(12, a(4)).unwrap() & WUTWF, 0);
        wr(&mut r, 0x14, 0, 4);
        assert_eq!(r.read(0x14, a(4)), Ok(3));
        assert_eq!(r.read(0x50, a(period + 1)), Ok(0));
        assert_eq!(r.read(0x54, a(period + 2)), Ok(4));
        r.system_reset(period + 2);
        assert!(r.irq_level());
        wr(&mut r, 0x5c, 4, period + 2);
        assert!(!r.irq_level());
        assert_eq!(r.read(16, a(period + 2)), Ok(7));
        assert_eq!(r.read(0x18, a(period + 2)), Ok(sel | WUTE | WUTIE));
    }
}
#[test]
fn binary_counter_and_mixed_calendar_use_bcdu_instead_of_prediv_s() {
    for mode in [0x100, 0x200, 0x600] {
        let mut r = start(mode);
        wr(&mut r, 0x18, BYPSHAD, 3);
        let p = 6 + 256;
        assert_eq!(r.read(8, a(p)), Ok(u32::MAX - 256));
        assert_eq!(
            r.read(0, a(p)),
            Ok(if mode == 0x200 { 0 } else { 0x235959 })
        );
        wr(&mut r, 12, 0, p);
        assert_eq!(r.read(12, a(p)).unwrap() & 0x1f00, mode);
    }
}
#[test]
fn rtc_kernel_uses_lse_without_system_enable_and_lsi_prescaler() {
    let mut params = RccParams::u585();
    params.lse_hz = 32768.0;
    params.lsi_hz = 32000.0;
    let hse = params.hse_hz as f64;
    let mut r = Rcc::new(params);
    for (bits, expected) in [
        (0x8101, 32768.0),
        (0x8200 | 1 << 26, 32000.0),
        (0x8200 | 1 << 26 | 1 << 28, 250.0),
        (0x8300, 0.0),
    ] {
        r.write(0xf0, bits, a(0)).unwrap();
        assert_eq!(r.rtc_clock(0), (expected, false));
    }
    r.write(0, 1 << 16, a(0)).unwrap();
    assert_eq!(r.rtc_clock(0), (hse / 32.0, false));
    r.write(0xf0, 0x8101, a(0)).unwrap();
    r.reset_cause(ResetCause::IndependentWatchdog);
    assert_eq!(r.rtc_clock(0), (32768.0, false));
    r.write(0xf0, 0x18101, a(0)).unwrap();
    assert_eq!(r.rtc_clock(0), (0.0, true));
    assert_eq!(r.peek(0xf0, a(0)), Ok(1 << 16));
}

#[test]
fn binary_alarm_and_ssr_underflow_schedule_separate_masked_flags() {
    let mut r = start(0x100);
    for (reg, v) in [
        (0x70, 0xfffffffd),
        (0x44, 32 << 24),
        (0x18, ALRAE | ALRAIE | 1 << 7),
    ] {
        wr(&mut r, reg, v, 2);
    }
    assert_eq!(r.read(0x54, a(7)), Ok(0));
    assert_eq!(r.read(0x54, a(8)), Ok(1));
    wr(&mut r, 0x24, 0xff, 8);
    wr(&mut r, 0x5c, 1, 8);
    let wrap = (1u64 << 32) + 6;
    assert_eq!(r.read(0x54, a(wrap - 1)), Ok(0));
    assert_eq!(r.read(0x54, a(wrap)), Ok(64));
    assert!(r.irq_level());
    wr(&mut r, 0x5c, 64, wrap);
    assert!(!r.irq_level());
}
