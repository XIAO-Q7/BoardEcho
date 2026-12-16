use super::*;
use extmem::{CTRL, D, I, TABLE};
use media::SPI1;
pub(super) fn machine(profile: PsramProfile) -> RamMachine {
    let path = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/ghidra-patched/Ghidra/Processors"
    ));
    let mut rom = vec![0; media::ROM_SIZE];
    rom[0x400..0x403].copy_from_slice(&[6, 255, 255]);
    RamMachine::from_rom_media(path, &rom, vec![0xab; 2 << 20], NorProfile::Ro, profile).unwrap()
}
fn wr(m: &RamMachine, a: u64, v: u32) {
    assert!(m.devices.borrow_mut().write(a, v), "{a:x} <- {v:x}");
}
fn spi(m: &RamMachine, off: u64, v: u32) {
    wr(m, SPI1 + off, v);
}
fn cmd(m: &RamMachine, op: u8, ph: u32, q: bool) -> bool {
    spi(m, 8, if q { 0x01000100 } else { 0 });
    spi(
        m,
        0x18,
        1 << 31 | ph << 27 | if q && ph == 9 { 1 << 15 } else { 0 },
    );
    spi(m, 0x20, 0x70000000 | u32::from(op));
    m.devices.borrow_mut().write(SPI1, 1 << 18)
}
pub(super) fn setup(m: &mut RamMachine) {
    spi(m, 0x34, 1);
    assert!(cmd(m, 0xf5, 0, true));
    spi(m, 0x28, 23);
    spi(m, 0x1c, 23 << 26);
    assert!(cmd(m, 0x9f, 10, false));
    assert_eq!(
        m.devices.borrow().peek(SPI1 + 0x58).unwrap() & 0xffffff,
        0x005d0d
    );
    assert!(cmd(m, 0x66, 0, false));
    assert!(cmd(m, 0x99, 0, false));
    assert!(cmd(m, 0x35, 0, false));
    for (a, v) in [
        (0x34, 1),
        (0x3c, 1),
        (0x40, (23 << 14) | (1 << 20) | (5 << 6) | 0x34),
        (0x48, 0x700000eb),
        (0x4c, 0x70000038),
        (0x50, 0x10001),
    ] {
        wr(m, spi0::BASE + a, v);
    }
    setup_cache(m);
}
fn setup_cache(m: &mut RamMachine) {
    wr(m, cache_sram::BASE + 0x14, 0x7f5);
    for (o, v) in [(0x148, 0xffffff), (0, 9), (4, 0), (0x60, 1), (0x64, 0)] {
        wr(m, CTRL + o, v);
    }
    for (i, p) in [0, 0, 31, 32].into_iter().enumerate() {
        wr(m, TABLE + 4 * i as u64, 0x8000 | p);
    }
    sync(m, 0);
}
fn sync(m: &mut RamMachine, core: usize) {
    m.select_bus(core);
    m.devices
        .borrow_mut()
        .sync_flash(&mut m.cores[core].cpu.mem, core)
        .unwrap();
}
pub(super) fn cpu(m: &mut RamMachine, core: usize, va: u64, b: Option<u8>) -> Option<u8> {
    sync(m, core);
    let mem = &mut m.cores[core].cpu.mem;
    if let Some(v) = b {
        mem.write_u8(va, v, perm::WRITE).ok()?;
    }
    mem.read_u8(va, perm::READ).ok()
}
pub(super) fn physical(m: &RamMachine, pa: u32, b: Option<u8>) -> u8 {
    spi(m, 4, pa);
    spi(m, 0x1c, 23 << 26 | 5);
    if let Some(v) = b {
        spi(m, 0x24, 7);
        spi(m, 0x58, v.into());
        assert!(cmd(m, 0x38, 9, true));
    }
    spi(m, 0x28, 7);
    assert!(cmd(m, 0xeb, 14, true));
    m.devices.borrow().peek(SPI1 + 0x58).unwrap() as u8
}
pub(super) fn maintain(m: &mut RamMachine, cmd: u32, addr: u64, lines: u32) {
    wr(m, CTRL + 0x2c, addr as u32);
    wr(m, CTRL + 0x30, lines);
    wr(m, CTRL + 0x28, cmd);
    assert_eq!(m.devices.borrow().peek(CTRL + 0x28), Some(cmd));
    sync(m, 0);
    assert_eq!(m.devices.borrow().peek(CTRL + 0x28), Some(8));
}
#[test]
fn chip_select_probe_and_floating_bits() {
    for attached in [false, true] {
        let m = machine(if attached {
            PsramProfile::Qspi2m
        } else {
            PsramProfile::None
        });
        spi(&m, 0x34, 0);
        assert!(!cmd(&m, 0x35, 0, false));
        spi(&m, 0x34, 2);
        spi(&m, 0x28, 7);
        assert!(cmd(&m, 0x35, 2, false));
        spi(&m, 0x34, 1);
        spi(&m, 0x1c, 23 << 26);
        spi(&m, 0x28, 23);
        if attached {
            wr(&m, 0x60009000 + 4 + 26 * 4, 1 << 12);
        }
        for _ in 0..2 {
            spi(&m, 0x58, 0xa5000000);
            assert!(cmd(&m, 0x9f, 10, false));
            assert_eq!(m.devices.borrow().peek(SPI1 + 0x58), Some(0xa5ffffff));
        }
        spi(&m, 0x28, 12);
        spi(&m, 0x58, 0);
        assert!(cmd(&m, 0x9f, 10, false));
        assert_eq!(m.devices.borrow().peek(SPI1 + 0x58), Some(0x1fff));
    }
}
#[test]
fn aliases_transport_maintenance_and_per_core_gates() {
    let mut m = machine(PsramProfile::Qspi2m);
    setup(&mut m);
    assert_eq!(physical(&m, 0, Some(0x41)), 0x41);
    for (command, pb, cached) in [(4, 0x41, 0x42), (1, 0x41, 0x41), (2, 0x42, 0x42)] {
        assert_eq!(cpu(&mut m, 0, D, Some(0x42)), Some(0x42));
        assert_eq!(cpu(&mut m, 1, D + 65536, None), Some(0x42));
        assert_eq!(cpu(&mut m, 1, D + 32, Some(0x55)), Some(0x55));
        maintain(&mut m, command, D + 65536, 1);
        assert_eq!(physical(&m, 0, None), pb);
        assert_eq!(cpu(&mut m, 1, D, None), Some(cached));
        assert_eq!(physical(&m, 32, None), 0);
        maintain(&mut m, 1, D, 1);
        assert_eq!(cpu(&mut m, 0, D, None), Some(pb));
    }
    wr(&m, CTRL + 4, 2);
    assert_eq!(cpu(&mut m, 1, D, None), None);
    assert_eq!(cpu(&mut m, 0, D, None), Some(0x42));
    wr(&m, CTRL + 4, 0);
    wr(&m, spi0::BASE + 0x48, 0);
    assert_eq!(cpu(&mut m, 0, D, None), Some(0x42));
    assert_eq!(cpu(&mut m, 0, D + 64, None), None);
    wr(&m, spi0::BASE + 0x48, 0x700000eb);
    assert_eq!(
        cpu(&mut m, 0, D + 2 * 65536 + 65535, Some(0x31)),
        Some(0x31)
    );
    assert_eq!(cpu(&mut m, 0, D + 3 * 65536, Some(0xff)), None);
    assert_eq!(cpu(&mut m, 0, I, None), None);
    physical(&m, 65536, Some(0x77));
    wr(&m, TABLE, 0x8001);
    for c in 0..2 {
        assert_eq!(cpu(&mut m, c, D, None), Some(0x77));
    }
    wr(&m, TABLE, 0);
    for c in 0..2 {
        assert_eq!(cpu(&mut m, c, D, None), Some(0xab));
    }
    assert_eq!(physical(&m, 0, None), 0x42);
    assert_eq!(physical(&m, 65536, None), 0x77);
    wr(&m, 0x60026058, 0xc0);
    assert_eq!(cpu(&mut m, 0, D + 65536, None), None);
    assert_eq!(cpu(&mut m, 0, D, None), Some(0xab));
    assert_eq!(physical(&m, 0, None), 0x42);
    wr(&m, 0x60026058, 0x06);
    assert!(!cmd(&m, 0xeb, 14, true));
    assert_eq!(cpu(&mut m, 0, D + 65536, None), Some(0x42));
}
#[test]
fn sparse_cow_reset_domains_and_pure_peek() {
    let mut m = machine(PsramProfile::Qspi2m);
    setup(&mut m);
    physical(&m, 4095, Some(0x99));
    physical(&m, 4096, Some(0x77));
    let state = |m: &RamMachine| {
        m.devices
            .borrow()
            .flash
            .as_ref()
            .unwrap()
            .psram
            .clone()
            .unwrap()
    };
    let before = state(&m);
    assert_eq!(before.pages.len() * 4096, 8192);
    for c in 0..2 {
        assert_eq!(m.peek::<1>(c, D as u32 + 4095).unwrap(), [0x99]);
    }
    assert!(*before == *state(&m));
    let saved = m.checkpoint();
    physical(&m, 4096, Some(0));
    physical(&m, 4095, Some(0));
    assert!(state(&m).pages.is_empty());
    m.restore(&saved).unwrap();
    assert_eq!(physical(&m, 4096, None), 0x77);
    for mask in [1, 2] {
        cpu(&mut m, 0, D, Some(0x42));
        m.apply_reset(reset::Reset::Cpu { mask, cause: 12 })
            .unwrap();
        assert_eq!(cpu(&mut m, usize::from(mask == 1), D, None), Some(0x42));
    }
    for r in [
        reset::Reset::Core(12),
        reset::Reset::DeepWake,
        reset::Reset::System(3),
        reset::Reset::Chip,
    ] {
        m.restore(&saved).unwrap();
        cpu(&mut m, 0, D, Some(0x42));
        m.apply_reset(r).unwrap();
        let p = state(&m);
        assert_eq!(p.byte(0), 0);
        assert_eq!(p.byte(4095), if r == reset::Reset::Chip { 0 } else { 0x99 });
        assert_eq!(p.qpi, r != reset::Reset::Chip);
        assert!(p.lines.is_empty());
        assert_eq!(m.devices.borrow().peek(TABLE), Some(0x4000));
    }
}

