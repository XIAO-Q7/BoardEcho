use crate::{
    chip::Target,
    component::Width,
    core::{tests::processors, ImagePlacement},
    harness::TargetPreset,
    runtime::{CancellationToken, RunBudget, Runtime, StopReason},
    Machine,
};

fn fixture(case: &str, ext: &str, board: bool) -> Runtime {
    let file = format!(
        "{}/../../target/h5/{case}/app.{ext}",
        env!("CARGO_MANIFEST_DIR")
    );
    let image = std::fs::read(file).expect("run python3 tests/h563/build.py first");
    TargetPreset::Stm32h563zi
        .build_runtime_at(
            &processors(),
            &image,
            None,
            board,
            ImagePlacement {
                load_addr: (ext == "bin").then_some(0x08000000),
                boot_vtor: None,
            },
        )
        .unwrap()
}

#[test]
#[ignore = "requires CubeH5 and Arm GCC; see docs/stm32h563zi.md"]
fn h563_gcc_images() {
    for ext in ["elf", "bin", "hex"] {
        let mut r = fixture("probe", ext, false);
        for addr in (0x20000000..0x20000100).step_by(4) {
            r.write_u32(addr, 0xa5a5a5a5).unwrap();
        }
        let report = r.run(
            RunBudget {
                instructions: 20000,
                positions: 20000,
                events: 10000,
            },
            &CancellationToken::default(),
        );
        eprintln!(
            "{ext}: {:?} pc={:x} pos={} hz={}",
            report.reason,
            r.pc(),
            report.position,
            report.clock_hz
        );
        assert_eq!(report.reason, StopReason::Breakpoint);
        for (i, v) in [0x543210ab, 0, 2048, 0x08000000, 42, 3]
            .into_iter()
            .enumerate()
        {
            assert_eq!(r.read_u32(0x20040000 + i as u64 * 4).unwrap(), v);
        }
        assert_eq!(report.clock_hz, 32_000_000);
    }
}

#[test]
#[ignore = "Arm GCC: tests/h563/identity.c"]
fn h563_rev_x_boot_registers() {
    let mut r = fixture("identity", "elf", false);
    for boot in 0..2 {
        if boot != 0 {
            r.system_reset().unwrap();
        }
        for i in 0..16 {
            r.write_u32(0x20040000 + i * 4, u32::MAX).unwrap();
        }
        advance(&mut r, 112000);
        let mut log: Vec<_> = (0..16)
            .map(|i| r.read_u32(0x20040000 + i * 4).unwrap())
            .collect();
        // HSEBYP and HSEEXT can survive a warm reset. Compare the reset
        // oscillator and divider here, not the prior board's bypass wiring.
        log[0] &= !0x140000;
        assert_eq!(
            log,
            [
                0x2b, 0, 0x13, 0x410fd214, 0x10076484, 0x40800, 0x800, 4, 0x001003e8, 0x10110021,
                0x11000011, 0x40, 0x30, 0x200, 0x563ca11b, 3,
            ]
        );
    }
}

