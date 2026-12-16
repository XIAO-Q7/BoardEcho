use super::*;

fn word(position: u64) -> Access {
    Access {
        position,
        width: Width::Word,
    }
}
fn put(c: &mut FdCan, o: u32, v: u32) {
    c.write(o, v, word(0)).unwrap();
}
fn get(c: &FdCan, o: u32) -> u32 {
    c.peek(o, word(0)).unwrap()
}
fn config() -> FdCan {
    let mut c = FdCan::default();
    c.set_clock(true, 1, None, 0);
    put(&mut c, 0x18, 3);
    c
}
fn classic(id: u32, ext: bool) -> CanFrame {
    CanFrame::data(id, ext, vec![id as u8]).unwrap()
}
fn send(c: &mut FdCan, mask: u32) {
    put(c, 0xcc, mask);
    assert!(c.next_deadline().is_some());
    c.on_deadline();
}

#[test]
fn reset_registers_reserved_space_and_sram_lanes() {
    let mut c = config();
    c.reset(0);
    for (o, v) in [
        (0, 0x3214_1218),
        (4, 0x8765_4321),
        (0xc, 0xa33),
        (0x18, 1),
        (0x1c, 0x0600_0a03),
        (0x28, 0xffff_0000),
        (0x2c, 0xffff),
        (0x44, 0x707),
        (0x84, 0x1fff_ffff),
        (0xc4, 3),
    ] {
        assert_eq!(get(&c, o), v);
    }
    for o in [
        0x10, 0x14, 0x20, 0x24, 0x40, 0x48, 0x50, 0x54, 0x58, 0x5c, 0x80, 0x88, 0x90, 0x94, 0x98,
        0x9c, 0xc0, 0xc8, 0xcc, 0xd0, 0xd4, 0xd8, 0xdc, 0xe0, 0xe4, 0xe8, 0x100,
    ] {
        assert_eq!(get(&c, o), 0);
    }
    for o in [
        0, 4, 0x40, 0x44, 0x88, 0x90, 0x98, 0xc4, 0xc8, 0xd4, 0xd8, 0xe4, 0x3f0, 0x3f4, 0x3f8,
        0x3fc, 0x400, 0x7fc, 0xb50, 0xbfc,
    ] {
        let old = get(&c, o);
        put(&mut c, o, !0);
        assert_eq!(get(&c, o), old);
    }
    put(&mut c, 0xb4c, 0x44332211);
    c.write(
        0xb4d,
        0x55,
        Access {
            width: Width::Byte,
            ..word(0)
        },
    )
    .unwrap();
    c.write(
        0xb4e,
        0xabcd,
        Access {
            width: Width::Half,
            ..word(0)
        },
    )
    .unwrap();
    assert_eq!(get(&c, 0xb4c), 0xabcd5511);
    assert_eq!(
        c.read(
            0xb4f,
            Access {
                width: Width::Byte,
                ..word(0)
            }
        ),
        Ok(0xab)
    );
    assert_eq!(c.read(0xb4d, word(0)), Err(AccessError::Unaligned));
}

