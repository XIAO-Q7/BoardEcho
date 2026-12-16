//! Closed, bounded Thumb steady-state spin fast-forward for Cortex-M runtimes.
//! Works identically across standalone single-board, WASI, and multi-board cluster
//! execution. The Flash index is only a hint: physical instruction/data bytes and
//! permissions are always re-verified at dispatch without invoking MMIO handlers.
use super::*;
use icicle_vm::cpu::{
    mem::{perm, MemoryMapping},
    ValueSource,
};
use std::collections::BTreeMap;

#[path = "spin_count.rs"]
mod count;
#[path = "spin_flash.rs"]
mod flash_poll;
#[path = "spin_gpio.rs"]
mod gpio;
#[path = "spin_idle.rs"]
mod idle;
#[path = "spin_uart.rs"]
mod uart;
pub(super) use uart::UartWitness;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Poll {
    FlashEntry,
    Ordinary,
    Uart,
    Flash,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct SpinPolicy {
    pub(super) spin_ff: bool,
    pub(super) jit: bool,
    pub(super) count_wait_hints: bool,
    pub(super) require_cluster_clock: bool,
}

impl SpinPolicy {
    pub(super) fn standalone() -> Self {
        Self {
            spin_ff: true,
            jit: false,
            count_wait_hints: false,
            require_cluster_clock: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpinWakeInfo {
    pub next_deadline: Option<u64>,
    pub loop_positions: u32,
    pub loop_retired: u32,
    pub phase: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Path {
    head: u64,
    words: [u16; 8],
    halfwords: u8,
    insts: u8,
    offsets: [u8; 8],
    writes: bool,
}
impl Path {
    #[inline]
    fn phase_of(self, pc: u64) -> Option<u8> {
        let off = pc.checked_sub(self.head)?;
        (0..usize::from(self.insts))
            .find(|&k| u64::from(self.offsets[k]) == off)
            .map(|k| k as u8)
    }
    #[inline]
    fn pc_at(self, phase: u8) -> u64 {
        self.head + u64::from(self.offsets[usize::from(phase)])
    }
    pub(super) fn decode(head: u64, words: &[u16]) -> Option<Self> {
        let n = words.len();
        if !(1..=8).contains(&n) {
            return None;
        }
        let (&branch, body) = words.split_last()?;
        let delta = if branch & 0xf800 == 0xe000 {
            i32::from(((branch << 5) as i16) >> 5)
        } else if matches!(branch >> 8, 0xd0 | 0xd1 | 0xd4 | 0xd5) {
            i32::from(branch as i8)
        } else {
            return None;
        };
        if delta != -(n as i32 + 1) {
            return None;
        }
        let mut offsets = [0u8; 8];
        let mut insts = 0u8;
        let mut writes = false;
        let allowed = match body {
            [] => {
                offsets[0] = 0;
                insts = 1;
                branch == 0xe7fe
            }
            // Only the architectural NOP, not YIELD/WFE/WFI/SEV or IT.
            _ if branch >> 11 == 0x1c && body.iter().all(|&word| word == 0xbf00) => {
                insts = n as u8;
                for (index, offset) in offsets[..n].iter_mut().enumerate() {
                    *offset = (2 * index) as u8;
                }
                true
            }
            // A plain SRAM increment is eligible for native execution only.
            [ld, add, st] if st & 0xf800 == 0x6000 => {
                writes = true;
                offsets[0] = 0;
                offsets[1] = 2;
                offsets[2] = 4;
                offsets[3] = 6;
                insts = 4;
                branch >> 11 == 0x1c
                    && ld & 0xf800 == 0x6800
                    && st ^ ld == 0x0800
                    && add & 0xf800 == 0x3000
                    && ((add >> 8) & 7) == ld & 7
                    && (ld >> 3) & 7 != ld & 7
            }
            _ => {
                let mut pos = 0usize;
                let mut pc_lit_reg: Option<u16> = None;
                if body.first().is_some_and(|w| w & 0xf800 == 0x4800) {
                    offsets[usize::from(insts)] = (pos * 2) as u8;
                    insts += 1;
                    pc_lit_reg = Some((body[0] >> 8) & 7);
                    pos += 1;
                }
                let rem = &body[pos..];
                let (rt, rn, test, test_off) = match rem {
                    // 16-bit `ldr Rt, [Rn, #imm5]` + 16-bit test
                    [ld, test] if ld & 0xf800 == 0x6800 => {
                        let rt = ld & 7;
                        let rn = (ld >> 3) & 7;
                        offsets[usize::from(insts)] = (pos * 2) as u8;
                        insts += 1;
                        (rt, rn, *test, (pos + 1) * 2)
                    }
                    // 32-bit Thumb-2 `ldr.w Rt, [Rn, #imm12]` + 16-bit test
                    [w0, w1, test] if w0 & 0xfff0 == 0xf8d0 => {
                        let rn = w0 & 0xf;
                        let rt = (w1 >> 12) & 0xf;
                        if rn == 15 || rt >= 8 {
                            return None;
                        }
                        offsets[usize::from(insts)] = (pos * 2) as u8;
                        insts += 1;
                        (rt, rn, *test, (pos + 2) * 2)
                    }
                    _ => return None,
                };
                // Load must not clobber its own base unless the base is reloaded by PC-relative ldr.
                if rn == rt && pc_lit_reg != Some(rn) {
                    return None;
                }
                offsets[usize::from(insts)] = test_off as u8;
                insts += 1;
                offsets[usize::from(insts)] = ((n - 1) * 2) as u8;
                insts += 1;
                let test_ok = if test & 0xf800 == 0x2800 {
                    // cmp Rt, #imm8
                    ((test >> 8) & 7) == rt && matches!(branch >> 8, 0xd0 | 0xd1)
                } else if test & 0xffc0 == 0x4200 {
                    // tst Rn, Rm
                    ((test & 7) == rt || ((test >> 3) & 7) == rt)
                        && matches!(branch >> 8, 0xd0 | 0xd1)
                } else if test & 0xffc0 == 0x4000 {
                    // ands Rdn, Rm (writes Rdn)
                    let rdn = test & 7;
                    rdn == rt
                        && (rdn != rn || pc_lit_reg == Some(rn))
                        && matches!(branch >> 8, 0xd0 | 0xd1)
                } else if test & 0xf800 == 0x0000 {
                    // lsls Rd, Rm, #imm5 (reads Rm, writes Rd)
                    let rd = test & 7;
                    let rm = (test >> 3) & 7;
                    rm == rt
                        && (rd != rn || pc_lit_reg == Some(rn))
                        && matches!(branch >> 8, 0xd0 | 0xd1 | 0xd4 | 0xd5)
                } else {
                    false
                };
                test_ok
            }
        };
        if !allowed {
            return None;
        }
        let mut code = [0; 8];
        code[..n].copy_from_slice(words);
        Some(Self {
            head,
            words: code,
            halfwords: n as u8,
            insts,
            offsets,
            writes,
        })
    }

    /// Check the suffix and the next full trip, including resolved addresses
    /// and the taken branch. Conditional paths have no stores; pure GPIO IDR
    /// and SPI/GPDMA status reads are allowed on read-only paths and returned
    /// with `is_mmio = true` so native JIT is bypassed for MMIO paths, plus an
    /// optional earliest status-change deadline.
    fn closed(self, rt: &Runtime, phase: usize) -> Option<(bool, Option<u64>)> {
        let cpu = &rt.core.vm.cpu;
        let get = |name| -> Option<u32> {
            cpu.arch
                .sleigh
                .get_varnode(name)
                .map(|v| cpu.read_dynamic(v.into()).zxt())
        };
        let mut regs = [0; 15];
        for (i, name) in [
            "r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9", "r10", "r11", "r12", "sp",
            "lr",
        ]
        .iter()
        .enumerate()
        {
            regs[i] = get(name)?;
        }
        let mut zero = get("ZR") == Some(1);
        let mut neg = get("NG") == Some(1);
        let mut gpio_mmio = false;
        let mut mmio_due: Option<u64> = None;
        let hw_len = usize::from(self.halfwords);
        for i in 0..hw_len {
            if physical::<2>(rt, self.head + 2 * i as u64, perm::EXEC)
                != Some(self.words[i].to_le_bytes())
            {
                return None;
            }
        }
        let n_insts = usize::from(self.insts);
        for idx in (phase..n_insts).chain(0..n_insts) {
            let off = u64::from(self.offsets[idx]);
            let hw = (off / 2) as usize;
            let w = self.words[hw];
            if w & 0xfff0 == 0xf8d0 {
                // 32-bit Thumb-2 `ldr.w Rt, [Rn, #imm12]`
                let w2 = self.words[hw + 1];
                let rn = usize::from(w & 0xf);
                let dst = usize::from((w2 >> 12) & 0xf);
                let imm12 = u64::from(w2 & 0xfff);
                let a = u64::from(regs[rn]) + imm12;
                if rt.core.ram_contains(a, 4) {
                    if a % 4 != 0
                        || a < rt.null_guard()
                        || rt
                            .dma_watch_ranges
                            .iter()
                            .any(|&(lo, hi)| a < u64::from(hi) && a + 4 > u64::from(lo))
                    {
                        return None;
                    }
                    let v = physical::<4>(rt, a, perm::READ)?;
                    regs[dst] = u32::from_le_bytes(v);
                } else if !self.writes && a >= rt.null_guard() {
                    let (v, due) = rt.machine.borrow().pure_spin_mmio_read(a)?;
                    regs[dst] = v;
                    gpio_mmio = true;
                    if let Some(d) = due {
                        mmio_due = Some(mmio_due.map_or(d, |cur| cur.min(d)));
                    }
                } else {
                    return None;
                }
                continue;
            }
            let dst = usize::from(w & 7);
            let reg = usize::from((w >> 8) & 7);
            let base = usize::from((w >> 3) & 7);
            match w >> 11 {
                0 => {
                    let shift = u32::from((w >> 6) & 31);
                    let v = regs[base].wrapping_shl(shift);
                    regs[dst] = v;
                    zero = v == 0;
                    neg = (v >> 31) != 0;
                }
                9 => {
                    let a = ((self.head + off + 4) & !3) + u64::from(w & 255) * 4;
                    if !rt.core.flash_contains(a, 4) || a < rt.null_guard() {
                        return None;
                    }
                    let v = physical::<4>(rt, a, perm::READ)?;
                    regs[reg] = u32::from_le_bytes(v);
                }
                12 | 13 => {
                    let a = u64::from(regs[base]) + u64::from((w >> 6) & 31) * 4;
                    let is_write = w >> 11 == 12;
                    if rt.core.ram_contains(a, 4) {
                        if a % 4 != 0
                            || a < rt.null_guard()
                            || rt
                                .dma_watch_ranges
                                .iter()
                                .any(|&(lo, hi)| a < u64::from(hi) && a + 4 > u64::from(lo))
                        {
                            return None;
                        }
                        let access = if is_write { perm::WRITE } else { perm::READ };
                        let v = physical::<4>(rt, a, access)?;
                        if !is_write {
                            regs[dst] = u32::from_le_bytes(v);
                        }
                    } else if !is_write && !self.writes && a >= rt.null_guard() {
                        let (v, due) = rt.machine.borrow().pure_spin_mmio_read(a)?;
                        regs[dst] = v;
                        gpio_mmio = true;
                        if let Some(d) = due {
                            mmio_due = Some(mmio_due.map_or(d, |cur| cur.min(d)));
                        }
                    } else {
                        return None;
                    }
                }
                5 => {
                    let v = regs[reg].wrapping_sub(u32::from(w & 255));
                    zero = v == 0;
                    neg = (v >> 31) != 0;
                }
                6 => regs[reg] = regs[reg].wrapping_add(u32::from(w & 255)),
                8 => {
                    let v = regs[dst] & regs[base];
                    if w & 0xffc0 == 0x4000 {
                        regs[dst] = v;
                    } else if w & 0xffc0 != 0x4200 {
                        return None;
                    }
                    zero = v == 0;
                    neg = (v >> 31) != 0;
                }
                23 if w == 0xbf00 => (),
                26 => {
                    let taken = match w >> 8 {
                        0xd0 => zero,
                        0xd1 => !zero,
                        0xd4 => neg,
                        0xd5 => !neg,
                        _ => return None,
                    };
                    if !taken {
                        return None;
                    }
                }
                28 => (),
                _ => return None,
            }
        }
        Some((gpio_mmio, mmio_due))
    }
}

fn physical<const N: usize>(rt: &Runtime, addr: u64, access: u8) -> Option<[u8; N]> {
    let mem = &rt.core.vm.cpu.mem;
    let (_, end, mapping) = mem.mapping.get_with_range(addr)?;
    if addr + N as u64 - 1 > end {
        return None;
    }
    match mapping {
        MemoryMapping::Physical(p) => mem
            .get_physical(p.index)
            .data()
            .read(addr, access | perm::INIT)
            .ok(),
        MemoryMapping::Unallocated(m) if m.perm & (access | perm::INIT) == access | perm::INIT => {
            Some([m.value; N])
        }
        _ => None,
    }
}

#[derive(Default, Debug, Clone)]
pub struct SpinMetrics {
    pub hclk: u64,
    pub missed: u32,
    pub warnings: u64,
    pub acr: u32,
    pub pwr: u32,
    pub position: u64,
    pub sleeping: bool,
    pub certificates: u64,
    pub iterations: u64,
    pub markers: u64,
    /// Subset of markers skipped by certified GPIO mirrors, excluding real witnesses.
    pub gpio_markers: u64,
    pub native_markers: u64,
    pub native_blocks: u64,
    pub sleep_entries: u64,
    pub by_pc: BTreeMap<u64, u64>,
    pub stores: BTreeMap<u64, u64>,
    pub rejected: BTreeMap<(u64, &'static str), u64>,
    pub native_by_pc: BTreeMap<u64, u64>,
    pub final_pc: u64,
    pub wait_hint_markers: u64,
}

#[derive(Clone, Copy)]
enum SpinWake {
    Path {
        path: Path,
        phase: u8,
        pos: u64,
        count: u64,
        deadline: Option<u64>,
    },
    Idle {
        idle: idle::Idle,
        phase: u8,
        pos: u64,
        count: u64,
        deadline: Option<u64>,
    },
}

#[derive(Default)]
pub(super) struct Spin {
    pub(super) policy: SpinPolicy,
    pub(super) running: bool,
    pub(super) landing: Option<(u64, u64)>,
    flash_poll: Option<crate::component::ComponentId>,
    paths: BTreeMap<u64, Path>,
    mirrors: BTreeMap<u64, gpio::Mirror>,
    countdowns: BTreeMap<u64, count::Countdown>,
    retry_gpio_at: u64,
    idle: BTreeMap<u64, (idle::Idle, usize)>,
    // Valid only until the next real dispatch, mutation, or intrinsic event.
    wake: Option<SpinWake>,
    pub(super) fixed_buf: Vec<u128>,
    pub(super) metrics: SpinMetrics,
    native: Rc<Cell<(u64, u64)>>,
    wait_hints: Rc<Cell<u64>>,
}
impl Spin {
    pub(super) fn clear_wake(&mut self) {
        self.wake = None;
        self.landing = None;
        self.retry_gpio_at = 0;
    }
    pub(super) fn threshold(&self) -> u32 {
        if self.policy.jit {
            50
        } else {
            0
        }
    }
    fn index_code(&mut self, base: u64, code: &[u16], wait_sites: &mut Vec<u64>) {
        for (i, &w) in code.iter().enumerate() {
            if self.policy.spin_ff && w & 0xf800 == 0xf000 {
                if let Some(p) = idle::Idle::decode(base, code, i) {
                    for (phase, pc) in p.sites.into_iter().enumerate() {
                        self.idle.insert(pc, (p, phase));
                    }
                }
            }
            let offset = match w {
                0xe400..=0xe7ff => i32::from(((w << 5) as i16) >> 5),
                0xd080..=0xd0ff | 0xd180..=0xd1ff | 0xd480..=0xd4ff | 0xd580..=0xd5ff => {
                    i32::from(w as i8)
                }
                _ => continue,
            };
            let n = -offset - 1;
            if self.policy == SpinPolicy::standalone() && n >= 3 && n as usize <= i + 1 {
                let start = i + 1 - n as usize;
                gpio::Mirror::index(&mut self.mirrors, base + 2 * start as u64, &code[start..=i]);
            }
            if !(1..=8).contains(&n) || n as usize > i + 1 {
                continue;
            }
            let start = i + 1 - n as usize;
            if self.policy == SpinPolicy::standalone() && w >> 8 == 0xd1 {
                let head = base + 2 * start as u64;
                if let Some(p) = count::Countdown::decode(head, &code[start..=i]) {
                    for phase in 0..n {
                        self.countdowns.insert(head + 2 * phase as u64, p);
                    }
                }
            }
            if let Some(path) = Path::decode(base + 2 * start as u64, &code[start..=i]) {
                // Cluster wake policy and native block selection stay unchanged.
                if path.words[0] == 0xbf00 && self.policy != SpinPolicy::standalone() {
                    continue;
                }
                for k in 0..usize::from(path.insts) {
                    self.paths
                        .insert(path.head + u64::from(path.offsets[k]), path);
                }
            }
        }
        if self.policy.count_wait_hints {
            wait_sites.extend(
                code.iter()
                    .enumerate()
                    .filter(|(i, w)| {
                        matches!(w, 0xbf20 | 0xbf30)
                            || **w == 0xf3af
                                && code
                                    .get(i + 1)
                                    .is_some_and(|x| matches!(x, 0x8002 | 0x8003))
                    })
                    .map(|(i, _)| base + 2 * i as u64),
            );
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn install_native_jit(&self, rt: &mut Runtime) {
        let vm = &mut rt.core.vm;
        // The native translator copies this list at construction. Named
        // SLEIGH temporaries are canonical: keep them live until a flush.
        // Restore the original list for the *unchanged* guest lifter.
        let temps = std::mem::take(&mut vm.cpu.arch.temporaries);
        vm.rebuild_jit();
        vm.cpu.arch.temporaries = temps;
        let native = self.native.clone();
        let hook = vm.cpu.add_hook(move |cpu: &mut icicle_vm::cpu::Cpu, _| {
            let k = cpu.jit_inst_offset;
            if k != 0 {
                let (b, m) = native.get();
                native.set((b + 1, m + k));
            }
        });
        vm.add_injector(NativeCount(hook, self.paths.keys().copied().collect()));
        rt.core.set_execution_policy(true, 50, false);
        // Each dispatch explicitly enables native execution only while a
        // checked path cannot leave ordinary memory or cross a deadline.
        rt.core.vm.enable_jit = false;
    }
    /// Index populated physical Flash pages directly from guest memory so ELF,
    /// Intel HEX, raw BIN, and cluster images all share one code path.
    pub(super) fn attach_from_memory(rt: &mut Runtime, policy: SpinPolicy, running: bool) {
        let mut s = Self {
            policy,
            running,
            ..Default::default()
        };
        let mut wait_sites = Vec::new();
        if policy == SpinPolicy::standalone() {
            let m = rt.machine.borrow();
            s.flash_poll = m.flash_ranges().into_iter().map(|(id, _)| id).find(|id| {
                matches!(
                    m.components[id.0],
                    crate::ip::component::Component::FlashF4(_)
                )
            });
        }
        {
            let layout = rt.core.memory();
            let flash_end = layout.flash_base.saturating_add(layout.flash_size);
            let mem = &rt.core.vm.cpu.mem;
            let page_size = mem.page_size();
            let mut run_base: Option<u64> = None;
            let mut run_end: u64 = 0;
            let mut run_words: Vec<u16> = Vec::new();
            for (start, len, mapping) in mem.mapping.overlapping_iter(layout.flash_base..flash_end)
            {
                let Some(MemoryMapping::Physical(p)) = mapping else {
                    if let Some(base) = run_base.take() {
                        s.index_code(base, &run_words, &mut wait_sites);
                        run_words.clear();
                    }
                    continue;
                };
                if start % 2 != 0 || len % 2 != 0 {
                    if let Some(base) = run_base.take() {
                        s.index_code(base, &run_words, &mut wait_sites);
                        run_words.clear();
                    }
                    continue;
                }
                if run_base.is_none() || start != run_end {
                    if let Some(base) = run_base.take() {
                        s.index_code(base, &run_words, &mut wait_sites);
                        run_words.clear();
                    }
                    run_base = Some(start);
                }
                let page = mem.get_physical(p.index).data();
                let off = (start % page_size) as usize;
                let slice = &page.data[off..off + len as usize];
                run_words.extend(
                    slice
                        .chunks_exact(2)
                        .map(|b| u16::from_le_bytes([b[0], b[1]])),
                );
                run_end = start + len;
            }
            if let Some(base) = run_base {
                s.index_code(base, &run_words, &mut wait_sites);
            }
        }
        if policy.count_wait_hints && !wait_sites.is_empty() {
            let count = s.wait_hints.clone();
            rt.core
                .vm
                .hook_many_addresses(&wait_sites, move |_, _| count.set(count.get() + 1));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if policy.jit {
            s.install_native_jit(rt);
        }
        rt.spin = Some(s);
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct NativeCount(pcode::HookId, BTreeSet<u64>);
#[cfg(not(target_arch = "wasm32"))]
impl icicle_vm::injector::CodeInjector for NativeCount {
    fn inject(
        &mut self,
        _: &mut icicle_vm::cpu::Cpu,
        group: &icicle_vm::cpu::BlockGroup,
        code: &mut icicle_vm::cpu::BlockTable,
    ) {
        for id in group.range() {
            let ops = &mut code.blocks[id].pcode.instructions;
            if ops.iter().any(|op| {
                op.op == pcode::Op::InstructionMarker
                    && !self.1.contains(&op.inputs.first().as_u64())
            }) {
                continue;
            }
            if let Some(i) = ops
                .iter()
                .rposition(|op| matches!(op.op, pcode::Op::InstructionMarker))
            {
                ops.insert(i + 1, pcode::Op::Hook(self.0).into());
                code.modified.insert(id);
            }
        }
    }
}

impl Runtime {
    pub(super) fn invalidate_spin(&mut self) {
        if let Some(s) = &mut self.spin {
            s.clear_wake();
        }
    }

    /// Enable or disable bounded steady-state spin fast-forward for standalone
    /// / WASI execution. Ensures `interpreter_batch` is large enough to cover
    /// multi-instruction poll loops unless lowered explicitly afterwards.
    pub fn set_spin_ff(&mut self, enabled: bool) {
        if enabled {
            if self.interpreter_batch < 128 {
                self.set_interpreter_batch(128);
            }
            if let Some(s) = &mut self.spin {
                s.policy.spin_ff = true;
                s.running = true;
                s.clear_wake();
            } else {
                spin::Spin::attach_from_memory(self, SpinPolicy::standalone(), true);
            }
        } else if let Some(s) = &mut self.spin {
            s.policy.spin_ff = false;
            s.running = false;
            s.clear_wake();
        }
    }

    pub fn spin_ff_enabled(&self) -> bool {
        self.spin
            .as_ref()
            .is_some_and(|s| s.running && s.policy.spin_ff)
    }

    fn spin_guard(&self, call_path: bool) -> Option<&'static str> {
        self.guard_path(call_path, Poll::Ordinary)
    }

    fn guard_path(&self, call_path: bool, poll: Poll) -> Option<&'static str> {
        let checked_poll = poll != Poll::Ordinary;
        let cpu = &self.core.vm.cpu;
        let reg = |name| {
            cpu.arch
                .sleigh
                .get_varnode(name)
                .map(|v| cpu.read_dynamic(v.into()).zxt())
        };

        let m = self.machine.borrow();
        macro_rules! require {
            ($ok:expr,$reason:literal) => {
                if !($ok) {
                    return Some($reason);
                }
            };
        }
        require!(self.wait.is_none(), "wait");
        require!(self.pending_stop.is_none(), "stop");
        require!(self.pending_position.is_none(), "position");
        if self
            .spin
            .as_ref()
            .is_some_and(|s| s.policy.require_cluster_clock)
        {
            require!(m.spin_cluster_clock_ok(), "clock");
        }
        require!(m.pending_count() == 0, "work");
        require!(
            if call_path {
                m.spin_bus_quiet()
            } else {
                m.spin_bus_quiet_until().is_some()
            },
            "dma"
        );
        require!(self.core.it_state() == 0, "it");
        require!(cpu.isa_mode() == 1, "isa");
        require!(!self.core.is_big_endian(), "endian");
        // Neither a closed spin path nor the idle call executes WFE or an
        // exclusive access. A reservation at the reset value (0) is disjoint
        // from all SRAM/GPIO accesses, and `exclusive_addr` is compared across
        // the real witness trip; any live LDREX sets a non-zero SRAM address
        // and is still rejected here.
        require!(
            reg("exclusive_addr") == Some(u64::from(u32::MAX)) || reg("exclusive_addr") == Some(0),
            "exclusive"
        );
        let Some(ipsr) = reg("_cortexm_ipsr") else {
            return Some("ipsr");
        };
        require!(checked_poll || ipsr == 0, "ipsr");
        // Checked polling excludes WFE and matches the raw event slot.
        require!(
            checked_poll || call_path || reg("_cortexm_event") == Some(0),
            "event"
        );
        require!(!cpu.enable_shadow_stack, "shadow");
        require!(cpu.pending_exception.is_none(), "exception");
        require!(!cpu.exit_requested, "exit");
        require!(cpu.jit_inst_offset == 0, "jit");
        require!(cpu.fuel.remaining == 0, "fuel");
        require!(cpu.fuel.start == 0, "start");
        // A program store can invalidate the translated cursor. Only a real
        // warm-up trip can reconstruct it. Never retire a period at entry.
        if poll != Poll::FlashEntry {
            require!(
                self.core
                    .vm
                    .get_current_block()
                    .and_then(|(id, off)| {
                        self.core
                            .vm
                            .code
                            .blocks
                            .get(id as usize)?
                            .pcode
                            .instructions
                            .get(off as usize)
                    })
                    .is_some_and(|op| {
                        matches!(op.op, pcode::Op::InstructionMarker)
                            && op.inputs.first().as_u64() == self.pc()
                    }),
                "cursor"
            );
            require!(
                cpu.exception.code == icicle_vm::cpu::ExceptionCode::InstructionLimit as u32,
                "limit"
            );
        }
        require!(!cpu.mem.exit_request, "mem-exit");
        require!(self.flash_dirty.get().is_none(), "flash");
        require!(self.sw_breakpoints.is_empty(), "sw-break");
        require!(self.hw_breakpoints.is_empty(), "hw-break");
        require!(self.core.vm.code.breakpoints.is_empty(), "vm-break");
        require!(self.watchpoints.is_empty(), "watch");
        require!(self.periph_watches.borrow().is_empty(), "periph-watch");
        require!(self.watch_hit.get().is_none(), "watch-hit");
        let sp_u64 = u64::from(self.core.stack_pointer());
        let stack_guard_ok = match self.stack_guard() {
            None => true,
            Some((lo, hi)) => {
                !call_path
                    && sp_u64 >= lo
                    && self
                        .stack_budget()
                        .is_none_or(|b| hi.saturating_sub(sp_u64) <= b)
            }
        };
        require!(stack_guard_ok, "stack-guard");
        require!(
            self.core.stack_pointer() >= self.arch.stack_limit(&self.core).1,
            "stack-limit"
        );
        if matches!(poll, Poll::Flash | Poll::FlashEntry) {
            require!(
                self.arch
                    .nvic()
                    .borrow()
                    .flash_poll_quiet(ipsr as usize, self.registers()),
                "nvic"
            );
        } else if checked_poll {
            // Poll witnesses check every fetch and load against the MPU.
            require!(
                self.arch
                    .nvic()
                    .borrow()
                    .spin_interrupts_quiet(ipsr as usize),
                "nvic"
            );
        } else {
            require!(self.arch.nvic().borrow().spin_quiet(), "nvic");
        }
        None
    }

    fn spin_quiet(&self) -> bool {
        self.spin_guard(false).is_none()
    }

    pub fn spin_wake_info(&self) -> Option<SpinWakeInfo> {
        match self.spin.as_ref()?.wake? {
            SpinWake::Path {
                path: p,
                phase,
                pos,
                count,
                deadline: d,
            } => {
                if self.pc() != p.pc_at(phase)
                    || pos != self.machine.borrow().position()
                    || count != self.executed_instructions()
                    || !self.spin_quiet()
                    || self.next_deadline() != d
                    || d.is_some_and(|t| t <= pos)
                    || p.closed(self, usize::from(phase)).is_none()
                {
                    return None;
                }
                Some(SpinWakeInfo {
                    next_deadline: d,
                    loop_positions: p.insts.into(),
                    loop_retired: p.insts.into(),
                    phase,
                })
            }
            SpinWake::Idle {
                idle: p,
                phase,
                pos,
                count,
                deadline: d,
            } => {
                if self.pc() != p.sites[usize::from(phase)]
                    || pos != self.machine.borrow().position()
                    || count != self.executed_instructions()
                    || self.spin_guard(true).is_some()
                    || self.next_deadline() != d
                    || d.is_some_and(|t| t <= pos)
                    || !p.closed_at_phase(self, usize::from(phase))
                {
                    return None;
                }
                Some(SpinWakeInfo {
                    next_deadline: d,
                    loop_positions: 9,
                    loop_retired: 9,
                    phase,
                })
            }
        }
    }

    pub(super) fn spin_step(
        &mut self,
        normal: u64,
        budget: u64,
        now: u64,
        single: bool,
        witness: &mut Option<UartWitness>,
    ) -> Result<Step, CoreError> {
        let previous = witness.take();
        let pc = self.pc();
        let s = self.spin.as_mut().unwrap();
        s.wake = None;
        let policy = s.policy;
        if !single && normal >= 32 && policy == SpinPolicy::standalone() {
            if let Some(id) = s.flash_poll {
                if self.flash_poll_ready(id, now, normal) {
                    return self.flash_poll_step(id, normal);
                }
            }
        }
        let s = self.spin.as_mut().unwrap();
        if let Some((p, phase)) = s.idle.get(&pc).copied() {
            return self.idle_step(p, phase, normal, budget, now, single);
        }
        if !single && policy == SpinPolicy::standalone() {
            if let Some(p) = s.countdowns.get(&pc).copied() {
                return self.countdown_step(p, normal, now);
            }
            if let Some(p) = s.mirrors.get(&pc).copied() {
                return self.mirror_step(p, normal, budget, now);
            }
        }
        let Some(p) = s.paths.get(&pc).copied() else {
            return self.core.run_steps(normal);
        };
        if p.writes {
            *s.metrics.stores.entry(p.head).or_default() += 1;
        }
        if !single && policy == SpinPolicy::standalone() && normal >= 6 {
            if let Some(proof) = p.uart_candidate(self, now) {
                return self.uart_step(proof, previous, witness, normal);
            }
        }
        if !(policy.jit || policy.spin_ff && !p.writes) {
            return self.core.run_steps(normal);
        }
        if let Some(reason) = if single {
            Some("single")
        } else {
            self.spin_guard(false)
        } {
            *self
                .spin
                .as_mut()
                .unwrap()
                .metrics
                .rejected
                .entry((p.head, reason))
                .or_default() += 1;
            return self.core.run_steps(normal);
        }
        let raw_deadline = self.next_deadline();
        let (spi_batch_on, bus_quiet_until) = {
            let m = self.machine.borrow();
            (m.acceleration().spi_batch, m.spin_bus_quiet_until())
        };
        let eff_deadline = if spi_batch_on {
            self.next_effective_deadline()
        } else {
            raw_deadline
        };
        let n = u64::from(p.insts);
        let Some(phase) = p.phase_of(pc) else {
            return self.core.run_steps(normal);
        };
        let closed = p.closed(self, usize::from(phase)).ok_or("path");
        let (gpio_mmio, mmio_due) = match closed {
            Ok(v) => v,
            Err(reason) => {
                *self
                    .spin
                    .as_mut()
                    .unwrap()
                    .metrics
                    .rejected
                    .entry((p.head, reason))
                    .or_default() += 1;
                return self.core.run_steps(normal);
            }
        };
        let mut deadline = eff_deadline;
        if let Some(bq) = bus_quiet_until.filter(|&t| t != u64::MAX) {
            deadline = Some(deadline.map_or(bq, |cur| cur.min(bq)));
        }
        if let Some(md) = mmio_due {
            deadline = Some(deadline.map_or(md, |cur| cur.min(md)));
        }
        let bound = budget
            .min(deadline.map_or(u64::MAX, |d| d.saturating_sub(now).saturating_sub(1)))
            .min(u64::MAX - self.executed_instructions());
        if bound < n || normal < n {
            *self
                .spin
                .as_mut()
                .unwrap()
                .metrics
                .rejected
                .entry((p.head, "fuel"))
                .or_default() += 1;
            return self.core.run_steps(normal);
        }
        let crossed_batched_spi = spi_batch_on && raw_deadline.is_some_and(|d| d <= now + bound);
        if p.writes || !policy.spin_ff {
            if gpio_mmio {
                return self.core.run_steps(normal);
            }
            return self.native_loop(normal.min(bound), n, p.head);
        }

        // A real trip, starting and ending at this exact phase. Compare every
        // raw canonical slot, VM exception and continuation, not a PC sample.
        let before = self.executed_instructions();
        if policy.jit && !gpio_mmio && normal >= 4 * n && bound >= 4 * n {
            let step = self.native_loop(3 * n, n, p.head)?;
            if step != Step::Executed
                || self.pc() != pc
                || self.executed_instructions() - before != 3 * n
            {
                return Ok(step);
            }
        }
        let mut fixed = std::mem::take(&mut self.spin.as_mut().unwrap().fixed_buf);
        fixed.clear();
        self.core.spin_fixed(&mut fixed);
        let anchor = self.executed_instructions();
        let step = self.core.run_steps(n)?;
        let used = self.executed_instructions() - before;
        let matched = self.core.spin_matches(&fixed);
        self.spin.as_mut().unwrap().fixed_buf = fixed;
        if step != Step::Executed || self.executed_instructions() - anchor != n || !matched {
            *self
                .spin
                .as_mut()
                .unwrap()
                .metrics
                .rejected
                .entry((p.head, "fixed"))
                .or_default() += 1;
            return Ok(step);
        }
        let k = (bound - used) / n;
        let extra = k * n;
        self.core.retire_spin_periods(extra)?;
        let s = self.spin.as_mut().unwrap();
        s.metrics.certificates += 1;
        s.metrics.iterations += k;
        s.metrics.markers += extra;
        *s.metrics.by_pc.entry(p.head).or_default() += k;
        let skip_residual = crossed_batched_spi
            || mmio_due.is_some()
            || bus_quiet_until.is_some_and(|t| t != u64::MAX);
        let residual = if skip_residual {
            0
        } else {
            bound - used - extra
        };
        let total = used + extra + residual;
        let step = if residual > 0 {
            self.core.run_steps(residual)?
        } else {
            step
        };
        let phase = ((u64::from(phase) + residual) % n) as u8;
        if step != Step::Executed
            || self.pc() != p.pc_at(phase)
            || self.executed_instructions() - before != total
        {
            return Err(CoreError::Execution {
                pc,
                exit: "spin residual violated certificate".into(),
            });
        }
        if extra > 0 && !skip_residual {
            self.spin.as_mut().unwrap().landing = Some((now + total, self.executed_instructions()));
        }
        if !skip_residual {
            self.spin.as_mut().unwrap().wake = Some(SpinWake::Path {
                path: p,
                phase,
                pos: now + total,
                count: self.executed_instructions(),
                deadline: raw_deadline,
            });
        }
        Ok(step)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn native_loop(&mut self, amount: u64, n: u64, head: u64) -> Result<Step, CoreError> {
        // Leave an actual interpreter suffix: the oracle's fuel exit is at
        // the next marker (including its raw exception.value and cursor).
        let native = amount.saturating_sub(1) / n * n;
        if native == 0 {
            return self.core.run_steps(amount);
        }
        self.core.vm.enable_jit = true;
        let before = self.executed_instructions();
        let initial = self.spin.as_ref().unwrap().native.get().1;
        let r = self.core.run_steps(native);
        self.core.vm.enable_jit = false;
        let s = self.spin.as_mut().unwrap();
        *s.metrics.native_by_pc.entry(head).or_default() += s.native.get().1 - initial;
        let step = r?;
        if step != Step::Executed || self.executed_instructions() - before != native {
            return Ok(step);
        }
        self.core.run_steps(amount - native)
    }

    #[cfg(target_arch = "wasm32")]
    fn native_loop(&mut self, amount: u64, _n: u64, _head: u64) -> Result<Step, CoreError> {
        self.core.run_steps(amount)
    }

    pub fn spin_metrics(&self) -> SpinMetrics {
        let Some(s) = &self.spin else {
            return SpinMetrics::default();
        };
        let mut m = s.metrics.clone();
        (m.native_blocks, m.native_markers) = s.native.get();
        m.final_pc = self.pc();
        m.wait_hint_markers = s.wait_hints.get();
        m
    }
}

#[cfg(test)]
mod standalone_tests {
    use super::*;
    use crate::{
        component::Width,
        core::tests::{image, processors},
        fabric::digital::Drive,
        harness::TargetPreset,
        session::{LoadConfig, RunRequest, Session},
    };

    #[test]
    fn flash_poll_keeps_debug_stops_and_small_budgets() {
        let execute = |fast, debug| {
            let fw = image(&[0x68eb, 0x03da, 0xd4fc, 0xe7fe]);
            let mut r = TargetPreset::Stm32f429zi
                .build_runtime(&processors(), &fw, None, false)
                .unwrap();
            r.set_spin_ff(fast);
            r.set_interpreter_batch(128);
            r.write_register("r5", 0x4002_3c00).unwrap();
            {
                let mut m = r.peripherals_mut();
                m.advance_to(0, 4096).unwrap();
                for (off, v) in [(4, 0x4567_0123), (4, 0xcdef_89ab), (16, 0x0001_020a)] {
                    m.write(0x4002_3c00 + off, v, Width::Word).unwrap();
                    m.advance_to(0, 4096).unwrap();
                }
            }
            match debug {
                1 => {
                    r.add_hw_breakpoint(0x0800_0104).unwrap();
                }
                2 => {
                    r.add_watchpoint(0x4002_3c0c, 4, WatchpointKind::Read)
                        .unwrap();
                }
                _ => {}
            }
            let mut points = vec![];
            let cancelled = CancellationToken::default();
            cancelled.cancel();
            let budget = |events| RunBudget {
                instructions: 501,
                positions: 501,
                events,
            };
            assert_eq!(
                r.run(budget(4096), &cancelled).reason,
                StopReason::Cancelled
            );
            assert_eq!(r.position(), 0);
            for events in [0, 1, 2, 3, 4096] {
                let mut q = r.run(budget(events), &Default::default());
                q.wall_elapsed = Default::default();
                points.push((q, r.registers()));
                if debug != 0 && r.position() > 0 {
                    break;
                }
            }
            if debug != 0 {
                assert!(r.position() < 5);
                assert_eq!(r.spin_metrics().markers, 0);
            }
            (points, r.take_trace())
        };
        for debug in 0..=2 {
            assert_eq!(execute(false, debug), execute(true, debug));
        }
    }

    #[test]
    fn flash_poll_discovers_loop_after_real_prefix_and_preserves_side_effects() {
        let run = |fast, prefix: usize, store| {
            let mut code = vec![0x3601u16; prefix];
            // Flash load, optional SRAM store (forbids folding), branch.
            code.extend([
                0x68eb,
                if store { 0x6023 } else { 0x3100 },
                0x03da,
                0xd4fb,
                0xe7fe,
            ]);
            let mut r = TargetPreset::Stm32f429zi
                .build_runtime(&processors(), &image(&code), None, false)
                .unwrap();
            r.set_spin_ff(fast);
            r.set_interpreter_batch(4096);
            r.write_register("r5", 0x4002_3c00).unwrap();
            r.write_register("r6", 0).unwrap();
            r.write_register("r4", 0x2000_2100).unwrap();
            r.core.write_ram_bytes(0x2000_2100, &[0; 4]).unwrap();
            {
                let mut m = r.peripherals_mut();
                m.advance_to(0, 4096).unwrap();
                for (offset, v) in [(4, 0x4567_0123), (4, 0xcdef_89ab), (16, 0x0001_020a)] {
                    m.write(0x4002_3c00 + offset, v, Width::Word).unwrap();
                    m.advance_to(0, 4096).unwrap();
                }
            }
            let q = r.run(
                RunBudget {
                    instructions: 2048,
                    positions: 2048,
                    events: 4096,
                },
                &Default::default(),
            );
            assert_eq!(q.position, 2048);
            assert_eq!(r.registers().r[6], prefix as u32);
            assert_eq!(
                r.read_u32(0x2000_2100).unwrap(),
                if store { 1 << 16 } else { 0 }
            );
            (r.registers(), q.events_processed, r.spin_metrics().markers)
        };
        for prefix in 1..=4 {
            for store in [true, false] {
                let a = run(false, prefix, store);
                let b = run(true, prefix, store);
                assert_eq!((a.0, a.1), (b.0, b.1));
                if store {
                    assert_eq!(b.2, 0);
                } else {
                    assert!(b.2 > 1800, "no fold after prefix {prefix}");
                }
            }
        }
    }

    #[test]
    fn flash_poll_program_keeps_masked_pending_until_unmask() {
        // Program a word, wait on SR, then unmask PendSV. The first PC after
        // CPSIE is the exception return address; the handler increments r7.
        let mut fw = image(&[0xb672, 0x6001, 0x68eb, 0x03da, 0xd4fc, 0xb662, 0xe7fe]);
        fw.resize(0x180, 0);
        fw[56..60].copy_from_slice(&0x0800_0181u32.to_le_bytes());
        fw.extend([0x3701u16, 0x4770].into_iter().flat_map(u16::to_le_bytes));
        let run = |fast, split| {
            let mut r = TargetPreset::Stm32f429zi
                .build_runtime(&processors(), &fw, None, false)
                .unwrap();
            r.set_spin_ff(fast);
            r.set_interpreter_batch(if fast { 4096 } else { 1 });
            r.write_register("r0", 0x0800_4000).unwrap();
            r.write_register("r1", 0x1234_5678).unwrap();
            r.write_register("r5", 0x4002_3c00).unwrap();
            r.write_register("r7", 0).unwrap();
            {
                let mut m = r.peripherals_mut();
                m.advance_to(0, 4096).unwrap();
                for (off, v) in [(4, 0x4567_0123), (4, 0xcdef_89ab), (16, 0x201)] {
                    m.write(0x4002_3c00 + off, v, Width::Word).unwrap();
                    m.advance_to(0, 4096).unwrap();
                }
            }
            let mut points = vec![];
            let mut count = 0;
            for end in [2, split, 260, 261, 262, 263, 264, 270] {
                let n = end - r.position();
                let q = r.run(
                    RunBudget {
                        instructions: n,
                        positions: n,
                        events: 4096,
                    },
                    &Default::default(),
                );
                assert_eq!(q.position, end);
                if end == 2 {
                    r.arch
                        .nvic()
                        .borrow_mut()
                        .write(0xe000_ed04, 1 << 28, 4)
                        .unwrap();
                }
                count += q.events_processed;
                let sr = r.peripherals().peek(0x4002_3c0c, Width::Word).unwrap();
                points.push((
                    r.registers(),
                    q.executed,
                    count,
                    sr,
                    r.read_u32(0x0800_4000).unwrap(),
                ));
            }
            assert_eq!(r.registers().r[7], 1);
            assert_eq!(points[0].4, 0x1234_5678);
            assert_ne!(points[0].3 & 0x10000, 0);
            assert_eq!(points.last().unwrap().3 & 0x10000, 0);
            (points, r.take_trace(), r.spin_metrics())
        };
        for split in 256..260 {
            let a = run(false, split);
            let b = run(true, split);
            assert_eq!(a.0, b.0);
            assert_eq!(a.1, b.1);
            assert!(
                b.2.markers > 180,
                "masked pending blocked the entire stable wait"
            );
        }
    }

    #[test]
    fn flash_poll_matches_scalar_with_tick_input_and_call() {
        // Poll SR.BSY and call a tiny counter reader. No firmware symbols or HAL.
        // Exit when counter reaches the timeout, before the pending erase ends.
        let mut fw = image(&[
            0x68eb, 0x03da, 0xd504, 0xf000, 0xf804, 0x2802, 0xd3f8, 0x2701, 0xe7fe, 0x6830, 0x4770,
        ]);
        fw.resize(0x180, 0);
        fw[60..64].copy_from_slice(&0x08000181u32.to_le_bytes());
        fw.extend(
            [0x6831u16, 0x3101, 0x6031, 0x4770]
                .into_iter()
                .flat_map(u16::to_le_bytes),
        );
        let run = |fast, tick: u32| {
            let mut r = TargetPreset::Stm32f429zi
                .build_runtime(&processors(), &fw, None, true)
                .unwrap();
            r.set_spin_ff(fast);
            r.set_interpreter_batch(if fast { 512 } else { 1 });
            r.write_register("r5", 0x4002_3c00).unwrap();
            r.write_register("r6", 0x2000_2000).unwrap();
            r.core.write_ram_bytes(0x2000_2000, &[0; 4]).unwrap();
            {
                let mut m = r.peripherals_mut();
                m.advance_to(0, 4096).unwrap();
                for (offset, v) in [(4, 0x4567_0123), (4, 0xcdef_89ab), (16, 0x0001_020a)] {
                    m.write(0x4002_3c00 + offset, v, Width::Word).unwrap();
                    m.advance_to(0, 4096).unwrap();
                }
                assert_ne!(m.peek(0x4002_3c0c, Width::Word).unwrap() & (1 << 16), 0);
            }
            for (a, v) in [(0xe000_e014, tick - 1), (0xe000_e018, 0), (0xe000_e010, 7)] {
                r.arch.nvic().borrow_mut().write(a, v, 4).unwrap();
            }
            r.schedule_pin(201, "gpioc.13", Drive::High).unwrap();
            let mut points = vec![];
            let mut events = 0;
            let t = u64::from(tick);
            for end in [
                1,
                2,
                199,
                200,
                201,
                202,
                t - 1,
                t,
                t + 1,
                t + 4,
                t + 5,
                2 * t - 1,
                2 * t,
                2 * t + 1,
                2 * t + 16,
            ] {
                let n = end - r.position();
                let q = r.run(
                    RunBudget {
                        positions: n,
                        instructions: n,
                        events: 8192,
                    },
                    &Default::default(),
                );
                assert_eq!(q.position, end);
                events += q.events_processed;
                points.push((
                    r.registers(),
                    q.executed,
                    events,
                    r.read_u32(0x2000_2000).unwrap(),
                    r.peripherals().earliest_deadline(),
                ));
            }
            assert_eq!(r.registers().r[7], 1);
            (points, r.take_trace(), r.spin_metrics())
        };
        for tick in 512..520 {
            let a = run(false, tick);
            let b = run(true, tick);
            assert_eq!(a.0, b.0);
            assert_eq!(a.1, b.1);
            assert!(b.2.markers > 450, "no certified busy polling: {:?}", b.2);
        }
    }

    #[test]
    fn uart_poll_matches_scalar_at_rx_and_systick_fences() {
        // Read SR until RXNE, consume DR exactly once, park. No sleep hints.
        let mut fw = image(&[0x681a, 0x0692, 0xd5fc, 0x685c, 0xe7fe]);
        fw.resize(0x180, 0);
        fw[60..64].copy_from_slice(&0x08000181u32.to_le_bytes());
        fw.extend([0x3501u16, 0x4770].iter().flat_map(|v| v.to_le_bytes()));
        let run = |fast, arrival| {
            let mut r = TargetPreset::Stm32f429zi
                .build_runtime(&processors(), &fw, None, true)
                .unwrap();
            r.set_spin_ff(fast);
            r.set_interpreter_batch(if fast { 128 } else { 1 });
            r.write_register("r3", 0x4000_4800).unwrap();
            r.write_register("r5", 0).unwrap();
            {
                let mut m = r.peripherals_mut();
                m.advance_to(0, 4096).unwrap();
                for (addr, value) in [
                    (0x4002_3840, 1 << 18),
                    (0x4000_4808, 139),
                    (0x4000_480c, 0x2004),
                ] {
                    m.write(addr, value, Width::Word).unwrap();
                    m.advance_to(0, 4096).unwrap();
                }
                let id = m.component_id("usart3").unwrap();
                m.schedule_usart_byte(arrival, id, 0x5a, 2).unwrap();
            }
            let nv = r.arch.nvic();
            for (a, v) in [
                (0xe000_ed94, 5),
                (0xe000_e014, 512),
                (0xe000_e018, 0),
                (0xe000_e010, 7),
            ] {
                nv.borrow_mut().write(a, v, 4).unwrap();
            }
            r.core.signal_event();
            let mut points = vec![];
            let mut deliveries = 0;
            for end in [
                1, 2, 3, 510, 511, 512, 513, 514, 515, 516, 517, 998, 999, 1000, 1001, 1002, 1003,
                1004, 1010,
            ] {
                let n = end - r.position();
                let report = r.run(
                    RunBudget {
                        instructions: n,
                        positions: n,
                        events: 8192,
                    },
                    &CancellationToken::default(),
                );
                assert_eq!(report.position, end);
                deliveries += report.events_processed;
                let sr = r.peripherals().peek(0x4000_4800, Width::Word).unwrap();
                points.push((
                    end,
                    r.registers(),
                    report.executed,
                    deliveries,
                    sr,
                    r.peripherals().topology_gen,
                ));
            }
            assert_eq!(r.registers().r[4], 0x5a);
            assert_eq!(r.registers().r[5], 1);
            assert_eq!(
                r.peripherals().peek(0x4000_4800, Width::Word).unwrap() & 0x22,
                0
            );
            (points, r.take_trace(), r.spin_metrics())
        };
        for arrival in [999, 1000, 1001] {
            let a = run(false, arrival);
            let b = run(true, arrival);
            assert_eq!(a.0, b.0);
            assert_eq!(a.1, b.1);
            assert!(
                b.2.by_pc.get(&0x0800_0100).copied().unwrap_or(0) > 100,
                "no proven UART trips: {:?}",
                b.2
            );
        }
    }

    #[test]
    fn uart_poll_preserves_small_event_budgets_and_observers() {
        let make = |fast, load| {
            let mut r = TargetPreset::Stm32f429zi
                .build_runtime(
                    &processors(),
                    &image(&[load, 0x0692, 0xd5fc, 0xbe00]),
                    None,
                    false,
                )
                .unwrap();
            r.set_spin_ff(fast);
            r.set_interpreter_batch(128);
            r.write_register("r3", 0x4000_4800).unwrap();
            let mut m = r.peripherals_mut();
            m.advance_to(0, 4096).unwrap();
            for (addr, val) in [(0x4002_3840, 1 << 18), (0x4000_480c, 0x2004)] {
                m.write(addr, val, Width::Word).unwrap();
                m.advance_to(0, 4096).unwrap();
            }
            drop(m);
            r
        };
        let run = |r: &mut Runtime, events| {
            let mut report = r.run(
                RunBudget {
                    positions: 503,
                    instructions: 503,
                    events,
                },
                &Default::default(),
            );
            report.wall_elapsed = Default::default();
            (
                report,
                r.registers(),
                r.take_trace(),
                r.peripherals().topology_gen,
            )
        };
        let (mut baseline, mut fast) = (make(false, 0x681a), make(true, 0x681a));
        for events in [
            0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 15, 16, 17, 98, 99, 100, 101, 127, 128, 129, 500,
            501, 502, 503, 504, 505, 4096,
        ] {
            assert_eq!(
                run(&mut baseline, events),
                run(&mut fast, events),
                "events {events}"
            );
        }
        assert!(fast.spin_metrics().markers > 0);
        let token = CancellationToken::default();
        token.cancel();
        let pos = fast.position();
        assert_eq!(
            fast.run(
                RunBudget {
                    positions: 503,
                    instructions: 503,
                    events: 4096
                },
                &token
            )
            .reason,
            StopReason::Cancelled
        );
        assert_eq!(fast.position(), pos);
        // Restoring must not reuse the previous run's witness.
        let snap = fast.snapshot();
        let next = run(&mut fast, 500);
        fast.restore(&snap).unwrap();
        assert_eq!(next, run(&mut fast, 500));
        for case in 0..6 {
            let mut r = make(true, if case == 0 { 0x685a } else { 0x681a });
            match case {
                0 => (), // DR, not SR
                1 => r
                    .add_watchpoint(0x4000_4800, 4, WatchpointKind::Read)
                    .unwrap(),
                2 => {
                    r.add_hw_breakpoint(0x0800_0104).unwrap();
                }
                3 => {
                    let mut m = r.peripherals_mut();
                    m.write(0x4002_3840, (1 << 18) | 1, Width::Word).unwrap();
                    m.advance_to(0, 4096).unwrap();
                } // shared TIM2
                4 => {
                    r.arch.nvic().borrow_mut().write(0xe000_e200, 1, 4).unwrap();
                }
                _ => {
                    let nv = r.arch.nvic();
                    for (a, v) in [
                        (0xe000_ed9c, 0x4000_4800),
                        (0xe000_eda0, 9),
                        (0xe000_ed94, 5),
                    ] {
                        nv.borrow_mut().write(a, v, 4).unwrap();
                    }
                }
            }
            let result = run(&mut r, 4096);
            assert_eq!(r.spin_metrics().markers, 0, "case {case}");
            match case {
                1 => assert!(matches!(result.0.reason, StopReason::Watchpoint { .. })),
                2 => assert_eq!(result.0.reason, StopReason::Breakpoint),
                5 => assert_eq!(r.fault_history().events[0].mmfar, Some(0x4000_4800)),
                _ => assert_eq!(result.0.position, 503),
            }
        }
    }

    #[test]
    fn uart_poll_inside_handler_stops_for_higher_priority_tick() {
        // IRQ28 polls RXNE. SysTick must interrupt it at its real phase.
        let mut fw = image(&[0xe7fe]);
        fw.resize(0x180, 0);
        fw[44 * 4..45 * 4].copy_from_slice(&0x08000181u32.to_le_bytes());
        fw[60..64].copy_from_slice(&0x080001c1u32.to_le_bytes());
        fw.extend(
            [0x681au16, 0x0692, 0xd5fc, 0x685c, 0x4770]
                .into_iter()
                .flat_map(u16::to_le_bytes),
        );
        fw.resize(0x1c0, 0);
        fw.extend([0x3501u16, 0x4770].into_iter().flat_map(u16::to_le_bytes));
        let run = |fast, tick: u32| {
            let mut r = TargetPreset::Stm32f429zi
                .build_runtime(&processors(), &fw, None, false)
                .unwrap();
            r.set_spin_ff(fast);
            r.set_interpreter_batch(if fast { 4096 } else { 1 });
            r.write_register("r3", 0x4000_4800).unwrap();
            r.write_register("r5", 0).unwrap();
            {
                let mut m = r.peripherals_mut();
                m.advance_to(0, 4096).unwrap();
                for (a, v) in [(0x4002_3840, 1 << 18), (0x4000_480c, 0x2004)] {
                    m.write(a, v, Width::Word).unwrap();
                    m.advance_to(0, 4096).unwrap();
                }
                let id = m.component_id("usart3").unwrap();
                m.schedule_usart_byte(999, id, 0xa5, 0).unwrap();
            }
            let nv = r.arch.nvic();
            for (a, v) in [
                (0xe000_ed94, 5),
                (0xe000_e41c, 0x80),
                (0xe000_e100, 1 << 28),
                (0xe000_e200, 1 << 28),
                (0xe000_e014, tick - 1),
                (0xe000_e018, 0),
                (0xe000_e010, 7),
            ] {
                nv.borrow_mut().write(a, v, 4).unwrap();
            }
            let mut points = vec![];
            let mut count = 0;
            let t = u64::from(tick);
            for cut in [t - 1, t, t + 1, t + 2, t + 3, 998, 999, 1000, 1008] {
                let k = cut - r.position();
                let rep = r.run(
                    RunBudget {
                        positions: k,
                        instructions: k,
                        events: 4096,
                    },
                    &Default::default(),
                );
                count += rep.events_processed;
                let regs = r.registers();
                let ipsr = regs.xpsr & 0x1ff;
                if cut == t - 1 {
                    assert_eq!(ipsr, 44);
                }
                if cut == t {
                    assert_eq!(ipsr, 15);
                    assert_eq!(regs.pc, 0x080001c0);
                }
                if cut == t + 3 {
                    assert_eq!(ipsr, 44);
                }
                let stack = r
                    .peek_mem_any(
                        u64::from(regs.sp),
                        if ipsr == 15 {
                            64
                        } else if ipsr == 44 {
                            32
                        } else {
                            0
                        },
                    )
                    .unwrap();
                points.push((rep.position, rep.executed, regs, stack, count));
            }
            assert_eq!(
                (
                    r.registers().r[4],
                    r.registers().r[5],
                    r.registers().xpsr & 0x1ff
                ),
                (0xa5, 1, 0)
            );
            (
                points,
                r.spin_metrics()
                    .by_pc
                    .get(&0x0800_0180)
                    .copied()
                    .unwrap_or(0),
            )
        };
        for tick in [512, 513, 514] {
            let slow = run(false, tick);
            let fast = run(true, tick);
            assert_eq!(slow.0, fast.0);
            assert!(fast.1 > 100, "no handler polling trips");
        }
    }

    #[test]
    fn countdown_preserves_phases_and_exit_flags() {
        // nop; subs r3,#1; bne loop; movs r2,#42; nop; nop
        let fw = image(&[0xbf00, 0x3b01, 0xd1fc, 0x222a, 0xbf00, 0xbf00]);
        for offset in 0..3 {
            let run = |fast| {
                let mut rt = TargetPreset::Stm32f429zi
                    .build_runtime(&processors(), &fw, None, false)
                    .unwrap();
                rt.set_interpreter_batch(if fast { 4096 } else { 1 });
                rt.set_spin_ff(fast);
                rt.write_register("r3", 3000).unwrap();
                rt.peripherals_mut()
                    .schedule_pin(3210 + offset, "gpioa.0", Drive::High)
                    .unwrap();
                let mut states = Vec::new();
                for end in [
                    3 + offset,
                    3209 + offset,
                    3210 + offset,
                    3211 + offset,
                    8995,
                    8996,
                    8997,
                    8998,
                    8999,
                    9000,
                    9001,
                ] {
                    let n = end - rt.position();
                    let r = rt.run(
                        RunBudget {
                            instructions: n,
                            positions: n,
                            events: 4096,
                        },
                        &CancellationToken::default(),
                    );
                    states.push((
                        r.reason,
                        r.position,
                        r.executed,
                        r.events_processed,
                        rt.registers(),
                        rt.irq_snapshot(),
                    ));
                }
                assert_eq!(rt.registers().r[2], 42);
                (states, rt.spin_metrics().markers)
            };
            let (a, _) = run(false);
            let (b, skipped) = run(true);
            assert_eq!(a, b);
            assert!(skipped > 5000, "no bounded acceleration: {skipped}");
        }
    }

    #[test]
    fn padded_wait_matches_single_step_at_odd_boundaries() {
        let fw = image(&[0xbf00, 0xbf00, 0xe7fc]);
        let run = |fast| {
            let mut rt = TargetPreset::Stm32f429zi
                .build_runtime(&processors(), &fw, None, false)
                .unwrap();
            rt.set_interpreter_batch(if fast { 1024 } else { 1 });
            rt.set_spin_ff(fast);
            let mut states = Vec::new();
            for n in [3, 3001, 1, 4, 5003] {
                let r = rt.run(
                    RunBudget {
                        instructions: n,
                        positions: n,
                        events: 4096,
                    },
                    &CancellationToken::default(),
                );
                states.push((r.position, r.executed, rt.registers()));
            }
            (states, rt.spin_metrics().markers)
        };
        let (states, markers) = run(true);
        assert_eq!(states, run(false).0);
        assert!(markers > 5000, "no padded wait acceleration: {markers}");
    }

    #[test]
    fn gpio_mirror_preserves_registers_and_input_phase() {
        // ldr r1,[r0,#16]; lsls r1,#1; str r1,[r0,#20]; b loop
        let fw = image(&[0x6901, 0x0049, 0x6141, 0xe7fb]);
        let run = |fast| {
            let mut rt = TargetPreset::Stm32f429zi
                .build_runtime(&processors(), &fw, None, false)
                .unwrap();
            rt.set_interpreter_batch(if fast { 4096 } else { 1 });
            rt.set_spin_ff(fast);
            rt.write_register("r0", 0x4002_0000).unwrap();
            {
                let mut m = rt.peripherals_mut();
                m.advance_to(0, 4096).unwrap();
                for (addr, val) in [
                    (0x4002_3830, 1),
                    (0x4002_0000, 0xffff_fff4),
                    (0x4002_000c, 2),
                ] {
                    m.write(addr, val, Width::Word).unwrap();
                    m.advance_to(0, 4096).unwrap();
                }
                m.schedule_pin(2003, "gpioa.0", Drive::High).unwrap();
            }
            let mut states = Vec::new();
            for n in [2002, 1, 1, 1, 2, 1, 10_003] {
                let r = rt.run(
                    RunBudget {
                        instructions: n,
                        positions: n,
                        events: 4096,
                    },
                    &CancellationToken::default(),
                );
                states.push((
                    r.reason,
                    r.position,
                    r.executed,
                    r.events_processed,
                    rt.registers(),
                    rt.peripherals().peek(0x4002_0014, Width::Word).unwrap(),
                ));
            }
            (states, rt.spin_metrics())
        };
        let (slow, _) = run(false);
        let (fast, m) = run(true);
        assert_eq!(slow, fast);
        assert_eq!(fast.last().unwrap().1, 12011);
        assert!(m.markers > 11000, "gpio mirror did not skip: {m:?}");
    }

    #[test]
    fn gpio_mirror_repeats_diagnostics_at_their_own_phases() {
        // Two samples of the same floating inputs in one period. ODR stays
        // at zero. No new warning sources should be invented or lost.
        let fw = image(&[0x6901, 0x6902, 0x6143, 0xe7fb]);
        let run = |fast, action| {
            let mut rt = TargetPreset::Stm32f429zi
                .build_runtime(&processors(), &fw, None, false)
                .unwrap();
            rt.set_interpreter_batch(if fast { 4096 } else { 1 });
            rt.set_spin_ff(fast);
            rt.set_diagnostic_action("floating_input", action).unwrap();
            rt.write_register("r0", 0x4002_0000).unwrap();
            rt.write_register("r3", 0).unwrap();
            {
                let mut m = rt.peripherals_mut();
                m.advance_to(0, 4096).unwrap();
                m.write(0x4002_3830, 1, Width::Word).unwrap();
                m.advance_to(0, 4096).unwrap();
                m.write(0x4002_0000, 0, Width::Word).unwrap();
                m.advance_to(0, 4096).unwrap();
            }
            let r = rt.run(
                RunBudget {
                    instructions: 5001,
                    positions: 5001,
                    events: 4096,
                },
                &CancellationToken::default(),
            );
            let m = rt.peripherals();
            (
                (
                    r.reason,
                    r.position,
                    rt.registers(),
                    m.soft_warnings().to_vec(),
                    m.soft_warning_counts().clone(),
                    m.topology_gen,
                ),
                rt.spin_metrics().markers,
            )
        };
        for action in [
            DiagnosticAction::Pause,
            DiagnosticAction::Stop,
            DiagnosticAction::Log,
        ] {
            let (slow, _) = run(false, action);
            let (fast, skipped) = run(true, action);
            assert_eq!(slow, fast);
            if action == DiagnosticAction::Log {
                assert!(!fast.3.is_empty());
                assert!(skipped > 3000, "no diagnostics merged, skipped {skipped}");
            } else {
                assert_eq!(skipped, 0);
                assert!(fast.1 < 4);
            }
        }
    }

    #[test]
    fn standalone_gpio_idr_poll_and_sram_spin_match_oracle_on_f429_and_u585() {
        // 1. STM32F429ZI (standalone, no cluster): pure GPIOA->IDR poll (`ldr r1, [r0, #16]; lsls r1, r1, #31; bpl -6; movs r3, #1; b .`)
        let gpio_fw = image(&[0x6901, 0x07c9, 0xd5fc, 0x2301, 0xe7fe]);
        let run_f429 = |spin_ff: bool| {
            let mut rt = TargetPreset::Stm32f429zi
                .build_runtime(&processors(), &gpio_fw, None, false)
                .unwrap();
            rt.set_interpreter_batch(4096);
            rt.set_spin_ff(spin_ff);
            rt.write_register("r0", 0x4002_0000).unwrap();
            rt.write_register("r3", 0).unwrap();
            {
                let mut m = rt.peripherals_mut();
                m.advance_to(0, 4096).unwrap();
                // Enable GPIOA clock, PA0 digital input with pull-down, PA1..15 analog.
                for (addr, val) in [
                    (0x4002_3830, 1u32),
                    (0x4002_0000, 0xffff_fffc),
                    (0x4002_000c, 0x0000_0002),
                ] {
                    m.write(addr, val, Width::Word).unwrap();
                    m.advance_to(0, 4096).unwrap();
                }
                m.schedule_pin(50_000, "gpioa.0", Drive::High).unwrap();
            }
            let r1 = rt.run(
                RunBudget {
                    positions: 20_000,
                    instructions: 20_000,
                    events: 4096,
                },
                &CancellationToken::default(),
            );
            let mid_wake = rt.spin_wake_info();
            let mid_r3 = rt.registers().r[3];
            let r2 = rt.run(
                RunBudget {
                    positions: 40_000,
                    instructions: 40_000,
                    events: 4096,
                },
                &CancellationToken::default(),
            );
            (
                r1.executed,
                r1.position,
                mid_r3,
                mid_wake,
                r2.executed,
                r2.position,
                rt.pc(),
                rt.registers(),
                rt.spin_metrics(),
            )
        };
        let oracle = run_f429(false);
        let fast = run_f429(true);
        assert_eq!(oracle.0, fast.0);
        assert_eq!(oracle.1, fast.1);
        assert_eq!(fast.2, 0);
        assert_eq!(
            fast.3.map(|w| w.next_deadline),
            Some(Some(50_000)),
            "expected SpinWakeInfo pointing to GPIO pin edge"
        );
        assert_eq!(oracle.4, fast.4);
        assert_eq!(oracle.5, fast.5);
        assert_eq!(oracle.6, fast.6);
        assert_eq!(oracle.7.r, fast.7.r);
        assert_eq!(fast.7.r[3], 1);
        assert!(
            fast.8.markers > 50_000,
            "expected F429 standalone spin_ff to skip >50,000 instructions, got {}",
            fast.8.markers
        );

        // 2. STM32U585CI via Session + LoadConfig::with_spin_ff (exercises Gpdma quiet check + dynamic layout)
        let sram_fw = image(&[0x6801, 0x2900, 0xd0fc, 0x2301, 0xe7fe]);
        let run_u585 = |spin_ff: bool| {
            let mut sess = Session::new(processors());
            let cfg =
                LoadConfig::new(TargetPreset::Stm32u585ci, sram_fw.clone()).with_spin_ff(spin_ff);
            sess.load(cfg).unwrap();
            {
                let rt = sess.runtime_mut().unwrap();
                assert_eq!(rt.spin_ff_enabled(), spin_ff);
                rt.write_register("r0", 0x2000_2000).unwrap();
                rt.write_register("r3", 0).unwrap();
                rt.write_u32(0x2000_2000, 0).unwrap();
            }
            let o1 = sess
                .run_blocking(
                    None,
                    RunRequest {
                        budget: RunBudget {
                            positions: 15_000,
                            instructions: 15_000,
                            events: 4096,
                        },
                        pace: None,
                    },
                )
                .unwrap();
            sess.runtime_mut()
                .unwrap()
                .write_u32(0x2000_2000, 1)
                .unwrap();
            let o2 = sess
                .run_blocking(
                    None,
                    RunRequest {
                        budget: RunBudget {
                            positions: 5_000,
                            instructions: 5_000,
                            events: 4096,
                        },
                        pace: None,
                    },
                )
                .unwrap();
            let rt = sess.runtime().unwrap();
            let result = (
                o1.report.executed,
                o1.report.position,
                o2.report.executed,
                o2.report.position,
                rt.pc(),
                rt.registers(),
                rt.spin_metrics(),
            );
            // Reset must preserve spin_ff setting.
            sess.reset(None).unwrap();
            assert_eq!(sess.runtime().unwrap().spin_ff_enabled(), spin_ff);
            result
        };
        let u5_oracle = run_u585(false);
        let u5_fast = run_u585(true);
        assert_eq!(u5_oracle.0, u5_fast.0);
        assert_eq!(u5_oracle.1, u5_fast.1);
        assert_eq!(u5_oracle.2, u5_fast.2);
        assert_eq!(u5_oracle.3, u5_fast.3);
        assert_eq!(u5_oracle.4, u5_fast.4);
        assert_eq!(u5_oracle.5.r, u5_fast.5.r);
        assert_eq!(u5_fast.5.r[3], 1);
        assert!(
            u5_fast.6.markers > 18_000,
            "expected U585 standalone spin_ff to skip >18,000 instructions, got {}",
            u5_fast.6.markers
        );
    }
}
