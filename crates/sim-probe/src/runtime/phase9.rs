//! Debugger controls: registers, breakpoints, watchpoints, passive reads and stepping.
use super::*;
use crate::component::Width;
use icicle_vm::cpu::mem::{Mmu, ReadAfterHook, WriteHook};

const MAX_HW_BREAKPOINTS: usize = 8;
const MAX_WATCHPOINTS: usize = 4;

struct MemWatchpointHook {
    start: u64,
    end: u64,
    kind: WatchpointKind,
    latch: WatchHitLatch,
    mute: Rc<Cell<u32>>,
}

impl ReadAfterHook for MemWatchpointHook {
    fn read(&mut self, mem: &mut Mmu, addr: u64, value: &[u8]) {
        if self.mute.get() > 0 || self.latch.get().is_some() {
            return;
        }
        let a_end = addr.saturating_add(value.len() as u64);
        if addr < self.end && a_end > self.start {
            self.latch.set(Some((addr, self.kind)));
            mem.exit_request = true;
        }
    }
}

impl WriteHook for MemWatchpointHook {
    fn write(&mut self, mem: &mut Mmu, addr: u64, value: &[u8]) {
        if self.mute.get() > 0 || self.latch.get().is_some() {
            return;
        }
        let a_end = addr.saturating_add(value.len() as u64);
        if addr < self.end && a_end > self.start {
            self.latch.set(Some((addr, self.kind)));
            mem.exit_request = true;
        }
    }
}

impl Runtime {
    pub fn symbols(&self) -> &ElfSymbols {
        self.core.symbols()
    }

    pub fn is_big_endian(&self) -> bool {
        self.core.is_big_endian()
    }

    pub fn fpu_registers(&self) -> ([u32; 32], u32) {
        self.core.read_fpu_regs()
    }

    pub fn read_register(&self, name: &str) -> Result<u32, String> {
        self.core.read_reg_named(name)
    }

    pub fn write_register(&mut self, name: &str, value: u32) -> Result<(), String> {
        self.core.write_reg_named(name, value)
    }

    pub fn write_fpu_d(&mut self, index: usize, value: u64) -> Result<(), String> {
        self.core.write_fpu_d(index, value)
    }

    pub fn executed_instructions(&self) -> u64 {
        self.core.executed_instructions()
    }

    pub fn position(&self) -> u64 {
        self.machine.borrow().position()
    }

    /// Pure debugger memory read across RAM, Flash, readonly data, SCS, and peripherals.
    /// Never clears peripheral flags (`USART_DR` RXNE, `SysTick` COUNTFLAG), never pops FIFOs,
    /// and never triggers diagnostics or memory hooks.
    pub fn peek_mem_any(&mut self, address: u64, len: usize) -> Result<Vec<u8>, String> {
        if len == 0 {
            return Ok(Vec::new());
        }
        let prev = self.mute_mem_hooks.get();
        self.mute_mem_hooks.set(prev + 1);
        let res = self.peek_mem_any_inner(address, len);
        self.mute_mem_hooks.set(prev);
        res
    }

    fn peek_mem_any_inner(&mut self, address: u64, len: usize) -> Result<Vec<u8>, String> {
        if let Ok(bytes) = self.core.read_range(address, len) {
            return Ok(bytes);
        }
        let big = self.core.is_big_endian();
        // Aligned single-word / halfword / byte peripheral or SCS peek.
        if matches!(len, 1 | 2 | 4) && address.is_multiple_of(len as u64) {
            let width = match len {
                1 => Width::Byte,
                2 => Width::Half,
                _ => Width::Word,
            };
            if let Ok(v) = self.peek_mmio(address, width) {
                let raw = if big && len == 4 {
                    v.to_be_bytes()
                } else {
                    v.to_le_bytes()
                };
                return Ok(raw[..len].to_vec());
            }
        }
        // Multi-word MMIO / SCS peek (word-aligned chunks where possible, else byte-by-byte).
        let mut out = Vec::with_capacity(len);
        let mut off = 0usize;
        while off < len {
            let cur = address + off as u64;
            let rem = len - off;
            if rem >= 4 && cur.is_multiple_of(4) {
                if let Ok(v) = self.peek_mmio(cur, Width::Word) {
                    let b = if big {
                        v.to_be_bytes()
                    } else {
                        v.to_le_bytes()
                    };
                    out.extend_from_slice(&b);
                    off += 4;
                    continue;
                }
            }
            if let Ok(b) = self.core.read_bytes::<1>(cur) {
                out.push(b[0]);
                off += 1;
            } else if let Ok(v) = self.peek_mmio(cur, Width::Byte) {
                out.push(v as u8);
                off += 1;
            } else {
                return Err(format!("unreadable address 0x{cur:08x}"));
            }
        }
        Ok(out)
    }

