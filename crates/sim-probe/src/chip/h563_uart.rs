use super::*;
use crate::dma::DmaMemory;
use crate::fabric::digital::{Drive, Level};
use crate::ip::usart_v2::{ISR_FE, ISR_IDLE, ISR_ORE, ISR_RXNE, ISR_TC, ISR_TXE};
const U: u64 = 0x40004800;
const R: u64 = 0x44020c00;
const D: u64 = 0x42020c00;
const W: Width = Width::Word;
fn wr(m: &mut Machine, a: u64, v: u32) {
    m.write(a, v, W).unwrap();
    m.advance_to(m.position(), 4096).unwrap();
}
fn status(m: &Machine) -> u32 {
    m.peek(U + 28, W).unwrap()
}
fn setup(wired: bool) -> Machine {
    let mut c = Target::Stm32h563zi.peripherals();
    if wired {
        c.digital
            .nets
            .push(vec!["gpiod.8".into(), "gpiod.9".into()]);
    }
    let mut m = Machine::new(c).unwrap();
    m.advance_to(0, 4096).unwrap();
    for (a, v) in [
        (R + 0x8c, 8),
        (R + 0x9c, 1 << 18),
        (D + 0x24, 0x77),
        (D, 0xa0000),
        (U + 12, 64),
        (U, 13),
    ] {
        wr(&mut m, a, v);
    }
    m.advance_to(1000, 4096).unwrap();
    m.take_trace();
    m
}
#[test]
fn h563_uart_wire_buffer_and_last_stop() {
    let mut m = setup(true);
    wr(&mut m, U, 13 | 32);
    assert_eq!(m.pin_level("gpiod.8").unwrap(), Level::High);
    wr(&mut m, U + 40, 0x55);
    assert_eq!(status(&m) & (ISR_TXE | ISR_TC), 0);
    m.advance_to(1001, 4096).unwrap();
    assert_eq!(status(&m) & (ISR_TXE | ISR_TC), ISR_TXE);
    wr(&mut m, U + 40, 0xa6);
    assert_eq!(status(&m) & (ISR_TXE | ISR_TC), 0);
    for (frame, word) in [0x55u32, 0xa6].into_iter().enumerate() {
        let start = 1001 + 640 * frame as u64;
        for bit in 0..10 {
            m.advance_to(start + 32 + bit * 64, 4096).unwrap();
            let high = bit == 9 || bit > 0 && word & (1 << (bit - 1)) != 0;
            assert_eq!(
                m.pin_level("gpiod.8").unwrap(),
                if high { Level::High } else { Level::Low }
            );
        }
        m.advance_to(start + 639, 4096).unwrap();
        assert_eq!(status(&m) & ISR_TC, 0);
        assert_eq!(m.irq_level(60), Some(true));
        for _ in 0..3 {
            assert_eq!(m.peek(U + 36, W).unwrap(), word);
            assert_ne!(status(&m) & ISR_RXNE, 0);
        }
        assert_eq!(m.read(U + 36, W).unwrap(), word);
        m.advance_to(start + 640, 4096).unwrap();
        assert_eq!(m.irq_level(60), Some(false));
    }
    assert_ne!(status(&m) & ISR_TC, 0);
}
#[test]
fn h563_uart_external_rx_overrun_bad_stop_and_idle() {
    let mut m = setup(false);
    m.schedule_pin(1010, "gpiod.9", Drive::High).unwrap();
    for (start, word, stop) in [(1100, 0x52, true), (1740, 0x93, true), (3100, 0x27, false)] {
        for bit in 0..10 {
            let high = if bit == 0 {
                false
            } else if bit == 9 {
                stop
            } else {
                word & (1 << (bit - 1)) != 0
            };
            m.schedule_pin(
                start + bit * 64,
                "gpiod.9",
                if high { Drive::High } else { Drive::Low },
            )
            .unwrap();
        }
    }
    m.advance_to(3050, 4096).unwrap();
    assert_eq!(status(&m) & (ISR_IDLE | ISR_ORE), ISR_IDLE | ISR_ORE);
    assert_eq!(m.read(U + 36, W).unwrap(), 0x52);
    m.advance_to(3050, 4096).unwrap();
    wr(&mut m, U + 32, ISR_ORE);
    assert_eq!(status(&m) & (ISR_ORE | ISR_IDLE), ISR_IDLE);
    m.advance_to(3800, 4096).unwrap();
    assert_ne!(status(&m) & ISR_FE, 0);
    assert_eq!(m.peek(U + 36, W).unwrap(), 0x27);
}
struct Data(Vec<u8>);
impl DmaMemory for Data {
    fn read(&mut self, a: u32, w: u8) -> Option<u32> {
        assert_eq!(w, 1);
        Some([0x36, 0x9c][(a - 0x20000000) as usize])
    }
    fn write(&mut self, a: u32, w: u8, v: u32) -> bool {
        assert_eq!(w, 1);
        assert_eq!(a, 0x20040000 + self.0.len() as u32);
        self.0.push(v as u8);
        true
    }
}
#[test]
fn h563_dual_dma_wire_tc_is_not_dma_completion() {
    for connected in [true, false] {
        let mut m = setup(connected);
        let mut r = Data(vec![]);
        wr(&mut m, R + 0x88, 3);
        wr(&mut m, U + 8, 192);
        for (b, tr1, tr2, s, d) in [
            (0x40020000, 8, 26 | 1024, 0x20000000, U + 40),
            (0x40021000, 1 << 19, 25, U + 36, 0x20040000),
        ] {
            for (o, v) in [
                (0x90, tr1),
                (0x94, tr2),
                (0x98, 2),
                (0x9c, s as u32),
                (0xa0, d as u32),
                (0x64, 257),
            ] {
                wr(&mut m, b + o, v);
            }
        }
        m.advance_with_memory(1100, 4096, &mut r).unwrap();
        assert_eq!(m.irq_level(27), Some(true));
        assert_eq!(status(&m) & ISR_TC, 0);
        assert!(r.0.is_empty());
        m.advance_with_memory(2450, 4096, &mut r).unwrap();
        assert_ne!(status(&m) & ISR_TC, 0);
        assert_eq!(m.irq_level(90), Some(connected));
        assert_eq!(r.0, if connected { vec![0x36, 0x9c] } else { vec![] });
    }
}

