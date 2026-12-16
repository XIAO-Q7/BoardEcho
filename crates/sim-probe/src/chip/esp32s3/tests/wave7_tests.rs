use super::*;
use crate::{
    chip::Target,
    fabric::digital::Drive,
    native::{BootImage, NativeSession},
};
use std::cell::RefCell;
const PC: u32 = I1 + 1;
fn processors() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/ghidra-patched/Ghidra/Processors"
    ))
}
fn elf(code: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; 84];
    bytes[..7].copy_from_slice(b"\x7fELF\x01\x01\x01");
    for (p, v) in [(16, 2u16), (18, 94), (40, 52), (42, 32), (44, 1)] {
        bytes[p..p + 2].copy_from_slice(&v.to_le_bytes());
    }
    for (p, v) in [
        (20, 1),
        (24, PC),
        (28, 52),
        (52, 1),
        (56, 84),
        (60, PC),
        (68, code.len() as u32),
        (72, code.len() as u32),
        (76, 5),
    ] {
        bytes[p..p + 4].copy_from_slice(&v.to_le_bytes());
    }
    bytes.extend(code);
    bytes
}
pub(crate) fn machine(code: &[u8]) -> RamMachine {
    RamMachine::load(processors(), &elf(code)).unwrap()
}
#[test]
fn download_clock_and_ps_are_distinct_from_direct_ram() {
    let code = [6, 255, 255]; // j .
    let mut m = RamMachine::load_download(processors(), &elf(&code)).unwrap();
    let mut direct = machine(&code);
    assert_ne!(m.identity().boot_mode, direct.identity().boot_mode);
    assert!(direct.restore(&m.checkpoint()).is_err());
    assert_eq!(m.read_regs(0).unwrap().1["PS"], 0x60320);
    m.run_budget(40, 100).unwrap();
    direct.run_budget(40, 100).unwrap();
    assert_eq!(m.cursor().quanta, 480);
    assert_eq!(direct.cursor().quanta, 120);
    let mut tree = m.devices.borrow().system.tree;
    assert_eq!(tree.read(0x60), Some(0xa8000));
    assert!(tree.write(0x60, 31));
    assert_eq!(tree.delta(), 384);
    assert!(tree.write(0x60, 0x400));
    assert_eq!(tree.read(0x60), Some(0xa8400));
    assert_eq!(tree.delta(), 6);
    assert_eq!(tree.time, 480);
}
pub(super) fn observe(m: &mut RamMachine) -> Rc<RefCell<Vec<(Cursor, Event)>>> {
    let events = Rc::new(RefCell::new(Vec::new()));
    let copy = events.clone();
    m.observe_events(move |c, e| copy.borrow_mut().push((c, e)));
    events
}
pub(super) fn same(a: &mut RamMachine, b: &mut RamMachine) {
    assert!(a.register_bytes() == b.register_bytes());
    assert!(a.ram_bytes().unwrap() == b.ram_bytes().unwrap());
    assert!(*a.devices.borrow() == *b.devices.borrow());
    assert_eq!(a.page_generations(), b.page_generations());
    assert_eq!(a.debug, b.debug);
    assert_eq!(
        (a.cursor(), a.bus_owner, a.retired, a.committed, a.lines),
        (b.cursor(), b.bus_owner, b.retired, b.committed, b.lines)
    );
}
#[test]
fn poll_signed_uart_constant_survives_partial_trips_and_restore() {
    // L32I.N a2,a3,0; MOVI.N a11,-1; BEQZ a2,head; J .
    let code = [0x28, 3, 0x7c, 0xfb, 0x16, 0x82, 0xff, 6, 255, 255];
    let [mut a, mut b] = [(); 2].map(|_| machine(&code));
    b.set_execution_mode(ExecutionMode::BoundedBatch);
    for m in [&mut a, &mut b] {
        m.write_regs(0, &[("a3", 0x6000001c)]).unwrap();
        m.run_budget(10, 100).unwrap();
    }
    let cp = b.checkpoint(); // after load, before the constant
    for _ in 0..3 {
        assert_eq!(
            a.run_budget(301, 999).unwrap(),
            b.run_budget(301, 999).unwrap()
        );
        assert_eq!(b.register(0, "a11"), Some(u32::MAX));
        same(&mut a, &mut b);
    }
    assert!(b.batch_stats().poll_skipped_instructions >= 900);
    b.restore(&cp).unwrap();
    b.run_budget(903, 999).unwrap();
    same(&mut a, &mut b);
    let site = b.entry() + 2;
    let cancel = crate::runtime::CancellationToken::default();
    cancel.cancel();
    for m in [&mut a, &mut b] {
        let before = m.cursor();
        assert_eq!(
            m.debug_run(None, 50, &cancel).unwrap().stop,
            DebugStop::Cancelled
        );
        assert_eq!(m.peek::<2>(0, site).unwrap(), [0x7c, 0xfb]);
        assert_eq!(m.cursor(), before);
        m.breakpoints(&[(0, site)]).unwrap();
        m.debug_run(None, 50, &Default::default()).unwrap();
        assert_eq!(m.breakpoint_hit(), Some((0, site)));
    }
    same(&mut a, &mut b);
}

