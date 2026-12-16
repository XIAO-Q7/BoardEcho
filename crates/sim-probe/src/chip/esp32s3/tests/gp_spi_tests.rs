use super::*;
use crate::{
    board::NetConfig,
    fabric::digital::{Level, Pull},
};
const GPIO: u64 = 0x60004000;
const IO: u64 = 0x60009000;
fn mux(d: &mut Devices, n: u64, func: u32, ie: bool) {
    assert!(d.write(IO + 4 * (n + 1), func << 12 | u32::from(ie) << 9));
}
fn route(d: &mut Devices, n: u64, sig: u8) {
    mux(d, n, 1, true);
    assert!(d.write(GPIO + 0x554 + n * 4, u32::from(sig)));
}
fn wire(d: &mut Devices, pins: &[usize], pull: Pull) {
    d.pads.nets = super::super::pads::Nets::compile(&[NetConfig {
        pins: pins.iter().map(|n| format!("mcu.GPIO{n}")).collect(),
        pull,
    }])
    .unwrap();
}
fn wr(d: &mut Devices, b: u64, regs: &[(u64, u32)]) {
    for &(off, v) in regs {
        assert!(d.write(b + off, v), "offset {off:x}: {:?}", d.reject_reason);
    }
}
thread_local! {
    pub(super) static GENERAL: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn private_tx(user: u32, dlen: u32, data: u32) -> Devices {
    use super::super::{wave7_tests::machine, P1Wiring};
    let m = machine(&[6, 255, 255])
        .with_p1_board(P1Wiring::default())
        .unwrap();
    let mut d = m.devices.borrow().clone();
    for pin in [10, 11, 12] {
        mux(&mut d, pin, 4, false);
    }
    wr(
        &mut d,
        gp_spi::BASE[0],
        &[
            (0xe8, 2),
            (12, 3 << 12 | 1 << 6 | 3),
            (16, user),
            (20, 3 << 22),
            (0x34, 4096),
            (0x38, 4096),
            (0x98, data),
            (28, dlen),
            (0, 1 << 23),
            (0, 1 << 24),
        ],
    );
    d.tick([false, true]);
    d
}

#[test]
fn private_spi_fragment_preserves_each_drive_and_sample() {
    let mut fast = private_tx(1 << 27 | 64, 31, 0xa5f05aaa);
    let mut slow = fast.clone();
    let run = |d: &mut Devices, enabled| {
        let mut edges = Vec::new();
        d.set_fast_spi(enabled);
        GENERAL.set(0);
        // Cut on the eighth rising edge, before a whole byte fits.
        let rounds = 15 * 24 / d.system.tree.delta() - 1;
        d.advance([false, true], rounds, |s, now| {
            edges.push((now, s.pad_level(10), s.pad_level(11), s.pad_level(12)));
        });
        d.set_fast_spi(true);
        (edges, GENERAL.get())
    };
    let (expected, baseline) = run(&mut slow, false);
    let (actual, general) = run(&mut fast, true);
    assert_eq!(expected.len(), 30);
    assert_eq!(expected, actual);
    assert!(slow == fast);
    assert!(
        baseline >= 15 && general <= 2,
        "general {general}, strict {baseline}"
    );
}

#[test]
fn private_spi_setup_and_partial_bit_keep_the_same_completion_deadline() {
    // One setup clock, payload and three hold clocks. Splitting at a rising
    // edge changes the remaining half-period, not the completion timestamp.
    let stalled = [false, true];
    for bits in [1, 7, 8, 9, 31, 32, 512] {
        let mut d = private_tx(1 << 27 | 192, bits - 1, 0x5a33a5cc);
        let mut slow = d.clone();
        slow.set_fast_spi(false);
        // The board can have an earlier independent deadline. Keep all
        // other clocks running with only this shifter gated as the control.
        let mut other = d.clone();
        other.gp_spi[0].write(0xe8, 0).unwrap();
        let delta = d.system.tree.delta();
        let done = (1 + u64::from(bits) + 3) * 48 / delta;
        for n in 1..=done + 1 {
            if n < (1 + u64::from(bits)) * 48 / delta {
                assert_eq!(d.gp_spi[0].display_tx_deadline(), Some((done - n) * delta));
            }
            if n < done {
                let independent = other.event_bound(stalled, 100000, true);
                assert_eq!(
                    d.event_bound(stalled, 100000, true),
                    independent.min(done - n),
                    "bits={bits}, n={n}"
                );
            }
            assert_eq!(d.gp_spi[0].irq(), n >= done);
            d.tick(stalled);
            other.tick(stalled);
        }
        let mut batch = slow.clone();
        batch.set_fast_spi(true);
        // Never grant past an independent device's deadline. As the CPU
        // scheduler does, run the actual event round separately.
        let mut left = done + 1;
        while left != 0 {
            let grant = batch.event_bound(stalled, left + 1, true);
            let step = (grant - 1).max(1);
            batch.advance(stalled, step, |_, _| {});
            slow.advance(stalled, step, |_, _| {});
            slow.set_fast_spi(true);
            assert!(slow == batch, "{bits} bits, remaining {left}, step {step}");
            slow.set_fast_spi(false);
            left -= step;
        }
        assert!(d == batch, "{bits} bits vs single rounds");
    }
}

#[test]
fn private_spi_fragment_stops_at_usb_and_rechecks_routes() {
    use crate::fabric::digital::Drive;
    let stalled = [false, true];
    let mut d = private_tx(1 << 27 | 64, 31, 0x123456aa);
    let delta = d.system.tree.delta();
    d.usb.attach(true, true).unwrap();
    d.usb_summary();
    assert!(d.usb.due.is_some());
    // A frame due exactly at a rising clock must be visible at drive,
    // not just at sample. The next fragment can use the private path again.
    let at = 5 * 24;
    d.usb.due = Some(at);
    assert_eq!(d.event_bound(stalled, 5000, true), at / delta - 1);
    let mut reference = d.clone();
    reference.set_fast_spi(false);
    let run = |d: &mut Devices| {
        let mut trace = vec![];
        GENERAL.set(0);
        d.advance(stalled, 13 * 24 / delta - 1, |s, now| {
            trace.push((now, s.usb.due, s.pad_level(12), s.pad_level(11)));
        });
        (trace, GENERAL.get())
    };
    let (strict, _) = run(&mut reference);
    let (fast, passes) = run(&mut d);
    assert_eq!(fast, strict);
    assert_eq!(fast.len(), 26);
    assert_eq!(fast[8].0, at);
    assert_ne!(fast[8].1, Some(at));
    assert!(passes < 13);
    reference.set_fast_spi(true);
    assert!(d == reference);

    // Mid-transfer wiring changes, a pad observer, a second clock owner or
    // a GPIO IRQ force the original bus. Don't infer this from final RGB.
    for case in 0..5 {
        let mut blocked = d.clone();
        match case {
            0 => blocked.set_fast_spi_runtime_ok(false),
            1 => assert!(blocked.drive_pad(12, Drive::Low)),
            2 => mux(&mut blocked, 11, 1, false),
            3 => assert!(blocked.write(GPIO + 0x74 + 4 * 12, 1 << 7)),
            _ => wr(
                &mut blocked,
                gp_spi::BASE[1],
                &[
                    (0xe8, 2),
                    (16, 1 << 27),
                    (28, 127),
                    (0, 1 << 23),
                    (0, 1 << 24),
                ],
            ),
        }
        blocked.tick(stalled);
        let mut slow = blocked.clone();
        slow.set_fast_spi(false);
        let n = 10 * 24 / delta;
        slow.advance(stalled, n, |_, _| {});
        slow.set_fast_spi(true);
        GENERAL.set(0);
        blocked.advance(stalled, n, |_, _| {});
        assert!(GENERAL.get() >= 10, "case {case}");
        assert!(blocked == slow, "case {case}");
    }
}

#[test]
fn private_spi_setup_respects_shadow_clock_and_extra_phases() {
    let b = gp_spi::BASE[0];
    for extra in [1 << 31, 1 << 30, 1 << 29, 1 << 28, 1 << 9] {
        let d = private_tx(1 << 27 | 192 | extra, 31, 0x98765432);
        assert_eq!(d.gp_spi[0].display_tx_deadline(), None);
    }
    let mut d = private_tx(1 << 27 | 192, 31, 0x98765432);
    // The ongoing transaction keeps its latched lengths and clock. Next:
    // 2 setup clocks, 9 bits, 3 hold clocks; 36 low + 12 high quanta.
    wr(
        &mut d,
        b,
        &[(12, 3 << 12 | 3), (20, 1 << 17 | 3 << 22), (28, 8)],
    );
    let delta = d.system.tree.delta();
    assert_eq!(d.gp_spi[0].display_tx_deadline(), Some(36 * 48 - delta));
    d.advance([false, true], 36 * 48 / delta - 1, |_, _| {});
    assert!(d.gp_spi[0].irq());
    wr(&mut d, b, &[(0x38, 4096), (0, 1 << 23), (0, 1 << 24)]);
    let mut slow = d.clone();
    slow.set_fast_spi(false);
    for q in (0..11 * 48).step_by(delta as usize) {
        assert_eq!(d.gp_spi[0].display_tx_deadline(), Some(14 * 48 - q));
        d.tick([false, true]);
    }
    d.advance([false, true], 3 * 48 / delta, |_, _| {});
    assert!(d.gp_spi[0].irq());
    slow.advance([false, true], 14 * 48 / delta, |_, _| {});
    slow.set_fast_spi(true);
    assert!(slow == d);
}

#[test]
fn spi_display_tail_keeps_done_at_end_of_hold() {
    let b = gp_spi::BASE[0];
    let d = private_tx(1 << 27 | 64, 31, 0x11223344);
    let stalled = [false, true];
    let delta = d.system.tree.delta();
    let done = (32 + 3) * 48 / delta;
    assert!(d.spi_fast_targets[0].is_some());
    assert!(d.spi_staging(b + 0x98).is_none());
    assert!(d.event_bound(stalled, 10000, false) < done - 1);
    for observer in [true, false] {
        let mut slow = d.clone();
        slow.set_fast_spi(!observer);
        slow.set_fast_spi_runtime_ok(observer);
        assert!(slow.event_bound(stalled, 10000, true) < done - 1);
    }
    assert_eq!(d.event_bound(stalled, 10000, true), done - 1);
    for stop in [
        32 * 48 / delta - 1,
        32 * 48 / delta,
        done - 1,
        done,
        done + 1,
    ] {
        let mut reference = d.clone();
        let mut batch = d.clone();
        reference.set_fast_spi(false);
        for _ in 1..stop {
            reference.tick(stalled);
        }
        reference.set_fast_spi(true);
        batch.advance(stalled, stop - 1, |_, _| ());
        assert_eq!(batch.gp_spi[0].irq(), stop >= done);
        assert_eq!(
            batch.pad_level(10),
            Some(if stop < done { Level::Low } else { Level::High })
        );
        // Compare controller, wires and display, including each malformed
        // command's diagnostic timestamp, not just the final pixel count.
        assert!(batch == reference, "stop {stop}");
    }
}

// Independent decoder observes physical CS/SCK/MOSI only. No shifter state,
// W buffer or controller input is used to infer which edge carries a bit.
#[test]
fn spi_clock_modes_native_and_matrix_wires() {
    for i in 0..2 {
        for mode in 0..4 {
            let b = gp_spi::BASE[i];
            let mut d = Devices::default();
            let (clk, mosi, miso, cs, func) = match (i, mode) {
                (0, 0) => (12, 11, 13, 10, 4),
                (0, 1) => (36, 35, 37, 34, 2),
                _ => (4, 7, 9, 8, 1),
            };
            let csn = if func == 1 {
                if i == 0 {
                    5
                } else {
                    2
                }
            } else {
                0
            };
            if func == 1 {
                route(&mut d, clk, [101, 66][i]);
                route(&mut d, mosi, [103, 68][i]);
                route(&mut d, cs, [115, 127][i]);
                mux(&mut d, miso, 1, true);
                assert!(d.write(
                    GPIO + 0x154 + 4 * u64::from(gp_spi::MISO[i]),
                    128 | miso as u32
                ));
            } else {
                for n in [clk, mosi, miso, cs] {
                    mux(&mut d, n, func, true);
                }
            }
            wire(&mut d, &[mosi as usize, miso as usize], Pull::Down);
            let cpol = mode >= 2;
            let late = mode % 2 != 0;
            wr(
                &mut d,
                b,
                &[
                    (0xe8, 7),
                    (8, 1 << 23),
                    (4, 0xb6000000),
                    (0x10, 0xf8000001 | (u32::from(late ^ cpol) << 9) | 192),
                    (0x14, 6 << 27 | 2 << 22),
                    (0x18, 8 << 28 | 0x80a5),
                    (0x1c, 36),
                    (0x20, (63 ^ (1 << csn)) | u32::from(cpol) << 29),
                    (0x98, 0x3c7581a3),
                    (0x9c, 0x000000d8),
                    (0, 1 << 23),
                    (0, 1 << 24),
                ],
            );
            let mut old = cpol;
            let mut bits = Vec::new();
            let mut samples = Vec::new();
            let mut end = 0;
            d.advance([false; 2], 2000, |d, now| {
                let ck = d.pad_level(clk as usize) == Some(Level::High);
                if ck != old && ck == (late == cpol) && d.pad_level(cs as usize) == Some(Level::Low)
                {
                    bits.push(d.pad_level(mosi as usize) == Some(Level::High));
                    samples.push(now);
                }
                old = ck;
                if end == 0 && d.peek(b).unwrap() & (1 << 24) == 0 {
                    end = now;
                }
            });
            let mut expected = vec![true, false, true, false, false, true, false, true, true]; // A5 + high byte's MSB
            expected.extend([true, false, true, true, false, true, true]); // ADDR bits 31..25
            expected.push(false); // one dummy clock
            for (byte, n) in [(0xa3, 8), (0x81, 8), (0x75, 8), (0x3c, 8), (0xd8, 5)] {
                expected.extend((0..n).map(|k| byte & (0x80 >> k) != 0));
            }
            assert_eq!(bits, expected, "instance {i} mode {mode}");
            assert!(samples.windows(2).all(|s| s[1] - s[0] == 6));
            assert_eq!(samples[0], if late { 12 } else { 9 });
            assert_eq!(end, 6 + 54 * 6 + 12);
            assert_eq!(d.peek(b + 0x98), Some(0x3cae81c5));
            assert_eq!(d.peek(b + 0x3c), Some(1 << 12));
            assert_eq!(d.pad_level(cs as usize), Some(Level::High));
        }
    }
}
#[test]
fn spi_disconnected_input_highpart_wrap_and_wrong_cs() {
    let mut d = Devices::default();
    let b = gp_spi::BASE[0];
    route(&mut d, 8, 110);
    route(&mut d, 9, 111);
    route(&mut d, 7, 103);
    mux(&mut d, 6, 1, true);
    wire(&mut d, &[6], Pull::Up);
    assert!(d.write(GPIO + 0x154 + 4 * 102, 128 | 6));
    wr(
        &mut d,
        b,
        &[
            (0xe8, 2),
            (0x20, 61 | 1 << 30),
            (0x10, 0x1b000001),
            (0x1c, 264 - 1),
            (0x98, 0x1234),
            (0xb8, 0x3412),
            (0, 1 << 23),
            (0, 1 << 24),
        ],
    );
    let mut rising = 0;
    let mut sclk = false;
    let mut bytes = Vec::new();
    let mut val = 0;
    route(&mut d, 5, 101);
    d.advance([true; 2], 2000, |d, _| {
        let new = d.pad_level(5) == Some(Level::High);
        if !sclk && new && d.pad_level(9) == Some(Level::Low) {
            assert_eq!(d.pad_level(8), Some(Level::High));
            rising += 1;
            val = val << 1 | u8::from(d.pad_level(7) == Some(Level::High));
            if rising % 8 == 0 {
                bytes.push(val);
            }
        }
        sclk = new;
    });
    assert_eq!(rising, 264);
    assert_eq!((bytes[0], bytes[1], bytes[32]), (0x12, 0x34, 0x12));
    assert_eq!(d.peek(b + 0x98), Some(0x1234));
    for n in 8..16 {
        assert_eq!(d.peek(b + 0x98 + 4 * n), Some(u32::MAX));
    }
    assert_eq!(d.pad_level(9), Some(Level::Low));
}
#[test]
fn spi_registers_gates_irqs_and_restore_mid_transaction() {
    let mut d = Devices::default();
    for b in gp_spi::BASE {
        for (off, val) in [
            (8, 0x3c0000),
            (12, 0x80003043),
            (16, 0x800000c0),
            (20, 0xb8410007),
            (24, 0x78000000),
            (32, 62),
            (48, 3),
            (0xe0, 0x02800000),
            (0xf0, 0x02101190),
        ] {
            assert_eq!(d.peek(b + off), Some(val));
        }
        for off in [0x48, 0x94, 0xd8, 0xdc, 0xec, 0xf4, 0xffc] {
            assert_eq!(d.peek(b + off), None);
            assert!(!d.write(b + off, 0));
        }
        wr(
            &mut d,
            b,
            &[
                (0xe8, 2),
                (0x10, 1 << 27),
                (0x1c, 12),
                (0, 1 << 23),
                (0, 1 << 24),
            ],
        );
    }
    let [a, b] = gp_spi::BASE;
    let clk = d.peek(SYSTEM + 0x18).unwrap();
    d.advance([true; 2], 3, |_, _| {});
    let mid = d.clone();
    d.advance([true; 2], 4, |_, _| {});
    let mut restored = mid;
    for _ in 0..4 {
        restored.tick([true; 2]);
    }
    assert!(d == restored);
    assert!(d.write(SYSTEM + 0x18, clk & !(1 << 6)));
    assert_eq!(d.peek(a), None);
    assert!(d.write(SYSTEM + 0x20, 1 << 16));
    assert!(d.write(SYSTEM + 0x20, 0));
    assert_eq!(d.peek(b), Some(0));
    d.advance([true; 2], 500, |_, _| {});
    assert!(d.write(SYSTEM + 0x18, clk));
    assert_ne!(d.peek(a), Some(0));
    d.advance([true; 2], 500, |_, _| {});
    for (i, base) in gp_spi::BASE.into_iter().enumerate() {
        wr(&mut d, base, &[(68, 1 << 12), (52, 1 << 12)]);
        for core in [0, 1] {
            assert!(d.write(MATRIX + core * 0x800 + 4 * (21 + i as u64), 2));
        }
    }
    for core in [0, 1] {
        assert_eq!(d.levels(core), 4);
    }
    wr(&mut d, a, &[(56, 1 << 12)]);
    assert_eq!(d.levels(0), 4);
    wr(&mut d, b, &[(60, 1 << 12)]);
    assert_eq!(d.levels(1), 0);
    for (reg, val) in [(48, 1 << 18), (16, 1 << 12), (36, 2 << 2)] {
        wr(
            &mut d,
            a,
            &[(48, 0), (16, 0), (36, 0), (reg, val), (0, 1 << 23)],
        );
        assert!(!d.write(a, 1 << 24));
        assert!(d.reject_reason.unwrap().contains("unsupported"));
        assert_eq!(d.peek(a + 60), Some(0));
    }
}

#[test]
fn spi_divided_clock_delay_taps_and_shadow_update() {
    // At CPHA=0, input tap 1 sees one falling-edge register, tap 2 sees two.
    for (mode, num, dout, expected) in [
        (0, 0, 0, 0xa6),
        (1, 0, 0, 0x53),
        (1, 1, 0, 0x29),
        (0, 0, 1, 0x53),
    ] {
        let mut d = Devices::default();
        let b = gp_spi::BASE[1];
        route(&mut d, 7, 68);
        route(&mut d, 4, 66);
        mux(&mut d, 9, 1, true);
        wire(&mut d, &[7, 9], Pull::Down);
        assert!(d.write(GPIO + 0x154 + 67 * 4, 128 | 9));
        wr(
            &mut d,
            b,
            &[
                (0xe8, 2),
                (12, 3 << 12 | 3),
                (0x10, 0x19000001),
                (0x1c, 7),
                (0x24, mode << 2),
                (0x28, num << 2),
                (0x2c, dout),
                (0x98, 0xa6),
                (0, 1 << 23),
                (0x1c, 0),
                (0, 1 << 24),
            ],
        );
        let mut edges = Vec::new();
        let mut old = false;
        d.advance([true; 2], 150, |d, t| {
            let v = d.pad_level(4) == Some(Level::High);
            if v != old {
                edges.push(t);
                old = v;
            }
        });
        assert_eq!(&edges[..4], &[36, 48, 84, 96]);
        assert_eq!(edges.len(), 16);
        assert_eq!(d.peek(b + 0xb8), Some(expected));
    }
}
