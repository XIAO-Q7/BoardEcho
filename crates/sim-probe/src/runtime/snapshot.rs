//! Phase 11 Explicit Full-Machine State Snapshot & Restore (`R-12`).
//!
//! Unlike the legacy empty `Environment::snapshot = Box::new(())` stub or OS `fork()`,
//! `RuntimeSnapshot` explicitly captures and restores 100% of in-process machine state:
//! - CPU registers (general-purpose, FPU `s0..s31`/`fpscr`, Cortex-M special registers
//!   `PRIMASK`/`IPSR`/`CONTROL`/`MSP`/`PSP`/`BASEPRI`/`FAULTMASK`/`MSPLIM`/`PSPLIM`/`CCR`,
//!   `IT` state, `WFE` event register), `icount`, exceptions, shadow stack, and COW physical
//!   RAM/Flash/permissions via `icicle_vm::Snapshot`.
//! - Full `Nvic` & `System` state (SysTick reload/current/`tick_at`/COUNTFLAG, DWT cycles,
//!   active exception stack, VTOR/AIRCR/SHCSR/CFSR/HFSR/BFAR/CPACR/FPCCR, all IRQ states).
//! - Full `Machine` state (all 23 peripheral IPs with active TX/RX shift registers, FIFOs,
//!   deadlines, baud counters, DMA channels/prefetch, Ethernet/USB rings, RTC shadows,
//!   IWDG/WWDG deadlines, RCC clock epochs & accumulated model seconds; `PinMux` resolved nets
//!   & external drivers; `Board` & all 6 `Part` kinds including framebuffers & bounce timers;
//!   `Event`/pending `Work` queues; scheduled future pin/analog/part/serial/frame input queues;
//!   trace/logs/diagnostics/soft warnings & actions).
//! - `Runtime` execution-control state (`wait`, `pending_position`, `pending_stop`, `terminal`,
//!   `io_fault`, `flash_dirty`, `watch_hit`, `mask_irqs_once`, scheduled `perturbs`/`perturb_logs`),
//!   with JIT/code-cache invalidation and `DmaWatchHook` resynchronization on restore.
//!
//! `RuntimeSnapshot` is immutable after creation and can be restored repeatedly onto the same
//! (or layout-identical) `Runtime` instance for deterministic A/B suffix branching.
//! LX7 checkpoints use the architecture-specific identity and restore preflight in
//! [`crate::chip::esp32s3::Checkpoint`]; ARM signatures retain their existing contract.
use super::*;