#[test]
fn cross_page_writeback_and_failed_dirty_eviction_are_atomic() {
    let mut m = machine(PsramProfile::Qspi2m);
    setup(&mut m);
    wr(&m, TABLE + 4, 0x8001);
    for o in [65504, 65536, 65568] {
        assert_eq!(cpu(&mut m, 0, D + o, Some(0x54)), Some(0x54));
    }
    maintain(&mut m, 2, D + 65504, 2);
    for (a, b) in [(65504, 0x54), (65536, 0x54), (65568, 0)] {
        assert_eq!(physical(&m, a, None), b);
    }
    wr(&m, spi0::BASE + 0x4c, 0x70000002);
    assert_eq!(cpu(&mut m, 1, D + 65568 - 32768, Some(0x99)), None);
    assert_eq!(physical(&m, 65568, None), 0);
    assert_eq!(cpu(&mut m, 1, D + 65568, None), Some(0x54));
    wr(&m, spi0::BASE + 0x4c, 0x70000038);
    assert_eq!(cpu(&mut m, 1, D + 65568 - 32768, Some(0x99)), Some(0x99));
    assert_eq!(physical(&m, 65568, None), 0x54);
    for off in [0x40, 0x44, 0x48, 0x50, 0x34] {
        let old = m.devices.borrow().peek(spi0::BASE + off).unwrap();
        wr(&m, spi0::BASE + off, if off == 0x44 { 1 << 13 } else { 0 });
        assert_eq!(cpu(&mut m, 1, D + 4096, None), None);
        wr(&m, spi0::BASE + off, old);
    }
    wr(&m, 0x600c0020, 2);
    wr(&m, 0x600c0020, 0);
    let d = m.devices.borrow();
    let p = d.flash.as_ref().unwrap().psram.as_ref().unwrap();
    assert!(p.qpi && p.lines.is_empty());
    assert_eq!(p.byte(65568), 0x54);
    assert_eq!(p.byte(65568 - 32768), 0);
}
#[test]
fn both_cores_vector_at_the_denied_psram_store() {
    let mut m = machine(PsramProfile::Qspi2m);
    setup(&mut m);
    let pc = I1 + 0x200;
    m.cores[0]
        .cpu
        .mem
        .write_bytes(pc.into(), &[0x29, 8], perm::NONE)
        .unwrap(); // s32i.n a2,a8,0
    wr(&m, system::BASE, 2);
    m.round().unwrap();
    let base = m.checkpoint();
    for c in 0..2 {
        for (reg, value, stat, mask) in [
            (TABLE, 0xc000, CTRL + 0xe4, 32),
            (TABLE, 0x8020, CTRL + 0xe4, 32),
            (CTRL + 4, 1 << c, CTRL + 0xf0 + 12 * c as u64, 8),
            (0x60026058, 0xc2, CTRL + 0xf0 + 12 * c as u64, 16),
            (spi0::BASE + 0x50, 0, CTRL + 0xf0 + 12 * c as u64, 16),
        ] {
            m.restore(&base).unwrap();
            wr(&m, reg, value);
            m.write_regs(c, &[("PC", pc), ("a2", 0x44332211), ("a8", D as u32)])
                .unwrap();
            m.execute_slot(c).unwrap();
            let diag = m.diagnostic().unwrap();
            assert_eq!(
                (diag.core_id, diag.pc, diag.addr, diag.cause),
                (c, pc, Some(D as u32), Cause::GuestVector(29))
            );
            assert_eq!(m.register(c, "EXCVADDR"), Some(D as u32));
            assert_eq!(m.register(c, "EXCCAUSE"), Some(29));
            let d = m.devices.borrow();
            assert_ne!(d.peek(stat).unwrap() & mask, 0);
            let f = d.flash.as_ref().unwrap();
            assert!(f.nor.state.pages.is_empty());
            let p = f.psram.as_ref().unwrap();
            assert!(p.pages.is_empty() && p.lines.is_empty());
        }
    }
}

