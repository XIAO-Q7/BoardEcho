//! Generic CPU ROM-store routing into the selected controller and real memory.
use super::io::{FaultLatch, MpuLatch, SharedChunk};
use crate::{arch::Nvic, component::ComponentId, ip::flash_f4::FlashOperation, Machine};
use icicle_vm::cpu::{
    mem::{perm, MemError, WriteHook},
    Mmu,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

impl super::Runtime {
    pub(crate) fn committed_flash(&self) -> Result<Option<Vec<u8>>, String> {
        if !self.has_flash {
            return Ok(None);
        }
        let (_, _, units) = self.flash_geometry()?;
        if units.iter().any(|u| u.activity.is_some()) {
            return Err(
                "Flash busy or staging: let the firmware finish before saving or resetting".into(),
            );
        }
        self.flash_bytes().map(Some)
    }

    // Only on a new unpublished runtime, before either mapping has translated code.
    pub(crate) fn seed_flash(&mut self, bytes: &[u8]) -> Result<(), String> {
        let original = self.committed_flash()?.ok_or("No programmable Flash")?;
        if original.len() != bytes.len() {
            return Err("Flash capacity mismatch".into());
        }
        let base = self.memory_layout().flash_base;
        let page = self.core.vm.cpu.mem.page_size() as usize;
        for (i, (src, old)) in bytes.chunks(page).zip(original.chunks(page)).enumerate() {
            if src == old {
                continue;
            }
            for start in [Some(base), self.core.boot_alias].into_iter().flatten() {
                self.core
                    .vm
                    .cpu
                    .mem
                    .write_bytes(start + (i * page) as u64, src, perm::NONE)
                    .map_err(|e| format!("Flash restore: {e:?}"))?;
            }
        }
        // Re-fetch SP and PC if firmware changed its reset vectors.
        if let Some(v) = self
            .core
            .boot_vtor
            .checked_sub(base)
            .filter(|&v| v < bytes.len() as u64)
        {
            let range = v as usize..v as usize + 8;
            if original.get(range.clone()) != bytes.get(range) {
                self.core
                    .system_reset()
                    .map_err(|e| format!("Flash vectors: {e:?}"))?;
            }
        }
        Ok(())
    }

    pub(crate) fn flash_geometry(
        &self,
    ) -> Result<(&'static str, bool, Vec<crate::flash_map::Unit>), String> {
        let layout = self.memory_layout();
        self.machine
            .borrow()
            .flash_geometry(layout.flash_base, layout.flash_size)
    }

    // Inspect backing storage, including never-touched FF pages. No bus reads,
    // page materialization, read hooks or TLB updates during a full-chip scan.
    pub(crate) fn flash_bytes(&self) -> Result<Vec<u8>, String> {
        use icicle_vm::cpu::mem::MemoryMapping;
        let layout = self.memory_layout();
        let mem = &self.core.vm.cpu.mem;
        let mut bytes = Vec::with_capacity(layout.flash_size as usize);
        while bytes.len() < layout.flash_size as usize {
            let addr = layout.flash_base + bytes.len() as u64;
            let (_, end, mapping) = mem
                .get_mapping()
                .get_with_range(addr)
                .ok_or("Unmapped Flash")?;
            let off = addr % mem.page_size();
            let count = (layout.flash_size - bytes.len() as u64)
                .min(end - addr + 1)
                .min(mem.page_size() - off) as usize;
            match mapping {
                MemoryMapping::Physical(p) => bytes.extend_from_slice(
                    &mem.get_physical(p.index).data().data[off as usize..off as usize + count],
                ),
                MemoryMapping::Unallocated(p) => bytes.resize(bytes.len() + count, p.value),
                _ => return Err("Not Flash backing memory".into()),
            }
        }
        Ok(bytes)
    }
}

/// Inclusive canonical addresses. Union all stores until retirement; covering
/// holes is conservative and needs no per-write allocation or persistent index.
#[derive(Clone, Copy, Debug)]
pub(super) struct Change {
    pub first: u64,
    pub last: u64,
}

impl Change {
    fn record(pending: &Cell<Option<Self>>, address: u32, length: u32) {
        let first = u64::from(address);
        let last = first + u64::from(length.saturating_sub(1));
        let span = pending.get().map_or(Self { first, last }, |old| Self {
            first: first.min(old.first),
            last: last.max(old.last),
        });
        pending.set(Some(span));
    }
}

impl super::Runtime {
    /// Keep the conservative path for debug and instrumentation environments.
    fn observed_flash_write(&self) -> bool {
        self.breakpoint_counts() != (0, 0, 0) || !self.core.vm.code.breakpoints.is_empty()
    }

    pub(super) fn finish_flash_write(&mut self) {
        if let Some(change) = self.flash_dirty.take() {
            if self.observed_flash_write() {
                self.core.mark_code_modified();
            } else {
                self.core.flash_written(change.first, change.last);
            }
        }
    }
}

pub(super) struct RomStore {
    pub machine: Rc<RefCell<Machine>>,
    pub nvic: Rc<RefCell<Nvic>>,
    pub chunk: SharedChunk,
    pub component: ComponentId,
    pub memory: crate::core::MemoryLayout,
    pub fault: FaultLatch,
    pub mpu_fault: MpuLatch,
    pub dirty: Rc<Cell<Option<Change>>>,
}
impl WriteHook for RomStore {
    fn write(&mut self, mem: &mut Mmu, address: u64, value: &[u8]) {
        let state = self.chunk.get();
        if state.multi_step {
            let pos = state
                .base_pos
                .saturating_add(mem.now.saturating_sub(state.base_icount));
            let _ = self.machine.borrow_mut().catch_up_for_mmio(pos);
            self.nvic.borrow_mut().advance_to(pos);
        }
        if state.in_cpu
            && !self.nvic.borrow().mpu().allows(
                address,
                value.len() as u64,
                perm::WRITE,
                state.privileged,
                state.hfnmi,
            )
        {
            self.mpu_fault.set(Some(crate::arch::mpu::MpuFault {
                pc: mem.pc as u32,
                address: address as u32,
                write: true,
                exec: false,
            }));
            mem.exit_request = true;
            return;
        }
        let mut old = vec![0; value.len()];
        if let Err(error) = mem.read_bytes(address, &mut old, perm::NONE) {
            *self.fault.borrow_mut() =
                Some(format!("Flash source read at 0x{address:x}: {error:?}"));
            return;
        }
        let result = match self.machine.try_borrow_mut() {
            Ok(mut machine) => machine
                .program_flash(self.component, address as u32, value, &old)
                .map_err(|e| format!("{e:?}")),
            Err(error) => Err(format!("nested Flash controller access: {error}")),
        };
        if let Err(error) = result {
            *self.fault.borrow_mut() = Some(format!("Flash store at 0x{address:x}: {error}"));
            return;
        }
        apply(
            &self.machine,
            mem,
            &self.fault,
            state.alias_base,
            self.memory,
            &self.dirty,
        );
    }
}

pub(super) fn apply(
    machine: &Rc<RefCell<Machine>>,
    mem: &mut Mmu,
    fault: &FaultLatch,
    alias_base: Option<(u64, u64)>,
    memory: crate::core::MemoryLayout,
    dirty: &Cell<Option<Change>>,
) {
    let operations = machine.borrow_mut().take_flash_operations();
    for (id, operation) in operations {
        let (address, length) = match &operation {
            FlashOperation::Write { address, data } => (*address, data.len() as u32),
            FlashOperation::Fill {
                address, length, ..
            } => (*address, *length),
        };
        // Validate both copies before changing either: an executed alias
        // carries its own self-modifying-code markers.
        let preflight = |base: u64| -> Result<(), MemError> {
            let mut off = 0;
            while off < u64::from(length) {
                let a = base + off;
                let n = (u64::from(length) - off).min(mem.page_size() - mem.page_offset(a) as u64);
                if let Some(page) = mem
                    .get_physical_index(a)
                    .map(|i| mem.get_physical(i))
                    .filter(|p| p.executed)
                {
                    let data = page.data();
                    for j in 0..n as usize {
                        let i = mem.page_offset(a) + j;
                        let new = match &operation {
                            FlashOperation::Write { data, .. } => data[off as usize + j],
                            FlashOperation::Fill { value, .. } => *value,
                        };
                        if data.perm[i] & perm::IN_CODE_CACHE != 0 && data.data[i] != new {
                            return Err(MemError::SelfModifyingCode);
                        }
                    }
                }
                off += n;
            }
            Ok(())
        };
        let validated = if u64::from(address) < memory.flash_base
            || u64::from(address) + u64::from(length) > memory.flash_base + memory.flash_size
        {
            Err(MemError::Unmapped)
        } else {
            match alias_base {
                Some((base, alias)) if mem.detect_self_modifying_code => {
                    preflight(u64::from(address))
                        .and_then(|()| preflight(u64::from(address) - base + alias))
                }
                _ => Ok(()),
            }
        };
        let mut apply_at = |a| match &operation {
            FlashOperation::Write { data, .. } => mem.write_bytes(a, data, perm::NONE),
            FlashOperation::Fill { value, .. } => mem.fill_mem(a, u64::from(length), *value),
        };
        let result = validated
            .and_then(|()| apply_at(u64::from(address)))
            .and_then(|()| match alias_base {
                Some((base, alias)) => apply_at(u64::from(address) - base + alias),
                None => Ok(()),
            });
        if result.is_ok() {
            Change::record(dirty, address, length);
        }
        machine.borrow_mut().flash_memory_result(
            id,
            address,
            length,
            result.as_ref().err().map(|e| format!("{e:?}")),
        );
        if let Err(error) = result {
            // Preserve the old executor limitation, but never hide other errors.
            if error != MemError::SelfModifyingCode {
                *fault.borrow_mut() = Some(format!(
                    "Flash memory operation at 0x{address:x}: {error:?}"
                ));
            }
        }
    }
}
