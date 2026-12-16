use super::*;

fn word(now: u64) -> Access {
    Access {
        position: now,
        width: Width::Word,
    }
}
fn put(c: &mut BxCan, reg: u32, value: u32) {
    c.write(reg, value, word(0)).unwrap();
}
fn read(c: &BxCan, reg: u32) -> u32 {
    c.peek(reg, word(0)).unwrap()
}
fn controller() -> BxCan {
    let mut c = BxCan::new(true);
    c.set_clock(true, 1, 0);
    c
}
fn accept_all(c: &mut BxCan, fifo: u32) {
    for (r, v) in [(0x20c, 1), (0x214, fifo), (0x21c, 1), (0x200, 14 << 8)] {
        put(c, r, v);
    }
}
fn data(id: u32) -> CanFrame {
    CanFrame::data(id, false, vec![id as u8]).unwrap()
}

#[test]
fn reset_masks_clock_and_filter_write_protection() {
    let mut c = BxCan::new(true);
    assert_eq!(
        c.access_limitation(0, Some(1), word(0)),
        Some(AccessLimitation::ClockDisabledWrite)
    );
    put(&mut c, 0, 1);
    for (r, v) in [
        (0, 0x10002),
        (4, 0xc02),
        (8, 0x1c00_0000),
        (12, 0),
        (16, 0),
        (20, 0),
        (24, 0),
        (28, 0x0123_0000),
        (0x200, 0x2a1c_0e01),
    ] {
        assert_eq!(read(&c, r), v);
    }
    c.set_clock(true, 1, 0);
    put(&mut c, 28, !0);
    assert_eq!(read(&c, 28), 0x0123_0000);
    put(&mut c, 0, !(1 << 15));
    assert_eq!(read(&c, 0), 0x100ff);
    assert_eq!(read(&c, 4), 0xc01);
    for (r, mask) in [
        (28, 0xc37f_03ff),
        (20, 0x38f7f),
        (0x200, 0x2a1c_3f01),
        (0x204, BANK_MASK),
        (0x20c, BANK_MASK),
        (0x214, BANK_MASK),
        (0x21c, BANK_MASK),
    ] {
        put(&mut c, r, !0);
        assert_eq!(read(&c, r), mask);
    }
    put(&mut c, 0x200, 14 << 8);
    for r in [0x204, 0x20c, 0x214] {
        put(&mut c, r, 0);
        assert_eq!(read(&c, r), BANK_MASK);
    }
    put(&mut c, 0x31c, 0x1234);
    assert_eq!(read(&c, 0x31c), 0);
    put(&mut c, 0x21c, 0);
    put(&mut c, 0x31c, 0x5678);
    put(&mut c, 0x180, 1);
    put(&mut c, 0, 0);
    assert!(c.next_deadline().is_some());
    put(&mut c, 0, 1 << 15);
    assert_eq!(
        (read(&c, 0), read(&c, 4), read(&c, 8)),
        (0x10002, 0xc02, 0x1c00_0000)
    );
    assert_eq!(read(&c, 0x31c), 0x5678);
    assert_eq!(read(&c, 20), 0);
    assert_eq!(c.next_deadline(), None);
    c.reset(1);
    assert_eq!(read(&c, 0x31c), 0);
    assert_eq!(read(&c, 0x200), FMR_RESET);
}

#[test]
fn sleep_wakeup_init_and_finit_gate_ingress() {
    let mut c = controller();
    put(&mut c, 20, 3 << 16);
    c.inject(0, data(2));
    assert_eq!(read(&c, 4), 0xc0a);
    assert!(c.irq_port(3));
    put(&mut c, 4, !0);
    assert!(!c.irq_port(3));
    put(&mut c, 0, AWUM | SLEEP);
    c.inject(0, data(2)); // FINIT: wake, but no FIFO entry.
    assert_eq!(read(&c, 0), AWUM);
    assert_eq!(read(&c, 4), 0xc08);
    assert_eq!(read(&c, 12), 0);
    accept_all(&mut c, 0);
    put(&mut c, 0, INRQ);
    c.inject(0, data(2));
    assert_eq!(read(&c, 12), 0);
    put(&mut c, 4, 8);
    put(&mut c, 0, AWUM | SLEEP);
    assert!(c.irq_port(3));
    assert_eq!(read(&c, 4), 0xc12);
    put(&mut c, 4, 16);
    c.inject(0, data(2));
    assert_eq!(read(&c, 12), 1);
    assert_eq!(read(&c, 4), 0xc08);
}