fn oct(m: &RamMachine, op: u16, addr: u32, bits: u32) -> bool {
    let (phases, dummy, read) = match op {
        0x4040 => (14, 7, true),
        0xc0c0 => (9, 0, false),
        0 => (14, 17, true),
        0x8080 => (13, 7, false),
        _ => unreachable!(),
    };
    for (off, v) in [
        (0x34, 1),
        (8, 0x270),
        (0x3c, 2),
        (0xe0, 3),
        (4, addr),
        (0x18, 1 << 31 | phases << 27),
        (0x1c, 31 << 26 | dummy),
        (0x20, 0xf0000000 | u32::from(op)),
        (if read { 0x28 } else { 0x24 }, bits - 1),
    ] {
        spi(m, off, v);
    }
    m.devices.borrow_mut().write(SPI1, 1 << 18)
}
fn input(m: &RamMachine) -> u32 {
    m.devices.borrow().peek(SPI1 + 0x58).unwrap()
}
pub(super) fn oct_cache(m: &mut RamMachine, clock: u32) {
    spi(m, 0x58, 0x28);
    assert!(oct(m, 0xc0c0, 0, 16));
    for (off, v) in [
        (0x34, 2),
        (0x3c, 1),
        (
            0x40,
            7 << 22 | 1 << 21 | 1 << 20 | 31 << 14 | 17 << 6 | 0x39,
        ),
        (0x44, 0x7c0000),
        (0x48, 0xf0000000),
        (0x4c, 0xf0008080),
        (0x50, clock),
        (0xe4, 3),
    ] {
        wr(m, spi0::BASE + off, v);
    }
    setup_cache(m);
}
#[test]
fn octal_mode_register_pairs_and_line_isolation() {
    for profile in [
        PsramProfile::Opi8m,
        PsramProfile::Qspi2m,
        PsramProfile::None,
    ] {
        let m = machine(profile);
        for (addr, value, mask) in [(0, 0x28, 0x3f), (4, 0xa6, 0xef), (8, 0xff, 7)] {
            spi(&m, 0x58, 0xaa00 | value);
            assert!(oct(&m, 0xc0c0, addr, 16));
            spi(&m, 0x58, 0xfe000000);
            assert!(oct(&m, 0x4040, addr, 16));
            let expect = if profile.is_octal() {
                value & mask
                    | (match addr {
                        0 => 0xd,
                        4 => 5,
                        8 => 0x28,
                        _ => unreachable!(),
                    } << 8)
            } else {
                0xffff
            };
            assert_eq!(input(&m), 0xfe000000 | expect);
        }
        spi(&m, 0x58, 0);
        assert!(oct(&m, 0xc0c0, 2, 16));
        assert!(oct(&m, 0x4040, 2, 16));
        assert_eq!(
            input(&m) & 0xffff,
            if profile.is_octal() { 0x6083 } else { 0xffff }
        );
        spi(&m, 0xe0, 0);
        spi(&m, 0x1c, 23 << 26);
        spi(&m, 4, 0);
        spi(&m, 0x28, 23);
        assert!(cmd(&m, 0x9f, 10, false));
        assert_eq!(
            input(&m) & 0xffffff,
            if profile == PsramProfile::Qspi2m {
                0x005d0d
            } else {
                0xffffff
            }
        );
        assert!(cmd(&m, 0x35, 0, false));
        if profile.is_octal() {
            assert!(
                !m.devices
                    .borrow()
                    .flash
                    .as_ref()
                    .unwrap()
                    .psram
                    .as_ref()
                    .unwrap()
                    .qpi
            );
        }
    }
}
#[test]
fn octal_power_on_pairs_and_burst_wrap() {
    let m = machine(PsramProfile::Opi8m);
    for (addr, pair) in [
        (0, 0x0d09u32),
        (1, 0x830d),
        (2, 0x6083),
        (3, 0x4060),
        (4, 0x0540),
        (8, 0x0905),
    ] {
        assert!(oct(&m, 0x4040, addr, 32));
        assert_eq!(input(&m), pair | pair << 16);
    }
    spi(&m, 0x58, 0x28);
    assert!(oct(&m, 0xc0c0, 0, 16));
    // The first 32 bytes wrap within the starting block, then hybrid mode
    // continues at its successor. 64 bytes also exercises all 16 FIFO words.
    for i in 0..16u32 {
        spi(&m, 0x58 + u64::from(i) * 4, 0x03020100 + i * 0x04040404);
    }
    assert!(oct(&m, 0x8080, 30, 512));
    for (addr, expected) in [
        (30, 0x0100),
        (0, 0x0302),
        (28, 0x1f1e),
        (32, 0x2120),
        (62, 0x3f3e),
    ] {
        assert!(oct(&m, 0, addr, 16));
        assert_eq!(input(&m) & 0xffff, expected);
    }
    // Two extra dummy edges capture two octets later in the burst.
    assert!(oct(&m, 0, 0, 16));
    spi(&m, 0x1c, 31 << 26 | 19);
    assert!(m.devices.borrow_mut().write(SPI1, 1 << 18));
    assert_eq!(input(&m) & 0xffff, 0x0504);
    for (off, value) in [
        (0xe0, 0),
        (8, 0x100),
        (0x1c, 23 << 26 | 17),
        (0x20, 0x70000000),
    ] {
        assert!(oct(&m, 0, 0, 16));
        spi(&m, off, value);
        assert!(!m.devices.borrow_mut().write(SPI1, 1 << 18));
    }
    assert!(!oct(&m, 0, 1, 16));
    assert!(!oct(&m, 0x8080, 0, 8));
    // BL16, no hybrid: byte 16 overwrites byte 0 in a single burst.
    spi(&m, 0x58, 0);
    assert!(oct(&m, 0xc0c0, 8, 16));
    for i in 0..8u32 {
        spi(&m, 0x58 + u64::from(i) * 4, 0x03020100 + i * 0x04040404);
    }
    assert!(oct(&m, 0x8080, 0, 256));
    assert!(oct(&m, 0, 0, 16));
    assert_eq!(input(&m) & 0xffff, 0x1110);
}
#[test]
fn octal_cache_miss_requires_matching_bus_format() {
    let mut m = machine(PsramProfile::Opi8m);
    oct_cache(&mut m, 1 << 31);
    for (off, mask) in [
        (0x40, 1 << 21),
        (0x40, 1),
        (0x40, 1 << 14),
        (0x40, 1 << 6),
        (0x44, 1 << 18),
        (0x48, 1 << 28),
        (0x48, 0xeb),
        (0xe4, 1),
        (0xe4, 4),
        (0x50, 1),
    ] {
        let v = m.devices.borrow().peek(spi0::BASE + off).unwrap();
        wr(&m, spi0::BASE + off, v ^ mask);
        assert_eq!(cpu(&mut m, 0, D, None), None);
        wr(&m, spi0::BASE + off, v);
    }
    assert_eq!(cpu(&mut m, 0, D, None), Some(0));
}
#[test]
fn octal_high_pages_share_spi_cache_and_checkpoint_at_both_clocks() {
    for clock in [0x10001, 1 << 31] {
        let mut m = machine(PsramProfile::Opi8m);
        oct_cache(&mut m, clock);
        for page in [32, 65, 127] {
            wr(&m, TABLE, 0x8000 | page);
            let pa = page * 65536 + 65532;
            spi(&m, 0x58, 0xc0de0000 | page);
            assert!(oct(&m, 0x8080, pa, 32));
            assert_eq!(cpu(&mut m, 1, D + 65532, None), Some(page as u8));
            assert_eq!(cpu(&mut m, 0, D + 65535, Some(0xab)), Some(0xab));
            maintain(&mut m, 2, D + 65504, 1);
            assert!(oct(&m, 0, pa, 32));
            assert_eq!(input(&m), 0xabde0000 | page);
        }
        spi(&m, 0x58, 0x28);
        assert!(oct(&m, 0xc0c0, 0, 16));
        let cp = m.checkpoint();
        spi(&m, 0x58, 0);
        assert!(oct(&m, 0xc0c0, 0, 16));
        assert!(oct(&m, 0x8080, 0x7ffffc, 32));
        m.restore(&cp).unwrap();
        assert!(oct(&m, 0, 0x7ffffc, 32));
        assert_eq!(input(&m), 0xabde007f);
        assert!(oct(&m, 0x4040, 0, 16));
        assert_eq!(input(&m) & 0xffff, 0x0d28);
        assert!(!oct(&m, 0x8080, 0x7ffffe, 32));
        assert!(!oct(&m, 0, 0x800000, 8));
        wr(&m, TABLE, 0x8080);
        assert_eq!(cpu(&mut m, 0, D, None), None);
    }
}

