use super::*;
use crate::{chip::Target, AccelerationConfig};
use std::collections::BTreeMap;
const SRC: u32 = 0x20000000;
const DST: u32 = 0x20001000;
const G1: u64 = 0x40020000;
const G2: u64 = 0x40021000;
const HCLK: u64 = 0x44020c88;
const W: Width = Width::Word;
#[derive(Default, Clone)]
struct Ram(BTreeMap<u32, u32>);
impl DmaMemory for Ram {
    fn read(&mut self, a: u32, w: u8) -> Option<u32> {
        assert_eq!(w, 4);
        self.0.get(&a).copied()
    }
    fn write(&mut self, a: u32, w: u8, v: u32) -> bool {
        assert_eq!(w, 4);
        self.0.insert(a, v);
        true
    }
}
fn machine(t: Target) -> Machine {
    let mut m = Machine::new(t.peripherals()).unwrap();
    m.advance_to(100, 4096).unwrap();
    m
}
fn write(m: &mut Machine, a: u64, v: u32) {
    m.write(a, v, W).unwrap();
    m.advance_to(m.position(), 4096).unwrap();
}
fn enable(m: &mut Machine, a: u64, v: u32) {
    let x = m.peek(a, W).unwrap();
    write(m, a, x | v);
}
fn gpdma(m: &mut Machine, b: u64, x: u32, y: u32, words: u32, prio: u32) {
    for (o, v) in [
        (0x90, 0xa000a),
        (0x94, 512),
        (0x98, 4 * words),
        (0x9c, x),
        (0xa0, y),
        (0x64, 0x301 | (prio << 22)),
    ] {
        write(m, b + o, v);
    }
}
fn settle(m: &mut Machine, r: &mut Ram, t: u64, b: usize) {
    for _ in 0..10000 {
        match m.advance_with_memory(t, b, r) {
            Ok(_) => return,
            Err(Error::BudgetExceeded { processed, .. }) => assert_eq!(processed, b),
            Err(e) => panic!("{e:?}"),
        }
    }
    panic!("stuck at {}", m.position());
}
fn trace(m: &mut Machine) -> Vec<(u64, usize, u8, DmaOperation)> {
    m.take_trace()
        .into_iter()
        .filter_map(|e| {
            if let EventKind::Dma {
                controller,
                channel,
                operation,
                success,
            } = e.kind
            {
                assert!(success);
                Some((e.position, controller.0, channel, operation))
            } else {
                None
            }
        })
        .collect()
}
fn copy(
    t: Target,
    dma2d: bool,
    budget: usize,
    acc: AccelerationConfig,
) -> Vec<(u64, usize, u8, DmaOperation)> {
    let mut m = machine(t);
    m.set_acceleration(acc);
    let mut ram = Ram::default();
    for n in 0..32 {
        ram.0.insert(SRC + n * 4, n + 17);
    }
    let (status, half, done) = match t {
        Target::Stm32f429zi if dma2d => {
            enable(&mut m, 0x40023830, 1 << 23);
            for (o, v) in [(12, SRC), (0x3c, DST), (0x44, 32 << 16 | 1), (0, 0x201)] {
                write(&mut m, 0x4002b000 + o, v);
            }
            (0x4002b004, 0, 2)
        }
        Target::Stm32f429zi => {
            enable(&mut m, 0x40023830, 1 << 22);
            for (o, v) in [
                (0x14, 32),
                (0x18, SRC),
                (0x1c, DST),
                (0x24, 4),
                (0x10, 0x5699),
            ] {
                write(&mut m, 0x40026400 + o, v);
            }
            (0x40026400, 16, 32)
        }
        Target::Stm32u585ci | Target::Stm32h563zi => {
            enable(
                &mut m,
                if t == Target::Stm32u585ci {
                    0x46020c88
                } else {
                    HCLK
                },
                1,
            );
            gpdma(&mut m, G1, SRC, DST, 32, 0);
            (G1 + 0x60, 512, 256)
        }
        _ => unreachable!(),
    };
    assert!(matches!(
        m.advance_with_memory(100, 0, &mut ram),
        Err(Error::BudgetExceeded { processed: 0, .. })
    ));
    // First 16 words take 40 positions on Rev X (2.5/word), starting at 100.
    let half_at = if t == Target::Stm32h563zi { 139 } else { 131 };
    settle(&mut m, &mut ram, half_at, budget);
    let sr = m.peek(status, W).unwrap();
    assert_eq!(
        sr & done,
        0,
        "{t:?} DMA completed before foreground could observe half"
    );
    assert_eq!(sr & half, half);
    assert_eq!(ram.0.get(&(DST + 60)), Some(&32));
    assert!(!ram.0.contains_key(&(DST + 64)));
    ram.0.insert(SRC + 124, 0x11223344);
    settle(&mut m, &mut ram, 200, budget);
    assert_ne!(m.peek(status, W).unwrap() & done, 0);
    for n in 0..32 {
        assert_eq!(ram.0[&(SRC + n * 4)], ram.0[&(DST + n * 4)]);
    }
    let events = trace(&mut m);
    assert!(events.len() >= 64 && events.windows(2).all(|p| p[0].0 < p[1].0));
    events
}
#[test]
fn cross_chip_dma_is_not_an_atomic_memcpy() {
    for (t, d) in [
        (Target::Stm32f429zi, false),
        (Target::Stm32f429zi, true),
        (Target::Stm32u585ci, false),
        (Target::Stm32h563zi, false),
    ] {
        let oracle = copy(t, d, 4096, AccelerationConfig::slow());
        for acc in [
            AccelerationConfig::slow(),
            AccelerationConfig::fast(),
            AccelerationConfig::transaction_fast(),
            AccelerationConfig::wasi_fast(),
        ] {
            assert_eq!(oracle, copy(t, d, 1, acc));
        }
    }
}
#[test]
fn independent_banks_can_run_in_parallel_but_shared_bank_rotates() {
    for second in [SRC + 0x40000, SRC + 0x400] {
        let mut m = machine(Target::Stm32h563zi);
        enable(&mut m, HCLK, 3);
        let mut ram = Ram::default();
        for a in [SRC, second] {
            for n in 0..4 {
                ram.0.insert(a + 4 * n, a + n);
            }
        }
        gpdma(&mut m, G1, SRC, DST, 4, 0);
        gpdma(&mut m, G2, second, second + 4096, 4, 0);
        settle(&mut m, &mut ram, 125, 1);
        let e = trace(&mut m);
        assert_eq!(e.len(), 18);
        assert_ne!(e[0].1, e[1].1);
        assert_eq!(e[0].0 == e[1].0, second == SRC + 0x40000);
        assert_eq!(ram.0[&(second + 4096 + 12)], second + 3);
    }
}