#[test]
fn compact_alu_observed_prefix_and_vm_suffix() {
    // MOVI.N a11,-1; ADDI.N a4,a4,1; J head. The jump stays in the VM.
    let code = [0x7c, 0xfb, 0x1b, 0x44, 0x06, 0xfe, 0xff];
    let [mut a, mut b] = [(); 2].map(|_| machine(&code));
    b.set_execution_mode(ExecutionMode::BoundedBatch);
    for m in [&mut a, &mut b] {
        m.observe_transitions(|_, _| {});
        m.write_regs(0, &[("a4", u32::MAX - 4)]).unwrap();
        m.run_budget(12, 100).unwrap();
    }
    let before = b.batch_stats().compact_alu;
    for n in [2, 1, 3, 31, 2] {
        assert_eq!(a.run_budget(n, 100).unwrap(), b.run_budget(n, 100).unwrap());
        same(&mut a, &mut b);
        assert_eq!(b.register(0, "a11"), Some(u32::MAX));
    }
    assert!(b.batch_stats().compact_alu >= before + 24);
    assert_eq!(a.batch_stats().compact_alu, 0);
}

#[test]
fn compact_alu_all_forms_across_cuts() {
    // MOVI.N -1, MOVI +255, ADDI -128, ADDI.N -1, MOV.N, ADD, ADD.N,
    // ADDX2/4/8, SUB, OR, AND, XOR, SLLI 31, SRLI 15, EXTUI 16:16, J head.
    let code = [
        0x7c, 0xfb, 0xc2, 0xa0, 0xff, 0x52, 0xc5, 0x80, 0x0b, 0x66, 0x7d, 0x06, 0xb0, 0x27, 0x80,
        0x5a, 0x3c, 0x30, 0x42, 0x90, 0x20, 0x83, 0xa0, 0x80, 0x93, 0xb0, 0x40, 0xa9, 0xc0, 0x90,
        0x28, 0x20, 0xa0, 0x87, 0x10, 0x80, 0x99, 0x30, 0x10, 0xd3, 0x01, 0xa0, 0xef, 0x41, 0xa0,
        0xf0, 0xf5, 0x46, 0xf3, 0xff,
    ];
    let [mut a, mut b] = [(); 2].map(|_| machine(&code));
    b.set_execution_mode(ExecutionMode::BoundedBatch);
    for m in [&mut a, &mut b] {
        m.write_regs(0, &[("a5", 0x8000007f), ("a6", 2)]).unwrap();
        m.run_budget(36, 100).unwrap();
    }
    for cut in 2..=18 {
        let before = b.batch_stats().compact_alu;
        assert_eq!(a.run_budget(cut, 100), b.run_budget(cut, 100));
        same(&mut a, &mut b);
        assert_eq!(b.batch_stats().compact_alu - before, cut.min(17));
        if cut < 18 {
            assert_eq!(a.run_budget(18 - cut, 100), b.run_budget(18 - cut, 100));
            same(&mut a, &mut b);
        }
    }
}