    /// Debugger / harness memory write: RAM (with DMA prefetch invalidation), Flash (with
    /// code-cache flush), SCS, or peripheral registers (single 32-bit bus write for aligned words).
    pub fn write_mem_debug(&mut self, address: u64, bytes: &[u8]) -> Result<(), String> {
        if bytes.is_empty() {
            return Ok(());
        }
        let prev = self.mute_mem_hooks.get();
        self.mute_mem_hooks.set(prev + 1);
        let res = self.write_mem_debug_inner(address, bytes);
        self.mute_mem_hooks.set(prev);
        res
    }

    fn write_mem_debug_inner(&mut self, address: u64, bytes: &[u8]) -> Result<(), String> {
        let len = bytes.len() as u64;
        if self.core.ram_contains(address, len) {
            self.core
                .write_ram_bytes(address, bytes)
                .map_err(|e| format!("RAM write 0x{address:08x}: {e}"))?;
            self.machine.borrow_mut().invalidate_dma_prefetch();
            return Ok(());
        }
        if self.core.flash_contains(address, len) {
            self.core
                .write_code_bytes(address, bytes)
                .map_err(|e| format!("Flash write 0x{address:08x}: {e}"))?;
            return Ok(());
        }
        let big = self.core.is_big_endian();
        let mut off = 0usize;
        while off < bytes.len() {
            let cur = address + off as u64;
            let rem = bytes.len() - off;
            let (step, width, val) = if rem >= 4 && cur.is_multiple_of(4) {
                let mut a = [0u8; 4];
                a.copy_from_slice(&bytes[off..off + 4]);
                let v = if big {
                    u32::from_be_bytes(a)
                } else {
                    u32::from_le_bytes(a)
                };
                (4, Width::Word, v)
            } else if rem >= 2 && cur.is_multiple_of(2) {
                let v = u32::from(u16::from_le_bytes([bytes[off], bytes[off + 1]]));
                (2, Width::Half, v)
            } else {
                (1, Width::Byte, u32::from(bytes[off]))
            };
            if (0xe000_e000..0xe000_f000).contains(&cur)
                || (0xe000_1000..0xe000_2000).contains(&cur)
            {
                self.arch
                    .nvic()
                    .borrow_mut()
                    .write(cur, val, step)
                    .map_err(|e| format!("SCS write 0x{cur:08x}: {e}"))?;
            } else {
                self.machine
                    .borrow_mut()
                    .write(cur, val, width)
                    .map_err(|e| format!("MMIO write 0x{cur:08x}: {e:?}"))?;
            }
            off += step;
        }
        Ok(())
    }

    // ---- Breakpoints & Watchpoints (R-04) ----

    pub(crate) fn is_debug_breakpoint(&self, pc: u64) -> bool {
        let a = pc & !1;
        self.sw_breakpoints.contains(&a) || self.hw_breakpoints.contains(&a)
    }

    pub(crate) fn breakpoint_counts(&self) -> (usize, usize, usize) {
        (
            self.sw_breakpoints.len(),
            self.hw_breakpoints.len(),
            self.watchpoints.len(),
        )
    }

    pub fn is_sw_breakpoint(&self, pc: u64) -> bool {
        self.sw_breakpoints.contains(&(pc & !1))
    }

    pub fn is_hw_breakpoint(&self, pc: u64) -> bool {
        self.hw_breakpoints.contains(&(pc & !1))
    }

    pub fn sw_breakpoints(&self) -> Vec<u64> {
        self.sw_breakpoints.iter().copied().collect()
    }

    pub fn add_sw_breakpoint(&mut self, addr: u64) -> bool {
        let a = addr & !1;
        if self.sw_breakpoints.insert(a) {
            if !self.hw_breakpoints.contains(&a) {
                self.core.add_breakpoint(a);
            }
            true
        } else {
            false
        }
    }

    pub fn remove_sw_breakpoint(&mut self, addr: u64) -> bool {
        let a = addr & !1;
        if self.sw_breakpoints.remove(&a) {
            if !self.hw_breakpoints.contains(&a) {
                self.core.remove_breakpoint(a);
            }
            true
        } else {
            false
        }
    }

    pub fn add_hw_breakpoint(&mut self, addr: u64) -> Result<bool, String> {
        let a = addr & !1;
        if self.hw_breakpoints.contains(&a) {
            return Ok(false);
        }
        if self.hw_breakpoints.len() >= MAX_HW_BREAKPOINTS {
            return Err(format!("max {MAX_HW_BREAKPOINTS} hardware breakpoints"));
        }
        self.hw_breakpoints.insert(a);
        if !self.sw_breakpoints.contains(&a) {
            self.core.add_breakpoint(a);
        }
        Ok(true)
    }

    pub fn remove_hw_breakpoint(&mut self, addr: u64) -> bool {
        let a = addr & !1;
        if self.hw_breakpoints.remove(&a) {
            if !self.sw_breakpoints.contains(&a) {
                self.core.remove_breakpoint(a);
            }
            true
        } else {
            false
        }
    }