#[test]
fn channel_priority_and_equal_service() {
    for high in [true, false] {
        let mut m = machine(Target::Stm32h563zi);
        enable(&mut m, HCLK, 1);
        let mut r = Ram::default();
        for n in 0..8 {
            r.0.insert(SRC + n * 4, n);
        }
        gpdma(&mut m, G1, SRC, DST, 8, 0);
        gpdma(
            &mut m,
            G1 + 128,
            SRC,
            DST + 128,
            8,
            if high { 3 } else { 0 },
        );
        settle(&mut m, &mut r, 105, 1);
        let events = trace(&mut m);
        if high {
            assert_eq!(events[0].2, 1);
        } else {
            assert!(events.iter().any(|e| e.2 == 1));
            assert!(events.iter().any(|e| e.2 == 0));
        }
        settle(&mut m, &mut r, 150, 4096);
        assert_eq!(r.0[&(DST + 128 + 28)], 7);
        assert_eq!(r.0[&(DST + 28)], 7);
    }
}
#[test]
fn flash_latency_and_inflight_reset() {
    let mut m = machine(Target::Stm32h563zi);
    enable(&mut m, HCLK, 1);
    let mut r = Ram::default();
    let src = 0x08004000;
    r.0.insert(src, 7);
    write(&mut m, 0x40022000, 5);
    gpdma(&mut m, G1, src, DST, 1, 0);
    settle(&mut m, &mut r, 104, 1);
    assert!(trace(&mut m).is_empty());
    let mut copy = m.clone();
    let mut backup = r.clone();
    m.system_reset();
    settle(&mut m, &mut r, 120, 1);
    assert!(!r.0.contains_key(&DST));
    assert!(trace(&mut m).is_empty());
    settle(&mut copy, &mut backup, 120, 4096);
    assert_eq!(backup.0[&DST], 7);
    assert_eq!(
        trace(&mut copy).iter().map(|e| e.0).collect::<Vec<_>>(),
        [105, 106, 107]
    );
}
#[test]
fn apb_prescaler_and_suspended_write() {
    let mut r = Ram::default();
    r.0.insert(SRC, 0x30);
    // Route a software transfer to a real APB register. Check the bridge and
    // cancellation between the setup and data phases without reading a FIFO.
    let mut u = machine(Target::Stm32u585ci);
    enable(&mut u, 0x46020c88, 1);
    enable(&mut u, 0x46020c9c, 1 << 18);
    write(&mut u, 0x46020c20, 4 << 4);
    let addr = 0x4000480c;
    gpdma(&mut u, G1, SRC, addr, 1, 0);
    settle(&mut u, &mut r, 103, 1);
    assert_eq!(u.peek(addr.into(), W).unwrap(), 0);
    let mut suspended = u.clone();
    write(&mut suspended, G1 + 0x64, 0x305);
    settle(&mut suspended, &mut r, 110, 4096);
    assert_eq!(suspended.peek(addr.into(), W).unwrap(), 0);
    write(&mut suspended, G1 + 0x64, 0x301);
    settle(&mut suspended, &mut r, 120, 1);
    assert_eq!(suspended.peek(addr.into(), W).unwrap(), 0x30);
    settle(&mut u, &mut r, 104, 4096);
    assert_eq!(u.peek(addr.into(), W).unwrap(), 0x30);
}