#[test]
fn h563_clocks_gpio_and_reset() {
    let mut m = Machine::new(Target::Stm32h563zi.peripherals()).unwrap();
    let w = Width::Word;
    let r = 0x44020c00;
    let b = 0x42020400;
    m.advance_to(0, 4096).unwrap();
    assert_eq!(m.peek(r, w).unwrap(), 0x2b);
    assert_eq!(m.clock_hz(), 32_000_000);
    assert!(m.pin_id("gpiob.11").is_err());
    assert!(m.pin_id("gpioe.1").is_err());
    assert!(m.pin_id("gpioh.1").is_ok());
    m.write(b, 1, w).unwrap();
    m.write(r + 0x8c, 2, w).unwrap();
    m.advance_to(0, 4096).unwrap();
    assert_ne!(m.peek(b, w).unwrap(), 1);
    m.write(b, 1, w).unwrap();
    m.advance_to(0, 4096).unwrap();
    m.write(b + 0x18, 1, w).unwrap();
    m.advance_to(0, 4096).unwrap();
    assert_eq!(m.peek(b + 0x14, w).unwrap(), 1);
    m.write(r + 0x64, 2, w).unwrap();
    m.advance_to(0, 4096).unwrap();
    m.write(r + 0x64, 0, w).unwrap();
    m.advance_to(0, 4096).unwrap();
    assert_eq!(m.peek(b + 0x14, w).unwrap(), 0);
    // Request PLL1 before its input is enabled. No finite wait makes it ready.
    for (off, v) in [
        (0x28, 0x10407),
        (0x34, 249 | (1 << 9)),
        (0x1c, 3),
        (0, 0x01000001),
    ] {
        m.write(r + off, v, w).unwrap();
        m.advance_to(0, 4096).unwrap();
    }
    m.advance_to(10000, 4096).unwrap();
    assert_eq!(m.peek(r, w).unwrap() & (1 << 25), 0);
    assert_eq!(m.peek(r + 0x1c, w).unwrap() & 0x38, 0);
    m.write(r, 0x01150001, w).unwrap();
    m.advance_to(10000, 4096).unwrap();
    assert_eq!(m.peek(r, w).unwrap() & 0x02020000, 0);
    m.advance_to(12879, 4096).unwrap();
    assert_eq!(m.clock_hz(), 64_000_000);
    m.advance_to(15000, 4096).unwrap();
    assert_eq!(m.clock_hz(), 250_000_000);
    let cfgr = m.peek(r + 0x28, w).unwrap();
    for bits in [u32::MAX, 0] {
        m.write(r + 0x28, bits, w).unwrap();
        m.advance_to(15000, 4096).unwrap();
        m.write(r + 0x34, bits, w).unwrap();
        m.advance_to(15000, 4096).unwrap();
        assert_eq!(m.peek(r + 0x28, w).unwrap(), cfgr | (1 << 17));
        assert_eq!(m.peek(r + 0x34, w).unwrap(), 249 | (1 << 9));
        assert_eq!(m.clock_hz(), 250_000_000);
    }
    m.write(r + 0x20, 0x548, w).unwrap();
    m.advance_to(15000, 4096).unwrap();
    assert_eq!(m.clock_hz(), 125_000_000);
    m.system_reset();
    m.advance_to(15000, 4096).unwrap();
    assert_eq!(m.peek(r, w).unwrap(), 0x14002b);
    assert_eq!(m.clock_hz(), 32_000_000);
}

#[test]
fn h563_power_status_is_timed_and_read_only() {
    let mut m = Machine::new(Target::Stm32h563zi.peripherals()).unwrap();
    m.advance_to(0, 4096).unwrap();
    let p = 0x44020800;
    let w = Width::Word;
    assert_eq!(m.peek(0x40022000, w).unwrap(), 0x13);
    m.write(p + 0x10, 0x30, w).unwrap();
    m.advance_to(0, 4096).unwrap();
    m.write(p + 0x14, u32::MAX, w).unwrap();
    m.advance_to(1, 4096).unwrap();
    for _ in 0..4 {
        assert_eq!(m.peek(p + 0x14, w).unwrap() & 0x2008, 0);
    }
    m.advance_to(2000, 4096).unwrap();
    assert_eq!(m.peek(p + 0x14, w).unwrap(), 0xe008);
    m.write(p + 0x10, 0, w).unwrap();
    m.advance_to(2000, 4096).unwrap();
    m.system_reset();
    m.advance_to(5000, 4096).unwrap();
    assert_eq!(m.peek(p + 0x14, w).unwrap(), 8);
}
fn advance(r: &mut Runtime, n: u64) {
    let report = r.run(
        RunBudget {
            instructions: n,
            positions: n,
            events: 100000,
        },
        &CancellationToken::default(),
    );
    eprintln!(
        "{:?} pc={:08x} pos={} hz={} model_s={} host={:?} cr={:x?} cfgr={:x?} warning={}",
        report.reason,
        r.pc(),
        report.position,
        report.clock_hz,
        report.simulated_seconds(),
        report.wall_elapsed,
        r.peek_mmio(0x44020c00, Width::Word),
        r.peek_mmio(0x44020c1c, Width::Word),
        report.soft_warning_records
    );
    assert!(matches!(
        report.reason,
        StopReason::LogicalBudget | StopReason::InstructionBudget
    ));
}
#[test]
#[ignore = "requires CubeH5 and Arm GCC"]
fn h563_cube_exti() {
    use crate::{fabric::digital::Level, parts::PartInput};
    let mut r = fixture("GPIO_EXTI", "elf", true);
    advance(&mut r, 50000);
    assert_eq!(r.peripherals().clock_hz(), 250_000_000);
    assert_eq!(r.peek_mmio(0x40022000, Width::Word).unwrap() & 15, 5);
    assert_eq!(r.peek_mmio(0x40030400, Width::Word).unwrap() & 1, 1);
    assert_eq!(r.pin_level("gpiob.0").unwrap(), Level::Low);
    let b = r.peripherals().part_id("b1").unwrap();
    for (press, led) in [
        (true, Level::Low),
        (false, Level::High),
        (true, Level::High),
        (false, Level::Low),
    ] {
        let at = r.peripherals().position() + 1;
        r.peripherals_mut()
            .schedule_part_input(at, b, PartInput::Press(press))
            .unwrap();
        advance(&mut r, 5000);
        assert_eq!(r.pin_level("gpiob.0").unwrap(), led);
        assert_eq!(r.peek_mmio(0x44022010, Width::Word).unwrap() & (1 << 13), 0);
    }
}
#[test]
#[ignore = "requires CubeH5 and Arm GCC; run release"]
fn h563_cube_toggle() {
    use crate::fabric::digital::Level;
    let mut r = fixture("GPIO_IOToggle", "elf", true);
    advance(&mut r, 50000);
    assert_eq!(r.peripherals().clock_hz(), 250_000_000);
    assert_eq!(r.pin_level("gpiob.0").unwrap(), Level::High);
    assert_eq!(r.pin_level("gpiof.4").unwrap(), Level::Low);
    advance(&mut r, 24_000_000);
    assert_eq!(r.pin_level("gpiof.4").unwrap(), Level::Low);
    advance(&mut r, 2_000_000);
    assert_eq!(r.pin_level("gpiof.4").unwrap(), Level::High);
}