#[test]
fn compact_ram_mixed_width_alias_and_restore() {
    // ADDI.N; S32I.N +4; L32I.N +4; L16UI +6; L8UI +5; S32I/L32I +1020; ADD; J head.
    let code = [
        0x1b, 0x44, 0x49, 0x13, 0x58, 0x13, 0x62, 0x13, 0x03, 0x72, 0x03, 0x05, 0x52, 0x63, 0xff,
        0x82, 0x23, 0xff, 0x70, 0x96, 0x80, 0xc6, 0xf9, 0xff,
    ];
    let [mut a, mut b] = [(); 2].map(|_| machine(&code));
    b.set_execution_mode(ExecutionMode::BoundedBatch);
    let data = D1 + 0x8000;
    for m in [&mut a, &mut b] {
        m.write_regs(0, &[("a3", data), ("a4", 0xfedc_bafb)])
            .unwrap();
        m.run_budget(18, 100).unwrap();
    }
    let cp = b.checkpoint();
    let before = b.batch_stats().compact_ram;
    for n in [9, 2, 5, 2, 27] {
        assert_eq!(a.run_budget(n, 100), b.run_budget(n, 100));
        same(&mut a, &mut b);
        let x = b.register(0, "a4").unwrap();
        assert_eq!(b.peek::<4>(0, I1 + 0x8004).unwrap(), x.to_le_bytes());
    }
    assert_eq!(b.register(0, "a6"), Some(0xfedc));
    assert_eq!(b.register(0, "a7"), Some(0xbb));
    assert_eq!(b.batch_stats().compact_ram - before, 30);
    b.restore(&cp).unwrap();
    b.run_budget(45, 100).unwrap();
    same(&mut a, &mut b);
}

#[test]
fn compact_ram_rechecks_live_address_and_code_alias() {
    // Warm a store to RAM. The same instruction may next target a peripheral
    // or an executed page; neither may use the direct store.
    let code = [0x29, 3, 0x1b, 0x22, 0x06, 0xfe, 0xff];
    let [mut a, mut b] = [(); 2].map(|_| machine(&code));
    b.set_execution_mode(ExecutionMode::BoundedBatch);
    for m in [&mut a, &mut b] {
        m.write_regs(0, &[("a3", END_D - 4), ("a2", 1)]).unwrap();
        m.run_budget(30, 100).unwrap();
    }
    let hits = b.batch_stats().compact_ram;
    assert!(hits > 0);
    for m in [&mut a, &mut b] {
        m.write_regs(0, &[("a3", 0x60024098)]).unwrap();
        m.run_budget(30, 100).unwrap();
    }
    same(&mut a, &mut b);
    assert_eq!(b.batch_stats().compact_ram, hits);
    b.write_regs(0, &[("a3", D1)]).unwrap();
    assert_eq!(b.prefix(0, true, &Watch::default(), &mut [0; 3]).0, 0);
    for m in [&mut a, &mut b] {
        // Replace the increment by ADDI.N a2,a2,-1 via the DRAM alias.
        m.poke(0, D1 + 3, &[0x0b, 0x22]).unwrap();
        m.write_regs(0, &[("a3", D2), ("a2", 10)]).unwrap();
        m.run_budget(24, 100).unwrap();
    }
    same(&mut a, &mut b);
    assert_eq!(b.register(0, "a2"), Some(2));
    assert!(b.batch_stats().compact_ram > hits);
}

