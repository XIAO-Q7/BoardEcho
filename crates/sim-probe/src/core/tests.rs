use super::*;
use std::{cell::RefCell, path::PathBuf, rc::Rc};

pub(crate) fn processors() -> PathBuf {
    std::env::var_os("GHIDRA_SRC")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/ghidra-patched")
        })
        .join("Ghidra/Processors")
}

pub(crate) fn memory() -> MemoryLayout {
    MemoryLayout {
        flash_base: 0x0800_0000,
        flash_size: 0x1000,
        ram_base: 0x2000_0000,
        ram_size: 0x1000,
    }
}

pub(crate) fn image(code: &[u16]) -> Vec<u8> {
    let mut image = vec![0; 0x100];
    image[..4].copy_from_slice(&0x2000_1000u32.to_le_bytes());
    image[4..8].copy_from_slice(&0x0800_0101u32.to_le_bytes());
    image.extend(code.iter().flat_map(|word| word.to_le_bytes()));
    image
}

type IoCalls = Rc<RefCell<Vec<(u64, Vec<u8>)>>>;

#[test]
fn boot_alias_observes_debugger_patches_without_sharing_permissions() {
    let m = memory();
    let mut c = Core::new(&processors(), m, &image(&[0xbe00])).unwrap();
    c.install_boot_alias().unwrap();
    // Warm the alias TLB before the same MMU operations used by the Flash controller.
    assert_eq!(c.read_u32(0x200).unwrap(), u32::MAX);
    c.write_code_bytes(m.flash_base + 0x200, &0x12345678u32.to_le_bytes())
        .unwrap();
    assert_eq!(c.read_u32(0x200).unwrap(), 0x12345678);
    c.vm.cpu.mem.update_perm(0, 0x1000, perm::INIT).unwrap();
    c.write_mem_bytes_raw(m.flash_base + 0x200, &[0xff; 4])
        .unwrap();
    assert_eq!(c.read_u32(0x200).unwrap(), u32::MAX);
    assert_eq!(c.vm.cpu.mem.get_perm(0) & perm::EXEC, 0);
    assert_ne!(c.vm.cpu.mem.get_perm(m.flash_base) & perm::EXEC, 0);
    assert!(c.write_u32(0x200, 0).is_err());
}