#[test]
fn ecc_registers_and_last_logical_word_survive_checkpoint() {
    let mut m = machine(PsramProfile::Opi8m);
    let reg = system::ECC_CTRL;
    assert_eq!(m.devices.borrow().peek(reg), Some(2 << 20));
    wr(&m, reg, u32::MAX);
    assert_eq!(m.devices.borrow().peek(reg), Some(0x003c_0000));
    wr(&m, reg, 0x0024_0000);
    assert!(!m.devices.borrow_mut().write(0x60026028, 0x1ff));
    assert_eq!(m.devices.borrow().peek(0x60026028), Some(255));
    wr(&m, 0x60026058, 0x1ff);
    assert_eq!(m.devices.borrow().peek(0x60026058), Some(0x1ff));
    wr(&m, spi0::BASE + 0xdc, 0x0100_b084);
    oct_cache(&mut m, 0x10001); // MR writes are unaffected by ECC
    const END: u32 = 7_864_320;
    wr(&m, TABLE, 0x8077);
    wr(&m, TABLE + 4, 0x8078);
    sync(&mut m, 0);
    m.cores[0]
        .cpu
        .mem
        .write(D + 65532, 0xc0de1234u32.to_le_bytes(), perm::WRITE)
        .unwrap();
    let before = m.psram_state().unwrap();
    let cp = m.checkpoint();
    maintain(&mut m, 2, D + 65532, 1);
    assert!(oct(&m, 0, END - 4, 32));
    assert_eq!(input(&m), 0xc0de1234);
    assert!(!oct(&m, 0x8080, END - 2, 32));
    assert!(!oct(&m, 0, END, 32));
    assert!(m.peek::<4>(0, D as u32 + 65536).is_err());
    assert_eq!(cpu(&mut m, 0, D + 65536, Some(0x12)), None);
    assert!(m.devices.borrow_mut().access_fault(0, D + 65536, true));
    assert_eq!(
        m.devices.borrow().peek(CTRL + 0x124),
        Some(D as u32 + 65536)
    );
    // Region zero ends before the limit; region one (no ECC) exposes that page.
    wr(&m, 0x60026078, 120);
    wr(&m, 0x6002606c, END);
    assert!(oct(&m, 0x8080, END, 32));
    wr(&m, reg, 0);
    wr(&m, spi0::BASE + 0xdc, 0x10000);
    m.restore(&cp).unwrap();
    assert_eq!(m.devices.borrow().peek(reg), Some(0x0024_0000));
    assert_eq!(
        m.devices.borrow().peek(spi0::BASE + 0xdc),
        Some(0x0100_b084)
    );
    assert_eq!(before.cache, m.psram_state().unwrap().cache);
    assert_eq!(before.physical, m.psram_state().unwrap().physical);
    assert!(!oct(&m, 0, END, 32));
    maintain(&mut m, 2, D + 65532, 1);
    assert!(oct(&m, 0, END - 4, 32));
    assert_eq!(input(&m), 0xc0de1234);
}