#[test]
fn compact_respects_loop_end_debug_and_dual_execution() {
    // Two increments followed by a normal backedge. A hardware loop at
    // the second increment must still update LCOUNT and redirect the PC.
    let code = [0x1b, 0x22, 0x1b, 0x44, 0x06, 0xfe, 0xff];
    let [mut a, mut b] = [(); 2].map(|_| machine(&code));
    b.set_execution_mode(ExecutionMode::BoundedBatch);
    for m in [&mut a, &mut b] {
        m.write_regs(0, &[("PS", 0)]).unwrap();
        m.run_budget(12, 100).unwrap();
        m.write_regs(0, &[("LBEG", PC), ("LEND", PC + 4), ("LCOUNT", 4)])
            .unwrap();
    }
    let before = b.batch_stats().compact_alu;
    for m in [&mut a, &mut b] {
        m.run_budget(6, 100).unwrap();
    }
    same(&mut a, &mut b);
    assert_eq!(b.register(0, "LCOUNT"), Some(1));
    assert_eq!(b.batch_stats().compact_alu - before, 3);
    let hits = b.batch_stats().compact_alu;
    for m in [&mut a, &mut b] {
        m.breakpoints(&[(0, PC + 2)]).unwrap();
        m.debug_run(None, 100, &Default::default()).unwrap();
        assert_eq!(m.breakpoint_hit(), Some((0, PC + 2)));
        m.breakpoints(&[]).unwrap();
        m.release_debug_core1(PC).unwrap();
        m.run_budget(128, 300).unwrap();
    }
    same(&mut a, &mut b);
    assert_eq!(b.batch_stats().compact_alu, hits);
    assert!(b.committed[1] > 0);
}

#[test]
fn p2_bounded_word_requires_one_mapping_and_all_byte_permissions() {
    let mut m = machine(&[0x28, 3, 0x1b, 0x44, 0x06, 0xfe, 0xff]);
    m.set_execution_mode(ExecutionMode::BoundedBatch);
    m.write_regs(0, &[("a3", D2)]).unwrap();
    m.run_budget(12, 100).unwrap();
    let prefix = |m: &mut RamMachine| m.prefix(0, true, &Watch::default(), &mut [0; 3]).0;
    assert_eq!(prefix(&mut m), 3);
    let addr = u64::from(D2) + 3;
    m.cores[0]
        .cpu
        .mem
        .update_perm(addr, 1, perm::WRITE)
        .unwrap();
    assert_eq!(prefix(&mut m), 0);
    let rw = perm::INIT | perm::READ | perm::WRITE;
    m.cores[0].cpu.mem.update_perm(addr, 1, rw).unwrap();
    assert_eq!(prefix(&mut m), 3);
    // Both halves readable, but in distinct mappings: do not certify a word.
    let other = D2 + 0x2000;
    m.write_regs(0, &[("a3", other)]).unwrap();
    let mem = &mut m.cores[0].cpu.mem;
    assert!(mem.unmap_memory_len(u64::from(other) + 2, 2));
    assert!(mem.map_memory_len(u64::from(other) + 2, 2, Mapping { perm: rw, value: 7 }));
    assert_eq!(prefix(&mut m), 0);
}

#[test]
fn p2_bounded_chain_preserves_input_watch_and_restore() {
    let code = [0x3a, 0x22, 0x1b, 0x44, 0x06, 0xfe, 0xff];
    let [mut a, mut b] = [(); 2].map(|()| machine(&code));
    b.set_execution_mode(ExecutionMode::BoundedBatch);
    for m in [&mut a, &mut b] {
        m.queue_pad(44, 44, Drive::Low).unwrap();
        m.run_budget(12, 100).unwrap();
    }
    let cp = b.checkpoint();
    let grant = b
        .try_batch::<false>(128, 200, &Watch::default())
        .unwrap()
        .unwrap();
    assert_eq!(grant, (31, 31));
    a.run_budget(31, 100).unwrap();
    same(&mut a, &mut b);
    b.restore(&cp).unwrap();
    b.run_budget(31, 100).unwrap();
    same(&mut a, &mut b);
    for m in [&mut a, &mut b] {
        m.run_budget(1, 10).unwrap();
        assert_eq!(m.input_cursor(), (1, 1));
        let site = m.entry() + 2;
        let watch = Watch::new(&[(0, site)]);
        let p = m
            .run_watched(100, 300, false, &watch, |_, _, pc| Ok(pc == site))
            .unwrap();
        assert_eq!(p.retired, 3);
    }
    same(&mut a, &mut b);
}