#[test]
fn arm_elf_loads_physical_segment_and_executes_thumb() {
    // One ELF32 PT_LOAD; an ELF file offset is not an MCU address.
    let payload = image(&[0x202a, 0xbe00]);
    let mut elf = vec![0u8; 0x100];
    elf[..7].copy_from_slice(b"\x7fELF\x01\x01\x01");
    for (o, v) in [(16, 2u16), (18, 40), (40, 52), (42, 32), (44, 1)] {
        elf[o..o + 2].copy_from_slice(&v.to_le_bytes());
    }
    for (o, v) in [
        (20, 1u32),
        (24, 0x08000101),
        (28, 52),
        (52, 1),
        (56, 0x100),
        (60, 0x08000000),
        (64, 0x08000000),
        (68, payload.len() as u32),
        (72, payload.len() as u32),
        (76, 5),
        (80, 4),
    ] {
        elf[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
    elf.extend(payload);
    let mut c = Core::new(&processors(), memory(), &elf).unwrap();
    assert_eq!(c.step().unwrap(), Step::Executed);
    let r = c.vm.cpu.arch.sleigh.get_varnode("r0").unwrap();
    assert_eq!(c.vm.cpu.read_var::<u32>(r), 42);
    assert_eq!(c.step().unwrap(), Step::Breakpoint);
}
struct ProbeIo(IoCalls);
impl icicle_vm::cpu::mem::IoMemory for ProbeIo {
    fn read(&mut self, address: u64, bytes: &mut [u8]) -> Result<(), MemError> {
        self.0.borrow_mut().push((address, vec![]));
        bytes.copy_from_slice(&7u32.to_le_bytes());
        Ok(())
    }
    fn write(&mut self, address: u64, bytes: &[u8]) -> Result<(), MemError> {
        self.0.borrow_mut().push((address, bytes.to_vec()));
        Ok(())
    }
}

#[test]
fn real_thumb_store_to_controller_owned_rom_uses_hook_without_granting_write_permission() {
    let mut core = Core::new(&processors(), memory(), &image(&[0x6001, 0xbe00])).unwrap(); // STR r1,[r0]
    let calls: IoCalls = Rc::new(RefCell::new(Vec::new()));
    let out = calls.clone();
    core.vm
        .cpu
        .mem
        .add_rom_store_hook(
            0x08000000,
            0x08001000,
            Box::new(
                move |mem: &mut icicle_vm::cpu::Mmu, addr: u64, value: &[u8]| {
                    out.borrow_mut().push((addr, value.to_vec()));
                    mem.write_bytes(addr, value, perm::NONE).unwrap();
                },
            ),
        )
        .unwrap();
    let r0 = core.vm.cpu.arch.sleigh.get_varnode("r0").unwrap();
    let r1 = core.vm.cpu.arch.sleigh.get_varnode("r1").unwrap();
    core.vm.cpu.write_var::<u32>(r0, 0x08000800);
    core.vm.cpu.write_var::<u32>(r1, 0x12345678);
    assert_eq!(core.step().unwrap(), Step::Executed);
    assert_eq!(core.read_u32(0x08000800).unwrap(), 0x12345678);
    assert_eq!(
        *calls.borrow(),
        vec![(0x08000800, 0x12345678u32.to_le_bytes().to_vec())]
    );
    core.vm
        .cpu
        .mem
        .write_bytes(0x08000804, &[9, 8, 7, 6], perm::NONE)
        .unwrap();
    assert_eq!(
        calls.borrow().len(),
        1,
        "host/model writes must not recursively reenter controller"
    );
    assert_eq!(core.step().unwrap(), Step::Breakpoint);
}

#[test]
fn dma_write_to_readonly_flash_is_dropped_without_transfer_error_like_legacy_bus() {
    let mut core = Core::new(&processors(), memory(), &image(&[0xbe00])).unwrap();
    let before = core.read_u32(0x08000800).unwrap();
    assert!(crate::dma::DmaMemory::write(
        &mut core, 0x08000800, 4, 0x12345678
    ));
    assert_eq!(core.read_u32(0x08000800).unwrap(), before);
    assert!(!crate::dma::DmaMemory::write(&mut core, 0x50000000, 4, 0));
}

#[test]
fn invalid_layout_is_rejected_before_the_executor_is_built() {
    let valid = memory();
    for layout in [
        MemoryLayout {
            flash_size: 0x2001_0000,
            ..valid
        },
        MemoryLayout {
            flash_size: u64::MAX,
            ..valid
        },
        MemoryLayout {
            flash_base: 1u64 << 32,
            ..valid
        },
        MemoryLayout {
            flash_size: 0,
            ..valid
        },
        MemoryLayout {
            ram_size: 0,
            ..valid
        },
        MemoryLayout {
            ram_base: u64::MAX - 1,
            ram_size: 4,
            ..valid
        },
        MemoryLayout {
            ram_base: 0xffff_fff0,
            ram_size: 32,
            ..valid
        },
    ] {
        assert!(
            matches!(
                Core::new(Path::new("/missing-processors"), layout, &image(&[0xbe00])),
                Err(CoreError::InvalidImage("invalid memory layout"))
            ),
            "layout {layout:?}"
        );
    }
}

#[test]
fn wfi_retires_once_and_resumes_after_the_instruction() {
    for code in [
        vec![0xbf30, 0x2042, 0xbe00],
        vec![0xf3af, 0x8003, 0x2042, 0xbe00],
    ] {
        let mut core = Core::new(&processors(), memory(), &image(&code)).unwrap();
        assert_eq!(core.step().unwrap(), Step::Wfi);
        assert_eq!(core.executed_instructions(), 1);
        assert_eq!(
            core.pc(),
            0x0800_0100 + if code[0] == 0xbf30 { 2 } else { 4 }
        );
        assert_eq!(core.step().unwrap(), Step::Executed);
        let r0 = core.vm.cpu.arch.sleigh.get_varnode("r0").unwrap();
        assert_eq!(core.vm.cpu.read_var::<u32>(r0), 0x42);
        assert_eq!(core.executed_instructions(), 2);
        assert_eq!(core.step().unwrap(), Step::Breakpoint);
    }
}

#[test]
fn sleep_and_svc_in_nonfinal_it_slots_retire_only_when_taken() {
    for jit in [false, true] {
        for (hint, taken) in [
            (&[0xbf20][..], Step::Wfe),
            (&[0xf3af, 0x8002][..], Step::Wfe),
            (&[0xbf30][..], Step::Wfi),
            (&[0xf3af, 0x8003][..], Step::Wfi),
            (&[0xdf00][..], Step::Svc),
        ] {
            for equal in [false, true] {
                for bypass in [false, true] {
                    let mut code = vec![0x2001, if equal { 0x2801 } else { 0x2800 }, 0xbf04];
                    code.extend(hint);
                    code.extend([0x212a, 0xbe00]);
                    let mut c = Core::new(&processors(), memory(), &image(&code)).unwrap();
                    c.set_jit(jit, 0);
                    for _ in 0..3 {
                        c.step().unwrap();
                    }
                    if bypass {
                        c.set_it_state(c.it_state());
                    }
                    assert_eq!(
                        c.step().unwrap(),
                        if equal { taken } else { Step::Executed }
                    );
                    assert_eq!(c.it_state(), 8);
                    assert_eq!(c.executed_instructions(), 4);
                    assert_eq!(c.step().unwrap(), Step::Executed);
                    assert_eq!(c.read_reg_named("r1").unwrap(), if equal { 42 } else { 0 });
                    assert_eq!(c.it_state(), 0);
                }
            }
        }
    }
}

#[test]
fn it_boundaries_are_per_core_and_zero_mask_hints_do_not_start_it() {
    let mut a = Core::new(
        &processors(),
        memory(),
        &image(&[0x2000, 0x2800, 0xbf08, 0x4601, 0xbe00]),
    )
    .unwrap();
    let mut b = Core::new(
        &processors(),
        memory(),
        &image(&[0xbf00, 0xbf30, 0xbf00, 0xbe00]),
    )
    .unwrap();
    for _ in 0..3 {
        assert_eq!(a.step().unwrap(), Step::Executed);
    }
    assert!(!a.at_exception_boundary());
    for expected in [Step::Executed, Step::Wfi, Step::Executed] {
        assert_eq!(b.step().unwrap(), expected);
        assert!(b.at_exception_boundary());
        assert!(!a.at_exception_boundary());
    }
    assert_eq!(a.executed_instructions(), 3);
    assert_eq!(b.executed_instructions(), 3);
    assert_eq!(a.step().unwrap(), Step::Executed);
    assert!(a.at_exception_boundary());
    assert_eq!(a.executed_instructions(), 4);
}

#[test]
fn wfi_in_final_it_slot_retires_once_and_allows_normal_execution() {
    for hint in [vec![0xbf30], vec![0xf3af, 0x8003]] {
        // ITT EQ; MOV r1,r0; WFI (last slot); MOVS r0,#42; BKPT.
        let mut code = vec![0x2000, 0x2800, 0xbf04, 0x4601];
        code.extend_from_slice(&hint);
        let resume_pc = 0x0800_0100 + code.len() as u64 * 2;
        code.extend([0x202a, 0xbe00]);
        let mut core = Core::new(&processors(), memory(), &image(&code)).unwrap();
        for _ in 0..4 {
            assert_eq!(core.step().unwrap(), Step::Executed);
        }
        assert!(!core.at_exception_boundary());
        assert_eq!(core.step().unwrap(), Step::Wfi);
        assert!(core.at_exception_boundary());
        assert_eq!(core.pc(), resume_pc);
        assert_eq!(core.executed_instructions(), 5);
        assert_eq!(core.step().unwrap(), Step::Executed);
        assert_eq!(core.executed_instructions(), 6);
        let r0 = core.vm.cpu.arch.sleigh.get_varnode("r0").unwrap();
        assert_eq!(core.vm.cpu.read_var::<u32>(r0), 42);
        assert_eq!(core.step().unwrap(), Step::Breakpoint);
    }
}

#[test]
fn skipped_wfi_keeps_the_following_it_else_slot_conditional() {
    for hint in [vec![0xbf30], vec![0xf3af, 0x8003]] {
        // Z=0; ITE EQ; WFI (skipped); MOVS r0,#42 (NE, executed); BKPT.
        let mut code = vec![0x2000, 0x2801, 0xbf0c];
        code.extend(hint);
        code.extend([0x202a, 0xbe00]);
        let mut core = Core::new(&processors(), memory(), &image(&code)).unwrap();
        for _ in 0..3 {
            assert_eq!(core.step().unwrap(), Step::Executed);
        }
        assert_eq!(core.step().unwrap(), Step::Executed);
        assert_eq!(core.executed_instructions(), 4);
        assert!(!core.at_exception_boundary());
        assert_eq!(core.step().unwrap(), Step::Executed);
        assert_eq!(core.executed_instructions(), 5);
        assert!(core.at_exception_boundary());
        let r0 = core.vm.cpu.arch.sleigh.get_varnode("r0").unwrap();
        assert_eq!(core.vm.cpu.read_var::<u32>(r0), 42);
        assert_eq!(core.step().unwrap(), Step::Breakpoint);
    }
}

#[test]
fn thumb_rbit_and_saturation_preserve_signed_result_and_q() {
    let mut c = Core::new(
        &processors(),
        memory(),
        &image(&[
            0x2001, 0xfa90, 0xf1a0, 0xf301, 0x0207, 0xf381, 0x0308, 0xbf10, 0xbe00,
        ]),
    )
    .unwrap();
    for _ in 0..5 {
        assert_eq!(c.step().unwrap(), Step::Executed);
    }
    for (name, want) in [("r1", 0x80000000u32), ("r2", 0xffffff80), ("r3", 0)] {
        let r = c.vm.cpu.arch.sleigh.get_varnode(name).unwrap();
        assert_eq!(c.vm.cpu.read_var::<u32>(r), want);
    }
    let q = c.vm.cpu.arch.sleigh.get_varnode("Q").unwrap();
    let value: u64 = c.vm.cpu.read_dynamic(q.into()).zxt();
    assert_ne!(value, 0);
}

#[test]
fn sev_is_a_single_local_event_consumed_by_wfe() {
    for (sev, wfe) in [
        (vec![0xbf40], vec![0xbf20]),
        (vec![0xf3af, 0x8004], vec![0xf3af, 0x8002]),
    ] {
        let code = [sev.clone(), sev, wfe.clone(), wfe, vec![0xbe00]].concat();
        let mut core = Core::new(&processors(), memory(), &image(&code)).unwrap();
        for _ in 0..3 {
            assert_eq!(core.step().unwrap(), Step::Executed);
        }
        // An empty WFE still uses the sleep path, not a second cached event.
        assert_eq!(core.step().unwrap(), Step::Wfe);
    }
}

#[test]
fn skipped_wfe_keeps_event_and_reset_clears_it() {
    // SEV; MOVS r0,#1 (Z=0); IT EQ; WFE (skipped); WFE; BKPT
    let mut c = Core::new(
        &processors(),
        memory(),
        &image(&[0xbf40, 0x2001, 0xbf08, 0xbf20, 0xbf20, 0xbe00]),
    )
    .unwrap();
    for _ in 0..5 {
        assert_eq!(c.step().unwrap(), Step::Executed);
    }
    assert_eq!(c.step().unwrap(), Step::Breakpoint);
    // Start with an empty WFE, SEV at the following instruction. Run SEV
    // first, then take a real system reset and execute the vector target.
    let mut c = Core::new(&processors(), memory(), &image(&[0xbf20, 0xbf40, 0xbe00])).unwrap();
    c.vm.cpu.write_pc(c.pc() + 2);
    assert_eq!(c.step().unwrap(), Step::Executed);
    c.system_reset().unwrap();
    assert_eq!(c.step().unwrap(), Step::Wfe);
}

#[test]
fn empty_wfe_retires_once_as_event_wait_not_wfi() {
    for code in [vec![0xbf20, 0xbe00], vec![0xf3af, 0x8002, 0xbe00]] {
        let mut core = Core::new(&processors(), memory(), &image(&code)).unwrap();
        let before = core.pc();
        assert_eq!(core.step().unwrap(), Step::Wfe);
        assert_eq!(core.pc(), before + 2 * (code.len() as u64 - 1));
        assert_eq!(core.executed_instructions(), 1);
    }
}

#[test]
fn cpu_mmio_uses_io_handler_but_public_observation_never_does() {
    let mut core = Core::new(
        &processors(),
        memory(),
        &image(&[
            0x4802, 0x212a, 0x6001, 0x6802, 0xbe00, 0xbf00, 0x0000, 0x4000,
        ]),
    )
    .unwrap();
    let calls = IoCalls::default();
    core.map_io(0x4000_0000, 0x100, ProbeIo(calls.clone()))
        .unwrap();
    assert!(core.read_u32(0x4000_0000).is_err());
    assert!(core.write_u32(0x4000_0000, 123).is_err());
    assert!(calls.borrow().is_empty());
    core.write_u32(0x2000_0000, 0xa5a5_1234).unwrap();
    assert_eq!(core.read_u32(0x2000_0000).unwrap(), 0xa5a5_1234);
    assert_eq!(core.read_u32(0x0800_0000).unwrap(), 0x2000_1000);
    assert!(core.write_u32(0x0800_0000, 0).is_err());
    assert!(core.write_u32(0x2000_0ffe, 0).is_err());
    assert!(core.read_u32(0x0800_0ffe).is_err());
    assert!(core.read_u32(u64::MAX).is_err());
    for (base, size) in [
        (0, 0),
        (u64::MAX, 4),
        (1u64 << 32, 1),
        (0x0800_0000, 4),
        (0x2000_0000, 4),
        (0x4000_0000, 4),
    ] {
        assert!(core.map_io(base, size, ProbeIo(calls.clone())).is_err());
    }
    for _ in 0..4 {
        assert_eq!(core.step().unwrap(), Step::Executed);
    }
    assert_eq!(
        &*calls.borrow(),
        &[
            (0x4000_0000, 42u32.to_le_bytes().to_vec()),
            (0x4000_0000, vec![])
        ]
    );
    let r2 = core.vm.cpu.arch.sleigh.get_varnode("r2").unwrap();
    assert_eq!(core.vm.cpu.read_var::<u32>(r2), 7);
    assert_eq!(core.executed_instructions(), 4);
}

#[test]
fn bin_uses_configured_load_address_and_vector_table() {
    let base = memory().flash_base + 0x400;
    let mut bytes = image(&[0xbe00]);
    bytes[4..8].copy_from_slice(&(base as u32 + 0x101).to_le_bytes());
    let view = BootImageView::parse_at(
        &bytes,
        memory(),
        None,
        ImagePlacement {
            load_addr: Some(base),
            boot_vtor: None,
        },
    )
    .unwrap();
    assert_eq!(view.reset as u64, base + 0x101);
    assert_eq!(view.read_u16(base + 0x100), Some(0xbe00));
}

#[test]
fn invalid_raw_placement_is_rejected_before_boot() {
    let m = memory();
    let bytes = image(&[0xbe00]);
    for (base, vtor) in [
        (m.ram_base + m.ram_size - 128, None),
        (0x40000000, None),
        (m.flash_base, Some(m.flash_base + 4)),
        (m.flash_base, Some(m.flash_base + 512)),
        (u64::MAX - 127, None),
    ] {
        assert!(BootImageView::parse_at(
            &bytes,
            m,
            None,
            ImagePlacement {
                load_addr: Some(base),
                boot_vtor: vtor
            }
        )
        .is_err());
    }
}

#[test]
fn thumb2_logical_instructions_update_carry_from_shifter_and_immediate() {
    // Regression test for Thumb-2 modified-immediate / shifted-register logical instructions
    // updating APSR.C from shift_carry (Ghidra ARMTHUMBinstructions.sinc `:and`/`:bic`/`:mov`/`:mvn`).
    // Exact GCC 15 -O1/-Os sequence for `(cerr < 0) ? cerr : count`:
    //   ands.w r0, r0, r0, asr #32
    //   it     cc
    //   movcc  r0, r4
    //   bkpt   #0
    let gcc_seq: &[u16] = &[0xea10, 0x0020, 0xbf38, 0x4620, 0xbe00];

    // Case 1: cerr == 0 with stale CY == 1 -> CY cleared -> movcc selects count (r4 = 4).
    let mut c = Core::new(&processors(), memory(), &image(gcc_seq)).unwrap();
    let r0 = c.vm.cpu.arch.sleigh.get_varnode("r0").unwrap();
    let r4 = c.vm.cpu.arch.sleigh.get_varnode("r4").unwrap();
    let cy = c.vm.cpu.arch.sleigh.get_varnode("CY").unwrap();
    let ov = c.vm.cpu.arch.sleigh.get_varnode("OV").unwrap();
    c.vm.cpu.write_var::<u32>(r0, 0);
    c.vm.cpu.write_var::<u32>(r4, 4);
    c.vm.cpu.write_var::<u8>(cy, 1);
    c.vm.cpu.write_var::<u8>(ov, 1);
    assert_eq!(c.step().unwrap(), Step::Executed); // ands.w
    assert_eq!(c.vm.cpu.read_var::<u8>(cy), 0);
    assert_eq!(c.vm.cpu.read_var::<u8>(ov), 1);
    assert_eq!(c.step().unwrap(), Step::Executed); // it cc
    assert_eq!(c.step().unwrap(), Step::Executed); // movcc r0, r4
    assert_eq!(c.vm.cpu.read_var::<u32>(r0), 4);
    assert_eq!(c.step().unwrap(), Step::Breakpoint);

    // Case 2: cerr == -2 (0xffff_fffe) with stale CY == 0 -> CY set -> movcc skipped -> r0 == -2.
    let mut c = Core::new(&processors(), memory(), &image(gcc_seq)).unwrap();
    c.vm.cpu.write_var::<u32>(r0, 0xffff_fffe);
    c.vm.cpu.write_var::<u32>(r4, 4);
    c.vm.cpu.write_var::<u8>(cy, 0);
    assert_eq!(c.step().unwrap(), Step::Executed); // ands.w
    assert_eq!(c.vm.cpu.read_var::<u8>(cy), 1);
    assert_eq!(c.vm.cpu.read_var::<u32>(r0), 0xffff_fffe);
    assert_eq!(c.step().unwrap(), Step::Executed); // it cc
    assert_eq!(c.step().unwrap(), Step::Executed); // movcc skipped
    assert_eq!(c.vm.cpu.read_var::<u32>(r0), 0xffff_fffe);
    assert_eq!(c.step().unwrap(), Step::Breakpoint);

    // Case 3: Verify all remaining fixed Thumb-2 logical encodings update CY from imm/shifter:
    //   ands.w r1, r1, #0x80000000 (CY=1) ; ands.w r1, r1, #0x40000000 (CY=0)
    //   bics.w r2, r2, #0x80000000 (CY=1) ; bics.w r2, r2, #0x40000000 (CY=0)
    //   movs.w r3, #0x80000000     (CY=1) ; movs.w r3, #0x40000000     (CY=0)
    //   mvns.w r5, #0x80000000     (CY=1) ; mvns.w r5, #0x40000000     (CY=0)
    //   mvns.w r6, r6, asr #32     (CY=bit31(r6)=0 when r6=0x1234)
    let all_ops: &[u16] = &[
        0xf011, 0x4100, // ands.w r1, r1, #0x80000000 -> CY=1
        0xf011, 0x4180, // ands.w r1, r1, #0x40000000 -> CY=0
        0xf032, 0x4200, // bics.w r2, r2, #0x80000000 -> CY=1
        0xf032, 0x4280, // bics.w r2, r2, #0x40000000 -> CY=0
        0xf05f, 0x4300, // movs.w r3, #0x80000000     -> CY=1
        0xf05f, 0x4380, // movs.w r3, #0x40000000     -> CY=0
        0xf07f, 0x4500, // mvns.w r5, #0x80000000     -> CY=1
        0xf07f, 0x4580, // mvns.w r5, #0x40000000     -> CY=0
        0xea7f, 0x0626, // mvns.w r6, r6, asr #32     -> CY=0 (from r6=0x1234)
        0xbe00, // bkpt #0
    ];
    let mut c = Core::new(&processors(), memory(), &image(all_ops)).unwrap();
    let r6 = c.vm.cpu.arch.sleigh.get_varnode("r6").unwrap();
    c.vm.cpu.write_var::<u32>(r6, 0x1234);
    c.vm.cpu.write_var::<u8>(cy, 0);
    for (step_idx, expected_cy) in [1u8, 0, 1, 0, 1, 0, 1, 0].into_iter().enumerate() {
        assert_eq!(c.step().unwrap(), Step::Executed, "step {step_idx}");
        assert_eq!(c.vm.cpu.read_var::<u8>(cy), expected_cy, "step {step_idx}");
    }
    // Force CY=1 before mvns.w r6, r6, asr #32 to verify it actively clears CY.
    c.vm.cpu.write_var::<u8>(cy, 1);
    assert_eq!(c.step().unwrap(), Step::Executed);
    assert_eq!(c.vm.cpu.read_var::<u8>(cy), 0);
    assert_eq!(c.vm.cpu.read_var::<u32>(r6), 0xffff_ffff);
    assert_eq!(c.step().unwrap(), Step::Breakpoint);
}

#[test]
fn bypass_fetch_and_instruction_traps_preserve_faulting_it_slot() {
    use icicle_vm::cpu::ExceptionCode as E;
    for jit in [false, true] {
        for (opcode, expected) in [
            (0xde00, E::InvalidInstruction),
            (0xbe00, E::SoftwareBreakpoint),
            (0x6801, E::ExecViolation),
        ] {
            let mut c = Core::new(
                &processors(),
                memory(),
                &image(&[0x2000, 0xbf04, opcode, 0x222a, 0xbe00]),
            )
            .unwrap();
            c.set_jit(jit, 0);
            for _ in 0..2 {
                c.step().unwrap();
            }
            let pc = c.pc();
            c.set_it_state(c.it_state());
            let count = c.executed_instructions();
            if expected == E::ExecViolation {
                c.vm.cpu
                    .mem
                    .update_perm(pc, 2, perm::READ | perm::INIT)
                    .unwrap();
            }
            let result = c.step();
            if expected == E::SoftwareBreakpoint {
                assert_eq!(result.unwrap(), Step::Breakpoint);
            } else {
                assert!(matches!(result, Err(CoreError::Execution { .. })));
            }
            assert_eq!(c.vm.cpu.exception.code, expected as u32);
            assert_eq!((c.pc(), c.it_state()), (pc, 4));
            assert_eq!(c.vm.cpu.block_id, u64::MAX);
            assert_eq!(
                c.executed_instructions(),
                count + u64::from(expected != E::ExecViolation)
            );
        }
    }
}

#[test]
fn all_it_encodings_round_trip_through_split_xpsr_bits() {
    for it in 0..=u8::MAX {
        let bits = encode_it_in_xpsr(it);
        assert_eq!(bits & !0x0600_fc00, 0);
        assert_eq!(decode_it_from_xpsr(bits | !0x0600_fc00), it);
    }
    for it in [0, 0xe8, 0xe4, 0x9b] {
        assert!(is_valid_it_state(it));
    }
    for it in [0x10, 0x80, 0xf8, 0xec] {
        assert!(!is_valid_it_state(it));
    }
}

#[test]
fn it_decode_context_matches_native_for_every_condition_field() {
    // Walk every legal encoding in one image so consecutive IT blocks and
    // normal lifter truncation are also exercised. Each slot has a distinct effect.
    let mut code = Vec::new();
    let mut blocks = Vec::new();
    for cond in 0u8..15 {
        for mask in 1u8..16 {
            let it = (cond << 4) | mask;
            if !is_valid_it_state(it) {
                continue;
            }
            let slots = 4 - mask.trailing_zeros() as usize;
            code.push(0xbf00 | u16::from(it));
            code.extend((0..slots).map(|i| 0x3001 + ((i as u16) << 8)));
            blocks.push((it, slots));
        }
    }
    code.push(0xbe00);
    let bytes = image(&code);
    for flags in [0x0000_0000, 0xf000_0000, 0x3000_0000, 0x9000_0000] {
        let new_core = || Core::new(&processors(), memory(), &bytes).unwrap();
        let (mut native, mut resumed) = (new_core(), new_core());
        native.write_xpsr(flags);
        resumed.write_xpsr(flags);
        for &(it, slots) in &blocks {
            for c in [&mut native, &mut resumed] {
                assert_eq!(c.step().unwrap(), Step::Executed);
                assert_eq!(c.it_state(), it);
            }
            resumed.set_it_state(it);
            for _ in 0..slots {
                assert_eq!(native.step().unwrap(), Step::Executed);
                assert_eq!(resumed.step().unwrap(), Step::Executed);
                assert_eq!(
                    native.registers(),
                    resumed.registers(),
                    "IT={it:02x}, flags={flags:x}"
                );
            }
        }
    }
}