#[test]
fn ethernet_descriptor_reads_are_paced() {
    let mut c = crate::chip::CortexM4Minimal::peripherals();
    c.instances.push(crate::chip::Instance {
        name: "eth".into(),
        base: 0x40028000,
        model: crate::chip::ModelConfig::Eth(crate::ip::eth_f4::PhyMode::None),
    });
    let mut m = Machine::new(c).unwrap();
    m.advance_to(0, 4096).unwrap();
    let mut ram = Ram::default();
    for (i, v) in [0xb0000000, 4, DST, 0].into_iter().enumerate() {
        ram.0.insert(SRC + i as u32 * 4, v);
    }
    write(&mut m, 0x40029010, SRC);
    write(&mut m, 0x40029018, 1 << 13);
    settle(&mut m, &mut ram, 4, 1);
    let e = trace(&mut m);
    assert_eq!(e.len(), 5);
    assert!(e.windows(2).all(|p| p[0].0 < p[1].0));
    assert_eq!(ram.0[&SRC] >> 31, 1);
}
#[test]
fn last_representable_tick_never_grants_twice() {
    let mut m = machine(Target::Stm32h563zi);
    enable(&mut m, HCLK, 1);
    m.advance_to(u64::MAX, 4096).unwrap();
    let mut r = Ram::default();
    r.0.insert(SRC, 123);
    gpdma(&mut m, G1, SRC, DST, 1, 0);
    for _ in 0..3 {
        settle(&mut m, &mut r, u64::MAX, 1);
    }
    assert_eq!(trace(&mut m).len(), 1);
    assert!(!r.0.contains_key(&DST));
}

#[test]
fn f4_dma1_obeys_usart_request_and_waits_for_the_apb_bridge() {
    let mut m = machine(Target::Stm32f429zi);
    let mut r = Ram::default();
    r.0.insert(SRC, 0x41);
    r.0.insert(SRC + 4, 0x42);
    let u = 0x40004400;
    let s = 0x40026000 + 0x10 + 6 * 0x18;
    enable(&mut m, 0x40023830, 1 << 21);
    enable(&mut m, 0x40023840, 1 << 17);
    write(&mut m, u + 8, 64);
    write(&mut m, u + 12, 0x2008);
    for (off, v) in [
        (4, 2),
        (8, u as u32 + 4),
        (12, SRC),
        (0, 4 << 25 | 2 << 13 | 2 << 11 | 1 << 10 | 1 << 6 | 17),
    ] {
        write(&mut m, s + off, v);
    }
    settle(&mut m, &mut r, 110, 1);
    assert!(trace(&mut m).is_empty());
    write(&mut m, u + 20, 128);
    settle(&mut m, &mut r, 114, 4096);
    let events = trace(&mut m);
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].0, 110);
    assert_eq!(events[1].0, 112);
    assert_eq!(m.peek(s + 4, W).unwrap(), 1);
    settle(&mut m, &mut r, 2000, 1);
    assert_eq!(m.peek(s + 4, W).unwrap(), 0);
    assert_eq!(m.irq_level(17), Some(true));
    assert_eq!(trace(&mut m).len(), 2);
}
#[test]
fn gpdma_flag_clear_on_another_channel_does_not_starve_in_flight_reads() {
    let mut m = machine(Target::Stm32h563zi);
    let mut r = Ram::default();
    let src = 0x08001200;
    r.0.insert(src, 0x328);
    enable(&mut m, HCLK, 1);
    write(&mut m, 0x40022000, 5);
    gpdma(&mut m, G1, src, DST, 1, 0);
    for t in 100..=120 {
        settle(&mut m, &mut r, t, 1);
        write(&mut m, G1 + 128 + 0x5c, 0x100);
    }
    assert_eq!(r.0.get(&DST), Some(&0x328));
}
