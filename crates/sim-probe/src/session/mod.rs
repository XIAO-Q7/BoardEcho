//! Stateful single-machine Session: lifecycle, generations, run IDs, idempotency,
//! bounded read-only event stream, input recording/replay, pure peek and exports.
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use crate::{
    adapters::json::{obj, sha256_hex, JsonValue},
    arch::IrqState,
    board::{BoardConfig, BoardLog},
    component::Width,
    core::CpuRegisters,
    diagnostics::{DiagnosticAction, SoftWarning},
    fabric::{digital::Level, frame::FrameRecord},
    harness::{
        run_report_to_json, soft_warning_to_json, InputEvent, InputTranscript, RecordedInput,
        TargetPreset,
    },
    parts::{PartValue, RgbFrame},
    runtime::{
        CancellationToken, RunBudget, RunReport, Runtime, RuntimeSnapshot, SnapshotMeta, StopReason,
    },
    AccelerationConfig, Event, PeripheralLog,
};

const MAX_EVENT_RING: usize = 256;
const SLICE_INSTS: u64 = 20_000;
const SLICE_POS: u64 = 100_000;
const SLICE_EVENTS: usize = 16_384;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    Empty,
    Ready,
    Running,
    Paused,
    Finished,
    Failed,
    Closed,
}

impl SessionState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Empty => "Empty",
            Self::Ready => "Ready",
            Self::Running => "Running",
            Self::Paused => "Paused",
            Self::Finished => "Finished",
            Self::Failed => "Failed",
            Self::Closed => "Closed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub pure_peek: bool,
    pub ram_read: bool,
    pub registers: bool,
    pub input_record_replay: bool,
    pub diagnostic_actions: bool,
    pub acceleration: bool,
    pub export_bundle: bool,
    pub fork_checkpoint: bool,
    pub full_snapshot: bool,
    pub gdb: bool,
    pub coverage: bool,
}

impl Capabilities {
    pub const fn compiled() -> Self {
        Self {
            pure_peek: true,
            ram_read: true,
            registers: true,
            input_record_replay: true,
            diagnostic_actions: true,
            acceleration: cfg!(feature = "jit"),
            export_bundle: false,
            fork_checkpoint: false,
            full_snapshot: true,
            gdb: true,
            coverage: false,
        }
    }
}

impl Default for Capabilities {
    fn default() -> Self {
        Self::compiled()
    }
}

impl Capabilities {
    pub fn to_json(&self) -> JsonValue {
        obj([
            ("pure_peek", JsonValue::Bool(self.pure_peek)),
            ("ram_read", JsonValue::Bool(self.ram_read)),
            ("registers", JsonValue::Bool(self.registers)),
            (
                "input_record_replay",
                JsonValue::Bool(self.input_record_replay),
            ),
            (
                "diagnostic_actions",
                JsonValue::Bool(self.diagnostic_actions),
            ),
            ("acceleration", JsonValue::Bool(self.acceleration)),
            ("export_bundle", JsonValue::Bool(self.export_bundle)),
            ("fork_checkpoint", JsonValue::Bool(self.fork_checkpoint)),
            ("full_snapshot", JsonValue::Bool(self.full_snapshot)),
            ("gdb", JsonValue::Bool(self.gdb)),
            ("coverage", JsonValue::Bool(self.coverage)),
        ])
    }
}

#[derive(Clone, Debug)]
pub struct LoadConfig {
    pub initial_inputs: Vec<InputEvent>,
    pub load_addr: Option<u64>,
    pub boot_vtor: Option<u64>,
    pub symbols: BTreeMap<String, u64>,
    pub fp_exact: bool,
    pub null_guard: Option<u64>,
    pub stack_guard: Option<(u64, u64)>,
    pub stack_budget: Option<u64>,
    pub target: TargetPreset,
    pub chip_pack: Option<std::sync::Arc<crate::chip::ChipPack>>,
    pub image: Vec<u8>,
    pub board: Option<BoardConfig>,
    pub use_reference_board: bool,
    pub acceleration: AccelerationConfig,
    pub spin_ff: bool,
    pub fp_actions: BTreeMap<String, DiagnosticAction>,
    pub diagnostic_actions: BTreeMap<String, DiagnosticAction>,
}

fn validate_stack_bounds(lo: u64, hi: u64) -> Result<(), SessionError> {
    if lo >= hi {
        return Err(SessionError::Diagnostic(
            "stack guard requires lo < hi".into(),
        ));
    }
    Ok(())
}

impl LoadConfig {
    pub(crate) fn build(&self, processors: &Path) -> Result<Runtime, SessionError> {
        let placement = crate::core::ImagePlacement {
            load_addr: self.load_addr,
            boot_vtor: self.boot_vtor,
        };
        let mut rt = if let Some(p) = &self.chip_pack {
            Runtime::for_chip_pack(
                processors,
                &self.image,
                p,
                self.board.clone().unwrap_or_else(|| {
                    if self.use_reference_board {
                        p.reference_board().clone()
                    } else {
                        Default::default()
                    }
                }),
                placement,
            )
        } else {
            self.target.build_runtime_at(
                processors,
                &self.image,
                self.board.clone(),
                self.use_reference_board,
                placement,
            )
        }
        .map_err(|e| SessionError::Runtime(e.to_string()))?;
        for (name, addr) in &self.symbols {
            rt.insert_symbol(name.clone(), *addr, 0);
        }
        rt.refresh_symbol_guards();
        if let Some(end) = self.null_guard {
            rt.set_null_guard(end);
        }
        if let Some((lo, hi)) = self.stack_guard {
            validate_stack_bounds(lo, hi)?;
            rt.set_stack_guard(Some((lo, hi)));
        }
        if let Some(bytes) = self.stack_budget {
            rt.set_stack_budget(Some(bytes));
        }
        rt.set_fp_exact(self.fp_exact);
        rt.set_acceleration(self.acceleration);
        if self.spin_ff {
            rt.set_spin_ff(true);
        }
        for (kind, &action) in &self.fp_actions {
            rt.set_fp_action(kind, action)
                .map_err(SessionError::Diagnostic)?;
        }
        for (kind, &action) in &self.diagnostic_actions {
            rt.set_diagnostic_action(kind, action)
                .map_err(SessionError::Diagnostic)?;
        }
        for ev in &self.initial_inputs {
            ev.apply(0, &mut rt).map_err(SessionError::Runtime)?;
        }
        Ok(rt)
    }

    pub fn new(target: TargetPreset, image: Vec<u8>) -> Self {
        Self {
            target,
            chip_pack: None,
            image,
            initial_inputs: Vec::new(),
            load_addr: None,
            boot_vtor: None,
            symbols: Default::default(),
            fp_exact: false,
            null_guard: None,
            stack_guard: None,
            stack_budget: None,
            board: None,
            use_reference_board: false,
            acceleration: AccelerationConfig::slow(),
            spin_ff: false,
            fp_actions: BTreeMap::new(),
            diagnostic_actions: BTreeMap::new(),
        }
    }
    pub fn from_chip_pack(p: std::sync::Arc<crate::chip::ChipPack>, image: Vec<u8>) -> Self {
        let mut cfg = Self::new(
            match p.as_ref() {
                crate::chip::ChipPack::Stm32(p) => p.extends.preset(),
                crate::chip::ChipPack::Esp32S3(_) => TargetPreset::Esp32s3,
            },
            image,
        );
        cfg.chip_pack = Some(p);
        cfg
    }
    pub fn with_board(mut self, board: BoardConfig) -> Self {
        self.board = Some(board);
        self
    }
    pub fn with_reference_board(mut self) -> Self {
        self.use_reference_board = true;
        self
    }
    pub fn with_acceleration(mut self, accel: AccelerationConfig) -> Self {
        self.acceleration = accel;
        self
    }
    pub fn with_spin_ff(mut self, enabled: bool) -> Self {
        self.spin_ff = enabled;
        self
    }
    pub fn with_fp_action(mut self, kind: impl Into<String>, action: DiagnosticAction) -> Self {
        let kind = kind.into();
        if kind == "all" {
            self.fp_actions.clear();
        }
        self.fp_actions.insert(kind, action);
        self
    }
    pub fn with_diagnostic_action(
        mut self,
        kind: impl Into<String>,
        action: DiagnosticAction,
    ) -> Self {
        let kind = kind.into();
        if kind == "all" {
            self.diagnostic_actions.clear();
        }
        self.diagnostic_actions.insert(kind, action);
        self
    }
}

