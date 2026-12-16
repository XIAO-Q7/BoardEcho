//! Timer channel acceptance, extending the public MMIO contract.
use super::*;
fn a(t: u64) -> Access {
    Access {
        position: t,
        width: Width::Word,
    }
}

#[test]
fn advanced_complementary_pwm_has_dead_time_and_moe_idle_delay() {
    let mut t = timer();
    t.params.advanced = Some(1);
    for (r, v) in [
        (ARR, 9),
        (CCR1, 5),
        (CCMR1, 0x60),
        (CCER, 5),
        (0x44, 0x8402),
        (CR1, 1),
    ] {
        put(&mut t, r, v);
    }
    for (n, main, comp) in [
        (0, false, false),
        (2, true, false),
        (5, false, false),
        (7, false, true),
        (10, false, false),
        (12, true, false),
    ] {
        advance(&mut t, n);
        assert_eq!(t.output(0, false, n), Some(main), "{n}");
        assert_eq!(t.output(0, true, n), Some(comp), "{n}");
    }
    t.write(CR2, 0x100, a(12)).unwrap();
    t.write(0x44, 0x402, a(12)).unwrap();
    assert_eq!(t.output(0, false, 12), Some(false));
    advance(&mut t, 14);
    assert_eq!(t.output(0, false, 14), Some(true));
}
#[test]
fn timer_subword_storage_masks_and_v2_uifremap() {
    let mut t = timer();
    t.write(CR1, 0xffff_ffff, a(0)).unwrap();
    assert_eq!(t.peek(CR1, a(0)).unwrap() & !16, 0x3ef);
    t.write(
        PSC + 1,
        0x12,
        Access {
            position: 0,
            width: Width::Byte,
        },
    )
    .unwrap();
    assert_eq!(t.peek(PSC, a(0)).unwrap(), 0x1200);
    t.write(0x80, 123, a(0)).unwrap();
    assert_eq!(t.peek(0x80, a(0)).unwrap(), 123);
    let mut v = timer();
    v.params.v2 = true;
    put(&mut v, CR1, 1 << 11);
    put(&mut v, EGR, 1);
    assert_eq!(v.peek(CNT, a(0)).unwrap(), 0x8000_0000);
    put(&mut v, ARR, 0xabcde);
    assert_eq!(v.peek(ARR, a(0)).unwrap(), 0xabcde);
}

#[test]
fn clock_gate_and_dma_requests_do_not_invent_transfers() {
    let mut t = timer();
    put(&mut t, ARR, 5);
    put(&mut t, CCR1, 2);
    put(&mut t, DIER, 0x300);
    put(&mut t, CR1, 1);
    advance(&mut t, 2);
    assert!(t.dma_request(1));
    assert!(!t.dma_request(0));
    t.dma_ack(1);
    assert!(!t.dma_request(1));
    t.set_clock(false, 1, 3);
    t.write(ARR, 99, a(3)).unwrap();
    assert_eq!(t.peek(ARR, a(3)).unwrap(), 5);
    assert!(t.access_limitation(ARR, Some(99), a(3)).is_some());
    assert_eq!(t.next_deadline(), None);
    assert_eq!(t.peek(CNT, a(30)).unwrap(), 3);
    t.set_clock(true, 2, 30);
    advance(&mut t, 36);
    assert_eq!(t.peek(CNT, a(36)).unwrap(), 0);
    assert!(t.dma_request(0));
    t.dma_ack(0);
    assert!(!t.dma_request(0));
}

#[test]
fn timer_partial_features_report_stored_only_without_hardware_flags() {
    let mut t = timer();
    put(&mut t, 0x44, 0x7000);
    assert!(t.access_limitation(0x44, Some(0x7000), a(0)).is_some());
    assert_eq!(t.peek(SR, a(0)).unwrap(), 0);
    assert!(!t.irq_level());
    put(&mut t, 0x48, 1);
    assert!(t.access_limitation(0x48, Some(1), a(0)).is_some());
    assert_eq!(t.peek(0x48, a(0)).unwrap(), 1);
}

#[test]
fn internal_ti_clock_uses_rational_deadlines_and_stops_with_source() {
    let mut t = timer();
    t.params.v2 = true;
    t.set_ti1_source(1, 5, 2, None, 0);
    for (r, v) in [(ARR, 100), (CCMR1, 1), (CCER, 1), (CR1, 1), (0x5c, 1)] {
        put(&mut t, r, v);
    }
    advance(&mut t, 3);
    assert_eq!(t.peek(CCR1, a(3)).unwrap(), 3);
    advance(&mut t, 8);
    assert_eq!(t.peek(CCR1, a(8)).unwrap(), 8);
    t.set_ti1_source(1, 0, 1, None, 8);
    advance(&mut t, 30);
    assert_eq!(t.peek(CCR1, a(30)).unwrap(), 8);
}