#[test]
fn p2_bounded_chain_stops_before_compare_order_and_retirement_limits() {
    // L32I.N a2,a3,0; ADDI.N a4,a4,1; J back. Not a polling loop.
    let code = [0x28, 3, 0x1b, 0x44, 0x06, 0xfe, 0xff];
    let [mut a, mut b] = [(); 2].map(|()| machine(&code));
    b.set_execution_mode(ExecutionMode::BoundedBatch);
    for m in [&mut a, &mut b] {
        m.write_regs(0, &[("a3", D2), ("CCOMPARE0", 51)]).unwrap();
        m.set_order(First::Pro, &[(94, First::App)]).unwrap();
        m.run_budget(12, 100).unwrap();
    }
    for (n, ins) in [(38, 200), (42, 200), (13, 14)] {
        let grant = b
            .try_batch::<false>(128, ins, &Watch::default())
            .unwrap()
            .unwrap();
        assert_eq!(grant, (n, n));
        a.run_budget(n, 200).unwrap();
        same(&mut a, &mut b);
        assert_eq!(a.run_budget(1, 10), b.run_budget(1, 10));
        same(&mut a, &mut b);
    }
    for ins in [1, 2, 17, 32, 127, 128, 129] {
        assert_eq!(a.run_budget(150, ins), b.run_budget(150, ins));
        same(&mut a, &mut b);
    }
}

#[test]
fn spi_staging_bounded_prefix_only_allows_idle_word_stores() {
    let code = [0x29, 3, 0x1b, 0x22, 0x06, 0xfe, 0xff];
    let [mut a, mut b] = [(); 2].map(|()| machine(&code));
    b.set_execution_mode(ExecutionMode::BoundedBatch);
    for m in [&mut a, &mut b] {
        m.write_regs(0, &[("a3", 0x60024098), ("a2", 7)]).unwrap();
        m.run_budget(12, 100).unwrap();
    }
    let prefix = |m: &mut RamMachine, single| m.prefix(0, single, &Watch::default(), &mut [0; 3]).0;
    assert_eq!(prefix(&mut b, true), 3);
    assert_eq!(prefix(&mut b, false), 0);
    for n in [13, 1, 19, 2048] {
        assert_eq!(a.run_budget(n, 5000), b.run_budget(n, 5000));
        same(&mut a, &mut b);
    }
    for off in [0, 0x30, 0x38, 0x40, 0x94, 0x99, 0xd8] {
        b.write_regs(0, &[("PC", b.entry()), ("a3", 0x60024000 + off)])
            .unwrap();
        assert_eq!(prefix(&mut b, true), 0);
    }
}

#[test]
fn bounded_mmio_accepts_only_stable_word_reads_on_a_single_core() {
    // L32I.N a2, a3, 0; ADDI.N a4, a4, 1; J back. Warm the decoder first.
    let code = [0x28, 0x03, 0x1b, 0x44, 0x06, 0xfe, 0xff];
    let [mut a, mut b] = [(); 2].map(|()| machine(&code));
    let ep = usb_serial_jtag::BASE as u32;
    b.set_execution_mode(ExecutionMode::BoundedBatch);
    for m in [&mut a, &mut b] {
        m.write_regs(0, &[("a3", ep + 4), ("a4", 0)]).unwrap();
        m.run_budget(12, 100).unwrap();
    }
    let prefix = |m: &mut RamMachine, single| m.prefix(0, single, &Watch::default(), &mut [0; 3]).0;
    assert_eq!(prefix(&mut b, true), 3);
    assert_eq!(prefix(&mut b, false), 0);
    let watch = Watch::new(&[(0, b.entry() + 2)]);
    assert_eq!(b.prefix(0, true, &watch, &mut [0; 3]).0, 1);
    for n in [1, 2, 3, 32, 16, 66] {
        assert_eq!(a.run_budget(n, 1000), b.run_budget(n, 1000));
        same(&mut a, &mut b);
    }
    for addr in [ep, ep + 5, 0x60000000, 0x60024030, 0x60024098] {
        b.write_regs(0, &[("PC", b.entry()), ("a3", addr)]).unwrap();
        assert_eq!(prefix(&mut b, true), 0);
    }
    b.write_regs(0, &[("a3", ep + 4)]).unwrap();
    assert!(b.devices.borrow_mut().write(ep.into(), 1));
    assert!(b.devices.borrow_mut().write(u64::from(ep) + 4, 1));
    assert_eq!(prefix(&mut b, true), 0);
}

