//! Test-build instrumentation; production queue timing does not include it.
use super::*;
use std::cell::Cell;
thread_local! {static WORK:Cell<[u64;82]>=const {Cell::new([0;82])};}
pub(super) fn work(which: usize) {
    WORK.with(|c| {
        let mut n = c.get();
        n[which] += 1;
        c.set(n)
    });
}

pub(super) fn crypto_work() -> [u64; 4] {
    WORK.get()[46..50].try_into().unwrap()
}

#[test]
#[ignore = "external production queue images and rev0 ROM"]
fn dormant_peripherals_never_schedule_or_sample_on_queues() {
    let rom = std::fs::read(std::env::var("S3_ROM").unwrap()).unwrap();
    let dir =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/ghidra-patched/Ghidra/Processors");
    for (queue, done, cycle) in [(1, 0x42005590, 121518287), (2, 0x42005c60, 121444984)] {
        let flash = std::fs::read(std::env::var(format!("S3_QUEUE{queue}")).unwrap()).unwrap();
        for mode in [
            ExecutionMode::Scalar,
            ExecutionMode::BoundedBatch,
            ExecutionMode::Fast,
        ] {
            let mut m = RamMachine::from_rom_media(
                &dir,
                &rom,
                flash.clone(),
                NorProfile::Ro,
                PsramProfile::None,
            )
            .unwrap();
            m.set_execution_mode(mode);
            WORK.set([0; 82]);
            let mut hit = false;
            m.run_watched(
                160_000_000,
                u64::MAX,
                true,
                &Watch::new(&[(0, done)]),
                |_, _, _| {
                    hit = true;
                    Ok(true)
                },
            )
            .unwrap();
            assert!(hit);
            assert_eq!(m.cursor().cycle, cycle);
            assert_eq!(sleep_work(), [0; 3], "queue{queue} {mode:?}");
            assert_eq!(touch_work(), [0; 5], "queue{queue} {mode:?}");
            if mode != ExecutionMode::Fast {
                continue;
            }
            assert_eq!(
            WORK.get(),
            [0; 82],
            "queue{queue}: LEDC deadline/period, PCNT listener/filter, TWAI deadline/input/drive, MCPWM0/1 deadline/elapse/drive/sample, I2S0/1 RX/TX deadlines and pad samples, ADC deadline/elapse/aperture/IRQ/service, USB deadline/frame, crypto deadline/elapse/AES pump/SHA pump, LCD/CAM and SDMMC deadlines/edges/SRAM grants/media stores/digests/edge IRQ refreshes; OTG deadlines/elapse/packets/SRAM grants/SOF/IRQ refreshes/digest"
        );
        }
    }
}

#[test]
fn clocked_pwm_static_and_capture_only_do_not_poll() {
    let mut d = devices::Devices::default();
    let clk = d.system.clk[0];
    assert!(d.write(0x600c0018, clk | 1 << 17 | 1 << 20));
    for (i, b) in mcpwm::BASE.into_iter().enumerate() {
        assert!(d.write(b + 0x4c, 2 << 6));
        assert!(d.write(b + 0xe8, 1));
        assert!(d.write(b + 0xf0, 7));
        assert!(d.write(0x60009004 + 4 * (36 + i as u64), 0x1200));
        assert!(d.write(0x60004154 + 4 * (166 + 9 * i as u64), 128 + 36 + i as u32));
        assert!(d.drive_pad(36 + i, crate::fabric::digital::Drive::Low));
    }
    WORK.set([0; 82]);
    for _ in 0..100_000 {
        d.advance_quiet([false; 2], 1);
    }
    assert_eq!(WORK.get(), [0; 82]);
    for (i, b) in mcpwm::BASE.into_iter().enumerate() {
        assert!(d.drive_pad(36 + i, crate::fabric::digital::Drive::High));
        assert_eq!(d.peek(b + 0xfc), Some(50_000));
        assert!(d.write(b + 8, 10));
    }
    d.advance_quiet([false; 2], 2);
    assert!(WORK.get()[7..15].iter().all(|n| *n > 0));
}

#[test]
fn clocked_audio_slave_without_bck_has_no_timed_work_or_pad_polling() {
    let mut d = devices::Devices::default();
    let clk = d.system.clk[0];
    assert!(d.write(0x600c0018, clk | 0x200010));
    let b = i2s::BASE[1];
    for (offset, value) in [
        (0x34, 1 << 29),
        (0x30, 1 << 26 | 4),
        (0x50, 1 << 16 | 3),
        (0x60, 0),
        (0x20, 0x89608 | 256),
    ] {
        assert!(d.write(b + offset, value));
    }
    d.advance_quiet([false; 2], 10);
    assert!(d.write(b + 0x20, 0x8960c));
    WORK.set([0; 82]);
    for _ in 0..100_000 {
        d.advance_quiet([false; 2], 1);
    }
    assert_eq!(&WORK.get()[15..39], &[0; 24]);
    assert!(d.write(0x60004154 + 31 * 4, 0xb8));
    assert!(WORK.get()[15 + 12 + 5] > 0);
}

pub(super) fn lcd_work() -> [u64; 5] {
    WORK.get()[52..57].try_into().unwrap()
}

pub(super) fn sd_work() -> [u64; 6] {
    WORK.get()[57..63].try_into().unwrap()
}

#[test]
fn powered_otg_with_default_phy_owner_does_no_timed_work() {
    let mut d = devices::Devices::default();
    assert!(d.system.clocked(23));
    assert_ne!(d.rtc.read(0x120), Some(0x180000));
    WORK.set([0; 82]);
    for _ in 0..100_000 {
        d.advance_quiet([false; 2], 1)
    }
    assert_eq!(otg_work(), [0; 7]);
}
pub(super) fn otg_work() -> [u64; 7] {
    WORK.get()[63..70].try_into().unwrap()
}

pub(super) fn touch_work() -> [u64; 5] {
    WORK.get()[74..79].try_into().unwrap()
}

pub(super) fn sleep_work() -> [u64; 3] {
    WORK.get()[79..].try_into().unwrap()
}
