use super::*;
use icicle_vm::cpu::mem::{Mmu, ReadAfterHook, WriteHook};
#[derive(Clone)]
pub(super) struct Guards {
    null_guard: u64,
    stack_guard: Option<(u64, u64)>,
    stack_budget: Option<u64>,
    sp_low: Option<u64>,
    budget_reported: bool,
    stack_sites: BTreeSet<(u32, u32)>,
}
impl Guards {
    pub(super) fn new(s: &ElfSymbols) -> Self {
        Self {
            null_guard: 0x400,
            stack_guard: symbol_stack_guard(s),
            stack_budget: s.resolve("_Min_Stack_Size").ok(),
            sp_low: None,
            budget_reported: false,
            stack_sites: Default::default(),
        }
    }
}
#[derive(Clone)]
struct NullHook {
    machine: Rc<RefCell<Machine>>,
    mute: Rc<Cell<u32>>,
    chunk: SharedChunk,
    end: u64,
}
impl NullHook {
    fn hit(&self, mem: &mut Mmu, addr: u64, len: usize, write: bool) {
        if self.mute.get() != 0 || !self.chunk.get().in_cpu || addr >= self.end {
            return;
        }
        let pc = mem.pc as u32;
        // DMA and peripheral callbacks may access the same MMU while Machine is borrowed.
        let Ok(mut m) = self.machine.try_borrow_mut() else {
            return;
        };
        let address = addr as u32;
        m.record_external_warning(
            WarningSource::Memory { pc, address },
            Kind::NullAccess {
                address,
                len: len as u16,
                write,
            },
        );
        mem.exit_request |= m.has_diagnostic_trap();
    }
}
impl ReadAfterHook for NullHook {
    fn read(&mut self, m: &mut Mmu, a: u64, v: &[u8]) {
        self.hit(m, a, v.len(), false);
    }
}
impl WriteHook for NullHook {
    fn write(&mut self, m: &mut Mmu, a: u64, v: &[u8]) {
        self.hit(m, a, v.len(), true);
    }
}
fn symbol_stack_guard(s: &ElfSymbols) -> Option<(u64, u64)> {
    let lo = s.resolve("_ebss").or_else(|_| s.resolve("end")).ok()?;
    let hi = s.resolve("_estack").ok()?;
    (lo < hi).then_some((lo, hi))
}

impl Runtime {
    pub(crate) fn symbol_stack_guard(&self) -> Option<(u64, u64)> {
        symbol_stack_guard(self.symbols())
    }

    pub(crate) fn refresh_symbol_guards(&mut self) {
        self.set_stack_guard(self.symbol_stack_guard());
        self.set_stack_budget(self.symbols().resolve("_Min_Stack_Size").ok());
    }

    pub fn null_guard(&self) -> u64 {
        self.guards.null_guard
    }
    pub fn set_null_guard(&mut self, end: u64) {
        self.guards.null_guard = end;
        self.sync_null_hook();
    }
    pub fn stack_guard(&self) -> Option<(u64, u64)> {
        self.guards.stack_guard
    }
    pub fn stack_budget(&self) -> Option<u64> {
        self.guards.stack_budget
    }
    pub fn sp_low(&self) -> Option<u64> {
        self.guards.sp_low
    }
    pub fn set_stack_guard(&mut self, bounds: Option<(u64, u64)>) {
        self.guards.stack_guard = bounds;
        self.guards.sp_low = None;
        self.guards.stack_sites.clear();
        self.guards.budget_reported = false;
    }
    pub fn set_stack_budget(&mut self, budget: Option<u64>) {
        self.guards.stack_budget = budget;
        self.guards.budget_reported = false;
    }
    pub(super) fn sync_null_hook(&mut self) {
        let end = self.null_guard();
        let enabled = self.diagnostic_action("null_access") != DiagnosticAction::Ignore;
        let mem = &mut self.core.vm.cpu.mem;
        if let Some((r, w)) = self.null_hooks.take() {
            mem.remove_read_after_hook(r);
            mem.remove_write_hook(w);
        }
        if enabled && end > 0 {
            let hook = NullHook {
                end,
                machine: self.machine.clone(),
                mute: self.mute_mem_hooks.clone(),
                chunk: self.chunk.clone(),
            };
            let r = mem
                .add_read_after_hook(0, end, Box::new(hook.clone()))
                .unwrap();
            let w = mem.add_write_hook(0, end, Box::new(hook)).unwrap();
            self.null_hooks = Some((r, w));
        }
    }
    pub(super) fn warn(&mut self, pc: u32, address: u32, kind: Kind) {
        self.machine
            .borrow_mut()
            .record_external_warning(WarningSource::Memory { pc, address }, kind);
    }
    // Failed loads do not reach ReadAfterHook. Use the faulting p-code
    // operation for the width (including FP loads), without decoding Thumb.
    pub(super) fn check_null_fault(&mut self) {
        use icicle_vm::cpu::ExceptionCode as E;
        let vm = &self.core.vm;
        let address = vm.cpu.exception.value;
        if address >= self.null_guard()
            || self.diagnostic_action("null_access") == DiagnosticAction::Ignore
        {
            return;
        }
        let write = match E::from_u32(vm.cpu.exception.code) {
            E::WritePerm | E::WriteUnmapped => true,
            E::ReadPerm | E::ReadUnmapped => false,
            _ => return,
        };
        let len = self.core.fault_access_width();
        self.warn(
            self.core.pc() as u32,
            address as u32,
            Kind::NullAccess {
                address: address as u32,
                len: u16::from(len),
                write,
            },
        );
    }
    pub(super) fn check_stack(&mut self) {
        if self.diagnostic_action("stack_overflow") == DiagnosticAction::Ignore {
            return;
        }
        let (psp, lim) = self.arch.stack_limit(&self.core);
        let sp = self.core.stack_pointer();
        let pc = self.core.pc() as u32;
        let g = &mut self.guards;
        let limit = if lim != 0 {
            if sp >= lim {
                return;
            }
            lim
        } else if let Some((lo, hi)) = g.stack_guard.filter(|_| !psp) {
            let s = u64::from(sp);
            if s >= hi {
                return;
            }
            if s < lo {
                lo as u32
            } else {
                g.sp_low = Some(g.sp_low.map_or(s, |old| old.min(s)));
                let Some(b) = g.stack_budget.filter(|&b| hi - s > b && !g.budget_reported) else {
                    return;
                };
                g.budget_reported = true;
                (hi - b) as u32
            }
        } else {
            return;
        };
        if g.stack_sites.insert((pc, limit)) {
            self.warn(pc, sp, Kind::StackOverflow { sp, limit });
        }
    }
}