#[test]
fn public_fast_load_keeps_the_other_session_scalar() {
    let img = elf(&[6, 255, 255]); // jump to self
    let NativeSession::Esp32s3(mut explicit) =
        NativeSession::load_s3(processors(), BootImage::RamElf(&img), ExecutionMode::Fast).unwrap()
    else {
        panic!()
    };
    let NativeSession::Esp32s3(mut default) =
        NativeSession::load(processors(), Target::Esp32s3, BootImage::RamElf(&img)).unwrap()
    else {
        panic!()
    };
    assert_eq!(default.execution_mode(), ExecutionMode::Scalar);
    assert_eq!(
        explicit.execution_mode(),
        if cfg!(feature = "jit") {
            ExecutionMode::Fast
        } else {
            ExecutionMode::Scalar
        }
    );
    for m in [&mut explicit, &mut default] {
        m.run_budget(4096, u64::MAX).unwrap();
    }
    same(&mut explicit, &mut default);
    assert_eq!(default.native_markers(), [0; 2]);
    assert_eq!(explicit.native_markers()[0] > 0, cfg!(feature = "jit"));
}
#[test]
fn public_load_rejects_bad_media_atomically() {
    let t = Target::Esp32s3;
    let img = elf(&[6, 255, 255]);
    assert!(t.gdb_rsp());
    let mut session = NativeSession::load(processors(), t, BootImage::RamElf(&img)).unwrap();
    let NativeSession::Esp32s3(m) = &mut session else {
        panic!()
    };
    m.step_with_budget(0, 1).unwrap();
    let cursor = m.cursor();
    assert_eq!(m.entry(), PC);
    for media in [
        BootImage::RamElf(&img[84..]),
        BootImage::CortexM(&img),
        BootImage::FlashBoot {
            rom: &[],
            flash: vec![],
        },
        BootImage::FlashBoot {
            rom: &vec![0; media::ROM_SIZE],
            flash: vec![0; 2 << 20],
        },
    ] {
        assert!(session.reload(processors(), t, media).is_err());
    }
    let NativeSession::Esp32s3(m) = &mut session else {
        panic!()
    };
    assert_eq!(m.cursor(), cursor);
    assert_eq!(m.step_with_budget(0, 2).unwrap().retired, [1, 0]);
}
#[test]
fn prefetch_breakpoints_and_atomic_window_register_writes() {
    let mut m = machine(&[6, 255, 255]);
    assert_eq!(
        m.step_with_budget(1, 10).unwrap().stop,
        DebugStop::Blocked(CoreState::ResetHeld)
    );
    assert_eq!(m.cursor().cycle, 0);
    m.release_debug_core1(PC).unwrap();
    m.set_execution_mode(ExecutionMode::BoundedBatch);
    m.write_regs(1, &[("a4", 42), ("f15", 0x7fa00031), ("BR", 0x8001)])
        .unwrap();
    m.write_regs(1, &[("WINDOWBASE", 1)]).unwrap();
    let (_, r) = m.read_regs(1).unwrap();
    assert_eq!((r["a0"], r["f15"], r["BR"]), (42, 0x7fa00031, 0x8001));
    assert!(!r.contains_key("s3BusHook"));
    assert_eq!(m.register(1, "s3BusHook"), None);
    for (reg, v) in [
        ("PRID", 0),
        ("FCR", 128),
        ("FSR", 1),
        ("CPENABLE", 2),
        ("WINDOWSTART", 65536),
        ("s3BusHook", 0),
    ] {
        assert!(m.write_regs(1, &[("a0", 999), (reg, v)]).is_err());
        assert_eq!(m.read_regs(1).unwrap().1, r);
    }
    assert!(m.write_regs(2, &[]).is_err());
    assert!(m.read_regs(2).is_err());
    m.breakpoints(&[(1, PC), (0, PC)]).unwrap();
    assert!(m.breakpoints(&[(2, PC)]).is_err());
    assert_eq!(m.run_budget(10, 100).unwrap().retired, 0);
    assert_eq!(m.breakpoint_hit(), Some((0, PC)));
    let cp = m.checkpoint();
    for _ in 0..2 {
        m.restore(&cp).unwrap();
        let r = m.step_with_budget(1, 1).unwrap();
        assert_eq!(r.stop, DebugStop::Breakpoint { core_id: 1, pc: PC });
        assert_eq!(r.retired, [1, 0]);
        assert_eq!(r.after.phase, Phase::SecondSlot);
        let half = m.cursor();
        let r = m.step_with_budget(1, 1).unwrap();
        assert_eq!(r.retired, [0, 1]);
        assert_eq!(r.after.quanta, half.quanta);
        assert_eq!(
            m.step_with_budget(1, 10).unwrap().stop,
            DebugStop::Breakpoint { core_id: 0, pc: PC }
        );
    }
}
#[cfg(feature = "jit")]
#[test]
fn gdb_alias_write_evicts_native_translations_on_both_cores() {
    let mut m = machine(&[6, 255, 255]); // j .
    m.release_debug_core1(PC).unwrap();
    m.set_execution_mode(ExecutionMode::Fast);
    // Single scheduler slots interpret with fuel=1. Prime an actual native
    // entry for each VM before patching their shared code through DRAM.
    for i in 0..2 {
        m.select_bus(i);
        m.cores[i].jit_hot_threshold = 0;
        assert_eq!(m.cores[i].step(8), VmExit::InstructionLimit);
        assert!(m.cores[i].jit.entry_points.contains_key(&u64::from(PC)));
        assert!(m.native_markers()[i] > 0);
    }
    let mut g = crate::debug::S3GdbServer::new(&mut m);
    assert_eq!(
        g.handle_packet("M3fc88001,5:0c7206ffff").as_deref(),
        Some("OK")
    ); // movi.n a2,7; j .
    for vm in &m.cores {
        assert!(!vm.jit.entry_points.contains_key(&u64::from(PC)));
    }
    m.run_budget(8, u64::MAX).unwrap();
    assert_eq!(m.pcs(), [u64::from(PC + 2); 2]);
    for c in 0..2 {
        assert_eq!(m.register(c, "a2"), Some(7));
    }
}

