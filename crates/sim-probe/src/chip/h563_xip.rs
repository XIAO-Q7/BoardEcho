use super::*;
use crate::{
    board::{BoardConfig, NetConfig, PartConfig},
    fabric::digital::Pull,
    parts::PartModel,
};
const X: u64 = 0x47001400;
const R: u64 = 0x44020c00;
const W: Width = Width::Word;
fn expansion(open: bool) -> BoardConfig {
    let mut board = BoardConfig::default();
    board.parts.push(PartConfig {
        name: "nor".into(),
        model: PartModel::OctoNor,
    });
    for (pad, signal) in [
        ("gpiob.10", "NCS"),
        ("gpiof.10", "CLK"),
        ("gpiof.8", "IO0"),
        ("gpiof.9", "IO1"),
        ("gpiof.7", "IO2"),
        ("gpiof.6", "IO3"),
    ] {
        if open && signal == "IO1" {
            continue;
        }
        board.nets.push(NetConfig {
            pins: vec![pad.into(), format!("nor.{signal}")],
            pull: Pull::None,
        });
    }
    board
}
fn load(open: bool) -> Runtime {
    let elf = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../target/h5/xip/app.elf"
    ))
    .unwrap();
    Runtime::for_target(&processors(), &elf, Target::Stm32h563zi, expansion(open)).unwrap()
}
fn run(r: &mut Runtime, events: usize) -> Vec<u32> {
    for _ in 0..50000 {
        let rep = r.run(
            RunBudget {
                instructions: 200000,
                positions: 200000,
                events,
            },
            &CancellationToken::default(),
        );
        if rep.reason == StopReason::EventBudget {
            continue;
        }
        let out: Vec<_> = (0..9)
            .map(|i| r.read_u32(0x20040000 + i * 4).unwrap())
            .collect();
        eprintln!(
            "XIP {:x} {:?} {:x?} xsr={:x?} cr={:x?} dly={:x?}",
            r.pc(),
            rep.reason,
            out,
            r.peek_mmio(X + 32, W),
            r.peek_mmio(X, W),
            r.peek_mmio(0x4600f004, W)
        );
        assert_eq!(rep.reason, StopReason::Breakpoint);
        return out;
    }
    panic!("failed to settle");
}
#[test]
#[ignore = "Arm GCC"]
fn h563_xip_reprogram() {
    let mut r = load(false);
    assert!(r.read_u32(0x90000100).is_err());
    advance(&mut r, 1700);
    let snap = r.snapshot();
    let full = run(&mut r, 200000);
    assert_eq!(
        &full[1..],
        &[0xef4014, 0x4770202a, 42, u32::MAX, 23, 1, 1, 0x4770202a]
    );
    assert!(r.read_u32(0x90000100).is_err());
    r.restore(&snap).unwrap();
    assert_eq!(run(&mut r, 1), full);
}
#[test]
#[ignore = "Arm GCC"]
fn h563_xip_disconnect() {
    let mut r = load(true);
    let l = run(&mut r, 200000);
    assert_eq!(l[1], 0xffffff);
    assert_eq!(l[7], 0);
    assert!(r.read_u32(0x90000100).is_err());
}
fn wr(m: &mut Machine, a: u64, v: u32) {
    m.write(a, v, W).unwrap();
    m.advance_to(m.position(), 4096).unwrap();
}
#[test]
fn h563_octospi_clock_and_peek() {
    let mut m = Machine::new(Target::Stm32h563zi.peripherals()).unwrap();
    m.advance_to(0, 4096).unwrap();
    wr(&mut m, X, 1);
    wr(&mut m, R + 0x94, 1 << 20);
    assert_eq!(m.peek(X, W).unwrap(), 0);
    for (o, v) in [
        (0, 1 | (1 << 28) | (1 << 17)),
        (0x40, 2),
        (0x100, 0x1000001),
        (0x110, 0x9f),
    ] {
        wr(&mut m, X + o, v);
    }
    assert_eq!(m.peek(X + 32, W).unwrap() & 34, 32);
    m.advance_to(12, 4096).unwrap();
    wr(&mut m, R + 0x94, 0);
    m.advance_to(2500, 4096).unwrap();
    wr(&mut m, R + 0x94, 1 << 20);
    assert_eq!(m.peek(X + 32, W).unwrap() & 34, 32);
    m.advance_to(2530, 4096).unwrap();
    assert_eq!(m.irq_level(78), Some(true));
    for _ in 0..3 {
        assert_eq!(m.peek(X + 0x50, Width::Byte).unwrap(), 255);
        assert_eq!(m.peek(X + 32, W).unwrap() >> 8, 3);
    }
    wr(&mut m, X + 36, 2);
    assert_eq!(m.irq_level(78), Some(false));
    wr(&mut m, R + 0x6c, 1 << 20);
    wr(&mut m, R + 0x6c, 0);
    assert_eq!(m.peek(X + 32, W).unwrap(), 0);
}
#[test]
#[ignore = "Arm GCC and unmodified CubeH5 HAL"]
fn h563_links_hal() {
    let elf = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../target/h5/links_hal/app.elf"
    ))
    .unwrap();
    let mut board = Target::Stm32h563zi.reference_board();
    let nor = expansion(false);
    board.parts.extend(nor.parts);
    board.nets.extend(nor.nets);
    let mut r = Runtime::for_target(&processors(), &elf, Target::Stm32h563zi, board).unwrap();
    let rep = r.run(
        RunBudget {
            instructions: 450000,
            positions: 450000,
            events: 150000,
        },
        &CancellationToken::default(),
    );
    let words: Vec<_> = (0..10)
        .map(|i| r.read_u32(0x20040000 + i * 4).unwrap())
        .collect();
    eprintln!("HAL links: {:x?} pc={:x} {:?}", words, r.pc(), rep.reason);
    assert_eq!(rep.reason, StopReason::Breakpoint);
    assert_eq!(words, [0, 0, 7, 0, 0xc131, 0, 0, 0, 0xef4014, 1]);
}