#[test]
fn pure_counter_projection_does_not_overflow_at_position_limit() {
    let mut t = timer();
    put(&mut t, ARR, 9);
    put(&mut t, CNT, 7);
    put(&mut t, CR1, 1);
    assert_eq!(
        t.peek(CNT, a(u64::MAX)).unwrap(),
        ((7u128 + u128::from(u64::MAX)) % 10) as u32
    );
}

#[test]
fn unimplemented_trigger_levels_warn_but_capture_filter_does_not() {
    let mut t = timer();
    put(&mut t, CR2, 16);
    assert!(t.access_limitation(CR2, Some(16), a(0)).is_some());
    put(&mut t, CCMR1, 0xf1);
    assert!(t.access_limitation(CCMR1, Some(0xf1), a(0)).is_none());
}

#[test]
fn clearing_cc_flag_does_not_replay_a_match_from_before_the_clear() {
    let mut t = timer();
    put(&mut t, ARR, 9);
    put(&mut t, CCR1, 3);
    put(&mut t, CR1, 1);
    advance(&mut t, 4);
    t.write(SR, 0, a(4)).unwrap();
    advance(&mut t, 5);
    assert_eq!(t.peek(SR, a(5)).unwrap() & 2, 0);
    advance(&mut t, 13);
    assert_eq!(t.peek(SR, a(13)).unwrap() & 2, 2);
}

#[test]
fn clock_divider_change_retains_fractional_prescaler_anchor() {
    let mut t = timer();
    put(&mut t, ARR, 9);
    put(&mut t, PSC, 3);
    put(&mut t, EGR, 1);
    put(&mut t, CR1, 1);
    t.set_clock(true, 2, 3);
    assert_eq!(t.peek(CNT, a(8)).unwrap(), 1);
}

#[test]
fn cpu_timer_pad_changes_retire_but_host_writes_settle_at_access_time() {
    use crate::{
        chip::{CortexM4Minimal, ModelConfig, TimerAfBinding},
        fabric::digital::Level,
        EventKind, Machine,
    };
    for cpu in [false, true] {
        let mut c = CortexM4Minimal::io_peripherals();
        let ModelConfig::Timer(p) = &mut c.instances[0].model else {
            panic!()
        };
        p.channels = 4;
        c.digital.timer_af.push(TimerAfBinding {
            pin: "gpioa.0".into(),
            af: 1,
            peripheral: "tim2".into(),
            channel: 0,
            complementary: false,
        });
        let mut m = Machine::new(c).unwrap();
        m.advance_to(0, 1000).unwrap();
        for (addr, v) in [
            (0x40020020, 1),
            (0x40020000, 2),
            (0x40000018, 0x40),
            (0x40000020, 1),
        ] {
            m.write(addr, v, Width::Word).unwrap();
            m.advance_to(0, 1000).unwrap();
        }
        m.take_trace();
        if cpu {
            m.begin_cpu_instruction();
        }
        m.write(0x40000018, 0x50, Width::Word).unwrap();
        if cpu {
            m.finish_cpu_instruction(1);
        }
        m.advance_to(u64::from(cpu), 1000).unwrap();
        let pin = m.pin_id("gpioa.0").unwrap();
        let positions: Vec<_> = m
            .take_trace()
            .iter()
            .filter_map(|e| {
                matches!(e.kind,EventKind::Pin{pin:p,level:Level::High} if p==pin)
                    .then_some(e.position)
            })
            .collect();
        assert_eq!(positions, vec![u64::from(cpu)]);
    }
}

#[test]
fn unchanged_ti_source_does_not_restart_phase_on_other_rcc_write() {
    let mut t = timer();
    t.params.v2 = true;
    t.set_ti1_source(1, 5, 1, None, 0);
    put(&mut t, 0x5c, 1);
    assert_eq!(t.next_deadline(), Some(5));
    t.set_ti1_source(1, 5, 1, None, 3);
    assert_eq!(t.next_deadline(), Some(5));
}
fn timer() -> Timer {
    Timer::new(TimerParams {
        bits: 16,
        clock_divider: 1,
        updown: true,
        rep_bits: 8,
        channels: 4,
        advanced: None,
        v2: false,
    })
}

