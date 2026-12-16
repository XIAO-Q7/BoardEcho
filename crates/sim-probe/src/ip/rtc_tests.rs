use super::*;
fn a(p: u64) -> Access {
    Access {
        position: p,
        width: Width::Word,
    }
}
#[test]
fn rtc_calendar_backup_and_shadow_survive_system_but_not_backup_reset() {
    let mut r = Rtc::new();
    r.set_time(0, 0.0, 32768);
    r.set_clock(true, 32768.0, 0.0);
    r.set_supply(true);
    for (o, v) in [(0x24, 0xca), (0x24, 0x53), (0xc, 128)] {
        r.write(o, v, a(0)).unwrap();
    }
    assert_eq!(r.read(0xc, a(1)).unwrap() & 64, 0);
    assert_ne!(r.read(0xc, a(2)).unwrap() & 64, 0);
    for (o, v) in [(0, 0x235959), (4, 0x240228), (0x50, 0x1234), (0xc, 0)] {
        r.write(o, v, a(2)).unwrap();
    }
    assert_eq!(r.read(4, a(32774)).unwrap() & 0xffffff, 0x242229);
    r.system_reset(32774);
    assert_eq!(r.peek(0x50, a(32774)).unwrap(), 0x1234);
    r.reset(32774);
    assert_eq!(r.peek(0x50, a(32774)).unwrap(), 0);
}

#[test]
fn rtc_shadows_stay_frozen_until_rsf_syncs_after_exit_init() {
    let mut r = Rtc::new();
    r.set_time(0, 0.0, 32768);
    r.set_clock(true, 32768.0, 0.0);
    r.set_supply(true);
    // Enter init before initial RSF completes; shadows stay at reset (0, 0x2101).
    for (o, v) in [(0x24, 0xca), (0x24, 0x53), (0x0c, 128)] {
        r.write(o, v, a(0)).unwrap();
    }
    assert_ne!(r.read(0x0c, a(2)).unwrap() & 64, 0);
    for (o, v) in [(0x00, 0x0012_3456), (0x04, 0x0026_5119), (0x0c, 0)] {
        r.write(o, v, a(2)).unwrap();
    }
    // Immediately after exit_init (c=2, RSF=0 until c=8), TR/DR still return reset shadow values.
    assert_eq!(r.read(0x0c, a(2)).unwrap() & (1 << 5), 0);
    assert_eq!(r.read(0x00, a(2)).unwrap(), 0);
    assert_eq!(r.read(0x04, a(2)).unwrap(), 0x0000_2101);
    // Once RSF sets (c >= 8), shadows reflect the programmed calendar.
    assert_ne!(r.read(0x0c, a(8)).unwrap() & (1 << 5), 0);
    assert_eq!(r.read(0x00, a(8)).unwrap(), 0x0012_3456);
    assert_eq!(r.read(0x04, a(8)).unwrap(), 0x0026_5119);
    // Second init freezes the last synced shadow values until the next RSF sync.
    r.write(0x0c, 128, a(8)).unwrap();
    assert_ne!(r.read(0x0c, a(10)).unwrap() & 64, 0);
    r.write(0x00, 0x0020_0000, a(10)).unwrap();
    r.write(0x04, 0x0027_5120, a(10)).unwrap();
    assert_eq!(r.read(0x00, a(10)).unwrap(), 0x0012_3456);
    assert_eq!(r.read(0x04, a(10)).unwrap(), 0x0026_5119);
    r.write(0x0c, 0, a(10)).unwrap();
    assert_eq!(r.read(0x00, a(10)).unwrap(), 0x0012_3456);
    assert_eq!(r.read(0x04, a(10)).unwrap(), 0x0026_5119);
    assert_ne!(r.read(0x0c, a(16)).unwrap() & (1 << 5), 0);
    assert_eq!(r.read(0x00, a(16)).unwrap(), 0x0020_0000);
    assert_eq!(r.read(0x04, a(16)).unwrap(), 0x0027_5120);
}