    pub fn add_watchpoint(
        &mut self,
        start: u64,
        len: u64,
        kind: WatchpointKind,
    ) -> Result<(), String> {
        let len = len.max(1);
        if self
            .watchpoints
            .iter()
            .any(|w| w.start == start && w.len == len && w.kind == kind)
        {
            return Ok(());
        }
        if self.watchpoints.len() >= MAX_WATCHPOINTS {
            return Err(format!("max {MAX_WATCHPOINTS} hardware watchpoints"));
        }
        let id = self.next_watch_id;
        self.next_watch_id = self.next_watch_id.wrapping_add(1).max(1);
        let end = start.saturating_add(len);
        let mut read_hook = None;
        let mut write_hook = None;
        let is_periph = (0x4000_0000..0x6000_0000).contains(&start)
            || (0xe000_0000..0xf000_0000).contains(&start);
        if is_periph {
            self.periph_watches.borrow_mut().push(PeriphWatch {
                id,
                start,
                len,
                kind,
            });
        } else {
            let hook_lo = start.saturating_sub(7);
            if matches!(kind, WatchpointKind::Read | WatchpointKind::Access) {
                read_hook = self.core.vm.cpu.mem.add_read_after_hook(
                    hook_lo,
                    end,
                    Box::new(MemWatchpointHook {
                        start,
                        end,
                        kind,
                        latch: self.watch_hit.clone(),
                        mute: self.mute_mem_hooks.clone(),
                    }),
                );
            }
            if matches!(kind, WatchpointKind::Write | WatchpointKind::Access) {
                write_hook = self.core.vm.cpu.mem.add_write_hook(
                    hook_lo,
                    end,
                    Box::new(MemWatchpointHook {
                        start,
                        end,
                        kind,
                        latch: self.watch_hit.clone(),
                        mute: self.mute_mem_hooks.clone(),
                    }),
                );
            }
        }
        self.watchpoints.push(ActiveWatchpoint {
            id,
            start,
            len,
            kind,
            read_hook,
            write_hook,
        });
        Ok(())
    }

    pub fn remove_watchpoint(&mut self, start: u64, len: u64, kind: WatchpointKind) -> bool {
        let len = len.max(1);
        let Some(pos) = self
            .watchpoints
            .iter()
            .position(|w| w.start == start && w.len == len && w.kind == kind)
        else {
            return false;
        };
        let wp = self.watchpoints.remove(pos);
        if let Some(h) = wp.read_hook {
            self.core.vm.cpu.mem.remove_read_after_hook(h);
        }
        if let Some(h) = wp.write_hook {
            self.core.vm.cpu.mem.remove_write_hook(h);
        }
        self.periph_watches.borrow_mut().retain(|p| p.id != wp.id);
        true
    }

    /// Execute a single instruction (lifting any breakpoint at the current PC for this step,
    /// then restoring it). When `mask_irqs` is true (`monitor maskisr auto`), pending external
    /// interrupts are not entered on this step.
    pub fn step_one(&mut self, mask_irqs: bool, cancel: &CancellationToken) -> RunReport {
        self.step_one_bounded(
            mask_irqs,
            RunBudget {
                instructions: 1,
                positions: 1_000_000,
                events: 100_000,
            },
            cancel,
        )
    }
    pub(crate) fn step_one_bounded(
        &mut self,
        mask_irqs: bool,
        budget: RunBudget,
        cancel: &CancellationToken,
    ) -> RunReport {
        let cur_pc = self.core.pc() & !1;
        let lifted = self.is_debug_breakpoint(cur_pc);
        if lifted {
            self.core.remove_breakpoint(cur_pc);
        }
        self.mask_irqs_once = mask_irqs;
        let report = self.run(
            RunBudget {
                instructions: budget.instructions.min(1),
                ..budget
            },
            cancel,
        );
        self.mask_irqs_once = false;
        if lifted {
            self.core.add_breakpoint(cur_pc);
        }
        report
    }

    /// Resume execution past a breakpoint currently at `pc` (steps 1 instruction with the
    /// breakpoint lifted, restores it, then runs up to `budget`).
    pub fn continue_from_debug(
        &mut self,
        budget: RunBudget,
        cancel: &CancellationToken,
    ) -> RunReport {
        let cur_pc = self.core.pc() & !1;
        if self.is_debug_breakpoint(cur_pc) {
            let step_rep = self.step_one(false, cancel);
            if !matches!(
                step_rep.reason,
                StopReason::InstructionBudget | StopReason::LogicalBudget
            ) {
                return step_rep;
            }
            let remaining = RunBudget {
                instructions: budget.instructions.saturating_sub(1),
                positions: budget.positions,
                events: budget.events,
            };
            if remaining.instructions == 0 {
                return step_rep;
            }
            return self.run(remaining, cancel);
        }
        self.run(budget, cancel)
    }

    // ---- Instrumentation (R-07 & R-08) ----

    pub fn code_epoch(&self) -> u64 {
        self.core.code_epoch()
    }
}