#[test]
fn abort_rearbitrates_without_stale_deadline_or_pending_writes() {
    let mut c = controller();
    put(&mut c, 0, INRQ);
    put(&mut c, 28, 0);
    put(&mut c, 0, 0);
    put(&mut c, 20, 1);
    put(&mut c, 0x184, 8);
    put(&mut c, 0x180, (1 << 21) | 1);
    for r in [0x180, 0x184, 0x188, 0x18c] {
        put(&mut c, r, !0);
    }
    assert_eq!(
        [
            read(&c, 0x180),
            read(&c, 0x184),
            read(&c, 0x188),
            read(&c, 0x18c)
        ],
        [0x200001, 8, 0, 0]
    );
    put(&mut c, 0x190, (2 << 21) | 1);
    assert_eq!(c.next_deadline(), Some(3 * (47 + 64)));
    c.write(8, 128, word(20)).unwrap();
    assert_eq!(c.next_deadline(), Some(20 + 3 * 47));
    assert_eq!(read(&c, 8) & 15, 1);
    assert_eq!(read(&c, 0x180) & 1, 0);
    assert!(c.irq_port(0));
    put(&mut c, 8, 1);
    assert!(!c.irq_port(0));
    c.on_deadline();
    assert_eq!(read(&c, 8), 0x1c00_0300);
    let packets = c.take_packets();
    assert_eq!(
        (packets.len(), packets[0].frame.id(), packets[0].position),
        (1, 2, 161)
    );
    c.write(
        9,
        1,
        Access {
            position: 161,
            width: Width::Byte,
        },
    )
    .unwrap();
    assert_eq!(read(&c, 8), 0x1c00_0000);
}

#[test]
fn arbitration_compares_stid_ide_exid_rtr_or_age_and_reports_low() {
    let st = 0x123 << 21;
    for (fifo, keys, order) in [
        (false, [st | 2, st | 4, st], [2, 0, 1]),
        (false, [st | 4 | 16, st | 4 | 8 | 2, st | 4 | 8], [2, 1, 0]),
        (false, [st, st, st], [0, 1, 2]),
        (true, [st, st | 2, st | 4], [1, 2, 0]),
    ] {
        let mut c = controller();
        let policy = if fifo { TXFP } else { 0 };
        put(&mut c, 0, INRQ | policy);
        put(&mut c, 28, 0);
        for m in [1, 2, 0] {
            put(&mut c, 0x188 + 16 * m, m);
            put(&mut c, 0x184 + 16 * m, 1);
            put(&mut c, 0x180 + 16 * m, keys[m as usize] | 1);
        }
        assert_eq!(c.next_deadline(), None);
        let low = order[2];
        assert_eq!(read(&c, 8), (low << 24) | (1 << (29 + low)));
        put(&mut c, 0, policy);
        for (i, m) in order.into_iter().enumerate() {
            c.on_deadline();
            assert_eq!(read(&c, 8) & (3 << (8 * m)), 3 << (8 * m));
            if i == 0 {
                assert_eq!(read(&c, 8) >> 24, (4 << m) | m);
            }
        }
    }
}

