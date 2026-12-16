use super::*;
const BASE: u32 = 0x08000000;
fn a(position: u64) -> Access {
    Access {
        position,
        width: Width::Word,
    }
}
fn write(f: &mut FlashU5, o: u32, v: u32) {
    f.write(o, v, a(0)).unwrap();
}
fn unlock(f: &mut FlashU5) {
    for k in [0x45670123, 0xcdef89ab] {
        write(f, 8, k);
    }
}
fn options(f: &mut FlashU5) {
    for k in [0x08192a3b, 0x4c5d6e7f] {
        write(f, 16, k);
    }
}
fn fill(offset: u32, length: u32) -> FlashOperation {
    FlashOperation::Fill {
        address: BASE + offset,
        length,
        value: 255,
    }
}
#[test]
fn key_lockouts_are_independent_and_last_until_reset() {
    let mut f = FlashU5::new(BASE);
    assert_eq!(f.peek(0x28, a(0)), Ok(LOCK | OPTLOCK));
    write(&mut f, 0x28, ERRIE | 1);
    write(&mut f, 8, 0x45670123);
    write(&mut f, 8, 0);
    unlock(&mut f);
    options(&mut f);
    assert_eq!(f.cr, LOCK | OPTLOCK);
    f.reset(10);
    unlock(&mut f);
    assert_eq!(f.cr, OPTLOCK);
    write(&mut f, 16, 42);
    options(&mut f);
    assert_eq!(f.cr, OPTLOCK);
    write(&mut f, 0x58, 1);
    assert_eq!(f.reg(0x58), WRP_RESET);
    write(&mut f, 0x28, LOCK);
    unlock(&mut f);
    assert_eq!(f.cr, OPTLOCK);
    f.reset(20);
    unlock(&mut f);
    options(&mut f);
    assert_eq!(f.cr, 0);
}
#[test]
fn flash_map_distinguishes_staging_program_and_mass_erase() {
    use crate::flash_map::Activity;
    let mut f = FlashU5::new(BASE);
    unlock(&mut f);
    write(&mut f, 0x28, 1);
    for i in 0..4 {
        f.program(BASE + 2 * BANK - PAGE + 4 * i, &[0; 4], &[255; 4], 0)
            .unwrap();
        let map = f.units((2 * BANK).into());
        assert_eq!(map[255].number, 127);
        assert_eq!(
            map[255].activity,
            Some(if i < 3 {
                Activity::Staging
            } else {
                Activity::Program
            })
        );
        assert_eq!(map.iter().filter(|u| u.activity.is_some()).count(), 1);
    }
    f.on_deadline();
    write(&mut f, 0x28, STRT | 4 | (1 << 15));
    assert!(f
        .units((2 * BANK).into())
        .iter()
        .all(|u| u.activity == Some(Activity::Erase)));
}

