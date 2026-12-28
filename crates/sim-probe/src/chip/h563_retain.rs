use super::*;
const W: Width = Width::Word;
const F: u64 = 0x40022000;
const R: u64 = 0x44020c00;
fn setup() -> Machine {
    let mut m = Machine::new(Target::Stm32h563zi.peripherals()).unwrap();
    m.advance_to(0, 4096).unwrap();
    m
}
fn wr(m: &mut Machine, a: u64, v: u32) {
    m.write(a, v, W).unwrap();
    m.advance_to(m.position(), 4096).unwrap();
}
fn unlock(m: &mut Machine) {
    wr(m, F + 4, 0x45670123);
    wr(m, F + 4, 0xcdef89ab);
}
#[test]
fn flash_deadline() {
    let mut m = setup();
    unlock(&mut m);
    assert_eq!(m.peek(F + 40, W).unwrap(), 0);
    wr(&mut m, F + 40, 0x10024);
    assert_eq!(m.peek(F + 32, W).unwrap(), 1);
    let t = m.earliest_deadline().unwrap();
    assert!(t > 1);
    m.advance_to(t - 1, 4096).unwrap();
    assert!(m.take_flash_operations().is_empty());
    m.advance_to(t, 4096).unwrap();
    assert_eq!(m.irq_level(6), Some(true));
    assert_eq!(m.peek(F + 32, W).unwrap(), 65536);
    assert_eq!(
        m.take_flash_operations()[0].1,
        crate::ip::flash_f4::FlashOperation::Fill {
            address: 0x08000000,
            length: 8192,
            value: 255
        }
    );
    wr(&mut m, F + 48, 65536);
    assert_eq!(m.irq_level(6), Some(false));
}
#[test]
#[ignore = "Arm GCC"]
fn retain_cpu() {
    let mut r = fixture("retain", "elf", false);
    let rep = r.run(
        RunBudget {
            instructions: 200000,
            positions: 5_000_000,
            events: 10000,
        },
        &CancellationToken::default(),
    );
    let l: Vec<_> = (0..10)
        .map(|i| r.read_u32(0x20040000 + i * 4).unwrap())
        .collect();
    eprintln!(
        "{:?} pos={} pc={:x} log={l:x?}",
        rep.reason,
        rep.position,
        r.pc()
    );
    assert_eq!(rep.reason, StopReason::Breakpoint);
    assert_eq!(l, [1, 65536, 2, 2, 1, 789, 0x4770202a, 1, 42, 1]);
    let data = r.committed_flash().unwrap().unwrap();
    assert_eq!(&data[data.len() - 4..], &789u32.to_le_bytes());
}
#[test]
#[ignore = "CubeH5"]
fn cube_flash_start() {
    let mut r = fixture("FLASH_EraseProgram", "elf", true);
    advance(&mut r, 150000);
    eprintln!(
        "flash nscr={:x?} nssr={:x?}",
        r.peek_mmio(F + 40, W),
        r.peek_mmio(F + 32, W)
    );
    assert_eq!(r.peek_mmio(F + 32, W).unwrap() & 1, 1);
    assert_eq!(r.peek_mmio(F + 40, W).unwrap() & 0x1fc7, 3 << 6 | 4);
}