#[test]
fn cce_protects_configuration_and_leaving_init_preserves_loopback() {
    let mut c = config();
    put(&mut c, 0x18, 1);
    let configs = [
        (0xc, 0x9f_1fff),
        (0x14, 255),
        (0x1c, 0xffff_ff7f),
        (0x20, 0xf_0003),
        (0x28, 0xffff_0007),
        (0x48, 0x7f7f),
        (0x80, 0xf3f_033f),
        (0x84, ID),
        (0xc0, 1 << 24),
        (0x100, 15),
    ];
    for (o, _) in configs {
        let old = get(&c, o);
        put(&mut c, o, !old);
        assert_eq!(get(&c, o), old);
    }
    put(&mut c, 0x18, 0xf3e5);
    put(&mut c, 0x10, 0x70);
    assert_eq!((get(&c, 0x18), get(&c, 0x10)), (1, 0));
    put(&mut c, 0x18, 3);
    for (o, mask) in configs {
        put(&mut c, o, !0);
        assert_eq!(get(&c, o), mask);
    }
    put(&mut c, 0x18, 0xf3e7);
    put(&mut c, 0x10, !0);
    put(&mut c, 0x18, 0);
    assert_eq!(get(&c, 0x18), 0xf3e4);
    assert_eq!(get(&c, 0x10), 0x70);
    put(&mut c, 0x18, 2);
    assert_eq!(get(&c, 0x18), 0xf3e4);
    for (o, mask) in configs {
        put(&mut c, o, 0);
        assert_eq!(get(&c, o), mask);
    }
    put(&mut c, 0x18, CSR);
    assert_eq!(get(&c, 0x18) & 31, 29);
    put(&mut c, 0x18, 3);
    assert_eq!(get(&c, 0x18) & 31, 7);
    put(&mut c, 0x18, 3);
    assert_eq!(get(&c, 0x10), 0);
}

#[test]
fn standard_filters_in_order_with_priority_only_and_terminal_actions() {
    let mut c = config();
    put(&mut c, 0x80, (7 << 16) | 0x20);
    for (i, (kind, action, a, b)) in [
        (3, 1, 0, 0x7ff),
        (0, 4, 9, 11),
        (1, 2, 10, 12),
        (2, 5, 0x120, 0x7f0),
        (1, 3, 20, 21),
        (0, 1, 20, 23),
        (0, 0, 0, 0x7ff),
    ]
    .into_iter()
    .enumerate()
    {
        put(
            &mut c,
            0x800 + 4 * i as u32,
            (kind << 30) | (action << 27) | (a << 16) | b,
        );
    }
    put(&mut c, 0x18, 0);
    for id in [9, 10, 12, 0x12f, 20, 23, 0x321] {
        c.inject(0, classic(id, false));
    }
    assert_eq!(get(&c, 0x90) & 7, 2);
    assert_eq!(get(&c, 0x98) & 7, 2);
    for (o, id, idx) in [
        (0x8b0, 0x12f, 3),
        (0x8f8, 23, 5),
        (0x988, 10, 2),
        (0x9d0, 12, 2),
    ] {
        assert_eq!(get(&c, o), (id << 18) | (id << 1));
        assert_eq!(get(&c, o + 4), (idx << 24) | (1 << 16));
    }
    assert_eq!(get(&c, 0x88), 0x380);
    assert_ne!(get(&c, 0x50) & HPM, 0);
}

#[test]
fn extended_filters_apply_xidam_except_for_unmasked_range() {
    let mut c = config();
    put(&mut c, 0x84, ID & !15);
    put(&mut c, 0x80, (4 << 24) | 8);
    for (i, (kind, action, a, b)) in [
        (0, 1, 0x1230, 0x1240),
        (1, 2, 0x3450, 0x4560),
        (2, 6, 0x7800, 0xff00),
        (3, 1, 0x8991, 0x8993),
    ]
    .into_iter()
    .enumerate()
    {
        put(&mut c, 0x870 + 8 * i as u32, (action << 29) | a);
        put(&mut c, 0x874 + 8 * i as u32, (kind << 30) | b);
    }
    put(&mut c, 0x18, 0);
    for id in [0x124a, 0x4569, 0x789f, 0x8991, 0x8990] {
        c.inject(0, classic(id, true));
    }
    for (o, id, i) in [
        (0x8b0, 0x124a, 0),
        (0x988, 0x4569, 1),
        (0x9d0, 0x789f, 2),
        (0x8f8, 0x8991, 3),
    ] {
        assert_eq!(get(&c, o), (1 << 30) | id);
        assert_eq!(get(&c, o + 4), (i << 24) | (1 << 16));
    }
    assert_eq!(get(&c, 0x88), 0x82c1);
    assert_eq!((get(&c, 0x90) & 7, get(&c, 0x98) & 7), (2, 2));
}