#[test]
fn erase_geometry_busy_retiming_and_completion_irq() {
    for (ctrl, expected) in [
        (2, vec![fill(0, PAGE)]),
        (2 | 1016 | 2048, vec![fill(2 * BANK - PAGE, PAGE)]),
        (4, vec![fill(0, BANK)]),
        (1 << 15, vec![fill(BANK, BANK)]),
        (4 | 1 << 15, vec![fill(0, BANK), fill(BANK, BANK)]),
    ] {
        let mut f = FlashU5::new(BASE);
        unlock(&mut f);
        write(&mut f, 0x28, ctrl | STRT | EOPIE);
        assert_eq!(f.take_operations(), expected);
        assert_ne!(f.reg(0x20) & 65536, 0);
        assert!(!f.irq_level());
        let initial = f.next_deadline().unwrap();
        let half = initial / 2;
        f.set_time(half, half as f64 / 16e6, 8_000_000);
        let end = f.next_deadline().unwrap();
        assert!(half < end && end < initial);
        assert_ne!(f.read(0x20, a(end - 1)).unwrap() & 65536, 0);
        f.on_deadline();
        assert_eq!(f.reg(0x20), 1);
        assert_eq!(f.cr & STRT, 0);
        assert!(f.irq_level());
        f.write(0x20, 1, a(end)).unwrap();
        assert!(!f.irq_level());
    }
}
#[test]
fn protection_uses_inclusive_page_ranges_and_preflights_mass_erase() {
    for (reg, bank) in [(0x58, 0), (0x5c, 0), (0x68, 1), (0x6c, 1)] {
        let mut f = FlashU5::new(BASE);
        unlock(&mut f);
        options(&mut f);
        write(&mut f, reg, (17 << 16) | 16);
        let protected: Vec<_> = f
            .units((2 * BANK).into())
            .into_iter()
            .filter(|u| u.protected)
            .map(|u| (u.bank, u.number))
            .collect();
        assert_eq!(protected, [(Some(bank + 1), 16), (Some(bank + 1), 17)]);
        for page in [16, 17] {
            write(&mut f, 0x28, ERRIE | STRT | 2 | (page << 3) | (bank << 11));
            assert_eq!(f.reg(0x20), 16);
            assert!(f.irq_level());
            write(&mut f, 0x20, 16);
        }
        write(&mut f, 0x28, 1);
        f.program(BASE + bank * BANK + 16 * PAGE, &[1; 4], &[255; 4], 0)
            .unwrap();
        assert_eq!(f.reg(0x20), 16);
        write(&mut f, 0x20, 16);
        write(&mut f, 0x28, STRT | 4 | 1 << 15);
        assert_eq!(f.reg(0x20), 16);
        assert!(f.take_operations().is_empty());
        write(&mut f, 0x20, 16);
        write(&mut f, 0x28, STRT | 2 | (18 << 3) | (bank << 11));
        assert_eq!(f.take_operations(), [fill(bank * BANK + 18 * PAGE, PAGE)]);
    }
}
#[test]
fn invalid_stores_cancel_partial_and_never_modify_memory() {
    let mut f = FlashU5::new(BASE);
    f.program(BASE, &[1; 4], &[255; 4], 0).unwrap();
    assert_eq!(f.sr, 128);
    unlock(&mut f);
    write(&mut f, 0x28, 1 | ERRIE);
    write(&mut f, 0x20, !0);
    for (off, size, flag) in [(4, 2, 64), (5, 4, 32), (8, 4, 128), (16, 4, 128)] {
        f.program(BASE, &[1; 4], &[255; 4], 0).unwrap();
        assert_eq!(f.reg(0x20), 1 << 17);
        f.program(BASE + off, &[1; 4][..size], &[255; 4][..size], 0)
            .unwrap();
        assert_eq!(f.reg(0x20), flag);
        assert!(f.irq_level());
        write(&mut f, 0x20, flag);
    }
    f.program(BASE, &[1; 4], &[255; 4], 0).unwrap();
    write(&mut f, 0x28, 0);
    write(&mut f, 0x28, 1);
    f.program(BASE + 4, &[1; 4], &[255; 4], 0).unwrap();
    assert_eq!(f.reg(0x20), 128);
    assert!(f.take_operations().is_empty());
}
#[test]
fn fourth_word_commits_atomically_and_checks_all_old_words() {
    for stale in [None, Some(0), Some(1), Some(2), Some(3)] {
        for value in [0, 42] {
            let mut f = FlashU5::new(BASE);
            unlock(&mut f);
            write(&mut f, 0x28, 1);
            for i in 0..4 {
                assert!(f.take_operations().is_empty());
                f.program(
                    BASE + 4 * i,
                    &[value; 4],
                    &[if stale == Some(i) { 254 } else { 255 }; 4],
                    0,
                )
                .unwrap();
            }
            if stale.is_some() && value != 0 {
                assert_eq!(f.reg(0x20), 8);
                assert!(f.take_operations().is_empty());
            } else {
                assert_eq!(
                    f.take_operations(),
                    [FlashOperation::Write {
                        address: BASE,
                        data: vec![value; 16]
                    }]
                );
                f.on_deadline();
                assert_eq!(f.reg(0x20), 0);
            }
        }
    }
}
