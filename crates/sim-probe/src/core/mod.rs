//! Icicle/SLEIGH adapter. This module does not interpret Thumb instructions.
//! Supports both single-instruction interpreter baseline and tiered Cranelift JIT chunks.
mod disasm;
mod dsp;
mod elf_sym;
pub mod fpu;
mod ihex;
mod image;
mod it;

pub(crate) use it::{advance_it_state, decode_it_from_xpsr, encode_it_in_xpsr, is_valid_it_state};
mod protection;
#[cfg(test)]
pub(crate) mod tests;
pub(crate) use protection::AppliedMpu;

pub use disasm::{DecodedInsn, RegId, StaticDecoder};
pub use elf_sym::{parse_u64, ElfSection, ElfSymbols, FuncSymbolEntry, SymbolInfo};
pub use image::{BootImageView, ImagePlacement};
use std::path::Path;

use icicle_vm::{
    cpu::{
        lifter::PcodeOpEffect,
        mem::{perm, Mapping, MemError},
        Config, Cpu, ExceptionCode, ValueSource,
    },
    Vm, VmExit,
};

/// Forces JIT-cached writes to `fpscr` (e.g. `VMSR FPSCR`, `VLDR FPSCR`) to flush to
/// `cpu.regs` immediately via `Op::Hook` (`varnode_fence`), so subsequent FPU `PcodeOp`
/// helpers in the same JIT block never observe stale rounding mode / FZ / DN / IXC bits.
struct FpscrSyncInjector {
    fpscr: pcode::VarNode,
    sync_hook: pcode::HookId,
    fp_ops: Vec<pcode::PcodeOpId>,
}

impl icicle_vm::injector::CodeInjector for FpscrSyncInjector {
    fn inject(
        &mut self,
        _cpu: &mut Cpu,
        group: &icicle_vm::cpu::BlockGroup,
        code: &mut icicle_vm::cpu::BlockTable,
    ) {
        for id in group.range() {
            let block = &mut code.blocks[id];
            if !block
                .pcode
                .instructions
                .iter()
                .any(|s| s.output.id == self.fpscr.id)
            {
                continue;
            }
            let insns = &block.pcode.instructions;
            let mut slice_start = 0usize;
            let mut sync_after = Vec::new();
            while slice_start < insns.len() {
                let mut slice_end = slice_start + 1;
                while slice_end < insns.len()
                    && !matches!(insns[slice_end].op, pcode::Op::InstructionMarker)
                {
                    slice_end += 1;
                }
                let slice = &insns[slice_start..slice_end];
                let has_fp_helper = slice.iter().any(|s| match s.op {
                    pcode::Op::PcodeOp(op_id) => self.fp_ops.contains(&op_id),
                    _ => false,
                });
                if !has_fp_helper {
                    for (off, s) in slice.iter().enumerate() {
                        if s.output.id == self.fpscr.id {
                            sync_after.push(slice_start + off);
                        }
                    }
                }
                slice_start = slice_end;
            }
            if sync_after.is_empty() {
                continue;
            }
            let old = std::mem::take(&mut block.pcode.instructions);
            let mut next_sync = sync_after.into_iter().peekable();
            for (idx, stmt) in old.into_iter().enumerate() {
                block.pcode.instructions.push(stmt);
                if next_sync.peek() == Some(&idx) {
                    next_sync.next();
                    block
                        .pcode
                        .instructions
                        .push(pcode::Op::Hook(self.sync_hook).into());
                }
            }
            code.modified.insert(id);
        }
    }
}

