//! FreeRTOS thread awareness for GDB and context-sensitive instrumentation (R-04 / R-07),
//! adapted from legacy `spike/probe/src/rtos.rs` with zero external Cargo dependencies.
//!
//! Detects FreeRTOS directly from ELF symbols (`pxCurrentTCB`, `xSchedulerRunning`,
//! `pxReadyTasksLists`, `xDelayedTaskList1/2`, `xPendingReadyList`, `xSuspendedTaskList`,
//! `xTasksWaitingTermination`) and recovers saved non-running task registers from BOTH:
//!   - ARM_CM4F port layout: `[r4..r11, (exc_return), (s16..s31 if FType=0), r0..r3, r12, lr, pc, xPSR, (s0..s15, fpscr, res)]`
//!   - ARM_CM33_NTZ port layout: `[psplim, exc_return, r4..r11, (s16..s31 if FType=0), r0..r3, r12, lr, pc, xPSR, ...]`
//!
//! All target reads go through caller-provided pure `peek` closures (never mutating peripherals).

use crate::core::ElfSymbols;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortStackLayout {
    /// ARM_CM33_NTZ: `pxTopOfStack -> PSPLIM, EXC_RETURN, r4..r11, [s16..s31], hw_frame`
    CortexM33Ntz,
    /// ARM_CM4F: `pxTopOfStack -> r4..r11, EXC_RETURN, [s16..s31], hw_frame`
    CortexM4F,
    /// ARM_CM3 / non-FPU CM4: `pxTopOfStack -> r4..r11, hw_frame`
    CortexM3,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RtosLayout {
    pub tcb_name: u32,
    pub tcb_name_len: u32,
    pub tcb_prio: u32,
    pub list_end: u32,
    pub item_next: u32,
    pub item_owner: u32,
    pub mini_next: u32,
    pub list_size: u32,
    pub tcb_event_item: u32,
    pub item_container: u32,
    pub tcb_notify_state: Option<u32>,
    pub mpu: bool,
    pub port: PortStackLayout,
}

impl Default for RtosLayout {
    fn default() -> Self {
        // FreeRTOS V10/V11 standard non-MPU layout (no integrity check bytes).
        Self {
            tcb_name: 52,
            tcb_name_len: 16,
            tcb_prio: 44,
            list_end: 8,
            item_next: 4,
            item_owner: 12,
            mini_next: 4,
            list_size: 20,
            tcb_event_item: 24,
            item_container: 16,
            tcb_notify_state: None,
            mpu: false,
            port: PortStackLayout::CortexM4F,
        }
    }
}

#[derive(Clone, Debug)]
pub struct FreeRtos {
    pub current: u64,
    pub running: Option<u64>,
    /// `(list_base_addr, num_lists, state_label)`
    pub lists: Vec<(u64, u32, &'static str)>,
    pub layout: RtosLayout,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskInfo {
    pub tcb: u32,
    pub name: String,
    pub state: &'static str,
    pub prio: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedTaskContext {
    pub r: [u32; 16],
    pub xpsr: u32,
    pub psp: u32,
    pub psplim: u32,
    pub exc_return: u32,
    pub s: Option<[u32; 32]>,
    pub fpscr: u32,
    /// Stacked SRAM address of each register (index = GDB regnum 0..=16; r13 is not stacked).
    pub slot: [Option<u32>; 17],
}

impl FreeRtos {
    /// Auto-detect FreeRTOS from parsed ELF symbols. Returns `None` if `pxCurrentTCB` is absent.
    pub fn detect(syms: &ElfSymbols) -> Option<Self> {
        let current = syms.address_of("pxCurrentTCB")?;
        let mut layout = RtosLayout::default();
        // Detect ARM_CM33_NTZ vs ARM_CM4F vs ARM_CM3 from well-known FreeRTOS port symbols.
        if syms.get("vPortRaiseBASEPRI").is_some()
            && syms.get("xPortIsInsideInterrupt").is_some()
            && syms.get("ulMaxSyscallInterruptPriority").is_none()
        {
            layout.port = PortStackLayout::CortexM33Ntz;
        } else if syms.get("vPortEnableVFP").is_some() {
            layout.port = PortStackLayout::CortexM4F;
        }
        let mut lists = Vec::new();
        if let Some(ready) = syms.get("pxReadyTasksLists") {
            let n = if ready.size > 0 {
                (ready.size / u64::from(layout.list_size)) as u32
            } else {
                1
            };
            lists.push((ready.address, n.max(1), "Ready"));
        }
        for (name, st) in [
            ("xDelayedTaskList1", "Blocked"),
            ("xDelayedTaskList2", "Blocked"),
            ("xPendingReadyList", "Ready"),
            ("xSuspendedTaskList", "Suspended"),
            ("xTasksWaitingTermination", "Deleted"),
        ] {
            if let Some(a) = syms.address_of(name) {
                lists.push((a, 1, st));
            }
        }
        Some(Self {
            current,
            running: syms.address_of("xSchedulerRunning"),
            lists,
            layout,
        })
    }

    pub fn active(&self, rd: &mut dyn FnMut(u64) -> Option<u32>) -> bool {
        match self.running {
            Some(a) => rd(a).is_some_and(|v| v != 0) && rd(self.current).is_some_and(|v| v != 0),
            None => rd(self.current).is_some_and(|v| v != 0),
        }
    }

    pub fn current_tcb(&self, rd: &mut dyn FnMut(u64) -> Option<u32>) -> Option<u32> {
        rd(self.current).filter(|&v| v != 0)
    }

    /// Enumerate all FreeRTOS tasks in list order (Ready lists highest priority first).
    pub fn tasks(
        &self,
        rd: &mut dyn FnMut(u64) -> Option<u32>,
        rdb: &mut dyn FnMut(u64, usize) -> Vec<u8>,
    ) -> Vec<TaskInfo> {
        let l = &self.layout;
        let cur = self.current_tcb(rd);
        let mut out: Vec<TaskInfo> = Vec::new();
        let mut add = |tcb: u32,
                       state: &'static str,
                       out: &mut Vec<TaskInfo>,
                       rd: &mut dyn FnMut(u64) -> Option<u32>| {
            if tcb == 0 || out.iter().any(|t| t.tcb == tcb) {
                return;
            }
            let raw = rdb(
                u64::from(tcb) + u64::from(l.tcb_name),
                l.tcb_name_len as usize,
            );
            let name: String = raw
                .iter()
                .take_while(|c| **c != 0)
                .map(|c| {
                    if c.is_ascii_graphic() || *c == b' ' {
                        *c as char
                    } else {
                        '?'
                    }
                })
                .collect();
            let prio = rd(u64::from(tcb) + u64::from(l.tcb_prio)).unwrap_or(0);
            let notify = l
                .tcb_notify_state
                .and_then(|o| rdb(u64::from(tcb) + u64::from(o), 1).first().copied())
                == Some(1);
            let waits = notify
                || rd(u64::from(tcb) + u64::from(l.tcb_event_item) + u64::from(l.item_container))
                    .is_some_and(|c| c != 0);
            let state = if Some(tcb) == cur {
                "Running"
            } else if state == "Suspended" && waits {
                "Blocked"
            } else {
                state
            };
            out.push(TaskInfo {
                tcb,
                name,
                state,
                prio,
            });
        };
        let mut expanded = Vec::new();
        for &(a, n, st) in &self.lists {
            if n > 1 {
                for i in (0..n).rev() {
                    expanded.push((a + u64::from(i * l.list_size), st));
                }
            } else {
                expanded.push((a, st));
            }
        }
        for (list, st) in expanded {
            let end = list + u64::from(l.list_end);
            let mut item = match rd(end + u64::from(l.mini_next)) {
                Some(v) => u64::from(v),
                None => continue,
            };
            for _ in 0..256 {
                if item == end || item == 0 {
                    break;
                }
                if let Some(owner) = rd(item + u64::from(l.item_owner)) {
                    add(owner, st, &mut out, rd);
                }
                item = match rd(item + u64::from(l.item_next)) {
                    Some(v) => u64::from(v),
                    None => break,
                };
            }
        }
        if let Some(c) = cur {
            add(c, "Running", &mut out, rd);
        }
        out
    }

    /// Recover saved registers of a non-running task from its stacked PendSV context.
    /// Auto-detects ARM_CM33_NTZ (`[psplim, exc_return, r4..r11]`) vs ARM_CM4F
    /// (`[r4..r11, exc_return]`) vs basic `[r4..r11]` from the EXC_RETURN sentinel on the stack!
    pub fn saved(
        &self,
        tcb: u32,
        fpu: bool,
        rd: &mut dyn FnMut(u64) -> Option<u32>,
    ) -> Option<SavedTaskContext> {
        if self.layout.mpu {
            return None;
        }
        let mut sp = u64::from(rd(u64::from(tcb))?); // pxTopOfStack
        if sp == 0 || !sp.is_multiple_of(4) {
            return None;
        }
        let mut s = SavedTaskContext::default();
        let w1 = rd(sp + 4)?;
        let w8 = rd(sp + 32)?;

        if w1 & 0xff00_0000 == 0xff00_0000 {
            // ARM_CM33_NTZ layout: PSPLIM, EXC_RETURN, r4..r11, [s16..s31], hw frame
            s.psplim = rd(sp)?;
            s.exc_return = w1;
            sp += 8;
            for i in 0..8 {
                s.r[4 + i] = rd(sp)?;
                s.slot[4 + i] = Some(sp as u32);
                sp += 4;
            }
        } else if w8 & 0xff00_0000 == 0xff00_0000 {
            // ARM_CM4F layout: r4..r11, EXC_RETURN, [s16..s31], hw frame
            for i in 0..8 {
                s.r[4 + i] = rd(sp)?;
                s.slot[4 + i] = Some(sp as u32);
                sp += 4;
            }
            s.exc_return = w8;
            sp += 4;
        } else {
            // Basic Cortex-M3 / non-FPU layout: r4..r11, hw frame
            for i in 0..8 {
                s.r[4 + i] = rd(sp)?;
                s.slot[4 + i] = Some(sp as u32);
                sp += 4;
            }
            s.exc_return = 0xffff_fffd;
        }

        let ext = fpu && (s.exc_return & 0x10 == 0);
        let mut fp = [0u32; 32];
        if ext {
            for slot in &mut fp[16..32] {
                *slot = rd(sp)?;
                sp += 4;
            }
        }
        // Hardware-stacked basic frame: r0, r1, r2, r3, r12, lr, pc, xPSR
        for (i, &reg) in [0usize, 1, 2, 3, 12, 14, 15].iter().enumerate() {
            let a = sp + 4 * i as u64;
            s.r[reg] = rd(a)?;
            s.slot[reg] = Some(a as u32);
        }
        s.r[15] &= !1;
        s.xpsr = rd(sp + 28)?;
        s.slot[16] = Some((sp + 28) as u32);
        let mut top = sp + 32;
        if ext {
            for (i, slot) in fp[..16].iter_mut().enumerate() {
                *slot = rd(top + 4 * i as u64)?;
            }
            s.fpscr = rd(top + 64)?;
            top += 72;
            s.s = Some(fp);
        }
        if s.xpsr & (1 << 9) != 0 {
            top += 4;
        }
        s.psp = top as u32;
        s.r[13] = top as u32;
        s.xpsr &= !(1 << 9);
        Some(s)
    }
}