#[test]
fn h563_uart_fifo_threshold_clock_gate_and_parity() {
    let mut m = setup(true);
    wr(&mut m, U, 0);
    wr(&mut m, U + 8, (2 << 25) | (1 << 28));
    wr(&mut m, U, 13 | (1 << 29) | (1 << 10) | (1 << 12)); // 8 data + even parity
    for v in 0..8 {
        wr(&mut m, U + 40, v);
    }
    assert_eq!(status(&m) & ISR_TXE, 0);
    m.advance_to(1020, 4096).unwrap();
    wr(&mut m, R + 0x9c, 0);
    m.advance_to(5000, 4096).unwrap();
    assert_eq!(m.pin_level("gpiod.8").unwrap(), Level::Floating);
    // Reinitialize both ends: gating may disconnect a receiver mid-frame.
    wr(&mut m, R + 0x74, 1 << 18);
    wr(&mut m, R + 0x74, 0);
    wr(&mut m, R + 0x9c, 1 << 18);
    wr(&mut m, U + 12, 64);
    wr(&mut m, U + 8, (2 << 25) | (1 << 28));
    wr(&mut m, U, 13 | (1 << 29) | (1 << 10) | (1 << 12));
    for v in 0..8 {
        wr(&mut m, U + 40, 0x81 + v);
    }
    m.advance_to(5000 + 8 * 11 * 64 + 2, 4096).unwrap();
    assert_eq!(m.irq_level(60), Some(true));
    assert_eq!(status(&m) & 15, 0);
    assert_ne!(status(&m) & (1 << 24), 0);
    for n in 0..8 {
        assert_eq!(m.read(U + 36, W).unwrap(), 0x81 + n);
        m.advance_to(m.position(), 4096).unwrap();
        assert_eq!(m.irq_level(60), Some(n < 4));
    }
}
pub(super) fn run_positions(r: &mut Runtime, delta: u64) {
    let end = r.peripherals().position() + delta;
    for _ in 0..512 {
        let left = end - r.peripherals().position();
        if left == 0 {
            return;
        }
        let rep = r.run(
            RunBudget {
                instructions: left,
                positions: left,
                events: 1_000_000,
            },
            &CancellationToken::default(),
        );
        assert!(
            matches!(
                rep.reason,
                StopReason::LogicalBudget | StopReason::InstructionBudget | StopReason::EventBudget
            ),
            "{rep:?}"
        );
    }
    panic!("no progress at {}", r.peripherals().position());
}
// A physical-level, store-and-forward test peer. The controller on the far
// end is separately clocked (64 MHz), receives only pin transitions and
// transmits only words actually read out of its RDR. No byte API injection.
#[test]
#[ignore = "CubeH5 transmitter and a pin-level test peer; use --release --features jit"]
fn h563_cube_uart_two_boards() {
    exchange(
        "UART_TwoBoards_ComPolling",
        "gpiod.5",
        "gpiod.6",
        111,
        false,
    );
}
#[test]
#[ignore = "requires CubeH5 and Arm GCC; use release"]
fn h563_cube_uart_linked_list() {
    exchange(
        "UART_TwoBoards_ComDMAlinkedlist",
        "gpiob.14",
        "gpiob.15",
        384,
        true,
    );
}
fn exchange(example: &str, tx_name: &str, rx_name: &str, expected: u64, linked: bool) {
    use crate::{parts::PartInput, EventKind};
    let mut r = fixture(example, "elf", true);
    r.set_acceleration(crate::AccelerationConfig::fast());
    r.set_spin_ff(true);
    r.schedule_pin(1, rx_name, Drive::High).unwrap();
    run_positions(&mut r, 50000);
    assert_eq!(r.peripherals().clock_hz(), 250_000_000);
    let b = r.peripherals().part_id("b1").unwrap();
    for (t, press) in [(51000, true), (75000, false)] {
        r.peripherals_mut()
            .schedule_part_input(t, b, PartInput::Press(press))
            .unwrap();
    }
    let tx = r.pin_id(tx_name).unwrap();
    run_positions(&mut r, 30_000_000 + expected * 261000);
    let mut peer = setup(false);
    // The independent peer runs from undivided HSI, not the /2 reset clock.
    wr(&mut peer, R, 1);
    assert_eq!(peer.clock_hz(), 64_000_000);
    wr(&mut peer, U + 12, 6667);
    peer.schedule_pin(1001, "gpiod.9", Drive::High).unwrap();
    let mut stamp = 0;
    for e in r.take_trace() {
        if let EventKind::Pin { pin, level } = e.kind {
            if pin == tx && e.position > 50000 {
                stamp = 1001 + e.position * 64 / 250;
                peer.schedule_pin(
                    stamp,
                    "gpiod.9",
                    match level {
                        Level::High => Drive::High,
                        Level::Low => Drive::Low,
                        _ => panic!("bad TX level"),
                    },
                )
                .unwrap();
            }
        }
    }
    assert!(
        stamp > 0,
        "no TX transitions pc={:x} isr={:x?}",
        r.pc(),
        r.peek_mmio(0x4000441c, W)
    );
    let mut data = vec![];
    for _ in 0..expected * 64 {
        let Some(at) = peer.earliest_deadline() else {
            break;
        };
        peer.advance_to(at, 4096).unwrap();
        if status(&peer) & ISR_RXNE != 0 {
            assert_eq!(status(&peer) & 15, 0);
            data.push(peer.read(U + 36, W).unwrap());
            peer.advance_to(at, 4096).unwrap();
        }
    }
    eprintln!("peer RX {} bytes, last transition {}", data.len(), stamp);
    assert_eq!(
        data.len() as u64,
        expected,
        "pc={:x} DMA={:x?} USART={:x?}",
        r.pc(),
        r.peek_mmio(0x40020060, W),
        r.peek_mmio(0x4001381c, W)
    );
    // The linked-list project's TX complete callback lights LD1, its RX
    // callback clears LD1, then the foreground sets it after comparing RAM.
    assert_eq!(
        r.pin_level("gpiob.0").unwrap(),
        if linked { Level::High } else { Level::Low }
    );
    let start = peer.position();
    peer.take_trace();
    let reply_at = r.peripherals().position() + 1000;
    for &byte in &data {
        wr(&mut peer, U + 40, byte);
        peer.advance_to(peer.position() + 66671, 4096).unwrap();
        assert_ne!(status(&peer) & ISR_TC, 0);
    }
    let output = peer.pin_id("gpiod.8").unwrap();
    for e in peer.take_trace() {
        if let EventKind::Pin { pin, level } = e.kind {
            if pin == output {
                let at = reply_at + (e.position - start) * 250 / 64;
                r.schedule_pin(
                    at,
                    rx_name,
                    match level {
                        Level::High => Drive::High,
                        Level::Low => Drive::Low,
                        _ => panic!("bad reply level"),
                    },
                )
                .unwrap();
            }
        }
    }
    run_positions(&mut r, (peer.position() - start) * 250 / 64 + 100000);
    if linked {
        for n in 0..3 {
            let tx = variable(&mut r, &format!("aTxBuffer{n}"), 128);
            let rx = variable(&mut r, &format!("aRxBuffer{n}"), 128);
            assert_eq!(rx, tx, "USART1 linked node {n}");
        }
        let led = r.pin_id("gpiob.0").unwrap();
        let transitions: Vec<_> = r
            .take_trace()
            .into_iter()
            .filter_map(|e| match e.kind {
                EventKind::Pin { pin, level } if pin == led => Some(level),
                _ => None,
            })
            .collect();
        assert_eq!(transitions, [Level::Low, Level::High]);
    }
    assert_eq!(r.pin_level("gpiog.4").unwrap(), Level::Low);
    assert_eq!(r.pin_level("gpiob.0").unwrap(), Level::High);
}