#[test]
#[ignore = "requires CubeH5 and Arm GCC; run release"]
fn h563_cube_rcc() {
    use crate::parts::PartInput;
    let mut r = fixture("RCC_ClockConfig", "elf", true);
    advance(&mut r, 50000);
    let b = r.peripherals().part_id("b1").unwrap();
    let source = |r: &Runtime| r.peek_mmio(0x44020c28, Width::Word).unwrap() & 3;
    assert_eq!(source(&r), 3);
    for expected in [1, 2, 3] {
        let at = r.peripherals().position() + 1;
        r.peripherals_mut()
            .schedule_part_input(at, b, PartInput::Press(true))
            .unwrap();
        r.peripherals_mut()
            .schedule_part_input(at + 5000, b, PartInput::Press(false))
            .unwrap();
        advance(&mut r, 26_000_000);
        assert_eq!(source(&r), expected);
        assert_eq!(r.peripherals().clock_hz(), 250_000_000);
    }
}

#[test]
#[ignore = "requires CubeH5 and Arm GCC"]
fn h563_cube_dma() {
    use crate::fabric::digital::Level;
    let mut r = fixture("DMA_FLASHToRAM", "elf", true);
    advance(&mut r, 50000);
    assert_eq!(r.pin_level("gpiob.0").unwrap(), Level::High);
    assert_eq!(r.pin_level("gpiog.4").unwrap(), Level::Low);
    let events: Vec<_> = r
        .take_trace()
        .into_iter()
        .filter(|e| matches!(e.kind, crate::EventKind::Dma { success: true, .. }))
        .collect();
    // 32 words, separate read and write grants, plus any block boundary.
    assert!(events.len() >= 64, "DMA events: {}", events.len());
    assert!(events
        .windows(2)
        .all(|pair| pair[0].position < pair[1].position));
    eprintln!(
        "DMA transactions {}: {}..{}",
        events.len(),
        events[0].position,
        events.last().unwrap().position
    );
}

#[test]
fn h563_ready_irq_clears_only_written_flags() {
    let mut m = Machine::new(Target::Stm32h563zi.peripherals()).unwrap();
    let r = 0x44020c00;
    let w = Width::Word;
    m.advance_to(0, 4096).unwrap();
    m.write(r + 0x50, 0x14, w).unwrap();
    m.advance_to(0, 4096).unwrap();
    m.write(r, 0x150101, w).unwrap();
    m.advance_to(1, 4096).unwrap();
    assert_eq!(m.irq_level(9), Some(false));
    m.advance_to(5000, 4096).unwrap();
    for clear in [0, 4, 16] {
        m.write(r + 0x58, clear, Width::Byte).unwrap();
        m.advance_to(5000, 4096).unwrap();
        let expected = match clear {
            0 => 0x14,
            4 => 0x10,
            _ => 0,
        };
        for _ in 0..2 {
            assert_eq!(m.peek(r + 0x54, w).unwrap(), expected);
        }
        assert_eq!(m.irq_level(9), Some(expected != 0));
    }
}

