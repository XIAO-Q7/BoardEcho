use super::*;
use crate::component::ResetCause;
const W: Width = Width::Word;
const R: u64 = 0x44020c00;
const I: u64 = 0x40003000;
const WW: u64 = 0x40002c00;
fn setup() -> Machine {
    let mut m = Machine::new(Target::Stm32h563zi.peripherals()).unwrap();
    at(&mut m, 0);
    m
}
fn at(m: &mut Machine, t: u64) {
    m.advance_to(t, 4096).unwrap();
    assert_eq!(m.position(), t);
}
fn wr(m: &mut Machine, a: u64, v: u32) {
    m.write(a, v, W).unwrap();
    at(m, m.position());
}
#[test]
fn crc_lanes_gate_reset() {
    let mut m = setup();
    let c = 0x40023000;
    wr(&mut m, c, 0);
    wr(&mut m, R + 0x88, 4096);
    assert_eq!(m.peek(c, W).unwrap(), u32::MAX);
    wr(&mut m, c + 20, 0x1021);
    wr(&mut m, c + 8, 9);
    for (w, data) in [
        (W, 0x31323334),
        (Width::Half, 0x3536),
        (Width::Half, 0x3738),
        (Width::Byte, 0x39),
    ] {
        m.write(c, data, w).unwrap();
        at(&mut m, 0);
    }
    assert_eq!(m.peek(c, W).unwrap(), 0x29b1);
    wr(&mut m, R + 0x60, 4096);
    wr(&mut m, R + 0x60, 0);
    assert_eq!(m.peek(c + 20, W).unwrap(), 0x04c11db7);
}
#[test]
fn wwdg_window_and_timeout() {
    for early in [true, false] {
        let mut m = setup();
        wr(&mut m, R + 0x9c, 2048);
        wr(&mut m, R + 0xf4, 1 << 23);
        wr(&mut m, WW + 4, 0x241);
        wr(&mut m, WW, 0xc2);
        if early {
            wr(&mut m, WW, 0x42);
        } else {
            at(&mut m, 4096);
            wr(&mut m, WW, 0x42);
            at(&mut m, 12287);
            assert_eq!(m.irq_level(0), Some(false));
            at(&mut m, 12288);
            assert_eq!(m.irq_level(0), Some(true));
            wr(&mut m, WW + 8, 0);
            assert_eq!(m.irq_level(0), Some(false));
            at(&mut m, 16383);
            assert_eq!(m.take_reset_request(), None);
            at(&mut m, 16384);
        }
        assert_eq!(m.take_reset_request(), Some(ResetCause::WindowWatchdog));
        m.system_reset_cause(ResetCause::WindowWatchdog);
        at(&mut m, if early { 0 } else { 16384 });
        assert_eq!(m.peek(R + 0xf4, W).unwrap() >> 28, 4);
    }
}
#[test]
fn iwdg_sync_ewi_and_timeout() {
    let mut m = setup();
    wr(&mut m, I + 8, 6);
    assert_eq!(m.peek(I + 8, W).unwrap(), 4095);
    for (o, v) in [(0, 0xcccc), (0, 0x5555), (4, 0), (8, 6), (20, 0x8003)] {
        wr(&mut m, I + o, v);
    }
    assert_eq!(m.peek(I + 12, W).unwrap() & 0x10b, 0x10b);
    // Reset HCLK is HSI/2; one 32 kHz LSI tick spans 1000 positions.
    at(&mut m, 10000);
    assert_eq!(m.peek(I + 12, W).unwrap(), 256);
    wr(&mut m, I, 0xaaaa);
    at(&mut m, 20000);
    assert_eq!(m.irq_level(35), Some(false));
    at(&mut m, 22500);
    assert_eq!(m.irq_level(35), Some(true));
    wr(&mut m, I + 20, 0xc003);
    assert_eq!(m.irq_level(35), Some(false));
    at(&mut m, 33500);
    assert_eq!(m.take_reset_request(), None);
    m.advance_to(34500, 4096).unwrap();
    assert!((34000..=34001).contains(&m.position()));
    assert_eq!(
        m.take_reset_request(),
        Some(ResetCause::IndependentWatchdog)
    );
}
#[test]
#[ignore = "CubeH5"]
fn cube_crc() {
    let mut r = fixture("CRC_UserDefinedPolynomial", "elf", true);
    advance(&mut r, 100000);
    assert_eq!(variable(&mut r, "uwCRCValue", 4), [0xef, 0, 0, 0]);
    assert_ne!(r.peek_mmio(0x42020414, W).unwrap() & 1, 0);
}
#[test]
#[ignore = "CubeH5"]
fn cube_iwdg_measure() {
    let mut r = fixture("IWDG_Reset", "elf", true);
    advance(&mut r, 600000);
    eprintln!(
        "freq={:?} tim15={:x?} sr={:x?}",
        variable(&mut r, "uwLsiFreq", 4),
        r.peek_mmio(0x4001405c, W),
        r.peek_mmio(I + 12, W)
    );
    assert_eq!(variable(&mut r, "uwCaptureNumber", 4), 2u32.to_le_bytes());
    assert_eq!(variable(&mut r, "uwLsiFreq", 4), 32000u32.to_le_bytes());
    assert_eq!(r.peek_mmio(I + 8, W).unwrap(), 1000);
}