const RTC: u64 = 0x44007800;
const PWR: u64 = 0x44020800;
#[test]
fn rtc_alarm_and_tamp() {
    let mut m = setup();
    wr(&mut m, R + 0xa8, 1 << 21);
    wr(&mut m, PWR + 0x24, 1);
    wr(&mut m, R + 0xf0, 1 << 26 | 0x8200);
    m.advance_to(10000, 4096).unwrap();
    for (o, v) in [(0x24, 0xca), (0x24, 0x53), (12, 128)] {
        wr(&mut m, RTC + o, v);
    }
    m.advance_to(16000, 4096).unwrap();
    assert_ne!(m.peek(RTC + 12, W).unwrap() & 64, 0);
    for (o, v) in [
        (0, 0x235959),
        (4, 0x244228),
        (16, 255),
        (12, 0),
        (0x40, 0x80808000),
        (0x18, 0x1120),
    ] {
        wr(&mut m, RTC + o, v);
    }
    // Four restart cycles plus 256 calendar ticks at HCLK/LSI=1000.
    m.advance_to(275999, 4096).unwrap();
    assert_eq!(m.irq_level(2), Some(false));
    m.advance_to(276001, 4096).unwrap();
    assert_eq!(m.irq_level(2), Some(true));
    assert_eq!(m.peek(RTC + 4, W).unwrap() & 255, 0x29);
    wr(&mut m, RTC + 0x5c, 1);
    assert_eq!(m.irq_level(2), Some(false));
}
#[test]
fn lp_pwm() {
    use crate::fabric::digital::Level;
    let mut m = setup();
    let t = 0x44004400;
    wr(&mut m, R + 0x8c, 2);
    wr(&mut m, R + 0xa8, 1 << 11);
    wr(&mut m, 0x42020420, 5 << 8);
    wr(&mut m, 0x42020400, 0xffff_ffef);
    for (o, v) in [(16, 1), (20, 49), (24, 99), (44, 2), (16, 5)] {
        wr(&mut m, t + o, v);
    }
    let pin = "gpiob.2";
    for (time, level) in [
        (1, Level::Low),
        (50, Level::High),
        (100, Level::Low),
        (150, Level::High),
        (200, Level::Low),
    ] {
        m.advance_to(time, 4096).unwrap();
        assert_eq!(m.pin_level(pin).unwrap(), level);
    }
}
#[test]
#[ignore = "Arm GCC"]
fn sleep_wake() {
    let mut r = fixture("wake", "elf", false);
    let rep = r.run(
        RunBudget {
            instructions: 50000,
            positions: 500000,
            events: 10000,
        },
        &CancellationToken::default(),
    );
    let l: Vec<_> = (0..7)
        .map(|i| r.read_u32(0x20040000 + i * 4).unwrap())
        .collect();
    eprintln!(
        "wake {:?} pos={} pc={:x} log={l:x?}",
        rep.reason,
        rep.position,
        r.pc()
    );
    assert_eq!(rep.reason, StopReason::Breakpoint);
    assert_eq!(l[0], 2);
    assert_eq!(l[1], 4);
    assert_ne!(l[2] & 2, 0);
    assert_eq!(l[3..], [0x13572468, 0x13572468, 0, 1]);
}
fn button(r: &mut Runtime) {
    let b = r.peripherals().part_id("b1").unwrap();
    let p = r.peripherals().position();
    for (dt, on) in [(1, true), (10000, false)] {
        r.peripherals_mut()
            .schedule_part_input(p + dt, b, crate::parts::PartInput::Press(on))
            .unwrap();
    }
}
#[test]
#[ignore = "CubeH5"]
fn cube_rtc_lsi() {
    let mut r = fixture("RTC_LSI", "elf", true);
    advance(&mut r, 220000);
    eprintln!(
        "bkp={:x?} ctl={:x?} bd={:x?}",
        r.peek_mmio(RTC + 0x504, W),
        r.peek_mmio(RTC + 24, W),
        r.peek_mmio(R + 240, W)
    );
    assert_eq!(r.peek_mmio(RTC + 0x504, W).unwrap(), 0x32f2);
    button(&mut r);
    advance(&mut r, 400000);
    assert_eq!(variable(&mut r, "uwLsiFreq", 4), 32000u32.to_le_bytes());
}

