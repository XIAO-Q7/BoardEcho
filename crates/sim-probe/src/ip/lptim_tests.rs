use super::*;
fn a(position: u64) -> Access {
    Access {
        position,
        width: Width::Word,
    }
}
fn write(t: &mut Lptim, reg: u32, val: u32, now: u64) {
    t.write(reg, val, a(now)).unwrap();
}
#[test]
fn synchronization_flags_masks_and_enable_rules() {
    let mut t = Lptim::default();
    for reg in [8, 0x14, 0x18, 0x28, 0x34] {
        write(&mut t, reg, !0, 0);
    }
    assert_eq!(t.reg(0x18), 1);
    assert_eq!(t.isr, 0);
    assert_eq!(t.dier, 0);
    write(&mut t, 16, 1, 0);
    write(&mut t, 12, !0, 0);
    write(&mut t, 0x24, !0, 0);
    assert_eq!((t.cfgr, t.cfgr2), (0, 0));
    for (reg, flag, mask) in [
        (0x14, 8, 65535),
        (0x18, 16, 65535),
        (0x28, 256, 255),
        (0x34, 1 << 19, 65535),
    ] {
        write(&mut t, reg, !0, 0);
        assert_eq!(t.reg(reg), mask);
        assert_eq!(t.isr, flag);
        write(&mut t, 4, flag, 0);
    }
    write(&mut t, 8, 1, 0);
    assert_eq!(t.isr, 1 << 24);
    assert!(!t.irq_level());
}
#[test]
fn compare_wrap_repeat_dma_and_irq_are_independent() {
    let mut t = Lptim::default();
    for (reg, v) in [
        (12, 1 << 9),
        (16, 1),
        (0x18, 5),
        (0x14, 2),
        (0x34, 3),
        (0x28, 1),
        (8, UEDE | 2),
        (4, !0),
        (16, 5),
    ] {
        write(&mut t, reg, v, 0);
    }
    assert_eq!(t.next_deadline(), Some(4));
    t.on_deadline();
    assert_eq!(t.isr, 1);
    assert!(!t.irq_level());
    t.on_deadline();
    assert_eq!(t.isr, 1 | 1 << 9);
    t.on_deadline();
    assert!(t.irq_level());
    assert_eq!(t.cnt, 5);
    assert!(!t.dma_request(0));
    write(&mut t, 4, 2, 10);
    assert_eq!(t.peek(0x1c, a(12)), Ok(0));
    assert_eq!(t.next_deadline(), Some(22));
    t.on_deadline();
    assert!(t.dma_request(0));
    assert!(!t.dma_request(1));
    t.dma_ack();
    assert!(!t.dma_request(0));
    assert_ne!(t.isr & UE, 0);
    write(&mut t, 4, !0, 22);
    assert!(!t.irq_level());
}
#[test]
fn fractional_kernel_phase_survives_stall_and_single_shot_stops() {
    let mut t = Lptim::default();
    t.set_clock(true, 2.5, 0);
    for (r, v) in [(16, 1), (0x18, 4), (16, 3)] {
        write(&mut t, r, v, 0);
    }
    t.set_clock(true, 0.0, 4);
    assert_eq!(t.cnt, 1);
    assert_eq!(t.next_deadline(), None);
    t.set_clock(false, 2.5, 100);
    assert_eq!(t.peek(0x1c, a(200)), Ok(1));
    t.set_clock(true, 2.5, 200);
    assert_eq!(t.read(0x1c, a(201)), Ok(2));
    assert_eq!(t.read(0x1c, a(206)), Ok(4));
    assert_eq!(t.read(0x1c, a(209)), Ok(0));
    assert_eq!(t.next_deadline(), None);
}
#[test]
fn preload_changes_on_update_and_only_guest_reads_reset_cnt() {
    let mut t = Lptim::default();
    for (r, v) in [(12, PRELOAD), (16, 1), (0x18, 5), (16, 5)] {
        write(&mut t, r, v, 0);
    }
    write(&mut t, 0x18, 10, 2);
    assert_eq!(t.read(0x1c, a(8)), Ok(2));
    write(&mut t, 16, 17, 8);
    assert_eq!(t.peek(0x1c, a(9)), Ok(3));
    assert_eq!(t.read(0x1c, a(10)), Ok(4));
    assert_eq!(t.read(0x1c, a(10)), Ok(0));
    write(&mut t, 16, 9, 13);
    assert_eq!(t.reg(0x1c), 0);
    assert_eq!(t.reg(16), 1);
}