fn probe(name: &str, count: usize) -> Vec<u32> {
    let mut r = fixture(name, "elf", false);
    let report = r.run(
        RunBudget {
            instructions: 2_000_000,
            positions: 2_000_000,
            events: 100000,
        },
        &CancellationToken::default(),
    );
    let log: Vec<_> = (0..count)
        .map(|i| r.read_u32(0x20040000 + 4 * i as u64).unwrap())
        .collect();
    eprintln!(
        "{name} pos={} pc={:x} {:?} RAM={:x?}",
        report.position,
        r.pc(),
        report.reason,
        log
    );
    assert_eq!(report.reason, StopReason::Breakpoint);
    log
}
#[test]
#[ignore = "Arm GCC"]
fn bank_h563() {
    let l = probe("bank", 19);
    // Subtract the two lengths to reject setup/IRQ cost. 384 more words.
    for (i, p) in l[..18].chunks_exact(2).enumerate() {
        let clocks = p[1] - p[0];
        let expected = if i / 3 == i % 3 { 960 } else { 1536 };
        assert!(clocks.abs_diff(expected) <= 12, "pair {i}: {clocks}");
    }
    assert_eq!(l[18], 1);
}
#[test]
#[ignore = "Arm GCC"]
fn latency_h563() {
    let l = probe("latency", 24);
    assert_eq!(&l[..13], &[1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
    assert!(l[13..17].iter().all(|&cycles| (16..=32).contains(&cycles)));
    assert!(l[17..20].windows(2).all(|p| p[0] < p[1]));
    assert_eq!(l[23], 1);
}
#[test]
#[ignore = "Arm GCC"]
fn reset_firmware() {
    let l = probe("watch", 7);
    assert_eq!(l, [0xc000000, 2, 0x44000000, 2, 0x24000000, 0, 1]);
}
#[test]
#[ignore = "Arm GCC + FreeRTOS"]
fn freertos() {
    let l = probe("rtos", 18);
    assert_eq!(&l[..4], &[1, 5, 4, 30]);
    assert_eq!(l[5], 60);
    assert_ne!(l[4], l[6]);
    assert_eq!(&l[7..12], &[1, 2, 3, 4, 5]);
    assert_eq!(&l[12..17], &[0, 2, 5, 8, 11]);
    assert_eq!(l[17], 1);
}

use crate::ip::adc::AnalogValue::Volts;
const A: u64 = 0x42028000;
const D: u64 = 0x42028400;
#[test]
fn adc_two_sar_sample_hold_and_gate() {
    let mut m = setup();
    wr(&mut m, R + 0x8c, 1025);
    wr(&mut m, A + 0x308, 3 << 16);
    for b in [A, A + 256] {
        assert_eq!(m.peek(b + 8, W).unwrap(), 1 << 29);
        wr(&mut m, b + 8, 1 << 28);
    }
    at(&mut m, 2000);
    for b in [A, A + 256] {
        wr(&mut m, b + 8, 0x90000000);
        assert_ne!(m.peek(b + 8, W).unwrap() >> 31, 0);
    }
    at(&mut m, 4000);
    for b in [A, A + 256] {
        assert_eq!(m.peek(b + 8, W).unwrap() >> 31, 0);
        wr(&mut m, b + 8, 0x10000001);
    }
    at(&mut m, 4100);
    m.schedule_voltage(4101, "gpioa.0", Volts(1.1)).unwrap();
    m.schedule_voltage(4111, "gpioa.0", Volts(2.2)).unwrap();
    wr(&mut m, A + 8, 0x10000005);
    at(&mut m, 4110);
    assert_eq!(m.peek(A, W).unwrap() & 6, 2);
    at(&mut m, 4112);
    wr(&mut m, A + 256 + 8, 0x10000005);
    at(&mut m, 4159);
    assert_eq!(m.peek(A, W).unwrap() & 4, 0);
    at(&mut m, 4160);
    assert_eq!(m.peek(A + 0x40, W).unwrap(), 1365);
    assert_ne!(m.peek(A + 0x300, W).unwrap() & 4, 0);
    assert_eq!(m.peek(A + 256, W).unwrap() & 4, 0);
    at(&mut m, 4172);
    assert_eq!(m.peek(A + 0x140, W).unwrap(), 2730);
    wr(&mut m, R + 0x64, 1024);
    wr(&mut m, R + 0x64, 0);
    assert_eq!(m.peek(A + 0x308, W).unwrap(), 0);
    assert_eq!(m.peek(A + 0x300, W).unwrap(), 0);
}
#[test]
#[ignore = "CubeH5"]
fn cube_adc_sw_dma() {
    for (v, expected) in [(1.1, 1365u16), (2.2, 2730)] {
        let mut r = fixture("ADC_SingleConversion_TriggerSW_DMA", "elf", true);
        r.peripherals_mut()
            .schedule_voltage(1, "gpioc.0", Volts(v))
            .unwrap();
        advance(&mut r, 160000);
        let data = variable(&mut r, "uhADCxConvertedData", 4);
        eprintln!(
            "adc {v} data={data:x?} cr={:x?} cfgr={:x?} ccr={:x?}",
            r.peek_mmio(A + 8, W),
            r.peek_mmio(A + 12, W),
            r.peek_mmio(A + 0x308, W)
        );
        assert_eq!(&data[..2], &expected.to_le_bytes());
    }
}
#[test]
#[ignore = "CubeH5"]
fn cube_adc_awd() {
    let mut r = fixture("ADC_AnalogWatchdog", "elf", true);
    for (t, v, status) in [(1, 1.1, 0), (170000, 2.2, 1)] {
        r.peripherals_mut()
            .schedule_voltage(t, "gpioc.0", Volts(v))
            .unwrap();
        advance(&mut r, 150000);
        assert_eq!(variable(&mut r, "ubAnalogWatchdog1Status", 1), [status]);
    }
    assert_eq!(
        variable(&mut r, "uhADCxConvertedData", 2),
        2730u16.to_le_bytes()
    );
}
fn press(r: &mut Runtime) {
    let b = r.peripherals().part_id("b1").unwrap();
    let p = r.peripherals().position();
    for (dt, on) in [(1, true), (5000, false)] {
        r.peripherals_mut()
            .schedule_part_input(p + dt, b, crate::parts::PartInput::Press(on))
            .unwrap();
    }
    advance(r, 30000);
}
#[test]
#[ignore = "CubeH5"]
fn cube_dac_simple() {
    let mut r = fixture("DAC_SimpleConversion", "elf", true);
    advance(&mut r, 100000);
    assert_eq!(r.peek_mmio(D + 0x2c, W).unwrap(), 0xff0);
    press(&mut r);
    assert_eq!(r.peek_mmio(D + 0x2c, W).unwrap(), 0x7f0);
}
#[test]
#[ignore = "CubeH5"]
fn cube_dac_waves_retained_triangle() {
    let mut r = fixture("DAC_SignalsGeneration", "elf", true);
    advance(&mut r, 100000);
    let dor = |r: &Runtime| r.peek_mmio(D + 0x2c, W).unwrap();
    let start = dor(&r);
    advance(&mut r, 2048);
    assert!(start >= 256);
    assert_eq!(dor(&r), start + 1);
    press(&mut r);
    // The Cube project gates DAC1 without asserting reset or clearing WAVE1.
    // DHR must loop exactly. DOR includes the still enabled triangle (not
    // the pure staircase advertised by the example README).
    assert_eq!((r.peek_mmio(D, W).unwrap() >> 6) & 3, 2);
    let mut holding = vec![];
    let mut codes = vec![];
    for _ in 0..13 {
        holding.push(r.peek_mmio(D + 8, W).unwrap());
        codes.push(dor(&r));
        advance(&mut r, 2048);
    }
    eprintln!(
        "wave={codes:x?} sr={:x?} cr={:x?}",
        r.peek_mmio(D + 0x34, W),
        r.peek_mmio(D, W)
    );
    let pattern = [0, 0x330, 0x660, 0x990, 0xcc0, 0xff0];
    assert!(holding.windows(6).any(|s| s == pattern));
    assert_eq!(&holding[..7], &holding[6..]);
    for i in 1..codes.len() {
        assert_eq!(
            codes[i],
            (holding[i - 1] + codes[0] - holding[5] + i as u32).min(4095)
        );
    }
    assert_eq!(r.peek_mmio(D + 0x34, W).unwrap() & 0x2000, 0);
}

#[test]
#[ignore = "Arm GCC"]
fn timed_analog_stream() {
    let l = probe("stream", 15);
    assert_eq!(
        &l[..10],
        &[16, 16, 128, 512, 1024, 1536, 2048, 2559, 3071, 3583]
    );
    assert_eq!(l[10] & 0x100, 0x100);
    assert_eq!(l[11] & 0x100, 0x100);
    assert_eq!(&l[12..], &[3584, 4095, 1]);
}
#[test]
fn adc_clock_stop_resume_and_read() {
    let mut m = setup();
    wr(&mut m, R + 0x8c, 1025);
    wr(&mut m, A + 0x308, 3 << 16);
    wr(&mut m, A + 8, 1 << 28);
    at(&mut m, 2000);
    wr(&mut m, A + 8, 0x10000001);
    at(&mut m, 2100);
    m.schedule_voltage(2101, "gpioa.0", Volts(1.1)).unwrap();
    wr(&mut m, A + 8, 0x10000005);
    at(&mut m, 2120);
    wr(&mut m, R + 0x8c, 1);
    at(&mut m, 3120);
    wr(&mut m, R + 0x8c, 1025);
    at(&mut m, 3159);
    assert_eq!(m.peek(A, W).unwrap() & 4, 0);
    at(&mut m, 3160);
    assert_eq!(m.peek(A + 0x40, W).unwrap(), 1365);
    assert_eq!(m.read(A + 0x40, W).unwrap(), 1365);
    at(&mut m, 3160);
    assert_eq!(m.peek(A + 0x300, W).unwrap() & 4, 0);
}
#[test]
fn dac_mismatched_trigger_delayed_output_underrun() {
    let mut m = setup();
    wr(&mut m, R + 0x8c, 2049);
    wr(&mut m, R + 0x9c, 16);
    let t = 0x40001000;
    wr(&mut m, t + 4, 32);
    wr(&mut m, D, 0x300b);
    wr(&mut m, D + 8, 1234);
    wr(&mut m, t + 20, 1);
    at(&mut m, 10);
    assert_eq!(m.peek(D + 44, W).unwrap(), 0);
    wr(&mut m, D, 0x3017);
    wr(&mut m, t + 20, 1);
    at(&mut m, 12);
    assert_eq!(m.peek(D + 44, W).unwrap(), 0);
    at(&mut m, 13);
    assert_eq!(m.peek(D + 44, W).unwrap(), 1234);
    wr(&mut m, t + 20, 1);
    assert_eq!(m.irq_level(38), Some(true));
    wr(&mut m, D + 52, 8192);
    assert_eq!(m.irq_level(38), Some(false));
    wr(&mut m, R + 0x64, 2048);
    wr(&mut m, R + 0x64, 0);
    at(&mut m, 25);
    assert_eq!(m.peek(D + 44, W).unwrap(), 0);
}

#[test]
fn iwdg_forces_lsi_until_reset() {
    let mut m = setup();
    wr(&mut m, I, 0xcccc);
    at(&mut m, 12000);
    wr(&mut m, R + 0xf0, 0);
    at(&mut m, 24000);
    assert_ne!(m.peek(R + 0xf0, W).unwrap() & (1 << 27), 0);
}
#[test]
fn wwdg_pause_preserves_divider() {
    let mut m = setup();
    wr(&mut m, R + 0x9c, 2048);
    wr(&mut m, WW, 0xc2);
    at(&mut m, 2048);
    wr(&mut m, R + 0x9c, 0);
    at(&mut m, 10000);
    wr(&mut m, R + 0x9c, 2048);
    at(&mut m, 12047);
    assert_eq!(m.peek(WW, W).unwrap(), 0xc2);
    at(&mut m, 12048);
    assert_eq!(m.peek(WW, W).unwrap(), 0xc1);
}
#[test]
fn adc_scan_oversampling_injected_and_irq() {
    let mut m = setup();
    wr(&mut m, R + 0x8c, 1025);
    wr(&mut m, A + 0x308, 3 << 16);
    wr(&mut m, A + 8, 1 << 28);
    at(&mut m, 2000);
    wr(&mut m, A + 8, 0x10000001);
    at(&mut m, 2100);
    m.schedule_voltage(2101, "gpioa.0", Volts(1.1)).unwrap();
    m.schedule_voltage(2101, "gpioa.1", Volts(2.2)).unwrap();
    wr(&mut m, A + 0x30, 1 | (1 << 12));
    wr(&mut m, A + 16, 1 | (1 << 5));
    wr(&mut m, A + 4, 4);
    wr(&mut m, A + 8, 0x10000005);
    at(&mut m, 2219);
    assert_eq!(m.irq_level(37), Some(false));
    at(&mut m, 2220);
    assert_eq!(m.irq_level(37), Some(true));
    assert_eq!(m.read(A + 64, W).unwrap(), 1365);
    at(&mut m, 2220);
    assert_eq!(m.irq_level(37), Some(false));
    at(&mut m, 2340);
    assert_eq!(m.read(A + 64, W).unwrap(), 2730);
    at(&mut m, 2340);
    assert_eq!(m.peek(A, W).unwrap() & 24, 8);
    wr(&mut m, A + 0x4c, 1 << 9);
    wr(&mut m, A + 4, 32);
    wr(&mut m, A + 8, 0x10000009);
    at(&mut m, 2400);
    assert_eq!(m.irq_level(37), Some(true));
    assert_eq!(m.read(A + 128, W).unwrap(), 2730);
    at(&mut m, 2400);
    assert_eq!(m.irq_level(37), Some(false));
}