#[test]
fn h563_remaining_serial_routes_use_real_shift_registers() {
    // Independent route samples; each pair is physically wired in the test fixture.
    for (base, irq, en, bit, port, tx, rx, af) in [
        (0x40004c00, 61, 0x9c, 19, 0, 0, 1, 8),
        (0x40005000, 62, 0x9c, 20, 1, 6, 5, 14),
        (0x40006400, 85, 0x9c, 25, 2, 6, 7, 7),
        (0x40007800, 98, 0x9c, 30, 5, 7, 6, 7),
        (0x40007c00, 99, 0x9c, 31, 4, 2, 0, 8),
        (0x40008000, 100, 0xa0, 0, 6, 1, 0, 11),
        (0x40006800, 86, 0x9c, 26, 4, 3, 2, 7),
        (0x40006c00, 87, 0x9c, 27, 0, 6, 7, 7),
        (0x40008400, 101, 0xa0, 1, 5, 2, 5, 6),
        (0x44002400, 63, 0xa8, 6, 1, 6, 7, 8),
    ] {
        let mut c = Target::Stm32h563zi.peripherals();
        let pad = |n| format!("gpio{}.{n}", char::from(b'a' + port));
        c.digital.nets.push(vec![pad(tx), pad(rx)]);
        let mut m = Machine::new(c).unwrap();
        m.advance_to(0, 4096).unwrap();
        wr(&mut m, R + 0x8c, 1 << port);
        wr(&mut m, R + en, 1 << bit);
        let gpio = 0x42020000 + u64::from(port) * 1024;
        wr(&mut m, gpio + 32, (af << (4 * tx)) | (af << (4 * rx)));
        wr(&mut m, gpio, (2u32 << (tx * 2)) | (2u32 << (rx * 2)));
        wr(
            &mut m,
            base + 12,
            if base == 0x44002400 { 64 << 8 } else { 64 },
        );
        wr(&mut m, base, 45);
        wr(&mut m, base + 40, 0xa7);
        m.advance_to(320, 4096).unwrap();
        assert_eq!(m.peek(base + 28, W).unwrap() & ISR_TC, 0);
        m.advance_to(655, 4096).unwrap();
        assert_eq!(m.irq_level(irq), Some(true), "{base:x}");
        assert_eq!(m.read(base + 36, W).unwrap(), 0xa7);
        m.advance_to(655, 4096).unwrap();
        assert_eq!(m.irq_level(irq), Some(false));
    }
}