#[test]
fn compare_trigger_pulses_and_oc_roles_are_not_update_aliases() {
    let mut t = timer();
    t.params.v2 = true;
    for (r, v) in [
        (ARR, 5),
        (CCR1, 2),
        (CCMR1, 0x30),
        (CCER, 1),
        (CR2, 0x30 | (2 << 20)),
        (CR1, 1),
    ] {
        put(&mut t, r, v);
    }
    t.take_triggers();
    advance(&mut t, 2);
    assert_eq!(t.take_triggers(), vec![0, 2]); // compare TRGO and OC1 rising, no TRGO2 update
    advance(&mut t, 6);
    assert_eq!(t.take_triggers(), vec![1]);
}
fn put(t: &mut Timer, off: u32, v: u32) {
    t.write(off, v, a(0)).unwrap();
}
fn advance(t: &mut Timer, end: u64) {
    for _ in 0..10000 {
        match t.next_deadline() {
            Some(n) if n <= end => {
                t.on_deadline();
            }
            _ => return,
        }
    }
    panic!("unbounded");
}
#[test]
fn compare_match_sets_cc_irq_and_pwm_switches_at_ccr() {
    let mut t = timer();
    put(&mut t, ARR, 5);
    put(&mut t, 0x34, 2);
    put(&mut t, 0x18, 0x60);
    put(&mut t, 0x20, 1);
    put(&mut t, DIER, 2);
    put(&mut t, CR1, 1);
    assert_eq!(t.output(0, false, 0), Some(true));
    advance(&mut t, 1);
    assert!(!t.irq_level());
    advance(&mut t, 2);
    assert_eq!(t.peek(SR, a(2)).unwrap() & 2, 2);
    assert!(t.irq_level());
    assert_eq!(t.output(0, false, 2), Some(false));
    advance(&mut t, 6);
    assert_eq!(t.output(0, false, 6), Some(true));
}

#[test]
fn ug_flags_newly_loaded_compare_value_but_not_unchanged_count() {
    let mut t = timer();
    put(&mut t, ARR, 5);
    put(&mut t, CCR1, 0);
    put(&mut t, CR1, 33);
    advance(&mut t, 4);
    t.write(SR, 0, a(4)).unwrap();
    t.write(EGR, 1, a(4)).unwrap();
    assert_eq!(t.peek(SR, a(4)).unwrap() & 2, 2);
    t.write(SR, 0, a(4)).unwrap();
    t.write(EGR, 1, a(4)).unwrap();
    assert_eq!(t.peek(SR, a(4)).unwrap() & 2, 0);
}

#[test]
fn capture_prescaler_overcapture_and_peek_are_distinct() {
    let mut t = timer();
    put(&mut t, ARR, 100);
    put(&mut t, CCMR1, 5);
    put(&mut t, CCER, 1);
    put(&mut t, CR1, 1);
    t.input(0, Some(false), 0);
    for n in [10, 20, 30, 40] {
        advance(&mut t, n);
        t.input(0, Some(true), n);
        t.input(0, Some(false), n);
    }
    assert_eq!(t.peek(CCR1, a(40)).unwrap(), 40);
    assert_eq!(t.peek(SR, a(40)).unwrap() & 0x202, 0x202);
    assert_eq!(t.read(CCR1, a(40)).unwrap(), 40);
    assert_eq!(t.peek(SR, a(40)).unwrap() & 0x202, 0x200);
}

#[test]
fn encoder_counts_physical_quadrature_not_elapsed_time() {
    let mut t = timer();
    put(&mut t, ARR, 100);
    put(&mut t, SMCR, 3);
    put(&mut t, CR1, 1);
    t.input(0, Some(false), 0);
    t.input(1, Some(false), 0);
    for (n, ch, high) in [(1, 0, true), (2, 1, true), (3, 0, false), (4, 1, false)] {
        t.input(ch, Some(high), n);
    }
    assert_eq!(t.peek(CNT, a(4)).unwrap(), 4);
    assert_eq!(t.next_deadline(), None);
    assert_eq!(t.peek(CNT, a(999)).unwrap(), 4);
    for (n, ch, high) in [(5, 1, true), (6, 0, true), (7, 1, false), (8, 0, false)] {
        t.input(ch, Some(high), n);
    }
    assert_eq!(t.peek(CNT, a(8)).unwrap(), 0);
    assert_eq!(t.peek(CR1, a(8)).unwrap() & 16, 16);
}