#[test]
fn rtc_alarm_views_preserve_mask_and_protection() {
    let mut m = setup();
    wr(&mut m, R + 0xa8, 1 << 21);
    wr(&mut m, PWR + 0x24, 1);
    wr(&mut m, RTC + 0x44, 0x03000011);
    wr(&mut m, RTC + 0x70, 0x1234);
    assert_eq!(m.peek(RTC + 0x44, W).unwrap(), 0x03001234);
    wr(&mut m, RTC + 0x18, 0x1100 | 0x20);
    assert_eq!(m.peek(RTC + 0x18, W).unwrap() & 0x1120, 0x1100);
    wr(&mut m, RTC + 0x70, 0x4321);
    wr(&mut m, RTC + 0x4c, 0x35);
    assert_eq!(m.peek(RTC + 0x44, W).unwrap(), 0x03001234);
    assert_eq!(m.peek(RTC + 0x74, W).unwrap(), 0x35);
    wr(&mut m, PWR + 0x24, 0);
    wr(&mut m, RTC + 0x74, 0x12);
    assert_eq!(m.peek(RTC + 0x74, W).unwrap(), 0x35);
}
#[test]
#[ignore = "Arm GCC: tests/h563/rtc_access.c"]
fn rtc_rev_x_field_protection() {
    let mut r = fixture("rtc_access", "elf", false);
    advance(&mut r, 120000);
    let words: Vec<_> = (0..10)
        .map(|i| r.read_u32(0x20040000 + i * 4).unwrap())
        .collect();
    assert_eq!(
        words,
        [0x1000101, 0x33, 0x1000102, 0x44, 0x1234, 0x7700, 0x1000101, 0, 0x1000101, 1]
    );
}
#[test]
#[ignore = "CubeH5"]
fn cube_alarm_rev_x() {
    let mut r = fixture("RTC_Alarm", "elf", true);
    advance(&mut r, 800000);
    eprintln!(
        "alarm tr={:x?} alarm={:x?} cr={:x?}",
        r.peek_mmio(RTC, W),
        r.peek_mmio(RTC + 0x40, W),
        r.peek_mmio(RTC + 24, W)
    );
    // Verified after HAL_RTC_SetAlarm_IT on Rev X. Exercise the actual
    // register writes; do not infer success from the display loop alone.
    assert_eq!(variable(&mut r, "RTCStatus", 4), 1u32.to_le_bytes());
    assert_eq!(r.peek_mmio(RTC, W).unwrap(), 0x022000);
    assert_eq!(r.peek_mmio(RTC + 0x40, W).unwrap(), 0x41022030);
    assert_eq!(r.peek_mmio(RTC + 0x44, W).unwrap(), 0x56);
    assert_eq!(r.peek_mmio(RTC + 24, W).unwrap() & 0x1100, 0x1100);
}
#[test]
fn extended_lptim_request() {
    let mut m = setup();
    wr(&mut m, R + 0x88, 1);
    wr(&mut m, 0x40020094, 135);
    assert_eq!(m.peek(0x40020094, W).unwrap(), 135);
}
#[test]
fn flash_rejection_and_abort() {
    let mut m = setup();
    let id = m.component_id("flash").unwrap();
    wr(&mut m, F + 4, 0);
    unlock(&mut m);
    assert_eq!(m.peek(F + 40, W).unwrap(), 1);
    m.system_reset();
    m.advance_to(0, 4096).unwrap();
    unlock(&mut m);
    wr(&mut m, F + 40, 2);
    for _ in 0..2 {
        m.program_flash(id, 0x8100000, &[0; 4], &[255; 4]).unwrap();
    }
    assert_eq!(m.peek(F + 32, W).unwrap(), 1 << 19);
    wr(&mut m, F + 48, 1 << 19);
    wr(&mut m, F + 40, 0x80000024);
    assert_eq!(m.peek(F + 32, W).unwrap(), 1);
    m.system_reset();
    m.advance_to(500000, 4096).unwrap();
    assert!(m.take_flash_operations().is_empty());
    assert_eq!(m.peek(F + 40, W).unwrap(), 1);
}
const CAN: u64 = 0x4000a400;
const RNG: u64 = 0x420c0800;
const C: u64 = 0x40023800;
const FM: u64 = 0x40023c00;
fn reference(r: &Runtime, name: &str, n: usize) -> Vec<u8> {
    let start = (r.symbols().address_of(name).unwrap() - 0x08000000) as usize;
    r.flash_bytes().unwrap()[start..start + n].to_vec()
}
#[test]
fn separate_message_ram() {
    let mut m = setup();
    wr(&mut m, R + 0xa0, 512);
    for (a, x) in [
        (CAN + 0x800, 42),
        (CAN + 0xb4c, 123),
        (CAN + 0xb50, 456),
        (CAN + 0xe9c, 789),
    ] {
        wr(&mut m, a, x);
    }
    for (a, x) in [
        (CAN + 0x800, 42),
        (CAN + 0xb4c, 123),
        (CAN + 0xb50, 456),
        (CAN + 0xe9c, 789),
    ] {
        assert_eq!(m.peek(a, W).unwrap(), x);
    }
}
#[test]
#[ignore = "CubeH5"]
fn cube_fdcan_strict_gate() {
    // Explicit counterfactual: block live gates to check clock dependence.
    let mut r = super::serial::configured_board("FDCAN_Loopback", &[], false);
    advance(&mut r, 250000);
    assert_eq!(r.peek_mmio(R + 0xe8, W).unwrap() >> 8 & 3, 1);
    assert_eq!(r.peek_mmio(R + 0x28, W).unwrap() & (1 << 17), 0);
    assert_eq!(r.peek_mmio(CAN + 0xd4, W).unwrap(), 0);
    assert_eq!(variable(&mut r, "rxData", 12), [0; 12]);
}
#[test]
#[ignore = "CubeH5"]
fn cube_fdcan_rev_x() {
    let mut r = fixture("FDCAN_Loopback", "elf", true);
    advance(&mut r, 450000);
    eprintln!(
        "can cccr={:x?} txbto={:x?} pll={:x?} mux={:x?} rx={:x?}",
        r.peek_mmio(CAN + 24, W),
        r.peek_mmio(CAN + 0xd4, W),
        r.peek_mmio(R + 0x28, W),
        r.peek_mmio(R + 0xe8, W),
        variable(&mut r, "rxData", 12)
    );
    assert_eq!(r.peek_mmio(R + 0x28, W).unwrap(), 0x30417);
    assert_eq!(r.peek_mmio(CAN + 0xd4, W).unwrap() & 7, 7);
    assert_eq!(variable(&mut r, "rxData", 12), [255, 0].repeat(6));
    assert_eq!(r.peek_mmio(0x42020414, W).unwrap() & 1, 1);
}
#[test]
fn rng_read_vs_peek() {
    let mut m = setup();
    wr(&mut m, R + 140, 1 << 18);
    wr(&mut m, RNG, 12);
    m.advance_to(256, 4096).unwrap();
    assert_eq!(m.peek(RNG + 4, W).unwrap() & 1, 0);
    wr(&mut m, R, 1 | 4096);
    // Reset CLKDIV=7. Allow HSI48 to settle, then 40 * 128 kernel clocks.
    m.advance_to(7338, 4096).unwrap();
    assert_eq!(m.irq_level(114), Some(false));
    m.advance_to(7339, 4096).unwrap();
    assert_eq!(m.irq_level(114), Some(true));
    let word = m.peek(RNG + 8, W).unwrap();
    assert_ne!(word, 0);
    assert_eq!(m.peek(RNG + 8, W).unwrap(), word);
    assert_eq!(m.read(RNG + 8, W).unwrap(), word);
    assert_eq!(m.peek(RNG + 4, W).unwrap() & 1, 0);
    m.advance_to(15000, 4096).unwrap();
    assert_ne!(m.peek(RNG + 8, W).unwrap(), word);
}
#[test]
#[ignore = "CubeH5"]
fn cube_rng() {
    let mut r = fixture("RNG_MultiRNG", "elf", true);
    advance(&mut r, 120000);
    button(&mut r);
    advance(&mut r, 120000);
    let data = variable(&mut r, "aRandom32bit", 32);
    eprintln!("rng={data:x?} cr={:x?}", r.peek_mmio(RNG, W));
    assert!(data.chunks_exact(4).all(|w| w != [0; 4]));
    assert_ne!(&data[..4], &data[4..8]);
}
#[test]
fn math_deadlines() {
    let mut m = setup();
    wr(&mut m, R + 0x88, 0xc000);
    wr(&mut m, C, 0x10061);
    wr(&mut m, C + 4, 0x40000000);
    m.advance_to(5, 4096).unwrap();
    assert_eq!(m.peek(C, W).unwrap() >> 31, 0);
    m.advance_to(6, 4096).unwrap();
    assert_eq!(m.irq_level(111), Some(true));
    let x = m.peek(C + 8, W).unwrap();
    assert!(x.abs_diff(0x7fffffff) < 4096);
    assert_eq!(m.read(C + 8, W).unwrap(), x);
    assert_eq!(m.irq_level(111), Some(false));
    assert_eq!(m.peek(FM + 20, W).unwrap(), 1);
}
#[test]
#[ignore = "CubeH5"]
fn cube_sine() {
    let mut r = fixture("CORDIC_Sin_DMA", "elf", true);
    advance(&mut r, 200000);
    let values = variable(&mut r, "aCalculatedSin", 256);
    let ref_data = reference(&r, "aRefSin", 256);
    // The Cube table encodes both peaks as 0x80000000. Check its
    // 32-bit residual AND the sign against an independent saturated sine.
    let angles = variable(&mut r, "aAngles", 256);
    let q = |w: &[u8]| i32::from_le_bytes(w.try_into().unwrap());
    let mut max = 0;
    let mut absolute = 0;
    for ((angle, result), reference) in angles
        .chunks_exact(4)
        .zip(values.chunks_exact(4))
        .zip(ref_data.chunks_exact(4))
    {
        let scale = 2147483648.;
        let expected =
            ((f64::from(q(angle)) * std::f64::consts::PI / scale).sin() * scale).round() as i32;
        absolute = absolute.max(q(result).abs_diff(expected));
        max = max.max(q(result).wrapping_sub(q(reference)).unsigned_abs());
    }
    eprintln!(
        "sine max={max} absolute={absolute} csr={:x?}",
        r.peek_mmio(C, W)
    );
    assert!(max <= 4096 && absolute <= 4096);
    assert_eq!(r.peek_mmio(0x42020414, W).unwrap() & 1, 1);
}
#[test]
#[ignore = "CubeH5"]
fn cube_iir() {
    let mut r = fixture("FMAC_IIR_PollingToDMA", "elf", true);
    advance(&mut r, 240000);
    let values = variable(&mut r, "aCalculatedFilteredData", 230);
    eprintln!(
        "iir={:x?} param={:x?} sr={:x?}",
        &values[..12],
        r.peek_mmio(FM + 12, W),
        r.peek_mmio(FM + 20, W)
    );
    assert_eq!(variable(&mut r, "ErrorCount", 4), [0; 4]);
    for name in ["HalfOutputDataReadyCallback", "OutputDataReadyCallback"] {
        assert_eq!(variable(&mut r, name, 4), 1u32.to_le_bytes());
    }
    assert_eq!(values, reference(&r, "aRefFilteredData", 230));
    assert_eq!(r.peek_mmio(0x42020414, W).unwrap() & 1, 1);
}