#[derive(Clone, Debug)]
pub struct RunRequest {
    pub budget: RunBudget,
    /// Optional wall-clock pacing: firmware seconds per wall second (`None` = full speed).
    pub pace: Option<f64>,
}

impl Default for RunRequest {
    fn default() -> Self {
        Self {
            budget: RunBudget {
                instructions: 1_000_000,
                positions: 10_000_000,
                events: 1_000_000,
            },
            pace: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct RunOutcome {
    pub run_id: u64,
    pub generation: u64,
    pub state: SessionState,
    pub report: RunReport,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduleReceipt {
    pub seq: u64,
    pub position: u64,
    pub generation: u64,
    pub deduplicated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionDescription {
    pub chip_id: Option<String>,
    pub recipe_sha256: Option<String>,
    pub state: SessionState,
    pub generation: u64,
    pub target: Option<TargetPreset>,
    pub image_sha256: Option<String>,
    pub capabilities: Capabilities,
}

#[derive(Clone, Debug)]
pub struct SessionStatus {
    pub state: SessionState,
    pub generation: u64,
    pub run_id: Option<u64>,
    pub position: u64,
    pub executed: u64,
    pub clock_hz: u64,
    pub simulated_seconds: f64,
    pub pending_inputs: usize,
    pub dropped_stream_events: u64,
    pub last_report: Option<RunReport>,
    pub last_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionError {
    InvalidState {
        state: SessionState,
        op: &'static str,
    },
    StaleGeneration {
        expected: u64,
        current: u64,
    },
    TimeReversal {
        requested: u64,
        current: u64,
    },
    Runtime(String),
    Diagnostic(String),
    Input(String),
    Observation(String),
    Export(String),
    Snapshot(String),
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for SessionError {}

#[derive(Clone)]
struct PendingEntry {
    position: u64,
    seq: u64,
    event: InputEvent,
}

#[derive(Clone)]
struct ActiveRunSnapshot {
    run_id: u64,
    start_executed: u64,
    start_position: u64,
    budget: RunBudget,
    events_used: usize,
    pace: Option<f64>,
}

/// Summary descriptor of a saved `Session` full-machine snapshot.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionSnapshotInfo {
    pub id: String,
    pub state: SessionState,
    pub generation: u64,
    pub meta: SnapshotMeta,
}

impl SessionSnapshotInfo {
    pub fn to_json(&self) -> JsonValue {
        obj([
            ("snapshot_id", JsonValue::String(self.id.clone())),
            ("state", JsonValue::String(self.state.as_str().into())),
            ("generation", JsonValue::Uint(self.generation)),
            ("position", JsonValue::Uint(self.meta.position)),
            ("executed", JsonValue::Uint(self.meta.executed)),
            ("clock_hz", JsonValue::Uint(self.meta.clock_hz)),
            (
                "simulated_seconds",
                JsonValue::Float(self.meta.simulated_seconds),
            ),
            (
                "pending_events",
                JsonValue::Uint(self.meta.pending_events as u64),
            ),
            ("sleeping", JsonValue::Bool(self.meta.sleeping)),
            (
                "ram_sha256",
                JsonValue::String(self.meta.ram_sha256.clone()),
            ),
        ])
    }
}

struct SessionSnapshot {
    info: SessionSnapshotInfo,
    runtime: RuntimeSnapshot,
    active_run: Option<ActiveRunSnapshot>,
    next_seq: u64,
    pending_inputs: Vec<PendingEntry>,
    seen_idempotency: HashMap<String, ScheduleReceipt>,
    transcript: InputTranscript,
    trace_archive: Vec<Event>,
    peripheral_logs_archive: Vec<PeripheralLog>,
    board_logs_archive: Vec<BoardLog>,
    frames_archive: Vec<FrameRecord>,
    last_report: Option<RunReport>,
    last_error: Option<String>,
}

struct ActiveRun {
    run_id: u64,
    start_executed: u64,
    start_position: u64,
    budget: RunBudget,
    events_used: usize,
    pace: Option<f64>,
    wall_origin: Instant,
    sim_origin_s: f64,
    slice_wall_start: Instant,
}

pub struct Session {
    processors: PathBuf,
    state: SessionState,
    generation: u64,
    next_run_id: u64,
    active_run: Option<ActiveRun>,
    config: Option<LoadConfig>,
    image_sha256: Option<String>,
    runtime: Option<Runtime>,
    next_seq: u64,
    pending_inputs: Vec<PendingEntry>,
    seen_idempotency: HashMap<String, ScheduleReceipt>,
    transcript: InputTranscript,
    trace_archive: Vec<Event>,
    peripheral_logs_archive: Vec<PeripheralLog>,
    board_logs_archive: Vec<BoardLog>,
    frames_archive: Vec<FrameRecord>,
    last_report: Option<RunReport>,
    last_error: Option<String>,
    event_ring: VecDeque<JsonValue>,
    dropped_stream_events: u64,
    snapshots: BTreeMap<String, SessionSnapshot>,
    next_snapshot_seq: u64,
}

impl Session {
    pub fn processors(&self) -> &Path {
        &self.processors
    }
    pub fn empty_at_generation(processors: PathBuf, generation: u64) -> Self {
        Self {
            generation,
            ..Self::new(processors)
        }
    }
    pub fn new(processors: PathBuf) -> Self {
        Self {
            processors,
            state: SessionState::Empty,
            generation: 0,
            next_run_id: 1,
            active_run: None,
            config: None,
            image_sha256: None,
            runtime: None,
            next_seq: 1,
            pending_inputs: Vec::new(),
            seen_idempotency: HashMap::new(),
            transcript: InputTranscript::default(),
            trace_archive: Vec::new(),
            peripheral_logs_archive: Vec::new(),
            board_logs_archive: Vec::new(),
            frames_archive: Vec::new(),
            last_report: None,
            last_error: None,
            event_ring: VecDeque::new(),
            dropped_stream_events: 0,
            snapshots: BTreeMap::new(),
            next_snapshot_seq: 1,
        }
    }

    pub fn state(&self) -> SessionState {
        self.state
    }
    /// Firmware and board recipe retained for reset and portable input replay.
    pub fn load_config(&self) -> Option<&LoadConfig> {
        self.config.as_ref()
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn active_run_id(&self) -> Option<u64> {
        self.active_run.as_ref().map(|r| r.run_id)
    }
    pub fn pending_inputs_len(&self) -> usize {
        self.pending_inputs.len()
    }
    pub fn transcript(&self) -> &InputTranscript {
        &self.transcript
    }
    pub fn dropped_stream_events(&self) -> u64 {
        self.dropped_stream_events
    }
    pub fn drain_stream_events(&mut self) -> Vec<JsonValue> {
        self.event_ring.drain(..).collect()
    }

    fn push_stream_event(&mut self, ev: JsonValue) {
        if self.event_ring.len() >= MAX_EVENT_RING {
            self.event_ring.pop_front();
            self.dropped_stream_events = self.dropped_stream_events.saturating_add(1);
        }
        self.event_ring.push_back(ev);
    }

    pub fn describe(&self) -> SessionDescription {
        SessionDescription {
            chip_id: self.config.as_ref().map(|c| {
                c.chip_pack
                    .as_ref()
                    .map_or_else(|| c.target.as_str().into(), |p| p.id.clone())
            }),
            recipe_sha256: self
                .config
                .as_ref()
                .and_then(|c| c.chip_pack.as_ref())
                .map(|p| p.recipe_sha256.clone()),
            state: self.state,
            generation: self.generation,
            target: self.config.as_ref().map(|c| c.target),
            image_sha256: self.image_sha256.clone(),
            capabilities: Capabilities::default(),
        }
    }

    pub fn status(&self) -> SessionStatus {
        let (position, executed, clock_hz, simulated_seconds) =
            if let Some(rt) = self.runtime.as_ref() {
                let p = rt.peripherals();
                (
                    p.position(),
                    self.last_report.as_ref().map_or(0, |r| r.executed),
                    p.clock_hz(),
                    p.simulated_seconds(),
                )
            } else {
                (0, 0, 0, 0.0)
            };
        SessionStatus {
            state: self.state,
            generation: self.generation,
            run_id: self.active_run.as_ref().map(|r| r.run_id),
            position,
            executed,
            clock_hz,
            simulated_seconds,
            pending_inputs: self.pending_inputs.len(),
            dropped_stream_events: self.dropped_stream_events,
            last_report: self.last_report.clone(),
            last_error: self.last_error.clone(),
        }
    }

    fn check_generation(&self, expected: Option<u64>) -> Result<(), SessionError> {
        if let Some(g) = expected {
            if g != self.generation {
                return Err(SessionError::StaleGeneration {
                    expected: g,
                    current: self.generation,
                });
            }
        }
        Ok(())
    }

    pub fn load(&mut self, config: LoadConfig) -> Result<u64, SessionError> {
        if config.target == TargetPreset::Esp32s3 {
            return Err(SessionError::Input(
                "esp32s3 requires explicit native boot mode".into(),
            ));
        }
        if matches!(self.state, SessionState::Running | SessionState::Closed) {
            return Err(SessionError::InvalidState {
                state: self.state,
                op: "load",
            });
        }
        let sha = sha256_hex(&config.image);
        let rt = config.build(&self.processors).inspect_err(|e| {
            if matches!(e, SessionError::Runtime(_)) {
                self.state = SessionState::Failed;
                self.last_error = Some(e.to_string());
            }
        })?;
        self.generation += 1;
        self.config = Some(config);
        self.image_sha256 = Some(sha);
        self.runtime = Some(rt);
        self.active_run = None;
        self.next_seq = 1;
        self.pending_inputs.clear();
        self.seen_idempotency.clear();
        self.transcript = InputTranscript::default();
        self.trace_archive.clear();
        self.peripheral_logs_archive.clear();
        self.board_logs_archive.clear();
        self.frames_archive.clear();
        self.last_report = None;
        self.last_error = None;
        self.snapshots.clear();
        self.state = SessionState::Ready;
        self.push_stream_event(obj([
            ("event", JsonValue::String("loaded".into())),
            ("generation", JsonValue::Uint(self.generation)),
        ]));
        Ok(self.generation)
    }

    pub fn set_acceleration(&mut self, accel: AccelerationConfig) -> Result<(), SessionError> {
        if matches!(
            self.state,
            SessionState::Empty | SessionState::Closed | SessionState::Running
        ) {
            return Err(SessionError::InvalidState {
                state: self.state,
                op: "set_acceleration",
            });
        }
        if let Some(cfg) = self.config.as_mut() {
            cfg.acceleration = accel;
        }
        if let Some(rt) = self.runtime.as_mut() {
            rt.set_acceleration(accel);
        }
        Ok(())
    }

    pub fn set_fp_action(
        &mut self,
        kind: &str,
        action: DiagnosticAction,
    ) -> Result<(), SessionError> {
        if matches!(self.state, SessionState::Empty | SessionState::Closed) {
            return Err(SessionError::InvalidState {
                state: self.state,
                op: "set_fp_action",
            });
        }
        if let Some(rt) = self.runtime.as_mut() {
            rt.set_fp_action(kind, action)
                .map_err(SessionError::Diagnostic)?;
        }
        if let Some(cfg) = self.config.as_mut() {
            if kind == "all" {
                cfg.fp_actions.clear();
            }
            cfg.fp_actions.insert(kind.to_owned(), action);
        }
        Ok(())
    }

    pub fn fp_action(
        &self,
        kind: crate::core::fpu::FpErr,
    ) -> Result<crate::core::fpu::FpAction, SessionError> {
        Ok(self.fp_diag()?.actions()[kind as usize])
    }
    pub fn fp_counts(&self) -> Result<&[u64; 8], SessionError> {
        Ok(&self.fp_diag()?.counts)
    }
    pub fn fp_records(&self) -> Result<&[crate::core::fpu::FpEvent], SessionError> {
        Ok(&self.fp_diag()?.first)
    }
    pub fn fp_diag(&self) -> Result<&crate::core::fpu::FpDiag, SessionError> {
        self.runtime
            .as_ref()
            .map(Runtime::fp_diag)
            .ok_or(SessionError::InvalidState {
                state: self.state,
                op: "fp_diag",
            })
    }
    pub fn set_diagnostic_action(
        &mut self,
        kind: &str,
        action: DiagnosticAction,
    ) -> Result<(), SessionError> {
        if matches!(self.state, SessionState::Empty | SessionState::Closed) {
            return Err(SessionError::InvalidState {
                state: self.state,
                op: "set_diagnostic_action",
            });
        }
        if let Some(rt) = self.runtime.as_mut() {
            rt.set_diagnostic_action(kind, action)
                .map_err(SessionError::Diagnostic)?;
        }
        if let Some(cfg) = self.config.as_mut() {
            if kind == "all" {
                cfg.diagnostic_actions.clear();
            }
            cfg.diagnostic_actions.insert(kind.to_owned(), action);
        }
        Ok(())
    }

    pub fn set_null_guard(&mut self, end: u64) -> Result<(), SessionError> {
        self.require_loaded_mut("set_null_guard")?
            .set_null_guard(end);
        self.config.as_mut().unwrap().null_guard = Some(end);
        Ok(())
    }

    /// Set explicit stack bounds, or restore the linker defaults with None.
    pub fn set_stack_guard(&mut self, bounds: Option<(u64, u64)>) -> Result<(), SessionError> {
        if let Some((lo, hi)) = bounds {
            validate_stack_bounds(lo, hi)?;
        }
        let rt = self.require_loaded_mut("set_stack_guard")?;
        rt.set_stack_guard(bounds.or_else(|| rt.symbol_stack_guard()));
        self.config.as_mut().unwrap().stack_guard = bounds;
        Ok(())
    }

    /// Set a stack budget, or restore the linker default with None.
    pub fn set_stack_budget(&mut self, bytes: Option<u64>) -> Result<(), SessionError> {
        let rt = self.require_loaded_mut("set_stack_budget")?;
        rt.set_stack_budget(bytes.or_else(|| rt.symbols().resolve("_Min_Stack_Size").ok()));
        self.config.as_mut().unwrap().stack_budget = bytes;
        Ok(())
    }

    pub fn schedule_input(
        &mut self,
        generation: Option<u64>,
        position: u64,
        idempotency_key: Option<String>,
        event: InputEvent,
    ) -> Result<ScheduleReceipt, SessionError> {
        if !matches!(
            self.state,
            SessionState::Ready
                | SessionState::Running
                | SessionState::Paused
                | SessionState::Finished
        ) {
            return Err(SessionError::InvalidState {
                state: self.state,
                op: "schedule_input",
            });
        }
        self.check_generation(generation)?;
        if let Some(ref key) = idempotency_key {
            if let Some(prev) = self.seen_idempotency.get(key) {
                let mut dup = prev.clone();
                dup.deduplicated = true;
                return Ok(dup);
            }
        }
        let now = self
            .runtime
            .as_ref()
            .map_or(0, |rt| rt.peripherals().position());
        if position < now {
            return Err(SessionError::TimeReversal {
                requested: position,
                current: now,
            });
        }
        let seq = self.next_seq;
        self.next_seq = seq
            .checked_add(1)
            .ok_or_else(|| SessionError::Input("input sequence overflow".into()))?;
        let ordered = self
            .pending_inputs
            .last()
            .is_none_or(|e| e.position <= position);
        self.pending_inputs.push(PendingEntry {
            position,
            seq,
            event,
        });
        if !ordered {
            self.pending_inputs.sort_by_key(|e| (e.position, e.seq));
        }
        let receipt = ScheduleReceipt {
            seq,
            position,
            generation: self.generation,
            deduplicated: false,
        };
        if let Some(key) = idempotency_key {
            self.seen_idempotency.insert(key, receipt.clone());
        }
        Ok(receipt)
    }

    /// Inject an input at the current logical position (effective at next slice boundary).
    pub fn inject_input_now(
        &mut self,
        generation: Option<u64>,
        idempotency_key: Option<String>,
        event: InputEvent,
    ) -> Result<ScheduleReceipt, SessionError> {
        let now = self
            .runtime
            .as_ref()
            .map_or(0, |rt| rt.peripherals().position());
        self.schedule_input(generation, now, idempotency_key, event)
    }

    pub fn load_transcript(
        &mut self,
        generation: Option<u64>,
        transcript: &InputTranscript,
    ) -> Result<usize, SessionError> {
        self.check_generation(generation)?;
        let mut sorted = transcript.entries.clone();
        sorted.sort_by_key(|e| (e.position, e.seq));
        let mut count = 0;
        for entry in sorted {
            self.schedule_input(Some(self.generation), entry.position, None, entry.event)?;
            count += 1;
        }
        Ok(count)
    }

    pub fn begin_run(
        &mut self,
        generation: Option<u64>,
        request: RunRequest,
    ) -> Result<u64, SessionError> {
        if !matches!(self.state, SessionState::Ready | SessionState::Finished) {
            return Err(SessionError::InvalidState {
                state: self.state,
                op: "run.start",
            });
        }
        self.check_generation(generation)?;
        let rt = self.runtime.as_ref().ok_or(SessionError::InvalidState {
            state: self.state,
            op: "run.start",
        })?;
        let run_id = self.next_run_id;
        self.next_run_id += 1;
        let p = rt.peripherals();
        let start_position = p.position();
        let sim_origin_s = p.simulated_seconds();
        let start_executed = self.last_report.as_ref().map_or(0, |r| r.executed);
        drop(p);
        self.active_run = Some(ActiveRun {
            run_id,
            start_executed,
            start_position,
            budget: request.budget,
            events_used: 0,
            pace: request.pace.filter(|&p| p.is_finite() && p > 0.0),
            wall_origin: Instant::now(),
            sim_origin_s,
            slice_wall_start: Instant::now(),
        });
        self.state = SessionState::Running;
        self.push_stream_event(obj([
            ("event", JsonValue::String("run_started".into())),
            ("run_id", JsonValue::Uint(run_id)),
            ("generation", JsonValue::Uint(self.generation)),
        ]));
        Ok(run_id)
    }

    pub fn pause(&mut self) -> Result<SessionStatus, SessionError> {
        match self.state {
            SessionState::Running => {
                self.state = SessionState::Paused;
                self.push_stream_event(obj([
                    ("event", JsonValue::String("paused".into())),
                    (
                        "run_id",
                        self.active_run_id()
                            .map_or(JsonValue::Null, JsonValue::Uint),
                    ),
                    ("generation", JsonValue::Uint(self.generation)),
                ]));
                Ok(self.status())
            }
            SessionState::Paused => Ok(self.status()),
            _ => Err(SessionError::InvalidState {
                state: self.state,
                op: "pause",
            }),
        }
    }

    pub fn resume(&mut self, generation: Option<u64>) -> Result<u64, SessionError> {
        if self.state != SessionState::Paused {
            return Err(SessionError::InvalidState {
                state: self.state,
                op: "resume",
            });
        }
        self.check_generation(generation)?;
        let run = self.active_run.as_mut().ok_or(SessionError::InvalidState {
            state: self.state,
            op: "resume",
        })?;
        if let Some(rt) = self.runtime.as_ref() {
            run.wall_origin = Instant::now();
            run.sim_origin_s = rt.peripherals().simulated_seconds();
        }
        let run_id = run.run_id;
        self.state = SessionState::Running;
        self.push_stream_event(obj([
            ("event", JsonValue::String("resumed".into())),
            ("run_id", JsonValue::Uint(run_id)),
            ("generation", JsonValue::Uint(self.generation)),
        ]));
        Ok(run_id)
    }

    pub fn cancel(&mut self) -> Result<SessionStatus, SessionError> {
        if !matches!(self.state, SessionState::Running | SessionState::Paused) {
            return Err(SessionError::InvalidState {
                state: self.state,
                op: "cancel",
            });
        }
        self.drain_runtime_logs();
        let report = if let Some(rt) = self.runtime.as_ref() {
            let p = rt.peripherals();
            let executed = self.last_report.as_ref().map_or(0, |r| r.executed);
            RunReport {
                reason: StopReason::Cancelled,
                executed,
                position: p.position(),
                clock_hz: p.clock_hz(),
                elapsed_model_seconds: p.simulated_seconds(),
                wall_elapsed: self
                    .active_run
                    .as_ref()
                    .map_or(Duration::ZERO, |r| r.slice_wall_start.elapsed()),
                events_processed: self.active_run.as_ref().map_or(0, |r| r.events_used),
                pending_events: p.pending_count(),
                pending_position: None,
                stable_boundary: p.pending_count() == 0,
                sleeping: false,
                validation_limited: p.validation_limited(),
                soft_warning_records: p.soft_warnings().len(),
            }
        } else {
            return Err(SessionError::InvalidState {
                state: self.state,
                op: "cancel",
            });
        };
        self.last_report = Some(report.clone());
        self.state = SessionState::Finished;
        self.push_stream_event(obj([
            ("event", JsonValue::String("run_finished".into())),
            (
                "run_id",
                self.active_run_id()
                    .map_or(JsonValue::Null, JsonValue::Uint),
            ),
            ("report", run_report_to_json(&report)),
        ]));
        Ok(self.status())
    }

    pub fn reset(&mut self, generation: Option<u64>) -> Result<u64, SessionError> {
        self.check_generation(generation)?;
        let flash = self
            .runtime()
            .map(|r| r.committed_flash())
            .transpose()
            .map_err(SessionError::Input)?
            .flatten();
        self.restart_with_flash(generation, flash.as_deref())
    }

    /// Rebuild volatile state. None deliberately uses the firmware image (replay/factory).
    pub fn restart_with_flash(
        &mut self,
        generation: Option<u64>,
        flash: Option<&[u8]>,
    ) -> Result<u64, SessionError> {
        if !matches!(
            self.state,
            SessionState::Ready | SessionState::Paused | SessionState::Finished
        ) {
            return Err(SessionError::InvalidState {
                state: self.state,
                op: "reset",
            });
        }
        self.check_generation(generation)?;
        let cfg = self.config.clone().ok_or(SessionError::InvalidState {
            state: self.state,
            op: "reset",
        })?;
        let mut rt = cfg.build(&self.processors)?;
        if let Some(bytes) = flash {
            rt.seed_flash(bytes).map_err(SessionError::Input)?;
        }
        self.generation += 1;
        self.runtime = Some(rt);
        self.active_run = None;
        self.next_seq = 1;
        self.pending_inputs.clear();
        self.seen_idempotency.clear();
        self.transcript = InputTranscript::default();
        self.trace_archive.clear();
        self.peripheral_logs_archive.clear();
        self.board_logs_archive.clear();
        self.frames_archive.clear();
        self.last_report = None;
        self.last_error = None;
        self.snapshots.clear();
        self.state = SessionState::Ready;
        self.push_stream_event(obj([
            ("event", JsonValue::String("reset".into())),
            ("generation", JsonValue::Uint(self.generation)),
        ]));
        Ok(self.generation)
    }

    pub fn close(&mut self) -> Result<(), SessionError> {
        self.state = SessionState::Closed;
        self.active_run = None;
        self.runtime = None;
        self.pending_inputs.clear();
        self.snapshots.clear();
        Ok(())
    }

    fn drain_runtime_logs(&mut self) {
        if let Some(rt) = self.runtime.as_mut() {
            self.trace_archive.extend(rt.take_trace());
            let mut p = rt.peripherals_mut();
            self.peripheral_logs_archive
                .extend(p.take_peripheral_logs());
            self.board_logs_archive.extend(p.take_board_logs());
            self.frames_archive.extend(p.take_frames());
        }
    }

    /// Arm timestamped external stimuli on the machine, including future ones.
    /// InputEvent::apply only schedules them. Thus a receiver asleep in WFI sees
    /// the next real deadline, and paused exports include the accepted tail.
    pub fn arm_external_inputs(&mut self) -> Result<(), SessionError> {
        let rt = self.runtime.as_mut().ok_or(SessionError::InvalidState {
            state: self.state,
            op: "arm_external_inputs",
        })?;
        let mut applied = 0;
        for entry in &self.pending_inputs {
            if let Err(err) = entry.event.apply(entry.position, rt) {
                self.pending_inputs.drain(..applied);
                return Err(SessionError::Input(err));
            }
            self.transcript.entries.push(RecordedInput {
                position: entry.position,
                seq: entry.seq,
                event: entry.event.clone(),
            });
            applied += 1;
        }
        self.pending_inputs.clear();
        Ok(())
    }

    /// Synchronize recorded host inputs for an externally driven (e.g. GDB) slice.
    pub fn prepare_external_slice(
        &mut self,
        mut budget: RunBudget,
    ) -> Result<RunBudget, SessionError> {
        self.apply_due_inputs()?;
        if let Some(entry) = self.pending_inputs.first() {
            budget.positions = budget.positions.min(
                entry
                    .position
                    .saturating_sub(self.runtime.as_ref().unwrap().position()),
            );
        }
        Ok(budget)
    }

    fn apply_due_inputs(&mut self) -> Result<(), SessionError> {
        let rt = self.runtime.as_mut().ok_or(SessionError::InvalidState {
            state: self.state,
            op: "apply_due_inputs",
        })?;
        let now = rt.peripherals().position();
        let mut remaining = Vec::new();
        let entries = std::mem::take(&mut self.pending_inputs);
        for entry in entries {
            if entry.position <= now {
                entry.event.apply(now, rt).map_err(SessionError::Input)?;
                self.transcript.entries.push(RecordedInput {
                    position: now,
                    seq: entry.seq,
                    event: entry.event,
                });
            } else {
                remaining.push(entry);
            }
        }
        self.pending_inputs = remaining;
        Ok(())
    }

    /// Execute one bounded slice of an active run. Returns `Ok(true)` if still `Running`,
    /// or `Ok(false)` if transitioned to `Paused`/`Finished`/`Failed`.
    pub fn step_slice(&mut self, cancel: &CancellationToken) -> Result<bool, SessionError> {
        if self.state != SessionState::Running {
            return Ok(false);
        }
        self.apply_due_inputs()?;
        let (now, clock_hz, next_input_pos) = {
            let rt = self.runtime.as_ref().ok_or(SessionError::InvalidState {
                state: self.state,
                op: "step_slice",
            })?;
            let p = rt.peripherals();
            let now = p.position();
            let hz = p.clock_hz().max(1);
            let next_in = self.pending_inputs.first().map(|e| e.position);
            (now, hz, next_in)
        };
        let run = self.active_run.as_ref().ok_or(SessionError::InvalidState {
            state: self.state,
            op: "step_slice",
        })?;
        let inst_done = self
            .last_report
            .as_ref()
            .map_or(0, |r| r.executed)
            .saturating_sub(run.start_executed);
        let pos_done = now.saturating_sub(run.start_position);
        let inst_left = run.budget.instructions.saturating_sub(inst_done);
        let pos_left = run.budget.positions.saturating_sub(pos_done);
        let ev_left = run.budget.events.saturating_sub(run.events_used);

        let max_slice_pos = if let Some(p) = run.pace {
            ((clock_hz as f64) * 0.01 * p).clamp(200.0, SLICE_POS as f64) as u64
        } else {
            SLICE_POS
        };
        let mut slice_pos = pos_left.min(max_slice_pos);
        let mut clamped_by_input = false;
        if let Some(next_pos) = next_input_pos {
            let to_input = next_pos.saturating_sub(now);
            if to_input < slice_pos {
                slice_pos = to_input;
                clamped_by_input = true;
            }
        }
        let slice_budget = RunBudget {
            instructions: inst_left.min(SLICE_INSTS),
            positions: slice_pos,
            events: ev_left.min(SLICE_EVENTS),
        };
        let pace = run.pace;
        let wall_origin = run.wall_origin;
        let sim_origin_s = run.sim_origin_s;

        let rt = self.runtime.as_mut().unwrap();
        let mut rep = rt.run(slice_budget, cancel);
        self.drain_runtime_logs();

        let run = self.active_run.as_mut().unwrap();
        run.events_used = run.events_used.saturating_add(rep.events_processed);
        let total_inst = rep.executed.saturating_sub(run.start_executed);
        let total_pos = rep.position.saturating_sub(run.start_position);
        let total_events = run.events_used;
        let budget = run.budget;
        let run_id = run.run_id;

        // Wall-clock pacing: never modifies model positions or simulated time.
        if let Some(p) = pace {
            let sim_dt = (rep.elapsed_model_seconds - sim_origin_s).max(0.0);
            let target_wall = Duration::from_secs_f64(sim_dt / p);
            while !cancel.is_cancelled() {
                let elapsed = wall_origin.elapsed();
                if elapsed >= target_wall {
                    break;
                }
                let rem = target_wall - elapsed;
                std::thread::sleep(rem.min(Duration::from_millis(2)));
            }
        }

        rep.events_processed = total_events;
        rep.wall_elapsed = run.slice_wall_start.elapsed();

        let finished = match &rep.reason {
            StopReason::InstructionBudget => total_inst >= budget.instructions,
            StopReason::LogicalBudget => {
                if clamped_by_input && total_pos < budget.positions {
                    false
                } else {
                    total_pos >= budget.positions
                }
            }
            StopReason::EventBudget => total_events >= budget.events,
            StopReason::Idle => {
                // If there are still future scheduled inputs, keep running by advancing time to them!
                if let Some(next_pos) = self.pending_inputs.first().map(|e| e.position) {
                    if next_pos <= run.start_position.saturating_add(budget.positions) {
                        let rt = self.runtime.as_mut().unwrap();
                        while self
                            .pending_inputs
                            .first()
                            .is_some_and(|e| e.position == next_pos)
                        {
                            let entry = self.pending_inputs.remove(0);
                            entry
                                .event
                                .apply(entry.position, rt)
                                .map_err(SessionError::Input)?;
                            self.transcript.entries.push(RecordedInput {
                                position: entry.position,
                                seq: entry.seq,
                                event: entry.event,
                            });
                        }
                        false
                    } else {
                        true
                    }
                } else {
                    true
                }
            }
            StopReason::DiagnosticPause(_) | StopReason::Watchpoint { .. } => {
                self.last_report = Some(rep.clone());
                self.state = SessionState::Paused;
                self.push_stream_event(obj([
                    ("event", JsonValue::String("diagnostic_pause".into())),
                    ("run_id", JsonValue::Uint(run_id)),
                    ("report", run_report_to_json(&rep)),
                ]));
                return Ok(false);
            }
            StopReason::Cancelled => {
                // External slice interrupt (pause/cancel): keep Running so the caller's
                // explicit pause() or cancel() command owns the final state transition.
                self.last_report = Some(rep);
                return Ok(false);
            }
            StopReason::Breakpoint | StopReason::DiagnosticStop(_) => true,
            StopReason::NoProgress | StopReason::ExecutionError(_) => {
                self.last_error = Some(format!("{:?}", rep.reason));
                self.last_report = Some(rep.clone());
                self.state = SessionState::Failed;
                self.push_stream_event(obj([
                    ("event", JsonValue::String("run_failed".into())),
                    ("run_id", JsonValue::Uint(run_id)),
                    ("report", run_report_to_json(&rep)),
                ]));
                return Ok(false);
            }
        };

        self.last_report = Some(rep.clone());
        if finished {
            self.state = SessionState::Finished;
            self.push_stream_event(obj([
                ("event", JsonValue::String("run_finished".into())),
                ("run_id", JsonValue::Uint(run_id)),
                ("report", run_report_to_json(&rep)),
            ]));
            Ok(false)
        } else {
            Ok(true)
        }
    }

    pub fn run_blocking(
        &mut self,
        generation: Option<u64>,
        request: RunRequest,
    ) -> Result<RunOutcome, SessionError> {
        let run_id = self.begin_run(generation, request)?;
        let cancel = CancellationToken::default();
        while self.step_slice(&cancel)? {}
        let report = self.last_report.clone().unwrap();
        Ok(RunOutcome {
            run_id,
            generation: self.generation,
            state: self.state,
            report,
        })
    }

    /// Pure MMIO/SCS peek (no side effects).
    pub fn peek(&self, address: u64, width: Width) -> Result<u32, SessionError> {
        if matches!(
            self.state,
            SessionState::Empty | SessionState::Closed | SessionState::Running
        ) {
            return Err(SessionError::InvalidState {
                state: self.state,
                op: "peek",
            });
        }
        let rt = self.runtime.as_ref().ok_or(SessionError::InvalidState {
            state: self.state,
            op: "peek",
        })?;
        rt.peek_mmio(address, width)
            .map_err(|e| SessionError::Observation(format!("peek({address:#010x}): {e:?}")))
    }

    /// Inspect a register or a scalar in Flash/RAM using guest byte order.
    pub fn peek_scalar(&mut self, address: u64, width: Width) -> Result<u32, SessionError> {
        let rt = self.require_loaded_mut("peek")?;
        let len = match width {
            Width::Byte => 1,
            Width::Half => 2,
            Width::Word => 4,
        };
        let bytes = match rt.peek_mmio(address, width) {
            Ok(value) => return Ok(value),
            Err(crate::Error::Unmapped(_)) => rt
                .peek_mem_any(address, len)
                .map_err(SessionError::Observation)?,
            // The bus can have unsettled events just after load. RAM/Flash is
            // still readable, but a real register must keep its PendingEvents error.
            Err(crate::Error::PendingEvents) => rt.read_ram_range(address, len).map_err(|_| {
                SessionError::Observation(format!("peek({address:#010x}): PendingEvents"))
            })?,
            Err(e) => {
                return Err(SessionError::Observation(format!(
                    "peek({address:#010x}): {e:?}"
                )))
            }
        };
        let mut raw = [0; 4];
        Ok(if rt.is_big_endian() {
            raw[4 - len..].copy_from_slice(&bytes);
            u32::from_be_bytes(raw)
        } else {
            raw[..len].copy_from_slice(&bytes);
            u32::from_le_bytes(raw)
        })
    }

    pub fn read_ram(&mut self, address: u64, len: usize) -> Result<Vec<u8>, SessionError> {
        if matches!(
            self.state,
            SessionState::Empty | SessionState::Closed | SessionState::Running
        ) {
            return Err(SessionError::InvalidState {
                state: self.state,
                op: "read_ram",
            });
        }
        let rt = self.runtime.as_mut().ok_or(SessionError::InvalidState {
            state: self.state,
            op: "read_ram",
        })?;
        rt.read_ram_range(address, len)
            .map_err(|e| SessionError::Observation(format!("read_ram({address:#010x}): {e:?}")))
    }

    pub fn registers(&self) -> Result<CpuRegisters, SessionError> {
        if matches!(
            self.state,
            SessionState::Empty | SessionState::Closed | SessionState::Running
        ) {
            return Err(SessionError::InvalidState {
                state: self.state,
                op: "registers",
            });
        }
        let rt = self.runtime.as_ref().ok_or(SessionError::InvalidState {
            state: self.state,
            op: "registers",
        })?;
        Ok(rt.registers())
    }

    pub fn irqs(&self) -> Result<Vec<IrqState>, SessionError> {
        if matches!(
            self.state,
            SessionState::Empty | SessionState::Closed | SessionState::Running
        ) {
            return Err(SessionError::InvalidState {
                state: self.state,
                op: "irqs",
            });
        }
        let rt = self.runtime.as_ref().ok_or(SessionError::InvalidState {
            state: self.state,
            op: "irqs",
        })?;
        Ok(rt.irq_snapshot())
    }

    pub fn pin_level(&self, pin: &str) -> Result<Level, SessionError> {
        let rt = self.runtime.as_ref().ok_or(SessionError::InvalidState {
            state: self.state,
            op: "pin_level",
        })?;
        rt.pin_level(pin)
            .map_err(|e| SessionError::Observation(format!("pin_level({pin}): {e:?}")))
    }

    pub fn part_view(&self, part: &str) -> Result<BTreeMap<String, PartValue>, SessionError> {
        let rt = self.runtime.as_ref().ok_or(SessionError::InvalidState {
            state: self.state,
            op: "part_view",
        })?;
        let p = rt.peripherals();
        let id = p
            .part_id(part)
            .map_err(|e| SessionError::Observation(format!("part_id({part}): {e:?}")))?;
        p.part_view(id)
            .map_err(|e| SessionError::Observation(format!("part_view({part}): {e:?}")))
    }

    pub fn part_frame(&self, part: &str) -> Result<Option<RgbFrame>, SessionError> {
        let rt = self.runtime.as_ref().ok_or(SessionError::InvalidState {
            state: self.state,
            op: "part_frame",
        })?;
        let p = rt.peripherals();
        let id = p
            .part_id(part)
            .map_err(|e| SessionError::Observation(format!("part_id({part}): {e:?}")))?;
        p.part_frame(id)
            .map_err(|e| SessionError::Observation(format!("part_frame({part}): {e:?}")))
    }

    pub fn diagnostics_json(&self) -> Result<JsonValue, SessionError> {
        let rt = self.runtime.as_ref().ok_or(SessionError::InvalidState {
            state: self.state,
            op: "diagnostics",
        })?;
        let p = rt.peripherals();
        let mut counts = BTreeMap::new();
        for (&k, &v) in p.soft_warning_counts() {
            counts.insert(k.to_owned(), JsonValue::Uint(v));
        }
        let mut actions = BTreeMap::new();
        for (&k, &a) in p.diagnostic_actions() {
            actions.insert(k.to_owned(), JsonValue::String(a.as_str().into()));
        }
        let records: Vec<JsonValue> = p.soft_warnings().iter().map(soft_warning_to_json).collect();
        Ok(obj([
            (
                "validation_limited",
                JsonValue::Bool(p.validation_limited()),
            ),
            (
                "fp_counts",
                JsonValue::Object(
                    crate::core::fpu::FP_ERR_NAMES
                        .into_iter()
                        .zip(rt.fp_diag().counts)
                        .map(|(k, v)| (k.to_owned(), JsonValue::Uint(v)))
                        .collect(),
                ),
            ),
            (
                "fp_actions",
                JsonValue::Object(
                    crate::core::fpu::FP_ERR_NAMES
                        .into_iter()
                        .zip(rt.fp_diag().actions())
                        .map(|(k, v)| (k.to_owned(), JsonValue::String(v.as_str().into())))
                        .collect(),
                ),
            ),
            (
                "fp_records",
                JsonValue::Array(
                    rt.fp_diag()
                        .first
                        .iter()
                        .map(|ev| {
                            obj([
                                ("kind", JsonValue::String(ev.kind.name().into())),
                                ("op", JsonValue::String(ev.op.into())),
                                ("pc", JsonValue::Uint(ev.pc)),
                                ("icount", JsonValue::Uint(ev.icount)),
                                ("a", JsonValue::Uint(ev.a)),
                                ("b", ev.b.map_or(JsonValue::Null, JsonValue::Uint)),
                                ("c", ev.c.map_or(JsonValue::Null, JsonValue::Uint)),
                                ("size", JsonValue::Uint(ev.size.into())),
                                ("result", JsonValue::Uint(ev.result)),
                                (
                                    "int_result",
                                    ev.int_result.map_or(JsonValue::Null, JsonValue::Int),
                                ),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("null_guard", JsonValue::Uint(rt.null_guard())),
            (
                "stack_guard",
                rt.stack_guard().map_or(JsonValue::Null, |(lo, hi)| {
                    JsonValue::Array(vec![JsonValue::Uint(lo), JsonValue::Uint(hi)])
                }),
            ),
            (
                "stack_budget",
                rt.stack_budget().map_or(JsonValue::Null, JsonValue::Uint),
            ),
            (
                "sp_low",
                rt.sp_low().map_or(JsonValue::Null, JsonValue::Uint),
            ),
            ("counts", JsonValue::Object(counts)),
            ("actions", JsonValue::Object(actions)),
            ("records", JsonValue::Array(records)),
            (
                "dropped_records",
                JsonValue::Uint(p.dropped_soft_warning_records()),
            ),
        ]))
    }

    pub fn soft_warnings(&self) -> Result<Vec<SoftWarning>, SessionError> {
        let rt = self.runtime.as_ref().ok_or(SessionError::InvalidState {
            state: self.state,
            op: "soft_warnings",
        })?;
        Ok(rt.peripherals().soft_warnings().to_vec())
    }

    /// Save an explicit full-machine snapshot at a clean boundary (`Ready`, `Paused`, or `Finished`).
    pub fn snapshot_save(
        &mut self,
        name: Option<String>,
    ) -> Result<SessionSnapshotInfo, SessionError> {
        if !matches!(
            self.state,
            SessionState::Ready | SessionState::Paused | SessionState::Finished
        ) {
            return Err(SessionError::InvalidState {
                state: self.state,
                op: "snapshot.save",
            });
        }
        let id = match name {
            Some(s) if !s.trim().is_empty() => s.trim().to_owned(),
            _ => {
                let seq = self.next_snapshot_seq;
                self.next_snapshot_seq += 1;
                format!("snap-{seq}")
            }
        };
        let rt = self.runtime.as_mut().ok_or(SessionError::InvalidState {
            state: self.state,
            op: "snapshot.save",
        })?;
        let runtime = rt.snapshot();
        let info = SessionSnapshotInfo {
            id: id.clone(),
            state: self.state,
            generation: self.generation,
            meta: runtime.meta().clone(),
        };
        let active_run = self.active_run.as_ref().map(|r| ActiveRunSnapshot {
            run_id: r.run_id,
            start_executed: r.start_executed,
            start_position: r.start_position,
            budget: r.budget,
            events_used: r.events_used,
            pace: r.pace,
        });
        self.snapshots.insert(
            id,
            SessionSnapshot {
                info: info.clone(),
                runtime,
                active_run,
                next_seq: self.next_seq,
                pending_inputs: self.pending_inputs.clone(),
                seen_idempotency: self.seen_idempotency.clone(),
                transcript: self.transcript.clone(),
                trace_archive: self.trace_archive.clone(),
                peripheral_logs_archive: self.peripheral_logs_archive.clone(),
                board_logs_archive: self.board_logs_archive.clone(),
                frames_archive: self.frames_archive.clone(),
                last_report: self.last_report.clone(),
                last_error: self.last_error.clone(),
            },
        );
        self.push_stream_event(obj([
            ("event", JsonValue::String("snapshot_saved".into())),
            ("snapshot_id", JsonValue::String(info.id.clone())),
            ("position", JsonValue::Uint(info.meta.position)),
        ]));
        Ok(info)
    }

    /// Restore full machine + session control-plane state from a previously saved snapshot.
    /// Does not consume the snapshot, so repeated restores from the same snapshot are supported.
    pub fn snapshot_restore(
        &mut self,
        id: &str,
        generation: Option<u64>,
    ) -> Result<SessionStatus, SessionError> {
        if !matches!(
            self.state,
            SessionState::Ready
                | SessionState::Paused
                | SessionState::Finished
                | SessionState::Failed
        ) {
            return Err(SessionError::InvalidState {
                state: self.state,
                op: "snapshot.restore",
            });
        }
        self.check_generation(generation)?;
        let snap = self
            .snapshots
            .get(id)
            .ok_or_else(|| SessionError::Snapshot(format!("unknown snapshot: {id}")))?;
        let rt = self.runtime.as_mut().ok_or(SessionError::InvalidState {
            state: self.state,
            op: "snapshot.restore",
        })?;
        rt.restore(&snap.runtime).map_err(SessionError::Snapshot)?;
        if let Some(cfg) = &mut self.config {
            cfg.null_guard = Some(rt.null_guard());
            cfg.stack_guard = rt.stack_guard();
            cfg.stack_budget = rt.stack_budget();
            cfg.fp_actions = crate::core::fpu::FP_ERR_NAMES
                .into_iter()
                .zip(rt.fp_diag().actions().iter().copied())
                .map(|(k, a)| (k.to_owned(), a))
                .collect();
            cfg.diagnostic_actions = rt
                .peripherals()
                .diagnostic_actions()
                .iter()
                .map(|(&k, &a)| (k.to_owned(), a))
                .collect();
        }

        let sim_origin_s = rt.peripherals().simulated_seconds();
        let now_instant = Instant::now();
        self.state = snap.info.state;
        self.active_run = snap.active_run.as_ref().map(|r| ActiveRun {
            run_id: r.run_id,
            start_executed: r.start_executed,
            start_position: r.start_position,
            budget: r.budget,
            events_used: r.events_used,
            pace: r.pace,
            wall_origin: now_instant,
            sim_origin_s,
            slice_wall_start: now_instant,
        });
        self.next_seq = snap.next_seq;
        self.pending_inputs = snap.pending_inputs.clone();
        self.seen_idempotency = snap.seen_idempotency.clone();
        self.transcript = snap.transcript.clone();
        self.trace_archive = snap.trace_archive.clone();
        self.peripheral_logs_archive = snap.peripheral_logs_archive.clone();
        self.board_logs_archive = snap.board_logs_archive.clone();
        self.frames_archive = snap.frames_archive.clone();
        self.last_report = snap.last_report.clone();
        self.last_error = snap.last_error.clone();

        let pos = snap.info.meta.position;
        self.push_stream_event(obj([
            ("event", JsonValue::String("snapshot_restored".into())),
            ("snapshot_id", JsonValue::String(id.to_owned())),
            ("position", JsonValue::Uint(pos)),
        ]));
        Ok(self.status())
    }

    pub fn snapshot_list(&self) -> Vec<SessionSnapshotInfo> {
        self.snapshots.values().map(|s| s.info.clone()).collect()
    }

    pub fn snapshot_delete(&mut self, id: &str) -> bool {
        self.snapshots.remove(id).is_some()
    }

    // Direct runtime access and ELF symbols.

    pub fn runtime(&self) -> Option<&Runtime> {
        self.runtime.as_ref()
    }

    pub fn runtime_mut(&mut self) -> Option<&mut Runtime> {
        self.runtime.as_mut()
    }

    fn require_loaded_mut(&mut self, op: &'static str) -> Result<&mut Runtime, SessionError> {
        if matches!(
            self.state,
            SessionState::Empty | SessionState::Closed | SessionState::Running
        ) {
            return Err(SessionError::InvalidState {
                state: self.state,
                op,
            });
        }
        self.runtime.as_mut().ok_or(SessionError::InvalidState {
            state: self.state,
            op,
        })
    }

    fn require_loaded_ref(&self, op: &'static str) -> Result<&Runtime, SessionError> {
        if matches!(self.state, SessionState::Empty | SessionState::Closed) {
            return Err(SessionError::InvalidState {
                state: self.state,
                op,
            });
        }
        self.runtime.as_ref().ok_or(SessionError::InvalidState {
            state: self.state,
            op,
        })
    }

    pub fn symbols_list(
        &self,
        prefix: Option<&str>,
        limit: usize,
    ) -> Result<Vec<(u64, u64, String)>, SessionError> {
        let rt = self.require_loaded_ref("symbols.list")?;
        let mut out: Vec<(u64, u64, String)> = rt
            .symbols()
            .all_symbols()
            .filter(|s| prefix.is_none_or(|p| s.name.starts_with(p)))
            .map(|s| (s.address, s.size, s.name.clone()))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
        if limit > 0 && out.len() > limit {
            out.truncate(limit);
        }
        Ok(out)
    }

    pub fn symbol_resolve(&self, expr: &str) -> Result<u64, SessionError> {
        let rt = self.require_loaded_ref("symbols.resolve")?;
        rt.symbols().resolve(expr).map_err(SessionError::Runtime)
    }
}

impl Session {
    pub fn trace_events(&self) -> &[Event] {
        &self.trace_archive
    }
    pub fn peripheral_logs(&self) -> &[PeripheralLog] {
        &self.peripheral_logs_archive
    }
    pub fn frames(&self) -> &[FrameRecord] {
        &self.frames_archive
    }
}

#[cfg(test)]
mod guard_tests {
    use super::*;
    use crate::core::tests::{image, processors};

    #[test]
    fn injected_guards_and_runtime_overrides_survive_reset() {
        let hi = 0x2000_1000;
        let mut cfg = LoadConfig::new(TargetPreset::CortexM4Minimal, image(&[0xb084, 0xbe00]))
            .with_diagnostic_action("stack_overflow", DiagnosticAction::Stop)
            .with_diagnostic_action("all", DiagnosticAction::Log);
        cfg.symbols.extend([
            ("_ebss".into(), hi - 128),
            ("_estack".into(), hi),
            ("_Min_Stack_Size".into(), 96),
        ]);
        let mut sess = Session::new(processors());
        sess.load(cfg.clone()).unwrap();
        assert_eq!(sess.runtime().unwrap().stack_guard(), Some((hi - 128, hi)));
        assert_eq!(sess.runtime().unwrap().stack_budget(), Some(96));
        assert_eq!(
            sess.runtime().unwrap().diagnostic_action("stack_overflow"),
            DiagnosticAction::Log
        );
        assert_eq!(
            sess.diagnostics_json().unwrap().get("sp_low"),
            Some(&JsonValue::Null)
        );
        sess.runtime_mut()
            .unwrap()
            .step_one(false, &Default::default());
        assert_eq!(
            sess.diagnostics_json().unwrap().get("sp_low"),
            Some(&JsonValue::Uint(hi - 16))
        );

        cfg.null_guard = Some(512);
        cfg.stack_guard = Some((hi - 64, hi));
        cfg.stack_budget = Some(40);
        sess.load(cfg).unwrap();
        sess.reset(None).unwrap();
        let diag = sess.diagnostics_json().unwrap();
        assert_eq!(diag.get("null_guard"), Some(&JsonValue::Uint(512)));
        assert_eq!(
            diag.get("stack_guard"),
            Some(&JsonValue::Array(vec![
                JsonValue::Uint(hi - 64),
                JsonValue::Uint(hi)
            ]))
        );
        assert_eq!(diag.get("stack_budget"), Some(&JsonValue::Uint(40)));
        sess.set_null_guard(256).unwrap();
        sess.set_stack_guard(Some((hi - 32, hi))).unwrap();
        sess.set_stack_budget(Some(24)).unwrap();
        sess.set_diagnostic_action("stack_overflow", DiagnosticAction::Stop)
            .unwrap();
        sess.set_diagnostic_action("all", DiagnosticAction::Ignore)
            .unwrap();
        sess.reset(None).unwrap();
        let rt = sess.runtime().unwrap();
        assert_eq!(
            (rt.null_guard(), rt.stack_guard(), rt.stack_budget()),
            (256, Some((hi - 32, hi)), Some(24))
        );
        assert_eq!(
            rt.diagnostic_action("stack_overflow"),
            DiagnosticAction::Ignore
        );
    }
}