#[test]
fn repeated_peek_and_unsupported_guest_access() {
    let mut m = machine(&[0x28, 8, 0x28, 8, 6, 255, 255]); // two L32I.N a2,a8,0
    m.devices.borrow_mut().receive_byte(0x5a);
    m.devices.borrow_mut().receive_byte(0xa6);
    m.write_regs(0, &[("a8", 0x60000000)]).unwrap();
    let devices = m.devices.borrow().clone();
    let before = m.cursor();
    for _ in 0..2 {
        assert_eq!(m.peek::<4>(1, 0x60000000).unwrap(), [0x5a, 0, 0, 0]);
        assert!(m.peek::<2>(0, 0x60000000).is_err());
        assert_eq!(
            m.peek::<4>(0, 0x60000004).unwrap(),
            devices.peek(0x60000004).unwrap().to_le_bytes()
        );
        assert!(m.peek::<4>(2, PC).is_err());
        assert!(m.peek::<4>(0, 0x600000fc).is_err());
    }
    {
        let mut gdb = crate::debug::S3GdbServer::new(&mut m);
        for _ in 0..2 {
            assert_eq!(gdb.handle_packet("m60000000,1").as_deref(), Some("5a"));
            assert_eq!(gdb.handle_packet("m60000001,2").as_deref(), Some("0000"));
            assert_eq!(gdb.handle_packet("m600000fc,4").as_deref(), Some("E14"));
        }
    }
    assert!(devices == *m.devices.borrow());
    assert_eq!(before, m.cursor());
    assert_eq!(m.step_with_budget(0, 1).unwrap().retired, [1, 0]);
    assert_eq!(m.register(0, "a2"), Some(0x5a));
    assert_eq!(m.peek::<4>(1, 0x60000000).unwrap()[0], 0xa6);
    m.write_regs(0, &[("a8", 0x600000fc)]).unwrap();
    let r = m.step_with_budget(0, 2).unwrap();
    let DebugStop::Diagnostic(d) = r.stop else {
        panic!("{r:?}")
    };
    assert_eq!(
        (d.core_id, d.pc, d.cycle, d.phase, d.access, d.addr, d.width, d.cause),
        (
            0,
            PC + 2,
            2,
            Phase::FirstSlot,
            Some(Access::Read),
            Some(0x600000fc),
            Some(4),
            Cause::UnimplementedMmio
        )
    );
}
#[test]
fn waiti_irq_selected_pc_precedes_fetch_and_survives_restore() {
    let code = [0, 0x70, 0, 6, 255, 255]; // WAITI 0
    let mut m = machine(&code);
    let vector = I1 + 0x300;
    m.cores[0]
        .cpu
        .mem
        .write_bytes(vector.into(), &[6, 255, 255], perm::NONE)
        .unwrap();
    m.write_regs(
        0,
        &[
            ("PS", 0),
            ("VECBASE", I1),
            ("INTENABLE", 64),
            ("CCOMPARE0", 6),
        ],
    )
    .unwrap();
    m.step_with_budget(0, 1).unwrap();
    assert_eq!(m.cores()[0].state, CoreState::Waiti);
    m.watch_pads(&[4]).unwrap();
    m.drive_pad(4, Drive::High).unwrap();
    m.queue_pad(5, 4, Drive::Low).unwrap();
    m.breakpoints(&[(0, vector)]).unwrap();
    let cp = m.checkpoint();
    let mut other = machine(&code);
    other.watch_pads(&[4]).unwrap();
    let mut baseline = None;
    for (i, m) in [&mut m, &mut other].into_iter().enumerate() {
        let events = observe(m);
        for pass in 0..2 {
            // First run is the uninterrupted reference, with a pending pin edge.
            if i != 0 || pass != 0 {
                m.restore(&cp).unwrap();
            }
            events.borrow_mut().clear();
            let zero = m.step_with_budget(0, 0).unwrap();
            assert_eq!(zero.before, zero.after);
            assert_eq!(m.step_with_budget(0, 2).unwrap().stop, DebugStop::Budget);
            let r = m.step_with_budget(0, 8).unwrap();
            assert_eq!(
                r.stop,
                DebugStop::Breakpoint {
                    core_id: 0,
                    pc: vector
                }
            );
            assert_eq!(r.retired, [0, 0]);
            assert_eq!(m.register(0, "EPC1"), Some(PC + 3));
            assert_eq!(m.step_with_budget(0, 1).unwrap().stop, DebugStop::Retired);
            let suffix = (
                events.borrow().clone(),
                m.cursor(),
                m.register_bytes(),
                m.input_cursor(),
            );
            assert!(suffix.0.iter().any(|(_, e)| matches!(
                e,
                Event::Pad {
                    pin: 4,
                    level: crate::fabric::digital::Level::High
                }
            )));
            if let Some(b) = &baseline {
                assert_eq!(b, &suffix);
            }
            baseline = Some(suffix);
        }
    }
}

#[test]
fn nonwindowed_calls_preserve_pending_entry_rotation() {
    for code in [[0x05, 0, 0], [0xc0, 0x08, 0]] {
        // CALL0; CALLX0 a8
        let mut m = machine(&code);
        let pc = m.entry();
        m.write_regs(0, &[("PS", 0x60030), ("a8", pc + 8)]).unwrap();
        m.round().unwrap();
        assert_eq!(m.register(0, "PS"), Some(0x60030));
        assert_eq!(m.register(0, "a0"), Some(pc + 3));
    }
}

#[test]
fn nsa_counts_redundant_sign_bits() {
    for (v, want) in [
        (0, 31),
        (u32::MAX, 31),
        (1, 30),
        (0xffff_fffe, 30),
        (0x4000_0000, 0),
        (0x8000_0000, 0),
        (0x1000, 18),
    ] {
        let mut m = machine(&[0xb0, 0xe9, 0x40]); // NSA a11,a9
        m.write_regs(0, &[("a9", v)]).unwrap();
        m.round().unwrap();
        assert_eq!(m.register(0, "a11"), Some(want), "{v:08x}");
    }
}