#[test]
fn h563_dma_instances_and_clock_gates_are_independent() {
    let mut m = Machine::new(Target::Stm32h563zi.peripherals()).unwrap();
    m.advance_to(0, 4096).unwrap();
    let w = Width::Word;
    let a = 0x4002009c;
    let b = 0x4002109c;
    for (addr, v) in [
        (0x44020c88, 1),
        (a, 0x20040000),
        (b, 0x20050000),
        (0x44020c88, 3),
    ] {
        m.write(addr, v, w).unwrap();
        m.advance_to(0, 4096).unwrap();
    }
    assert_eq!(m.peek(a, w).unwrap(), 0x20040000);
    assert_eq!(m.peek(b, w).unwrap(), 0);
    m.write(b, 0x20050000, w).unwrap();
    m.advance_to(0, 4096).unwrap();
    for v in [1, 0] {
        m.write(0x44020c60, v, w).unwrap();
        m.advance_to(0, 4096).unwrap();
    }
    assert_eq!(m.peek(a, w).unwrap(), 0);
    assert_eq!(m.peek(b, w).unwrap(), 0x20050000);
}

#[test]
#[ignore = "requires CubeH5 and Arm GCC"]
fn h563_dma_cancel_and_resume() {
    compare_dma_slices("DMA_FLASHToRAM", 50000);
}
#[test]
#[ignore = "Arm GCC"]
fn h563_stream_cancel_and_resume() {
    compare_dma_slices("stream", 62000);
}
fn compare_dma_slices(case: &str, end: u64) {
    let mut r = fixture(case, "elf", true);
    let mut oracle = fixture(case, "elf", true);
    advance(&mut oracle, end);
    let mut cancelled = false;
    let mut actual = Vec::new();
    for _ in 0..10000 {
        let left = end - r.peripherals().position();
        if left == 0 {
            break;
        }
        let rep = r.run(
            RunBudget {
                instructions: 1024,
                positions: left,
                events: 1,
            },
            &CancellationToken::default(),
        );
        let e = r.take_trace();
        let transferring = e
            .iter()
            .any(|e| matches!(e.kind, crate::EventKind::Dma { .. }));
        actual.extend(e);
        if transferring && !cancelled {
            let token = CancellationToken::default();
            token.cancel();
            let stopped = r.run(
                RunBudget {
                    instructions: 100,
                    positions: 100,
                    events: 100,
                },
                &token,
            );
            assert_eq!(stopped.reason, StopReason::Cancelled);
            assert_eq!(stopped.position, rep.position);
            assert_eq!(stopped.executed, rep.executed);
            assert!(r.take_trace().is_empty());
            cancelled = true;
        }
    }
    assert!(cancelled);
    assert_eq!(r.peripherals().position(), end);
    assert_eq!(r.pc(), oracle.pc());
    assert_eq!(actual, oracle.take_trace());
    assert_eq!(
        r.read_ram_range(0x20000000, 640 * 1024).unwrap(),
        oracle.read_ram_range(0x20000000, 640 * 1024).unwrap()
    );
}

#[path = "h563_uart.rs"]
mod uart;

#[cfg(test)]
fn variable(r: &mut Runtime, name: &str, n: usize) -> Vec<u8> {
    let addr = r
        .symbols()
        .address_of(name)
        .expect("required observation symbol missing");
    r.read_ram_range(addr, n).unwrap()
}
#[test]
#[ignore = "CubeH5"]
fn h563_cube_memory_chain() {
    let mut r = fixture("DMA_LinkedList", "elf", true);
    advance(&mut r, 100000);
    for (i, words) in [(1, 8), (2, 16), (3, 24)] {
        let src = variable(&mut r, &format!("aSRC_Buffer{i}"), words * 4);
        let dst = variable(&mut r, &format!("aDST_Buffer{i}"), words * 4);
        assert!(src.iter().any(|&v| v != 0));
        assert_eq!(src, dst, "node {i}");
    }
    assert_ne!(variable(&mut r, "TransferCompleteDetected", 4), [0; 4]);
    assert_eq!(variable(&mut r, "TransferErrorDetected", 4), [0; 4]);
    let beats = r
        .take_trace()
        .into_iter()
        .filter(|e| {
            matches!(
                e.kind,
                crate::EventKind::Dma {
                    channel: 7,
                    success: true,
                    ..
                }
            )
        })
        .count();
    eprintln!("channel 7 transactions {beats}");
    assert!(beats > 96);
}

#[path = "h563_timing.rs"]
mod timing;

#[path = "h563_ether.rs"]
mod ether;
#[path = "h563_four.rs"]
mod four;
#[path = "h563_retain.rs"]
mod retain;
#[path = "h563_sense.rs"]
mod sense;
#[path = "h563_serial.rs"]
mod serial;
#[path = "h563_usb.rs"]
mod usb;
#[path = "h563_xip.rs"]
mod xip;