#[test]
fn global_filter_routes_nonmatching_and_rejects_remote_before_matching() {
    for ext in [false, true] {
        for an in 0..4 {
            let mut c = config();
            put(&mut c, 0x80, an << if ext { 2 } else { 4 });
            put(&mut c, 0x18, 0);
            c.inject(0, CanFrame::new(17, ext, true, 8, vec![]).unwrap());
            assert_eq!(get(&c, 0x90) & 7, u32::from(an == 0));
            assert_eq!(get(&c, 0x98) & 7, u32::from(an == 1));
            if an < 2 {
                let o = if an == 0 { 0x8b0 } else { 0x988 };
                assert_eq!(get(&c, o + 4), 0x8008_0000);
                assert_ne!(get(&c, o) & (1 << 29), 0);
            }
        }
        let mut c = config();
        put(&mut c, 0x800, (1 << 27) | 0x7ff);
        put(&mut c, 0x870, 1 << 29);
        put(&mut c, 0x874, ID);
        put(&mut c, 0x80, 0x01010000 | if ext { 1 } else { 2 });
        put(&mut c, 0x18, 0);
        c.inject(0, CanFrame::new(1, ext, true, 4, vec![]).unwrap());
        assert_eq!(get(&c, 0x90), 0);
    }
}

#[test]
fn both_rx_rings_block_or_overwrite_and_ack_across_wrap() {
    for fifo in 0..2 {
        for overwrite in [false, true] {
            let mut c = config();
            put(
                &mut c,
                0x80,
                (fifo << 4) | (u32::from(overwrite) << (9 - fifo)),
            );
            put(&mut c, 0x18, 0);
            for id in 0..4 {
                c.inject(0, classic(id, false));
            }
            let s = 0x90 + 8 * fifo;
            let head = u32::from(overwrite);
            assert_eq!(get(&c, s), 0x03000003 | (head << 16) | (head << 8));
            assert_eq!((get(&c, 0x50) >> (3 * fifo)) & 7, 7);
            let base = if fifo == 0 { 0x8b0 } else { 0x988 };
            assert_eq!(
                get(&c, base),
                if overwrite { (3 << 18) | (3 << 1) } else { 0 }
            );
            put(&mut c, s + 4, (head + 1) % 3);
            assert_eq!((get(&c, s) & 0x01000307), 1 | (((head + 2) % 3) << 8));
            c.inject(0, classic(5, false));
            put(&mut c, s + 4, head);
            assert_eq!(get(&c, s) & 7, 0);
            put(&mut c, 0x50, 4 << (3 * fifo));
            assert_eq!(get(&c, s) & (1 << 25), 0);
        }
    }
}

#[test]
fn fifo_submission_vs_queue_arbitration_and_nonpreemptive_flight() {
    for queue in [false, true] {
        let mut c = config();
        put(&mut c, 0xc0, u32::from(queue) << 24);
        put(&mut c, 0x18, 0);
        for (i, h) in [
            0x124 << 18,
            (1 << 30) | (0x123 << 18) | 1,
            (1 << 29) | (0x123 << 18),
        ]
        .into_iter()
        .enumerate()
        {
            put(&mut c, 0xa78 + i as u32 * 72, h);
        }
        put(&mut c, 0xcc, 7);
        assert_eq!(get(&c, 0xc8), 7);
        assert_eq!(get(&c, 0xc4) & 0x200007, 0x200000);
        for _ in 0..3 {
            c.on_deadline();
        }
        let packets = c.take_packets();
        let ids = packets.iter().map(|p| p.frame.id()).collect::<Vec<_>>();
        let extended = (0x123 << 18) | 1;
        assert_eq!(
            ids,
            if queue {
                vec![0x123, extended, 0x124]
            } else {
                vec![0x124, extended, 0x123]
            }
        );
        assert!(packets.windows(2).all(|p| p[0].position < p[1].position));
        assert_eq!((get(&c, 0xc4) & 7, get(&c, 0xd4)), (3, 7));
    }
    let mut c = config();
    put(&mut c, 0xc0, 1 << 24);
    put(&mut c, 0x18, 0);
    // Slot 2 is already on the bus. Of the remaining two, data wins over RTR.
    for (b, h) in [
        (2, 0x700 << 18),
        (1, 0x55 << 18),
        (0, (0x55 << 18) | (1 << 29)),
    ] {
        put(&mut c, 0xa78 + 72 * b, h);
        put(&mut c, 0xcc, 1 << b);
    }
    for _ in 0..3 {
        c.on_deadline();
    }
    let p = c.take_packets();
    assert_eq!(p[0].frame.id(), 0x700);
    assert!(!p[1].frame.rtr() && p[2].frame.rtr());
}