#[test]
fn ecc_alternate_packing_faults_inside_an_mmu_page() {
    let mut m = machine(PsramProfile::Opi8m);
    oct_cache(&mut m, 0x10001);
    wr(&m, 0x60026058, 0x1ff);
    for (ctrl, timing, end) in [
        (0, 0x18000, (8 << 20) / 256 * 14 * 16),
        (3 << 20, 0x10000, (8 << 20) / 18 * 16),
        (1 << 20, 0, (8 << 20) / 17 * 16),
    ] {
        wr(&m, system::ECC_CTRL, ctrl);
        wr(&m, spi0::BASE + 0xdc, timing);
        wr(&m, TABLE, 0x8000 | (end - 1) >> 16);
        let last = D + u64::from((end - 1) & 65535);
        assert_eq!(cpu(&mut m, 0, last, Some(0x43)), Some(0x43));
        maintain(&mut m, 2, last, 1);
        assert!(oct(&m, 0, end - 2, 16));
        assert_eq!(input(&m) >> 8 & 255, 0x43);
        wr(&m, TABLE, 0x8000 | end >> 16);
        let va = D + u64::from(end & 65535);
        assert_eq!(cpu(&mut m, 0, va, None), None);
        wr(&m, CTRL + 0xe0, 32);
        assert!(m.devices.borrow_mut().access_fault(0, va, false));
        assert_eq!(m.devices.borrow().peek(CTRL + 0x124), Some(va as u32));
    }
}