#[test]
fn rtr_timing_clock_pause_and_loopback_visibility() {
    let mut c = controller();
    accept_all(&mut c, 1);
    c.set_clock(true, 2, 0);
    put(&mut c, 0, INRQ);
    put(&mut c, 28, LBKM | 0x12_0001);
    put(&mut c, 0, 0);
    put(&mut c, 0x184, 7);
    put(&mut c, 0x180, (0x1234567 << 3) | 7);
    let duration = (67 + 8 * 7) * 6 * 2 * 2;
    assert_eq!(c.next_deadline(), Some(duration));
    c.set_clock(false, 2, 100);
    assert_eq!(c.next_deadline(), None);
    c.set_clock(true, 1, 200);
    assert_eq!(c.next_deadline(), Some(200 + (duration - 100) / 2));
    c.on_deadline();
    let packet = c.take_packets().pop().unwrap();
    assert_eq!(
        packet.frame,
        CanFrame::new(0x1234567, true, true, 7, vec![]).unwrap()
    );
    assert_eq!(read(&c, 0x1c4), 7);
    put(&mut c, 0, INRQ);
    put(&mut c, 28, SILM | LBKM);
    put(&mut c, 0, 0);
    put(&mut c, 0x180, 1);
    c.on_deadline();
    assert!(c.take_packets().is_empty());
    assert_eq!(read(&c, 16), 2);
}

#[test]
fn filters_count_inactive_slots_per_fifo_and_rank_overlapping_matches() {
    // Inactive bank 0 takes four indices in FIFO1. Bank 1 (16-bit mask)
    // matches the upper bits of an extended remote frame in its second slot.
    let mut c = controller();
    let ext = CanFrame::new((0x200 << 18) | (5 << 15) | 7, true, true, 4, vec![]).unwrap();
    let k16 = (0x200 << 5) | 16 | 8 | 5;
    let k32 = (ext.id() << 3) | 6;
    for (r, v) in [
        (0x204, 0b10101),
        (0x20c, 0b11000),
        (0x214, 0b00111),
        (0x248, 0xffff_0000),
        (0x24c, 0xffff_0000 | k16),
        (0x250, 0),
        (0x254, k16 << 16),
        (0x258, k32),
        (0x25c, !0),
        (0x260, 0),
        (0x264, k32),
        (0x200, 14 << 8),
        (0, 0),
    ] {
        put(&mut c, r, v);
    }
    for (active, fifo, fmi) in [(2, 1, 5), (6, 1, 9), (14, 0, 0), (30, 0, 2)] {
        put(&mut c, 0x21c, active);
        c.inject(0, ext.clone());
        let rfr = 12 + 4 * fifo;
        assert_eq!(read(&c, rfr), 1);
        assert_eq!(read(&c, 0x1b4 + 16 * fifo), 4 | (fmi << 8));
        put(&mut c, rfr, 32);
    }
    // Both list slots match; lower index wins.
    put(&mut c, 0x21c, 0);
    put(&mut c, 0x260, k32);
    put(&mut c, 0x21c, 16);
    c.inject(0, ext);
    assert_eq!(read(&c, 0x1b4), 0x104);
    c.inject(0, data(0x200));
    assert_eq!(read(&c, 12), 1);
}

#[test]
fn fifo_overrun_keeps_oldest_two_and_irq_sources_clear_independently() {
    for fifo in 0..2 {
        for lock in [0, RFLM] {
            let mut c = controller();
            accept_all(&mut c, fifo);
            let port = 1 + fifo as u8;
            let shift = 3 * fifo;
            let rfr = 12 + 4 * fifo;
            put(&mut c, 0, lock);
            for id in 1..=4 {
                c.inject(0, data(id));
            }
            assert_eq!(read(&c, rfr), 0x1b);
            for en in [2, 4, 8] {
                put(&mut c, 20, en << shift);
                assert!(c.irq_port(port));
                assert!(!c.irq_port(3 - port));
            }
            put(&mut c, rfr, 16);
            assert!(!c.irq_port(port));
            put(&mut c, 20, 4 << shift);
            put(&mut c, rfr, 8);
            assert!(!c.irq_port(port));
            for id in [1, 2, if lock == 0 { 4 } else { 3 }] {
                assert_eq!(read(&c, 0x1b0 + 16 * fifo), id << 21);
                put(&mut c, rfr, 32);
            }
            assert_eq!(read(&c, rfr), 0);
        }
    }
}