fn declare_helper_effects(vm: &mut Vm) {
    let mut set = |name: &str, effect: PcodeOpEffect| {
        if let Some(id) = vm.cpu.arch.sleigh.get_userop(name) {
            vm.lifter.set_pcodeop_effect(id, effect);
        }
    };
    for name in [
        "SignedSaturate",
        "SignedDoesSaturate",
        "UnsignedSaturate",
        "UnsignedDoesSaturate",
        "Absolute",
        "SatQ",
        "ReverseBitOrder",
        "count_leading_zeros",
        "count_leading_zeroes",
        "countLeadingZeros",
        "count_leading_ones",
        "countLeadingOnes",
        "HintYield",
        "HintDebug",
        "HintPreloadData",
        "HintPreloadDataForWrite",
        "HintPreloadInstruction",
        "DataMemoryBarrier",
        "DataSynchronizationBarrier",
        "InstructionSynchronizationBarrier",
        "consumptionOfSpeculativeDataBarrier",
        "physicalSpeculativeStoreBypassBarrier",
    ] {
        set(name, PcodeOpEffect::Pure);
    }
    for (name, _) in fpu::HELPERS {
        set(name, PcodeOpEffect::Opaque);
    }
    for name in [
        "getMainStackPointer",
        "getProcessStackPointer",
        "getMainStackPointerLimit",
        "getProcessStackPointerLimit",
        "getBasePriority",
        "getCurrentExceptionNumber",
        "isCurrentModePrivileged",
        "isThreadModePrivileged",
        "isThreadMode",
        "isUsingMainStack",
        "isIRQinterruptsEnabled",
        "isFIQinterruptsEnabled",
        "readControlRegister",
    ] {
        set(name, PcodeOpEffect::ReadsRegisters);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryLayout {
    pub flash_base: u64,
    pub flash_size: u64,
    pub ram_base: u64,
    pub ram_size: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuRegisters {
    pub r: [u32; 13],
    pub sp: u32,
    pub lr: u32,
    pub pc: u32,
    pub xpsr: u32,
    pub msp: u32,
    pub psp: u32,
    pub primask: u32,
    pub basepri: u32,
    pub faultmask: u32,
    pub control: u32,
    pub msplim: u32,
    pub psplim: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoreError {
    FpDiagnostic(fpu::FpEvent, fpu::FpAction),
    Build(String),
    InvalidAccess {
        address: u64,
        operation: &'static str,
    },
    InvalidImage(&'static str),
    Memory {
        address: u64,
        error: MemError,
    },
    Execution {
        pc: u64,
        exit: String,
    },
    NoProgress {
        pc: u64,
    },
}
impl std::fmt::Display for CoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for CoreError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Svc,
    Executed,
    Breakpoint,
    Wfi,
    Wfe,
}

fn contains(base: u64, size: u64, address: u64, len: u64) -> bool {
    address >= base
        && address
            .checked_add(len)
            .zip(base.checked_add(size))
            .is_some_and(|(end, region_end)| end <= region_end)
}

pub struct Core {
    fp_diag: fpu::FpDiag,
    pub(crate) boot_alias: Option<u64>,
    code_epoch: u64,
    code_identity: std::rc::Rc<()>,
    pub(crate) xip: Option<(u64, std::rc::Rc<Vec<u8>>)>,
    readonly_data: Vec<(u64, u64)>,
    extra_ram: Option<RamBank>,
    pub(crate) vm: Vm,
    event: pcode::VarNode,
    itstate: pcode::VarNode,
    it_ctx_fields: it::ItContext,
    bypass_lifter: icicle_vm::cpu::lifter::BlockLifter,
    bypass_injectors: it::SharedInjectors,
    bypass_fault_width: u8,
    memory: MemoryLayout,
    pub(crate) boot_vtor: u64,
    ram_code: Option<(u64, u64)>,
    symbols: ElfSymbols,
}
impl crate::dma::DmaMemory for Core {
    fn read(&mut self, address: u32, width: u8) -> Option<u32> {
        let a = u64::from(address);
        let w = u64::from(width);
        if !matches!(width, 1 | 2 | 4)
            || !a.is_multiple_of(w)
            || (!self.dma_ram_contains(a, w)
                && !self.flash_contains(a, w)
                && !self.xip_contains(a, w))
        {
            return None;
        }
        match width {
            1 => self
                .vm
                .cpu
                .mem
                .read::<1>(a, perm::NONE)
                .ok()
                .map(|v| u32::from(v[0])),
            2 => self
                .vm
                .cpu
                .mem
                .read::<2>(a, perm::NONE)
                .ok()
                .map(|v| u32::from(u16::from_le_bytes(v))),
            4 => self
                .vm
                .cpu
                .mem
                .read::<4>(a, perm::NONE)
                .ok()
                .map(u32::from_le_bytes),
            _ => None,
        }
    }
    fn write(&mut self, address: u32, width: u8, value: u32) -> bool {
        let a = u64::from(address);
        let w = u64::from(width);
        if !matches!(width, 1 | 2 | 4) || !a.is_multiple_of(w) {
            return false;
        }
        // Legacy BusPort acknowledges DMA writes to readable ROM without
        // changing it. Only CPU stores use the Flash programming controller.
        if self.flash_contains(a, w) {
            return true;
        }
        if !self.dma_ram_contains(a, w) {
            return false;
        }
        self.write_ram_bytes(a, &value.to_le_bytes()[..usize::from(width)])
            .is_ok()
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RamBank {
    pub base: u64,
    pub size: u64,
    pub dma: bool,
}

/// Complete architectural CPU + physical/virtual memory snapshot (COW via `icicle_vm::Snapshot`).
pub(crate) struct CoreSnapshot {
    fp_diag: fpu::FpDiag,
    pub(crate) vm: icicle_vm::Snapshot,
    pub(crate) boot_alias: Option<u64>,
    pub(crate) code_epoch: u64,
    code_identity: std::rc::Rc<()>,
    pub(crate) xip: Option<(u64, std::rc::Rc<Vec<u8>>)>,
    pub(crate) memory: MemoryLayout,
    pub(crate) extra_ram: Option<RamBank>,
    pub(crate) register_count: usize,
}
impl Core {
    pub fn new(processors: &Path, memory: MemoryLayout, image: &[u8]) -> Result<Self, CoreError> {
        Self::with_bank(processors, memory, image, None, Default::default())
    }
    pub(crate) fn with_bank(
        processors: &Path,
        memory: MemoryLayout,
        image: &[u8],
        extra_ram: Option<RamBank>,
        placement: ImagePlacement,
    ) -> Result<Self, CoreError> {
        Self::with_partitions(processors, memory, image, extra_ram, placement, &[], &[])
    }
    /// Contiguous banks share the load aperture but retain separate VM mappings.
    pub(crate) fn with_partitions(
        processors: &Path,
        memory: MemoryLayout,
        image: &[u8],
        extra_ram: Option<RamBank>,
        placement: ImagePlacement,
        flash_sizes: &[u64],
        ram_sizes: &[u64],
    ) -> Result<Self, CoreError> {
        let flash_end = memory.flash_base.checked_add(memory.flash_size);
        let ram_end = memory.ram_base.checked_add(memory.ram_size);
        if memory.flash_size == 0
            || memory.ram_size == 0
            || flash_end.is_none_or(|end| end > (1u64 << 32))
            || ram_end.is_none_or(|end| end > (1u64 << 32))
            || (memory.flash_base < ram_end.unwrap() && memory.ram_base < flash_end.unwrap())
        {
            return Err(CoreError::InvalidImage("invalid memory layout"));
        }
        let image::BootImage {
            sp,
            reset,
            big,
            segments,
            ..
        } = image::BootImage::parse(image, memory, extra_ram, placement)?;
        // ARM triple retains the explicit Thumb mode index (1). The language is M-profile.
        let config = Config {
            enable_jit: false,
            enable_shadow_stack: false,
            enable_recompilation: false,
            optimize_instructions: false,
            optimize_block: false,
            ..Config::from_target_triple("armv7m-none-eabi")
        };
        let mut vm = icicle_vm::build_with_language(&config, processors, Some("ARM:LE:32:v8-m"))
            .map_err(|e| CoreError::Build(e.to_string()))?;
        // Token matchers are compiled from LE Thumb; the interpreter/JIT use this flag for data loads/stores.
        vm.cpu.arch.sleigh.big_endian = big;
        if big {
            vm.rebuild_jit();
        }
        let event = vm
            .cpu
            .arch
            .sleigh
            .add_custom_reg("_cortexm_event", 1)
            .ok_or_else(|| CoreError::Build("cannot allocate event register".into()))?;
        vm.cpu.write_var(event, 0u8);
        let itstate = vm
            .cpu
            .arch
            .sleigh
            .add_custom_reg("_cortexm_itstate", 1)
            .ok_or_else(|| CoreError::Build("cannot allocate IT state register".into()))?;
        vm.cpu.write_var(itstate, 0u8);
        let it_ctx_fields = it::ItContext::new(&vm.cpu)?;
        let bypass_lifter = it::bypass_lifter(&mut vm.cpu)?;
        let bypass_injectors = it::SharedInjectors::default();
        // Instrument guest effects first so the IT body-entry rollback precedes even alignment hooks.
        vm.add_injector(bypass_injectors.clone());
        vm.add_injector(it::ItInjector(itstate));
        declare_helper_effects(&mut vm);
        for (n, size) in [("_fp_fast", 1), ("_fp_pending", 4)] {
            let v = vm
                .cpu
                .arch
                .sleigh
                .add_custom_reg(n, size)
                .ok_or_else(|| CoreError::Build("FP register allocation failed".into()))?;
            vm.cpu.write_trunc(v, u32::from(n == "_fp_fast"));
        }
        icicle_vm::builder_register_helpers(&mut vm, fpu::HELPERS);
        let fpscr = vm
            .cpu
            .arch
            .sleigh
            .get_varnode("fpscr")
            .ok_or_else(|| CoreError::Build("missing fpscr register".into()))?;
        let fp_ops: Vec<pcode::PcodeOpId> = fpu::HELPERS
            .iter()
            .filter_map(|(name, _)| vm.cpu.arch.sleigh.get_userop(name))
            .collect();
        let fpscr_sync_hook = vm.cpu.add_hook(|_cpu: &mut Cpu, _pc: u64| {});
        vm.add_injector(FpscrSyncInjector {
            fpscr,
            sync_hook: fpscr_sync_hook,
            fp_ops,
        });
        icicle_vm::builder_register_helpers(&mut vm, dsp::HELPERS);
        icicle_vm::builder_register_helpers(
            &mut vm,
            &[
                ("SendEvent", |cpu, _, _| {
                    let reg = cpu.arch.sleigh.get_varnode("_cortexm_event").unwrap();
                    cpu.write_var(reg, 1u8);
                }),
                ("consumeLocalEvent", |cpu, dst, _| {
                    let reg = cpu.arch.sleigh.get_varnode("_cortexm_event").unwrap();
                    let v = cpu.read_var::<u8>(reg);
                    cpu.write_var(reg, 0u8);
                    cpu.write_var(dst, v);
                }),
            ],
        );
        let mut regions = Vec::new();
        for (mut base, total, sizes, permissions, fill) in [
            (
                memory.flash_base,
                memory.flash_size,
                flash_sizes,
                perm::READ | perm::EXEC,
                0xff,
            ),
            (
                memory.ram_base,
                memory.ram_size,
                ram_sizes,
                perm::READ | perm::WRITE,
                0,
            ),
        ] {
            if sizes.is_empty() {
                regions.push((base, total, permissions, fill));
                continue;
            }
            let mut remaining = total;
            for &size in sizes {
                if size == 0 || size > remaining {
                    return Err(CoreError::InvalidImage("invalid bank size"));
                }
                regions.push((base, size, permissions, fill));
                remaining -= size;
                base += size;
            }
            if remaining != 0 {
                return Err(CoreError::InvalidImage("incomplete memory bank layout"));
            }
        }
        for (base, size, permissions, fill) in regions {
            if !vm.cpu.mem.map_memory_len(
                base,
                size,
                Mapping {
                    perm: permissions | perm::INIT,
                    value: fill,
                },
            ) {
                return Err(CoreError::InvalidImage(
                    "memory regions overlap or cannot be mapped",
                ));
            }
        }
        if let Some(bank) = extra_ram {
            if !vm.cpu.mem.map_memory_len(
                bank.base,
                bank.size,
                Mapping {
                    perm: perm::READ | perm::WRITE | perm::INIT,
                    value: 0,
                },
            ) {
                return Err(CoreError::InvalidImage("secondary RAM overlap"));
            }
        }
        for (address, bytes) in segments {
            if !contains(
                memory.flash_base,
                memory.flash_size,
                address,
                bytes.len() as u64,
            ) {
                vm.cpu
                    .mem
                    .update_perm(
                        address,
                        bytes.len() as u64,
                        perm::READ | perm::WRITE | perm::EXEC | perm::INIT,
                    )
                    .map_err(|error| CoreError::Memory { address, error })?;
            }
            vm.cpu
                .mem
                .write_bytes(address, &bytes, perm::NONE)
                .map_err(|error| CoreError::Memory { address, error })?;
        }
        (vm.cpu.arch.on_boot)(&mut vm.cpu, u64::from(reset));
        vm.cpu.write_var::<u32>(vm.cpu.arch.reg_sp, sp);
        let symbols = ElfSymbols::parse(image);
        Ok(Self {
            fp_diag: Default::default(),
            boot_alias: None,
            code_epoch: 0,
            code_identity: Default::default(),
            readonly_data: Vec::new(),
            xip: None,
            extra_ram,
            vm,
            event,
            itstate,
            it_ctx_fields,
            bypass_lifter,
            bypass_injectors,
            bypass_fault_width: 0,
            memory,
            ram_code: placement
                .load_addr
                .filter(|a| !contains(memory.flash_base, memory.flash_size, *a, 1))
                .map(|a| (a, image.len() as u64)),
            boot_vtor: placement
                .boot_vtor
                .or(placement.load_addr)
                .unwrap_or(memory.flash_base),
            symbols,
        })
    }
    pub(crate) fn set_jit(&mut self, enable: bool, hot_threshold: u32) {
        self.set_execution_policy(enable, hot_threshold, enable && cfg!(feature = "jit"));
    }
    pub(crate) fn set_execution_policy(
        &mut self,
        enable: bool,
        hot_threshold: u32,
        optimize: bool,
    ) {
        let enable = enable && cfg!(feature = "jit");
        let changed = self.vm.enable_jit != enable
            || self.vm.jit_hot_threshold != if enable { hot_threshold } else { 0 }
            || self.vm.lifter.settings.optimize != optimize
            || self.vm.lifter.settings.optimize_block != optimize;
        self.vm.enable_jit = enable;
        self.vm.jit_hot_threshold = if enable { hot_threshold } else { 0 };
        self.vm.lifter.settings.optimize = optimize;
        self.vm.lifter.settings.optimize_block = optimize;
        if changed {
            self.invalidate_code_cache();
        }
    }
    pub(crate) fn invalidate_code_cache(&mut self) {
        self.vm.jit.clear();
        self.vm.code.flush_code();
        self.reset_translation_cursor();
    }

    fn reset_translation_cursor(&mut self) {
        self.vm.cpu.block_id = u64::MAX;
        self.vm.cpu.block_offset = 0;
        self.vm.cpu.jit_inst_offset = 0;
    }

    /// Record that executable code or translation injectors changed, bumping `code_epoch`
    /// and flushing lifted/JIT caches so subsequent snapshot restores stay sound.
    pub(crate) fn mark_code_modified(&mut self) {
        self.advance_code_identity();
        self.invalidate_code_cache();
    }

    fn advance_code_identity(&mut self) {
        self.code_epoch = self.code_epoch.wrapping_add(1);
        self.code_identity = Default::default();
    }

    /// Only the controller's committed, range-checked writes use this path.
    /// Compare against the actual lifted blocks, not ELF sections or current
    /// page flags (a snapshot can restore older flags with a warm cache).
    pub(crate) fn flash_written(&mut self, first: u64, last: u64) {
        // Icicle's instruction lifter reads a 16-byte decode window. Include
        // the trailing attempt at block.end: even a failed decode can be
        // cached as an invalid exit. Include the whole of every touched page.
        const DECODE_BYTES: u64 = 16;
        let mask = self.vm.cpu.mem.page_size() - 1;
        let touches = |base: u64| {
            let lo = (base + (first - self.memory.flash_base)) & !mask;
            let hi = (base + (last - self.memory.flash_base)) | mask;
            self.vm.code.blocks.iter().any(|b| {
                b.end < b.start || (b.start <= hi && b.end.saturating_add(DECODE_BYTES - 1) >= lo)
            })
        };
        if touches(self.memory.flash_base) || self.boot_alias.is_some_and(touches) {
            self.mark_code_modified();
        } else {
            // Data can later be executed or restored along a different branch.
            // Never reuse the old snapshot identity or the in-flight cursor.
            self.advance_code_identity();
            self.reset_translation_cursor();
        }
    }

    pub(crate) fn code_epoch(&self) -> u64 {
        self.code_epoch
    }

    pub(crate) fn snapshot(&mut self) -> CoreSnapshot {
        CoreSnapshot {
            fp_diag: self.fp_diag.clone(),
            vm: self.vm.snapshot(),
            boot_alias: self.boot_alias,
            code_epoch: self.code_epoch,
            code_identity: self.code_identity.clone(),
            xip: self.xip.clone(),
            memory: self.memory,
            extra_ram: self.extra_ram,
            register_count: self.vm.cpu.arch.sleigh.num_registers(),
        }
    }

    pub(crate) fn restore(
        &mut self,
        snap: &CoreSnapshot,
        applied: &AppliedMpu,
    ) -> Result<(), String> {
        if self.memory != snap.memory || self.extra_ram != snap.extra_ram {
            return Err("incompatible snapshot memory layout".into());
        }
        if self.vm.cpu.arch.sleigh.num_registers() != snap.register_count {
            return Err("incompatible snapshot CPU architecture register table".into());
        }
        // Equal epoch numbers can belong to different branches of a snapshot.
        let code_changed = !std::rc::Rc::ptr_eq(&self.code_identity, &snap.code_identity)
            || self.ram_code_changed(snap, applied);
        self.code_identity = snap.code_identity.clone();
        let old_fp = self.fp_diag.enabled();
        self.fp_diag = snap.fp_diag.clone();
        self.vm.restore(&snap.vm);
        self.xip = snap.xip.clone();
        self.bypass_fault_width = 0;
        self.sync_fp_helpers(old_fp);
        self.boot_alias = snap.boot_alias;
        self.code_epoch = snap.code_epoch;
        if code_changed {
            self.invalidate_code_cache();
        } else {
            // Executable Flash bytes and translation injectors are unchanged since the snapshot:
            // preserve the warm Cranelift JIT cache and only reset the active block cursor.
            self.reset_translation_cursor();
        }
        Ok(())
    }

    pub(crate) fn fault_access_width(&self) -> u8 {
        if self.bypass_fault_width != 0 {
            return self.bypass_fault_width;
        }
        let vm = &self.vm;
        vm.code
            .blocks
            .get(vm.cpu.block_id as usize)
            .and_then(|b| b.pcode.instructions.get(vm.cpu.block_offset as usize))
            .map_or(0, it::access_width)
    }
    pub fn pc(&self) -> u64 {
        self.vm.cpu.read_pc()
    }
    /// Factory data and the unimplemented system ROM are readable, not executable.
    fn xip_contains(&self, address: u64, n: u64) -> bool {
        self.xip
            .as_ref()
            .is_some_and(|(base, image)| contains(*base, image.len() as u64, address, n))
    }
    /// Project an immutable external code image into Icicle. Changes require a
    /// complete translation barrier even when the same address is reused.
    pub(crate) fn sync_xip(
        &mut self,
        base: u64,
        image: Option<std::rc::Rc<Vec<u8>>>,
    ) -> Result<bool, CoreError> {
        match (&self.xip, &image) {
            (None, None) => return Ok(false),
            (Some((a, b)), Some(v)) if *a == base && std::rc::Rc::ptr_eq(b, v) => return Ok(false),
            _ => {}
        }
        self.mark_code_modified();
        let mem = &mut self.vm.cpu.mem;
        if let Some((old, v)) = self.xip.take() {
            if !mem.unmap_memory_len(old, v.len() as u64) {
                return Err(CoreError::InvalidImage("cannot revoke XIP"));
            }
        }
        if let Some(data) = image {
            if !mem.map_memory_len(
                base,
                data.len() as u64,
                Mapping {
                    perm: perm::READ | perm::EXEC | perm::INIT,
                    value: 255,
                },
            ) {
                return Err(CoreError::InvalidImage("XIP aperture conflict"));
            }
            let page = mem.page_size() as usize;
            for (i, bytes) in data.chunks(page).enumerate() {
                if bytes.iter().any(|&b| b != 255) {
                    let address = base + (page * i) as u64;
                    mem.write_bytes(address, bytes, perm::NONE)
                        .map_err(|error| CoreError::Memory { address, error })?;
                }
            }
            self.xip = Some((base, data));
        }
        Ok(true)
    }
    pub(crate) fn map_readonly(
        &mut self,
        base: u64,
        size: u64,
        fill: u8,
        initial: &[u8],
    ) -> Result<(), CoreError> {
        if size == 0
            || initial.len() as u64 > size
            || base.checked_add(size).is_none_or(|v| v > 1u64 << 32)
            || !self.vm.cpu.mem.map_memory_len(
                base,
                size,
                Mapping {
                    perm: perm::READ | perm::INIT,
                    value: fill,
                },
            )
        {
            return Err(CoreError::InvalidImage("invalid read-only data region"));
        }
        if !initial.is_empty() {
            self.vm
                .cpu
                .mem
                .write_bytes(base, initial, perm::NONE)
                .map_err(|error| CoreError::Memory {
                    address: base,
                    error,
                })?;
        }
        self.readonly_data.push((base, size));
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn install_boot_alias(&mut self) -> Result<(), CoreError> {
        self.install_boot_alias_at(0)
    }
    pub(crate) fn install_boot_alias_at(&mut self, base: u64) -> Result<(), CoreError> {
        // Permissions live on physical pages: the boot alias needs its own copy.
        let mem = &mut self.vm.cpu.mem;
        if !mem.map_memory_len(
            base,
            self.memory.flash_size,
            Mapping {
                perm: perm::READ | perm::EXEC | perm::INIT,
                value: 0xff,
            },
        ) {
            return Err(CoreError::InvalidImage("boot alias overlaps mapped memory"));
        }
        let mut page = vec![0; mem.page_size() as usize];
        for offset in (0..self.memory.flash_size).step_by(page.len()) {
            let n = (self.memory.flash_size - offset).min(page.len() as u64) as usize;
            let address = self.memory.flash_base + offset;
            // Unprogrammed Flash already has the alias mapping's erased value.
            // Keep those pages lazy instead of allocating both sides at boot.
            if matches!(mem.mapping.get_with_range(address),Some((_,hi,icicle_vm::cpu::mem::MemoryMapping::Unallocated(m))) if m.value==0xff && hi+1>=address+n as u64)
            {
                continue;
            }
            mem.read_bytes(address, &mut page[..n], perm::NONE)
                .map_err(|error| CoreError::Memory { address, error })?;
            if page[..n].iter().any(|b| *b != 0xff) {
                mem.write_bytes(base + offset, &page[..n], perm::NONE)
                    .map_err(|error| CoreError::Memory {
                        address: offset,
                        error,
                    })?;
            }
        }
        self.boot_alias = Some(base);
        self.mark_code_modified();
        Ok(())
    }
    pub(crate) fn code_contains(&self, addr: u64, len: u64) -> bool {
        self.flash_contains(addr, len)
            || self
                .ram_code
                .is_some_and(|(b, s)| contains(b, s, addr, len))
    }
    pub(crate) fn readonly_banks(&self) -> &[(u64, u64)] {
        &self.readonly_data
    }
    pub(crate) fn flash_contains(&self, address: u64, len: u64) -> bool {
        contains(self.memory.flash_base, self.memory.flash_size, address, len)
            || self
                .boot_alias
                .is_some_and(|a| contains(a, self.memory.flash_size, address, len))
    }
    pub fn set_fp_action(&mut self, kind: &str, action: fpu::FpAction) -> Result<(), String> {
        let old = self.fp_diag.enabled();
        self.fp_diag.set_action(kind, action)?;
        self.sync_fp_helpers(old);
        Ok(())
    }
    fn sync_fp_helpers(&mut self, previous: bool) {
        if self.fp_diag.enabled() != previous {
            let helpers = if previous {
                fpu::HELPERS
            } else {
                fpu::helpers::<true>()
            };
            icicle_vm::builder_register_helpers(&mut self.vm, helpers);
            self.invalidate_code_cache();
        }
    }
    pub fn fp_action(&self, kind: crate::core::fpu::FpErr) -> crate::core::fpu::FpAction {
        self.fp_diag().actions()[kind as usize]
    }
    pub fn fp_counts(&self) -> &[u64; 8] {
        &self.fp_diag().counts
    }
    pub fn fp_records(&self) -> &[crate::core::fpu::FpEvent] {
        &self.fp_diag().first
    }
    pub fn fp_diag(&self) -> &fpu::FpDiag {
        &self.fp_diag
    }
    pub fn fp_exact(&self) -> bool {
        let cpu = &self.vm.cpu;
        cpu.read_var::<u8>(cpu.arch.sleigh.get_varnode("_fp_fast").unwrap()) == 0
    }
    pub fn set_fp_exact(&mut self, exact: bool) {
        let v = self.vm.cpu.arch.sleigh.get_varnode("_fp_fast").unwrap();
        self.vm.cpu.write_var(v, u8::from(!exact));
    }
    pub(crate) fn system_reset(&mut self) -> Result<(), CoreError> {
        let sp = self.read_u32(self.boot_vtor)? & !3;
        let reset = self.read_u32(self.boot_vtor + 4)?;
        let exact = self.fp_exact();
        let executed = self.vm.cpu.icount;
        self.vm.cpu.exception.clear();
        (self.vm.cpu.arch.on_boot)(&mut self.vm.cpu, u64::from(reset));
        self.set_fp_exact(exact);
        self.vm.cpu.icount = executed;
        self.vm.cpu.write_var::<u32>(self.vm.cpu.arch.reg_sp, sp);
        self.vm.cpu.write_pc(u64::from(reset & !1));
        self.clear_it_state();
        self.bypass_fault_width = 0;
        self.vm.cpu.write_var(self.event, 0u8);
        self.vm.cpu.exit_requested = false;
        self.vm.cpu.jit_inst_offset = 0;
        Ok(())
    }
    pub fn stack_pointer(&self) -> u32 {
        self.vm.cpu.read_var(self.vm.cpu.arch.reg_sp)
    }
    pub fn executed_instructions(&self) -> u64 {
        self.vm.cpu.icount
    }

    pub(crate) fn it_state(&self) -> u8 {
        self.vm.cpu.read_var(self.itstate)
    }
    pub(crate) fn at_exception_boundary(&self) -> bool {
        self.it_state() == 0
    }
    pub(crate) fn set_it_state(&mut self, it: u8) {
        self.vm.cpu.write_var(self.itstate, it);
        self.vm.cpu.block_id = u64::MAX;
        self.vm.cpu.block_offset = 0;
        self.vm.cpu.jit_inst_offset = 0;
    }
    pub(crate) fn clear_it_state(&mut self) {
        self.set_it_state(0);
    }
    pub(crate) fn signal_event(&mut self) {
        self.vm.cpu.write_var(self.event, 1u8);
    }
    fn resume_retired(&mut self) {
        self.vm.cpu.resume_next();
        self.vm.cpu.exception.clear();
        let it = self.it_state();
        if it != 0 {
            self.set_it_state(advance_it_state(it));
        }
    }
    pub fn map_io(
        &mut self,
        base: u64,
        size: u64,
        handler: impl icicle_vm::cpu::mem::IoMemory + 'static,
    ) -> Result<(), CoreError> {
        if size == 0 || base.checked_add(size).is_none_or(|end| end > (1u64 << 32)) {
            return Err(CoreError::InvalidAccess {
                address: base,
                operation: "invalid IO range",
            });
        }
        let io = self.vm.cpu.mem.register_io_handler(handler);
        if !self.vm.cpu.mem.map_memory_len(base, size, io) {
            return Err(CoreError::InvalidAccess {
                address: base,
                operation: "IO region overlaps mapped memory",
            });
        }
        Ok(())
    }

    pub(crate) fn ram_contains(&self, address: u64, len: u64) -> bool {
        contains(self.memory.ram_base, self.memory.ram_size, address, len)
            || self
                .extra_ram
                .is_some_and(|b| contains(b.base, b.size, address, len))
    }
    fn dma_ram_contains(&self, address: u64, len: u64) -> bool {
        contains(self.memory.ram_base, self.memory.ram_size, address, len)
            || self
                .extra_ram
                .is_some_and(|b| b.dma && contains(b.base, b.size, address, len))
    }

    pub fn write_u32(&mut self, address: u64, value: u32) -> Result<(), CoreError> {
        if !self.ram_contains(address, 4) {
            return Err(CoreError::InvalidAccess {
                address,
                operation: "write requires RAM",
            });
        }
        self.prepare_host_write(address, 4)?;
        self.vm
            .cpu
            .mem
            .write(
                address,
                if self.vm.cpu.arch.sleigh.big_endian {
                    value.to_be_bytes()
                } else {
                    value.to_le_bytes()
                },
                perm::NONE,
            )
            .map_err(|error| CoreError::Memory { address, error })
    }

    /// Observation only: never invokes side-effectful MMIO read handlers.
    pub fn read_u32(&mut self, address: u64) -> Result<u32, CoreError> {
        let bytes = self.read_bytes::<4>(address)?;
        Ok(if self.vm.cpu.arch.sleigh.big_endian {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        })
    }
    pub fn read_bytes<const N: usize>(&mut self, address: u64) -> Result<[u8; N], CoreError> {
        if !self.ram_contains(address, N as u64)
            && !self.flash_contains(address, N as u64)
            && !self.xip_contains(address, N as u64)
            && !self
                .readonly_data
                .iter()
                .any(|&(base, size)| contains(base, size, address, N as u64))
        {
            return Err(CoreError::InvalidAccess {
                address,
                operation: "observation requires RAM or Flash",
            });
        }
        self.vm
            .cpu
            .mem
            .read::<N>(address, perm::NONE)
            .map_err(|error| CoreError::Memory { address, error })
    }
    pub fn memory(&self) -> MemoryLayout {
        self.memory
    }
    pub(crate) fn symbols_mut(&mut self) -> &mut ElfSymbols {
        &mut self.symbols
    }
    pub fn symbols(&self) -> &ElfSymbols {
        &self.symbols
    }
    pub fn is_big_endian(&self) -> bool {
        self.vm.cpu.arch.sleigh.big_endian
    }
    pub fn extra_ram_range(&self) -> Option<(u64, u64)> {
        self.extra_ram.map(|b| (b.base, b.base + b.size))
    }
    pub fn read_fpu_regs(&self) -> ([u32; 32], u32) {
        let cpu = &self.vm.cpu;
        let reg = |name: &str| -> u32 {
            cpu.arch
                .sleigh
                .get_varnode(name)
                .map_or(0, |v| cpu.read_var::<u32>(v))
        };
        let mut s = [0u32; 32];
        for (i, slot) in s.iter_mut().enumerate() {
            *slot = reg(&format!("s{i}"));
        }
        (s, reg("fpscr"))
    }
    pub fn read_reg_named(&self, name: &str) -> Result<u32, String> {
        let n = name.trim().to_ascii_lowercase();
        let regs = self.registers();
        match n.as_str() {
            "sp" => Ok(regs.sp),
            "lr" => Ok(regs.lr),
            "pc" => Ok(regs.pc),
            "xpsr" => Ok(regs.xpsr),
            "msp" => Ok(regs.msp),
            "psp" => Ok(regs.psp),
            "primask" => Ok(regs.primask),
            "basepri" => Ok(regs.basepri),
            "faultmask" => Ok(regs.faultmask),
            "control" => Ok(regs.control),
            "msplim" => Ok(regs.msplim),
            "psplim" => Ok(regs.psplim),
            "fpscr" => Ok(self.read_fpu_regs().1),
            _ => {
                if let Some(idx) = n.strip_prefix('r').and_then(|x| x.parse::<usize>().ok()) {
                    if idx < 13 {
                        return Ok(regs.r[idx]);
                    }
                    if idx == 13 {
                        return Ok(regs.sp);
                    }
                    if idx == 14 {
                        return Ok(regs.lr);
                    }
                    if idx == 15 {
                        return Ok(regs.pc);
                    }
                }
                if let Some(idx) = n.strip_prefix('s').and_then(|x| x.parse::<usize>().ok()) {
                    if idx < 32 {
                        return Ok(self.read_fpu_regs().0[idx]);
                    }
                }
                Err(format!("unknown register {name:?}"))
            }
        }
    }
    pub fn write_reg_named(&mut self, name: &str, value: u32) -> Result<(), String> {
        let n = name.trim().to_ascii_lowercase();
        match n.as_str() {
            "sp" | "r13" => {
                self.set_active_sp(value);
                return Ok(());
            }
            "pc" | "r15" => {
                self.redirect_pc(u64::from(value & !1));
                return Ok(());
            }
            "xpsr" => {
                self.write_xpsr(value);
                return Ok(());
            }
            "msp" => {
                self.write_var_named("_cortexm_msp", value);
                let ipsr = self.read_var_named("_cortexm_ipsr");
                let ctrl = self.read_var_named("_cortexm_control");
                if ipsr != 0 || ctrl & 2 == 0 {
                    self.vm.cpu.write_var::<u32>(self.vm.cpu.arch.reg_sp, value);
                }
                return Ok(());
            }
            "psp" => {
                self.write_var_named("_cortexm_psp", value);
                let ipsr = self.read_var_named("_cortexm_ipsr");
                let ctrl = self.read_var_named("_cortexm_control");
                if ipsr == 0 && ctrl & 2 != 0 {
                    self.vm.cpu.write_var::<u32>(self.vm.cpu.arch.reg_sp, value);
                }
                return Ok(());
            }
            "primask" => {
                self.write_var_named("_cortexm_primask", value & 1);
                return Ok(());
            }
            "basepri" => {
                self.write_var_named("_cortexm_basepri", value & 0xff);
                return Ok(());
            }
            "faultmask" => {
                self.write_var_named("_cortexm_faultmask", value & 1);
                return Ok(());
            }
            "control" => {
                self.write_var_named("_cortexm_control", value & 7);
                let ipsr = self.read_var_named("_cortexm_ipsr");
                if ipsr == 0 {
                    let active = if value & 2 != 0 {
                        self.read_var_named("_cortexm_psp")
                    } else {
                        self.read_var_named("_cortexm_msp")
                    };
                    self.vm
                        .cpu
                        .write_var::<u32>(self.vm.cpu.arch.reg_sp, active);
                }
                return Ok(());
            }
            "msplim" => {
                self.write_var_named("_cortexm_msplim", value & !7);
                return Ok(());
            }
            "psplim" => {
                self.write_var_named("_cortexm_psplim", value & !7);
                return Ok(());
            }
            "lr" | "r14" => {
                self.write_var_named("lr", value);
                return Ok(());
            }
            "fpscr" => {
                self.write_var_named("fpscr", value);
                return Ok(());
            }
            _ => {}
        }
        if let Some(idx) = n.strip_prefix('r').and_then(|x| x.parse::<usize>().ok()) {
            if idx < 13 {
                self.write_var_named(&format!("r{idx}"), value);
                return Ok(());
            }
        }
        if let Some(idx) = n.strip_prefix('s').and_then(|x| x.parse::<usize>().ok()) {
            if idx < 32 {
                self.write_var_named(&format!("s{idx}"), value);
                return Ok(());
            }
        }
        Err(format!("unknown register {name:?}"))
    }
    pub fn write_fpu_d(&mut self, index: usize, value: u64) -> Result<(), String> {
        if index >= 16 {
            return Err(format!("invalid VFP register d{index}"));
        }
        self.write_var_named(&format!("s{}", 2 * index), value as u32);
        self.write_var_named(&format!("s{}", 2 * index + 1), (value >> 32) as u32);
        Ok(())
    }
    pub fn set_active_sp(&mut self, sp: u32) {
        self.vm.cpu.write_var::<u32>(self.vm.cpu.arch.reg_sp, sp);
        let ipsr = self.read_var_named("_cortexm_ipsr");
        let ctrl = self.read_var_named("_cortexm_control");
        if ipsr == 0 && ctrl & 2 != 0 {
            self.write_var_named("_cortexm_psp", sp);
        } else {
            self.write_var_named("_cortexm_msp", sp);
        }
    }
    pub fn write_xpsr(&mut self, xpsr: u32) {
        for (name, bit) in [
            ("NG", 31u32),
            ("ZR", 30),
            ("CY", 29),
            ("OV", 28),
            ("Q", 27),
            ("GE1", 16),
            ("GE2", 17),
            ("GE3", 18),
            ("GE4", 19),
        ] {
            self.write_var_named(name, (xpsr >> bit) & 1);
        }
    }
    pub fn redirect_pc(&mut self, pc: u64) {
        self.vm.cpu.write_pc(pc & !1);
        self.vm.cpu.set_isa_mode(1);
        self.vm.cpu.block_id = u64::MAX;
        self.vm.cpu.block_offset = 0;
        self.vm.cpu.exception.clear();
    }
    fn read_var_named(&self, name: &str) -> u32 {
        self.vm
            .cpu
            .arch
            .sleigh
            .get_varnode(name)
            .map_or(0, |v| match v.size {
                1 => u32::from(self.vm.cpu.read_var::<u8>(v)),
                2 => u32::from(self.vm.cpu.read_var::<u16>(v)),
                4 => self.vm.cpu.read_var::<u32>(v),
                8 => self.vm.cpu.read_var::<u64>(v) as u32,
                _ => 0,
            })
    }
    fn write_var_named(&mut self, name: &str, value: u32) {
        if let Some(v) = self.vm.cpu.arch.sleigh.get_varnode(name) {
            self.vm.cpu.write_trunc(v, value);
        }
    }
    /// Write bytes into mapped RAM (without touching Flash or MMIO).
    pub fn write_ram_bytes(&mut self, address: u64, bytes: &[u8]) -> Result<(), CoreError> {
        if bytes.is_empty() {
            return Ok(());
        }
        if !self.ram_contains(address, bytes.len() as u64) {
            return Err(CoreError::InvalidAccess {
                address,
                operation: "write requires RAM",
            });
        }
        self.prepare_host_write(address, bytes.len() as u64)?;
        self.vm
            .cpu
            .mem
            .write_bytes(address, bytes, perm::NONE)
            .map_err(|error| CoreError::Memory { address, error })
    }
    /// Raw memory write (bypasses permission bits; flushes code cache if Flash/code touched).
    pub fn write_mem_bytes_raw(&mut self, address: u64, bytes: &[u8]) -> Result<(), CoreError> {
        if bytes.is_empty() {
            return Ok(());
        }
        let len = bytes.len() as u64;
        let is_code = self.flash_contains(address, len);
        if !is_code && !self.ram_contains(address, len) {
            return Err(CoreError::InvalidAccess {
                address,
                operation: "raw write requires RAM or Flash",
            });
        }
        if !is_code {
            return self.write_ram_bytes(address, bytes);
        }
        self.clear_code_cache_perm(address, len)?;
        if let Some(alias) = self.boot_alias {
            let mirror = if contains(self.memory.flash_base, self.memory.flash_size, address, len) {
                address - self.memory.flash_base + alias
            } else {
                address - alias + self.memory.flash_base
            };
            self.clear_code_cache_perm(mirror, len)?;
            self.vm
                .cpu
                .mem
                .write_bytes(mirror, bytes, perm::NONE)
                .map_err(|error| CoreError::Memory {
                    address: mirror,
                    error,
                })?;
        }
        self.vm
            .cpu
            .mem
            .write_bytes(address, bytes, perm::NONE)
            .map_err(|error| CoreError::Memory { address, error })?;
        self.mark_code_modified();
        Ok(())
    }
    /// Write instruction bytes for the debugger and invalidate stale code translations.
    pub fn write_code_bytes(&mut self, address: u64, bytes: &[u8]) -> Result<(), CoreError> {
        if bytes.is_empty() {
            return Ok(());
        }
        let len = bytes.len() as u64;
        if !self.flash_contains(address, len) {
            return Err(CoreError::InvalidAccess {
                address,
                operation: "code patch requires Flash",
            });
        }
        self.write_mem_bytes_raw(address, bytes)
    }
    fn prepare_host_write(&mut self, address: u64, len: u64) -> Result<(), CoreError> {
        if self.clear_code_cache_perm(address, len)? {
            self.mark_code_modified();
        }
        Ok(())
    }
    fn clear_code_cache_perm(&mut self, address: u64, len: u64) -> Result<bool, CoreError> {
        let mem = &mut self.vm.cpu.mem;
        let mut changed = false;
        let end = address + len;
        let mut cursor = address;
        while cursor < end {
            let stop = (mem.page_aligned(cursor) + mem.page_size()).min(end);
            if mem
                .get_physical_index(cursor)
                .is_some_and(|i| mem.get_physical(i).executed)
            {
                for a in cursor..stop {
                    let p = mem.get_perm(a);
                    if p & perm::IN_CODE_CACHE != 0 {
                        mem.update_perm(a, 1, p & !perm::IN_CODE_CACHE)
                            .map_err(|error| CoreError::Memory { address: a, error })?;
                        changed = true;
                    }
                }
            }
            cursor = stop;
        }
        Ok(changed)
    }
    pub fn add_breakpoint(&mut self, addr: u64) -> bool {
        self.vm.add_breakpoint(addr & !1)
    }
    pub fn remove_breakpoint(&mut self, addr: u64) -> bool {
        self.vm.remove_breakpoint(addr & !1)
    }
    /// Pure read-only snapshot of Cortex-M core and special registers.
    pub fn registers(&self) -> CpuRegisters {
        let cpu = &self.vm.cpu;
        let reg = |name: &str| -> u32 {
            cpu.arch
                .sleigh
                .get_varnode(name)
                .map_or(0, |v| match v.size {
                    1 => u32::from(cpu.read_var::<u8>(v)),
                    2 => u32::from(cpu.read_var::<u16>(v)),
                    4 => cpu.read_var::<u32>(v),
                    8 => cpu.read_var::<u64>(v) as u32,
                    _ => 0,
                })
        };
        let mut r = [0u32; 13];
        for (i, name) in [
            "r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9", "r10", "r11", "r12",
        ]
        .iter()
        .enumerate()
        {
            r[i] = reg(name);
        }
        let mut xpsr =
            encode_it_in_xpsr(self.it_state()) | (1u32 << 24) | (reg("_cortexm_ipsr") & 0x1ff);
        for (name, bit) in [
            ("NG", 31u32),
            ("ZR", 30),
            ("CY", 29),
            ("OV", 28),
            ("Q", 27),
            ("GE1", 16),
            ("GE2", 17),
            ("GE3", 18),
            ("GE4", 19),
        ] {
            if reg(name) & 1 != 0 {
                xpsr |= 1u32 << bit;
            }
        }
        CpuRegisters {
            r,
            sp: self.stack_pointer(),
            lr: reg("lr"),
            pc: self.pc() as u32,
            xpsr,
            msp: reg("_cortexm_msp"),
            psp: reg("_cortexm_psp"),
            primask: reg("_cortexm_primask") & 1,
            basepri: reg("_cortexm_basepri") & 0xff,
            faultmask: reg("_cortexm_faultmask") & 1,
            control: reg("_cortexm_control"),
            msplim: reg("_cortexm_msplim"),
            psplim: reg("_cortexm_psplim"),
        }
    }
    /// Observation only: read a contiguous byte slice from RAM, Flash, or readonly data.
    pub fn read_range(&mut self, address: u64, len: usize) -> Result<Vec<u8>, CoreError> {
        let len_u64 = len as u64;
        if len == 0 {
            return Ok(Vec::new());
        }
        if !self.ram_contains(address, len_u64)
            && !self.flash_contains(address, len_u64)
            && !self.xip_contains(address, len_u64)
            && !self
                .readonly_data
                .iter()
                .any(|&(base, size)| contains(base, size, address, len_u64))
        {
            return Err(CoreError::InvalidAccess {
                address,
                operation: "observation requires RAM or Flash",
            });
        }
        let mut out = vec![0u8; len];
        self.vm
            .cpu
            .mem
            .read_bytes(address, &mut out, perm::NONE)
            .map_err(|error| CoreError::Memory { address, error })?;
        Ok(out)
    }

    pub fn step(&mut self) -> Result<Step, CoreError> {
        self.run_steps(1)
    }

    pub(crate) fn run_steps(&mut self, max_steps: u64) -> Result<Step, CoreError> {
        let start_pc = self.pc();
        if start_pc >= 0xffff_ff00 {
            return Err(CoreError::Execution {
                pc: start_pc,
                exit: "EXC_RETURN must be handled by CortexM::try_return".to_owned(),
            });
        }
        self.bypass_fault_width = 0;
        if self.vm.cpu.block_id == u64::MAX {
            if !self.at_exception_boundary() {
                return self.step_it_bypass();
            }
            // A taken SVC/sleep may have ended the previous lift with more IT
            // slots pending. With no predecessor, Vm::update_context will not
            // replace that context when it lifts the first handler instruction.
            if self.vm.cpu.isa_mode() == 1 {
                self.vm
                    .lifter
                    .set_context(self.vm.cpu.arch.isa_mode_context[1]);
            }
        }
        let before = self.executed_instructions();
        let exit = fpu::scoped(&mut self.fp_diag, || self.vm.step(max_steps.max(1)));
        self.finish_steps(before, exit)
    }

    fn finish_steps(&mut self, before: u64, exit: VmExit) -> Result<Step, CoreError> {
        if self.vm.cpu.exception.code == ExceptionCode::Environment as u32
            && self.vm.cpu.exception.value == 0xf90000
        {
            let (event, action) = self.fp_diag.trap.take().expect("FP trap without event");
            self.vm.cpu.exception.clear();
            self.vm.cpu.icount = self.vm.cpu.icount.saturating_sub(1);
            self.fp_diag.resume_at =
                (action == fpu::FpAction::Pause).then(|| (self.pc(), self.vm.cpu.icount));
            self.vm.cpu.block_id = u64::MAX;
            self.vm.cpu.block_offset = 0;
            return Err(CoreError::FpDiagnostic(event, action));
        }
        match exit {
            _ if self.vm.cpu.exception.code == ExceptionCode::Syscall as u32 => {
                self.resume_retired();
                Ok(Step::Svc)
            }
            VmExit::Halt if self.vm.cpu.exception.code == ExceptionCode::Sleep as u32 => {
                // Both SLEIGH userops are lifted to Sleep. Classify only after
                // Icicle executed the instruction; this is not a Thumb executor.
                let pc = self.pc();
                let opcode = self
                    .vm
                    .cpu
                    .mem
                    .read::<2>(pc, perm::READ)
                    .map_err(|error| CoreError::Memory { address: pc, error })?;
                let first = u16::from_le_bytes(opcode);
                let hint = if first == 0xf3af {
                    let second =
                        self.vm
                            .cpu
                            .mem
                            .read::<2>(pc + 2, perm::READ)
                            .map_err(|error| CoreError::Memory {
                                address: pc + 2,
                                error,
                            })?;
                    u16::from_le_bytes(second)
                } else {
                    first
                };
                let reason = match hint {
                    0xbf20 | 0x8002 => None,
                    0xbf30 | 0x8003 => {
                        let ipsr = self
                            .vm
                            .cpu
                            .arch
                            .sleigh
                            .get_varnode("_cortexm_ipsr")
                            .map_or(0, |reg| self.vm.cpu.read_var::<u32>(reg));
                        if ipsr != 0 {
                            Some("handler WFI unsupported")
                        } else {
                            None
                        }
                    }
                    _ => Some("unsupported Sleep instruction"),
                };
                if let Some(reason) = reason {
                    return Err(CoreError::Execution {
                        pc,
                        exit: reason.to_owned(),
                    });
                }
                if self.executed_instructions() == before {
                    return Err(CoreError::NoProgress { pc });
                }
                self.resume_retired();
                Ok(if matches!(hint, 0xbf20 | 0x8002) {
                    Step::Wfe
                } else {
                    Step::Wfi
                })
            }
            VmExit::UnhandledException((
                ExceptionCode::ExecViolation
                | ExceptionCode::ReadUnmapped
                | ExceptionCode::CodeNotTranslated,
                val,
            )) if val >= 0xffff_ff00 || self.pc() >= 0xffff_ff00 => {
                if self.pc() < 0xffff_ff00 {
                    self.vm.cpu.write_pc(val);
                }
                self.vm.cpu.exception.clear();
                Ok(Step::Executed)
            }
            VmExit::InstructionLimit if self.executed_instructions() > before => Ok(Step::Executed),
            VmExit::Breakpoint => Ok(Step::Breakpoint),
            VmExit::InstructionLimit => Err(CoreError::NoProgress { pc: self.pc() }),
            exit => Err(CoreError::Execution {
                pc: self.pc(),
                exit: format!("{exit:?}"),
            }),
        }
    }
}

mod spin;