#[test]
fn mode_register_read_samples_first_dqs_in_variable_dummy_window() {
    let m = machine(PsramProfile::Opi8m);
    assert!(oct(&m, 0x4040, 0, 16));
    // Register pair after LC5, even with a window for a ten-clock read.
    spi(&m, 0x1c, 31 << 26 | 17);
    assert!(m.devices.borrow_mut().write(SPI1, 1 << 18));
    assert_eq!(input(&m) & 0xffff, 0x0d09);
    // Without DQS gating, a fixed sample one edge later sees MR1 first.
    spi(&m, 0xe0, 1);
    spi(&m, 0x1c, 31 << 26 | 8);
    assert!(m.devices.borrow_mut().write(SPI1, 1 << 18));
    assert_eq!(input(&m) & 0xffff, 0x090d);
    spi(&m, 0x1c, 31 << 26 | 6);
    assert!(!m.devices.borrow_mut().write(SPI1, 1 << 18));
}

#[test]
#[cfg(feature = "jit")]
fn native_psram_grant_preserves_dirty_lines_remaps_and_checkpoint_replay() {
    let [mut a, mut b] = [(); 2].map(|_| {
        let mut m = machine(PsramProfile::Qspi2m);
        setup(&mut m);
        let mut program = Vec::new();
        for off in 0..96 {
            program.extend([0x22, 0x43, off, 0x42, 3, off]); // S8I / L8UI
        }
        program.extend([6, 255, 255]);
        m.poke(0, I1, &program).unwrap();
        m.write_regs(0, &[("PC", I1), ("PS", 0), ("a2", 0x5a), ("a3", D as u32)])
            .unwrap();
        m
    });
    b.set_execution_mode(ExecutionMode::Fast);
    b.cores[0].jit_hot_threshold = 0;
    for m in [&mut a, &mut b] {
        m.run_budget(192, u64::MAX).unwrap();
    }
    wave7_tests::same(&mut a, &mut b);
    assert_eq!(b.register(0, "a4"), Some(0x5a));
    assert!(
        b.batch_stats().single.keys().any(|&n| n >= 64),
        "{:?}",
        b.batch_stats()
    );
    let saved = [a.checkpoint(), b.checkpoint()];
    for cmd in [1, 2, 4] {
        for (m, cp) in [(&mut a, &saved[0]), (&mut b, &saved[1])] {
            m.restore(cp).unwrap();
            maintain(m, cmd, D, 96);
            assert_eq!(physical(m, 0, None), if cmd == 2 { 0x5a } else { 0 });
            assert_eq!(cpu(m, 0, D, None), Some(if cmd == 1 { 0 } else { 0x5a }));
        }
        wave7_tests::same(&mut a, &mut b);
    }
    for change in [(TABLE, 0x8001), (CTRL + 4, 1), (0x60026058, 2)] {
        for (m, cp) in [(&mut a, &saved[0]), (&mut b, &saved[1])] {
            m.restore(cp).unwrap();
            wr(m, change.0, change.1);
            m.write_regs(0, &[("PC", I1), ("a2", 0x6d)]).unwrap();
        }
        let x = a.run_budget(8, u64::MAX);
        assert_eq!(x, b.run_budget(8, u64::MAX));
        wave7_tests::same(&mut a, &mut b);
        assert_eq!(
            b.devices.borrow().resident_psram(0, D, 1, true),
            change.0 == TABLE
        );
    }
}
#[test]
fn commercial_density_boundary_and_checkpoint() {
    for (p, (mib, eid, mr2)) in PsramProfile::ALL.into_iter().zip([
        (0, 255, 255),
        (2, 0, 255),
        (4, 32, 255),
        (8, 64, 255),
        (4, 255, 0x81),
        (8, 255, 0x83),
        (16, 255, 0x85),
    ]) {
        let cap = mib << 20;
        assert_eq!(p.capacity(), cap);
        assert_eq!(PsramProfile::parse(p.name()), Some(p));
        let mut m = machine(p);
        assert!(oct(&m, 0x4040, 2, 16));
        assert_eq!(input(&m) & 255, mr2);
        spi(&m, 0xe0, 0);
        spi(&m, 0x1c, 23 << 26);
        spi(&m, 4, 0);
        spi(&m, 0x28, 23);
        assert!(cmd(&m, 0x9f, 10, false));
        assert_eq!(input(&m) >> 16 & 255, eid);
        if p.is_octal() {
            spi(&m, 0x58, 0x28);
            assert!(oct(&m, 0xc0c0, 0, 16));
            spi(&m, 0x58, 0xa55a);
            assert!(oct(&m, 0x8080, cap as u32 - 2, 16));
            assert!(oct(&m, 0, cap as u32 - 2, 16));
            assert_eq!(input(&m) & 0xffff, 0xa55a);
            assert!(!oct(&m, 0x8080, cap as u32 - 2, 32));
        } else if cap > 0 {
            assert!(cmd(&m, 0x35, 0, false));
            assert_eq!(physical(&m, cap as u32 - 2, Some(0x5a)), 0x5a);
            assert_eq!(physical(&m, cap as u32 - 1, Some(0xa5)), 0xa5);
            spi(&m, 0x24, 15);
            assert!(!cmd(&m, 0x38, 9, true));
        }
        let cp = m.checkpoint();
        let mut target = machine(p);
        target.restore(&cp).unwrap();
        if cap != 0 {
            let d = target.devices.borrow();
            let ram = d.flash.as_ref().unwrap().psram.as_ref().unwrap();
            assert_eq!([ram.byte(cap - 2), ram.byte(cap - 1)], [0x5a, 0xa5]);
        }
    }
}