use crate::{
    adapters::json::{obj, sha256_hex, JsonValue},
    arch::Nvic,
    core::CoreSnapshot,
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct MachineSignature {
    recipe: Option<String>,
    has_flash: bool,
    irq_lines: usize,
    component_count: usize,
    part_names: Vec<String>,
    plugins: Vec<(String, String, u32, String, String)>,
}

/// Summary metadata of a captured `RuntimeSnapshot`.
#[derive(Clone, Debug, PartialEq)]
pub struct SnapshotMeta {
    pub position: u64,
    pub executed: u64,
    pub clock_hz: u64,
    pub simulated_seconds: f64,
    pub pending_events: usize,
    pub sleeping: bool,
    pub ram_sha256: String,
}

impl SnapshotMeta {
    pub fn to_json(&self) -> JsonValue {
        obj([
            ("position", JsonValue::Uint(self.position)),
            ("executed", JsonValue::Uint(self.executed)),
            ("clock_hz", JsonValue::Uint(self.clock_hz)),
            (
                "simulated_seconds",
                JsonValue::Float(self.simulated_seconds),
            ),
            (
                "pending_events",
                JsonValue::Uint(self.pending_events as u64),
            ),
            ("sleeping", JsonValue::Bool(self.sleeping)),
            ("ram_sha256", JsonValue::String(self.ram_sha256.clone())),
        ])
    }
}

/// Complete, immutable, repeatable in-process snapshot of a `Runtime`.
pub struct RuntimeSnapshot {
    guards: super::Guards,
    meta: SnapshotMeta,
    signature: MachineSignature,
    core: CoreSnapshot,
    applied_mpu: crate::core::AppliedMpu,
    nvic: Nvic,
    faults: crate::arch::FaultHistory,
    machine: Machine,
    flash_dirty: Option<super::flash::Change>,
    wait: Option<Wait>,
    pending_position: Option<u64>,
    pending_stop: Option<StopReason>,
    terminal: Option<StopReason>,
    io_fault: Option<String>,
    watch_hit: Option<(u64, WatchpointKind)>,
    mask_irqs_once: bool,
}

impl RuntimeSnapshot {
    pub fn meta(&self) -> &SnapshotMeta {
        &self.meta
    }
}

impl Runtime {
    fn snapshot_signature(&self) -> MachineSignature {
        let m = self.machine.borrow();
        MachineSignature {
            recipe: self.chip_identity().map(|(_, digest)| digest.into()),
            has_flash: self.has_flash,
            irq_lines: self.irq_lines,
            component_count: m.component_count(),
            part_names: m.part_names(),
            plugins: m
                .board
                .parts
                .iter()
                .filter_map(|p| {
                    let c = p.model.external_config()?;
                    let meta = &c.plugin.meta;
                    Some((
                        p.name.clone(),
                        meta.id.clone(),
                        meta.state_version,
                        meta.module_sha256.clone(),
                        c.params_json.clone(),
                    ))
                })
                .collect(),
        }
    }

    /// Capture an explicit, lossless full-machine snapshot at the current execution boundary.
    pub fn snapshot(&mut self) -> RuntimeSnapshot {
        let mem = self.core.memory();
        let ram_sha256 = self
            .read_ram_range(mem.ram_base, mem.ram_size as usize)
            .map(|bytes| sha256_hex(&bytes))
            .unwrap_or_default();

        let signature = self.snapshot_signature();
        let machine = self.machine.borrow().clone();
        let nvic = self.arch.nvic().borrow().clone();
        let meta = SnapshotMeta {
            position: machine.position(),
            executed: self.core.executed_instructions(),
            clock_hz: machine.clock_hz(),
            simulated_seconds: machine.simulated_seconds(),
            pending_events: machine.pending_count(),
            sleeping: self.wait.is_some(),
            ram_sha256,
        };
        let core = self.core.snapshot();

        RuntimeSnapshot {
            meta,
            faults: self.arch.faults.clone(),
            guards: self.guards.clone(),
            signature,
            core,
            applied_mpu: self.applied_mpu.clone(),
            nvic,
            machine,
            flash_dirty: self.flash_dirty.get(),
            wait: self.wait,
            pending_position: self.pending_position,
            pending_stop: self.pending_stop.clone(),
            terminal: self.terminal.clone(),
            io_fault: self.io_fault.borrow().clone(),
            watch_hit: self.watch_hit.get(),
            mask_irqs_once: self.mask_irqs_once,
        }
    }

    /// Restore full CPU, memory, NVIC/SCS, peripheral, board/part, event/input queue,
    /// diagnostic, and execution-control state from `snapshot`.
    ///
    /// Restoring does not mutate `snapshot`, so the same snapshot can be restored repeatedly.
    pub fn restore(&mut self, snapshot: &RuntimeSnapshot) -> Result<(), String> {
        let current_sig = self.snapshot_signature();
        if current_sig != snapshot.signature {
            return Err(format!(
                "incompatible snapshot target/machine (current {:?}, snapshot {:?})",
                current_sig, snapshot.signature
            ));
        }

        let mut restored_machine = snapshot.machine.clone();
        for p in &mut restored_machine.board.parts {
            p.model.prepare_restore()?;
        }
        // Restore Core (CPU registers + COW memory + code/JIT cache invalidation) first;
        // if layout/MMIO handler counts disagree, return error before mutating Machine/NVIC.
        self.invalidate_spin();
        self.core.restore(&snapshot.core, &self.applied_mpu)?;

        let restored_accel = restored_machine.acceleration();
        restored_machine.mark_dma_watch_dirty();
        *self.machine.borrow_mut() = restored_machine;
        *self.arch.nvic().borrow_mut() = snapshot.nvic.clone();
        self.arch.faults = snapshot.faults.clone();

        self.mpu_fault.set(None);
        self.applied_mpu = snapshot.applied_mpu.clone();
        self.sync_mpu().map_err(|e| e.to_string())?;
        self.flash_dirty.set(snapshot.flash_dirty);
        self.chunk.set(ChunkState::default());
        self.wait = snapshot.wait;
        self.pending_position = snapshot.pending_position;
        self.pending_stop = snapshot.pending_stop.clone();
        self.terminal = snapshot.terminal.clone();
        *self.io_fault.borrow_mut() = snapshot.io_fault.clone();
        self.watch_hit.set(snapshot.watch_hit);
        self.mask_irqs_once = snapshot.mask_irqs_once;

        // Keep Core JIT settings and DMA source-watch hooks coherent with restored Machine state.
        self.core
            .set_jit(restored_accel.jit, restored_accel.jit_hot_threshold);
        if let Some(s) = &self.spin {
            self.core.vm.jit_hot_threshold = s.threshold();
        }
        self.guards = snapshot.guards.clone();
        self.sync_null_hook();
        self.sync_dma_watch();
        Ok(())
    }
}