#[test]
fn cancellation_updates_pending_completion_and_fifo_empty_interrupts() {
    let mut c = config();
    put(&mut c, 0x18, 0);
    put(&mut c, 0xe0, 4);
    put(&mut c, 0xdc, 1);
    put(&mut c, 0xcc, 7);
    put(&mut c, 0xd0, 6);
    assert_eq!((get(&c, 0xc8), get(&c, 0xd8), get(&c, 0x50)), (1, 6, TCF));
    c.on_deadline();
    assert_eq!((get(&c, 0xd4), get(&c, 0x50)), (1, TCF | TC | TFE));
    put(&mut c, 0x50, !0);
    put(&mut c, 0xcc, 7);
    assert_eq!((get(&c, 0xd4), get(&c, 0xd8)), (0, 0));
    put(&mut c, 0xd0, 7);
    assert_eq!(c.next_deadline(), None);
    assert_eq!((get(&c, 0xd8), get(&c, 0x50)), (7, TCF | TFE));
}

#[test]
fn loopback_payloads_and_event_fifo_overflow_ack() {
    for silent in [false, true] {
        let mut c = config();
        put(
            &mut c,
            0x18,
            3 | TEST_MODE | FDOE | BRSE | (u32::from(silent) << 5),
        );
        put(&mut c, 0x10, 16);
        put(&mut c, 0x18, 0);
        for (i, (fd, dlc, bytes)) in [
            (false, 15, 8),
            (true, 9, 12),
            (true, 10, 16),
            (true, 15, 64),
        ]
        .into_iter()
        .enumerate()
        {
            let b = i as u32 % 3;
            let t = 0xa78 + 72 * b;
            let r = 0x8b0 + 72 * b;
            let h = 0x123 << 18 | if fd { 1 << 31 } else { 0 };
            let format = if fd { 3 << 20 } else { 0 };
            put(&mut c, t, h);
            put(
                &mut c,
                t + 4,
                (0xb2 << 24) | (1 << 23) | format | (dlc << 16),
            );
            for j in 0..bytes / 4 {
                put(&mut c, t + 8 + 4 * j, 0xfedc_ba00 + j);
            }
            send(&mut c, 1 << b);
            assert_eq!(get(&c, r), h | (0x123 << 1));
            assert_eq!(get(&c, r + 4), 0x8000_0000 | format | (dlc << 16));
            for j in 0..bytes / 4 {
                assert_eq!(get(&c, r + 8 + 4 * j), 0xfedc_ba00 + j);
            }
            put(&mut c, 0x94, b);
            if i < 3 {
                assert_eq!(get(&c, 0xa60 + b * 8), h);
                assert_eq!(get(&c, 0xa64 + b * 8), 0xb240_0000 | format | (dlc << 16));
            }
        }
        assert_eq!(get(&c, 0xe4), 0x03000003);
        assert_eq!(get(&c, 0x50) & (TEFN | TEFF | TEFL), TEFN | TEFF | TEFL);
        put(&mut c, 0xe8, 2);
        put(&mut c, 0x50, TEFL);
        assert_eq!(get(&c, 0xe4), 0);
        let packets = c.take_packets();
        if silent {
            assert!(packets.is_empty());
        } else {
            assert_eq!(packets.len(), 4);
            assert_eq!(packets[3].frame.data().len(), 64);
            assert_eq!(
                packets[3].frame.fd_flags(),
                Some(FdFlags {
                    esi: true,
                    brs: true
                })
            );
        }
        c.inject(0, classic(7, false));
        assert_eq!(get(&c, 0x90) & 7, u32::from(!silent));
        let psr = c.read(0x44, word(0)).unwrap();
        assert_eq!(psr & 0x3807, 0x3800);
        assert_eq!(get(&c, 0x44) & 0x3f07, 0x707);
    }
}