#[test]
fn can_internal_loopback_both_instances() {
    let mut m = setup();
    wr(&mut m, R + 0xa0, 512);
    wr(&mut m, R, 0x50001);
    m.advance_to(2000, 4096).unwrap();
    for (ctl, ram, irq, data) in [
        (CAN, CAN + 0x800, 39, 0x04030201),
        (CAN + 1024, CAN + 0xb50, 109, 0x88776655),
    ] {
        for (o, v) in [
            (0x18, 3),
            (0x18, 0xa3),
            (0x10, 16),
            (0x54, 1),
            (0x5c, 1),
            (0x18, 0),
        ] {
            wr(&mut m, ctl + o, v);
        }
        wr(&mut m, ram + 0x278, 0x123 << 18);
        wr(&mut m, ram + 0x27c, 4 << 16);
        wr(&mut m, ram + 0x280, data);
        wr(&mut m, ctl + 0xcc, 1);
        assert_eq!(m.peek(ctl + 0x90, W).unwrap() & 127, 0);
        let t = m
            .next_deadline(
                m.component_id(if ctl == CAN { "fdcan1" } else { "fdcan2" })
                    .unwrap(),
            )
            .unwrap()
            .unwrap();
        m.advance_to(t - 1, 4096).unwrap();
        assert_eq!(m.irq_level(irq), Some(false));
        m.advance_to(t, 4096).unwrap();
        assert_eq!(m.irq_level(irq), Some(true));
        assert_eq!(m.peek(ram + 0xb8, W).unwrap(), data);
        assert_eq!(m.peek(ctl + 0x90, W).unwrap() & 127, 1);
        wr(&mut m, ctl + 0x94, 0);
        assert_eq!(m.peek(ctl + 0x90, W).unwrap() & 127, 0);
        wr(&mut m, ctl + 0x50, 1);
        assert_eq!(m.irq_level(irq), Some(false));
    }
}
#[test]
fn gated_fir_and_reset() {
    let mut m = setup();
    wr(&mut m, R + 0x88, 32768);
    // Two-tap moving average, three samples. The output queue is non-destructive on peek.
    for (o, v) in [
        (0, 0x400),
        (4, 0x204),
        (8, 0x206),
        (12, 0x82000002),
        (24, 16384),
        (24, 16384),
        (16, 1),
        (12, 0x88000002),
        (24, 100),
        (24, 200),
        (24, 300),
    ] {
        wr(&mut m, FM + o, v);
    }
    m.advance_to(2, 4096).unwrap();
    wr(&mut m, R + 0x88, 0);
    m.advance_to(102, 4096).unwrap();
    wr(&mut m, R + 0x88, 32768);
    assert_eq!(m.peek(FM + 20, W).unwrap() & 1, 1);
    m.advance_to(103, 4096).unwrap();
    assert_eq!(m.peek(FM + 28, W).unwrap(), 150);
    assert_eq!(m.irq_level(112), Some(true));
    assert_eq!(m.read(FM + 28, W).unwrap(), 150);
    assert_eq!(m.irq_level(112), Some(false));
    wr(&mut m, R + 0x60, 32768);
    wr(&mut m, R + 0x60, 0);
    m.advance_to(200, 4096).unwrap();
    assert_eq!(m.peek(FM + 20, W).unwrap(), 1);
}
#[test]
fn protected_backup_reset() {
    let mut m = setup();
    wr(&mut m, R + 0xa8, 1 << 21);
    wr(&mut m, PWR + 0x24, 1);
    wr(&mut m, RTC + 0x504, 123);
    wr(&mut m, PWR + 0x24, 0);
    wr(&mut m, R + 240, 1 << 16);
    wr(&mut m, R + 240, 0);
    assert_eq!(m.peek(RTC + 0x504, W).unwrap(), 123);
}