#[test]
fn each_ir_bit_routes_by_group_and_w1c_respects_byte_lanes() {
    let mut c = config();
    put(&mut c, 0x54, !0);
    put(&mut c, 0x5c, !0);
    put(&mut c, 0x58, !0);
    assert_eq!(
        (get(&c, 0x54), get(&c, 0x58), get(&c, 0x5c)),
        (0xff_ffff, 127, 3)
    );
    // Fault IRQs have no bus fault injector: stimulate the latched source directly.
    for (group, bits) in [
        (0, 0..3),
        (1, 3..6),
        (2, 6..9),
        (3, 9..13),
        (4, 13..16),
        (5, 16..18),
        (6, 18..24),
    ] {
        for bit in bits {
            c.reg[IR] = 1 << bit;
            put(&mut c, 0x58, 1 << group);
            put(&mut c, 0x5c, 3);
            assert!(!c.irq_port(0) && c.irq_port(1));
            put(&mut c, 0x5c, 1);
            assert!(!c.irq_port(1));
            put(&mut c, 0x58, 0);
            assert!(c.irq_port(0) && !c.irq_port(1));
            c.write(
                0x50 + bit / 8,
                1 << (bit % 8),
                Access {
                    width: Width::Byte,
                    ..word(0)
                },
            )
            .unwrap();
            assert!(!c.irq_port(0));
        }
    }
    c.reg[IR] = 0x81;
    put(&mut c, 0x5c, 3);
    put(&mut c, 0x58, 4);
    assert!(c.irq_port(0) && c.irq_port(1));
    put(&mut c, 0x54, 0);
    assert!(!c.irq_port(0) && !c.irq_port(1));
}

#[test]
fn kernel_ratio_prescalers_data_phase_and_clock_stop_resume() {
    let mut c = config();
    c.set_clock(true, 8, Some(0.0), 0);
    put(&mut c, 0x18, 3 | FDOE | BRSE);
    put(&mut c, 0x1c, 1 << 16); // 6 kernel ticks per nominal bit before CKDIV
    put(&mut c, 0xc, 0); // 3 per data bit
    put(&mut c, 0x100, 3); // divide by 6
    put(&mut c, 0x18, 0);
    put(&mut c, 0xa7c, (3 << 20) | (10 << 16));
    put(&mut c, 0xcc, 1);
    assert_eq!(c.next_deadline(), None);
    c.inject(0, classic(1, false));
    assert_eq!(get(&c, 0x90), 0);
    c.set_clock(true, 8, Some(0.5), 100);
    let duration = (32 * 36 + (22 + 128) * 18) / 2;
    assert_eq!(c.next_deadline(), Some(100 + duration));
    c.set_clock(true, 8, Some(0.0), 110);
    assert_eq!(c.next_deadline(), None);
    c.set_clock(true, 8, None, 300);
    assert_eq!(c.next_deadline(), Some(300 + (duration - 10) * 16));
    c.set_clock(false, 8, None, 301);
    put(&mut c, 0xd0, 1);
    assert_eq!(get(&c, 0xc8), 1);
    assert_eq!(c.next_deadline(), None);
    c.set_clock(true, 8, None, 400);
    c.on_deadline();
    assert_eq!(get(&c, 0xd4), 1);
}
