use super::{board, wire::*};
mod media;
use sim_probe::parts::plugin::{PartPlugin, PartPluginMeta, Registry};
use sim_probe::{
    adapters::s3::S3Session,
    component::Width,
    debug::{
        gdb::{hex_encode, GdbServer, GdbSessionState},
        s3_gdb::{S3GdbServer, S3GdbSessionState},
    },
    harness::{self, InputEvent, InputTranscript, TargetPreset},
    parts::{PartInput, RgbFrame},
    runtime::{RunBudget, Runtime, StopReason},
    session::{LoadConfig, Session, SessionState},
    EventKind,
};
use std::collections::BTreeMap;
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const MAX_ARM_SLICE_INSTRUCTIONS: u64 = 1_000_000;
const MAX_ARM_SLICE_POSITIONS: u64 = 10_000_000;
const MAX_ARM_SLICE_EVENTS: u64 = 1_000_000;
const MAX_S3_SLICE_CYCLES: u64 = 10_000_000;
const MAX_GDB_POLL_BUDGET: u32 = 1_000_000;
enum GdbState {
    Arm(GdbSessionState),
    S3(S3GdbSessionState),
}
use sim_probe::chip::{BoardPack, ChipPack, Esp32S3Pack, Stm32Pack};
use std::sync::Arc;
pub struct Kernel {
    part_plugins: Registry,
    chips: BTreeMap<String, ChipPack>,
    active_pack: Option<Arc<Stm32Pack>>,
    pub session: Session,
    s3_pack: Option<Arc<Esp32S3Pack>>,
    s3: Option<S3Session>,
    s3_boot: Option<V>,
    modified_boot: bool,
    gdb: Option<GdbState>,
    target: Option<TargetPreset>,
    board: V,
    batch: u64,
    canvas_state: SessionState,
    resume_breakpoint: bool,
    stop: V,
    pub frame: Option<(String, RgbFrame)>,
}
fn custom_input(q: &V) -> Result<PartInput> {
    let key = string(q, "key")?;
    if key.is_empty() || key.len() > 256 {
        return Err("invalid control key".into());
    }
    Ok(PartInput::Custom {
        key: key.into(),
        value: sim_probe::parts::PartValue::from_json(q.get("value").unwrap_or(&V::Bool(true)))?,
    })
}
fn host_backend(handle: u32) -> Arc<dyn sim_probe::parts::plugin::PartPluginBackend> {
    #[cfg(target_arch = "wasm32")]
    {
        Arc::new(sim_probe::parts::plugin::wasm_host::WasmBackend(handle))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        use sim_probe::parts::plugin::*;
        struct MissingHost;
        impl PartPluginBackend for MissingHost {
            fn create(&self, _: u32, _: &[u8]) -> R<Box<dyn PluginInstance>> {
                Err("no sibling Wasm host on native target")
            }
        }
        let _ = handle;
        Arc::new(MissingHost)
    }
}
impl Default for Kernel {
    fn default() -> Self {
        Self {
            part_plugins: Default::default(),
            session: Session::new("Processors".into()),
            s3_pack: None,
            s3: None,
            s3_boot: None,
            modified_boot: false,
            gdb: None,
            chips: Default::default(),
            active_pack: None,
            target: None,
            board: V::Null,
            batch: 1,
            canvas_state: SessionState::Empty,
            resume_breakpoint: false,
            stop: V::Null,
            frame: None,
        }
    }
}
impl Kernel {
    fn resolve(&self, q: &V) -> Result<(TargetPreset, Option<Arc<Stm32Pack>>)> {
        if let Ok(t) = board::target(q) {
            return Ok((t, None));
        }
        let id = string(q, "target")?;
        let p = self
            .chips
            .get(id)
            .ok_or_else(|| format!("unknown target {id}"))?;
        let ChipPack::Stm32(p) = p else {
            return Err("expected STM32 target".into());
        };
        Ok((p.extends.preset(), Some(p.clone())))
    }
    fn module_digests(&self, board: &V) -> Result<V> {
        Ok(V::Object(
            items(board, "parts")?
                .iter()
                .filter_map(|p| self.part_plugins.get(p.get("type")?.as_str()?))
                .map(|p| (p.meta.id.clone(), s(&p.meta.module_sha256)))
                .collect(),
        ))
    }
    fn target_id(&self) -> Option<&str> {
        self.active_pack
            .as_ref()
            .map(|p| p.id.as_str())
            .or_else(|| self.target.map(|t| t.as_str()))
    }
    fn rt(&mut self) -> Result<&mut Runtime> {
        self.session
            .runtime_mut()
            .ok_or_else(|| "no firmware loaded".into())
    }
    pub fn with_gdb<T>(
        &mut self,
        arm: impl FnOnce(&mut GdbServer) -> T,
        s3: impl FnOnce(&mut S3GdbServer) -> T,
    ) -> Result<T> {
        let (state, result) = match self.gdb.take().ok_or("GDB is not attached")? {
            GdbState::Arm(state) => {
                let mut server = GdbServer::from_state(self.rt()?, state);
                let result = arm(&mut server);
                (GdbState::Arm(server.state), result)
            }
            GdbState::S3(state) => {
                let mut server = S3GdbServer::from_state(
                    self.s3.as_mut().ok_or("no S3 machine")?.machine_mut(),
                    state,
                );
                let result = s3(&mut server);
                (GdbState::S3(server.state), result)
            }
        };
        self.gdb = Some(state);
        Ok(result)
    }
    pub fn detach(&mut self) -> Result<()> {
        if let (Some(GdbState::S3(_)), Some(s3)) = (&self.gdb, &mut self.s3) {
            s3.machine_mut().breakpoints(&[])?;
        }
        self.gdb = None;
        Ok(())
    }
    pub fn is_s3(&self) -> bool {
        self.s3.is_some()
    }
    pub fn part_frame(&self, name: &str) -> Result<Option<RgbFrame>> {
        if let Some(active) = &self.s3 {
            return Ok(active.machine().board_part(name).and_then(|p| p.frame()));
        }
        Ok(self.session.part_frame(name)?)
    }
    pub fn running(&self) -> bool {
        match &self.gdb {
            Some(GdbState::Arm(g)) => g.is_running(),
            Some(GdbState::S3(g)) => g.is_running(),
            None => false,
        }
    }
    pub fn poll(&mut self, inst: u32) -> Result<Option<String>> {
        let cycles = u64::from(inst.clamp(1, MAX_GDB_POLL_BUDGET));
        let mut budget = RunBudget {
            instructions: cycles,
            positions: cycles
                .saturating_mul(8)
                .clamp(100_000, MAX_ARM_SLICE_POSITIONS),
            events: cycles.clamp(16_384, MAX_ARM_SLICE_EVENTS) as usize,
        };
        if !self.is_s3() {
            budget = self.session.prepare_external_slice(budget)?;
        }
        let reply = self.with_gdb(|g| g.poll_run_slice(budget), |g| g.poll_run_slice(cycles))?;
        if let Some(ref msg) = reply {
            self.stop = s(msg);
            self.canvas_state = SessionState::Paused;
        }
        Ok(reply)
    }
    pub fn interrupt(&mut self) -> Result<Option<String>> {
        let reply = self.with_gdb(|g| g.interrupt_async(), |g| g.interrupt_async())?;
        if let Some(ref msg) = reply {
            self.stop = s(msg);
            self.canvas_state = SessionState::Paused;
        }
        Ok(reply)
    }
    fn fresh(&mut self) -> Result<()> {
        self.modified_boot = false;
        self.gdb = None;
        self.canvas_state = SessionState::Ready;
        self.resume_breakpoint = false;
        self.frame = None;
        self.stop = V::Null;
        let batch = self.batch;
        self.rt()?.set_interpreter_batch(batch);
        Ok(())
    }
    fn reset(&mut self) -> Result<()> {
        let changed = self
            .session
            .flash_map()
            .is_ok_and(|m| m.units.iter().any(|u| u.changed));
        self.session.reset(None)?;
        self.fresh()?;
        self.modified_boot = changed;
        Ok(())
    }
    fn load(&mut self, q: &V, fast: sim_probe::AccelerationConfig) -> Result<V> {
        self.boot(q, fast, None)
    }
    fn boot(
        &mut self,
        q: &V,
        fast: sim_probe::AccelerationConfig,
        nor: Option<&[u8]>,
    ) -> Result<V> {
        let id = string(q, "target")?;
        let pack = match self.chips.get(id) {
            Some(ChipPack::Esp32S3(p)) => Some(p.clone()),
            _ => None,
        };
        if id == "esp32s3" || pack.is_some() {
            // Parse the full board input (including protected eFuse slots) before
            // taking either the running machine or its checkpoint namespace.
            let mut args = params(q)?;
            let circuit = q.get("board").is_some_and(|b| b.as_object().is_some());
            let (board_cfg, board) = board::merge_s3(
                &self.part_plugins,
                pack.as_deref(),
                if circuit || q.get("board").is_none() {
                    q
                } else {
                    &V::Null
                },
            )?;
            if let V::Object(m) = &mut args {
                m.remove("use_reference_board");
                if circuit {
                    m.remove("board");
                }
                if !m.contains_key("execution_mode") && !m.contains_key("fast") {
                    m.insert("execution_mode".into(), s("fast"));
                }
            }
            let processors = self.session.processors().to_owned();
            let mut active = S3Session::load_module(&processors, &args, pack.as_deref())?;
            active.mount_board(&board_cfg)?;
            if let Some(bytes) = nor {
                let old = self
                    .s3
                    .as_ref()
                    .ok_or("No active NOR")?
                    .machine()
                    .identity();
                let new = active.machine().identity();
                if old.flash != new.flash
                    || old.rom != new.rom
                    || old.wiring != new.wiring
                    || old.nor_profile != new.nor_profile
                {
                    return Err("S3 boot media or wiring changed".into());
                }
                active.machine_mut().seed_nor(bytes)?;
            }

            let generation = self.session.generation() + 1;
            let mut response = active.describe(generation);
            if let V::Object(m) = &mut response {
                if pack.is_some() || circuit {
                    m.insert("board".into(), board.clone());
                }
            }
            if let Some(old) = self.s3.take() {
                active.inherit_checkpoints(old);
            }
            *self = Self {
                session: Session::empty_at_generation(processors, generation),
                chips: std::mem::take(&mut self.chips),
                s3_pack: pack,
                s3_boot: (string(q, "boot_mode")? == "flash_boot").then(|| q.clone()),
                board,
                s3: Some(active),
                ..Self::default()
            };
            return Ok(response);
        }
        let (t, pack) = self.resolve(q)?;
        let (b, bjson) = board::merge(&self.part_plugins, t, pack.as_deref(), q)?;
        let image = match (q.get("firmware_path"), q.get("firmware_base64")) {
            (Some(p), None) => std::fs::read(p.as_str().ok_or("expected firmware path")?)?,
            (None, Some(b)) => base64(b.as_str().ok_or("expected base64 text")?)?,
            _ => return Err("provide exactly one of firmware_path or firmware_base64".into()),
        };
        let format = if image.starts_with(b":") {
            "hex"
        } else if image.starts_with(b"\x7fELF") {
            "elf"
        } else {
            "bin"
        };
        let single_step = flag(q, "single_step_mode", false)?;
        let strict_spi =
            single_step || flag(q, "strict_spi", false)? || flag(q, "strict_pins", false)?;
        let spin_ff = !single_step && flag(q, "spin_ff", true)?;
        let accel = if single_step {
            sim_probe::AccelerationConfig::slow()
        } else if strict_spi {
            sim_probe::AccelerationConfig {
                spi_tx_fast: false,
                ..fast
            }
        } else {
            fast
        };
        let mut cfg = LoadConfig::new(t, image)
            .with_board(b)
            .with_spin_ff(spin_ff)
            .with_acceleration(accel);
        cfg.chip_pack = pack.clone().map(|p| Arc::new(ChipPack::Stm32(p)));
        cfg.load_addr = q.get("load_addr").map(integer).transpose()?;
        let addr = cfg
            .load_addr
            .unwrap_or_else(|| pack.as_ref().map_or(0x08000000, |p| p.memory.flash_base));
        let batch = if single_step {
            1
        } else {
            opt_num(q, "batch_size", 4096)?.clamp(1, 65536)
        };
        let generation = self.session.load(cfg)?;
        self.s3 = None;
        self.s3_boot = None;
        self.s3_pack = None;
        self.target = Some(t);
        self.active_pack = pack.clone();
        self.batch = batch;
        self.board = bjson;
        self.fresh()?;
        Ok(obj([
            ("target", s(self.target_id().unwrap())),
            ("generation", n(generation)),
            ("format", s(format)),
            ("load_addr", n(addr)),
            ("entry_pc", n(self.rt()?.pc())),
            (
                "symbol_count",
                n(self.rt()?.symbols().all_symbols().count() as u64),
            ),
            ("board", self.board.clone()),
            (
                "uarts",
                board::uarts(&pack.map_or_else(|| t.peripherals(), |p| p.chip_config.clone())),
            ),
        ]))
    }
    fn signals(&mut self, op: &str, q: &V) -> Result<V> {
        use sim_probe::signals::Value;
        let generation = self.session.generation();
        let start = op == "signals_start";
        let uart = flag(q, "uart", false)?;
        let pins = items(q, "pins")?
            .iter()
            .map(|v| v.as_str().ok_or("invalid signal name"))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if start
            && (pins.len() > 16
                || (pins.is_empty() && !uart)
                || pins
                    .iter()
                    .enumerate()
                    .any(|(i, name)| name.len() > 64 || pins[..i].contains(name)))
        {
            return Err("select up to 16 unique pins or UART".into());
        }
        let (position, seconds, batch) = if let Some(s3) = &mut self.s3 {
            if op == "signals_stop" {
                s3.stop_signals()?;
                return Ok(V::Null);
            }
            if start {
                s3.start_signals(&pins, uart)?;
            }
            let c = s3.machine().cursor();
            (c.cycle, c.quanta as f64 / 480_000_000.0, s3.drain_signals())
        } else {
            let mut m = self.rt()?.peripherals_mut();
            if op == "signals_stop" {
                m.stop_signals();
                return Ok(V::Null);
            }
            if start {
                m.start_signals(&pins, uart)?;
            }
            (m.position(), m.simulated_seconds(), m.drain_signals())
        };
        let batch = batch.ok_or("no active capture")?;
        let events = array(batch.events.into_iter().map(|e| {
            let (kind, value, flags) = match e.value {
                Value::Pin(l) => ("pin", s(harness::level_to_str(l)), 0),
                Value::UartByte {
                    incoming,
                    byte,
                    flags,
                } => (
                    if incoming { "uart_rx" } else { "uart_tx" },
                    n(byte.into()),
                    flags,
                ),
                Value::UartLine(high) => ("uart_line", s(if high { "high" } else { "low" }), 0),
            };
            obj([
                ("position", n(e.position)),
                ("seconds", V::Float(e.seconds)),
                ("kind", s(kind)),
                ("channel", s(e.channel)),
                ("value", value),
                ("flags", n(flags.into())),
            ])
        }));
        Ok(obj([
            ("generation", n(generation)),
            ("position", n(position)),
            ("seconds", V::Float(seconds)),
            ("dropped", n(batch.dropped)),
            ("events", events),
        ]))
    }
    fn state(&mut self) -> Result<V> {
        let rt = self.rt()?;
        let fault_count = rt.fault_history().total;
        let executed = rt.executed_instructions();
        let pc = rt.pc();
        let trace = rt.take_trace();
        let mut p = rt.peripherals_mut();
        let mut uart = BTreeMap::<String, Vec<u8>>::new();
        for ev in trace {
            if let EventKind::SerialByte {
                component,
                byte,
                incoming: false,
                ..
            } = ev.kind
            {
                if let Some(name) = p.component_name(component) {
                    uart.entry(name.into()).or_default().push(byte);
                }
            }
        }
        p.take_peripheral_logs();
        p.take_board_logs();
        // Frame records are completed hardware transactions, not live endpoint
        // reads. Preserve ZLPs and the original position across both transports.
        let frames = p.take_frames();
        let ethernet_tx = array(frames.iter().filter_map(|record| {
            let sim_probe::fabric::frame::FramePayload::EthernetTx(packet) = &record.payload else {
                return None;
            };
            Some(obj([
                ("component", s(p.component_name(record.component)?)),
                ("position", n(packet.position)),
                ("hex", s(hex_encode(&packet.bytes))),
            ]))
        }));
        let usb_in = array(frames.into_iter().filter_map(|record| {
            let sim_probe::fabric::frame::FramePayload::UsbIn(packet) = record.payload else {
                return None;
            };
            Some(obj([
                ("component", s(p.component_name(record.component)?)),
                ("endpoint", n(packet.endpoint.into())),
                ("position", n(packet.position)),
                ("hex", s(hex_encode(&packet.bytes))),
            ]))
        }));
        drop(p);
        let uart = array(uart.into_iter().map(|(name, bytes)| {
            obj([
                ("component", s(name)),
                ("hex", s(hex_encode(&bytes))),
                ("text", s(String::from_utf8_lossy(&bytes))),
            ])
        }));
        let mut parts = BTreeMap::new();
        for part in items(&self.board, "parts")? {
            let id = string(part, "id")?;
            let view = V::Object(
                self.session
                    .part_view(id)?
                    .iter()
                    .map(|(k, v)| (k.to_string(), harness::part_value_to_json(v)))
                    .collect(),
            );
            parts.insert(
                id.to_owned(),
                obj([("type", s(string(part, "type")?)), ("view", view)]),
            );
        }
        let st = self.session.status();
        let diag = self.session.diagnostics_json()?;
        Ok(obj([
            (
                "state",
                s(if self.running() {
                    "Running"
                } else {
                    self.canvas_state.as_str()
                }),
            ),
            ("generation", n(st.generation)),
            ("executed", n(executed)),
            ("position", n(st.position)),
            ("simulated_seconds", V::Float(st.simulated_seconds)),
            ("pc", n(pc)),
            ("stop_reason", self.stop.clone()),
            ("gdb_running", V::Bool(self.running())),
            ("fault_count", n(fault_count)),
            ("parts", V::Object(parts)),
            ("uart_tx", uart),
            ("usb_in", usb_in),
            ("ethernet_tx", ethernet_tx),
            ("diagnostics", diag.get("fp_records").cloned().unwrap()),
            ("soft_warnings", diag.get("records").cloned().unwrap()),
        ]))
    }
    fn inspect_flash_map(&self, q: &V) -> Result<V> {
        use sim_probe::flash_map::Activity;
        let map = if let Some(active) = &self.s3 {
            let offset = u32::try_from(opt_num(q, "table_offset", 0x8000)?)?;
            active.machine().flash_map(offset)?
        } else {
            self.session.flash_map()?
        };
        let units = array(map.units.into_iter().map(|u| {
            obj([
                ("bank", u.bank.map_or(V::Null, |v| n(v.into()))),
                ("number", n(u.number.into())),
                ("offset", n(u.offset.into())),
                ("size", n(u.size.into())),
                ("protected", V::Bool(u.protected)),
                ("blank", V::Bool(u.blank)),
                ("changed", V::Bool(u.changed)),
                (
                    "activity",
                    u.activity.map_or(V::Null, |a| {
                        s(match a {
                            Activity::Program => "program",
                            Activity::Erase => "erase",
                            Activity::Both => "erase + program",
                            Activity::Staging => "staging",
                        })
                    }),
                ),
            ])
        }));
        let partitions = map.partitions.map_or(V::Null, |table| {
            let entries = array(table.entries.into_iter().map(|p| {
                obj([
                    ("label", s(p.label)),
                    ("kind", n(p.kind.into())),
                    ("subtype", n(p.subtype.into())),
                    ("offset", n(p.offset.into())),
                    ("size", n(p.size.into())),
                    ("flags", n(p.flags.into())),
                ])
            }));
            obj([
                ("offset", n(table.offset.into())),
                ("status", s(table.status)),
                ("entries", entries),
            ])
        });
        Ok(obj([
            ("model", s(map.model)),
            ("base", n(map.base.into())),
            ("capacity", n(map.capacity.into())),
            ("locked", V::Bool(map.locked)),
            ("units", units),
            ("partitions", partitions),
        ]))
    }
    fn inspect_memory(&mut self, q: &V) -> Result<V> {
        let space = string(q, "space")?;
        let addr = u32::try_from(integer(q.get("addr").ok_or("missing addr")?)?)?;
        let len = opt_num(q, "len", 0)?;
        let core = opt_num(q, "core_id", 0)?;
        if !(1..=65536).contains(&len) || u64::from(addr) + len > 1 << 32 {
            return Err("Invalid memory range (1–65536 bytes, 32-bit address)".into());
        }
        if core > u64::from(self.is_s3()) {
            return Err("Invalid core".into());
        }
        let len = len as usize;
        let core = core as usize;
        let bytes = if space == "registers" {
            if addr & 3 != 0 || len % 4 != 0 || len > 256 {
                return Err("Use aligned 32-bit registers, up to 256 bytes".into());
            }
            let mut data = Vec::with_capacity(len);
            for offset in (0..len).step_by(4) {
                let a = addr + offset as u32;
                let word = match &self.s3 {
                    Some(s3) => s3.machine().peek::<4>(core, a)?,
                    None => self
                        .session
                        .peek_scalar(a.into(), Width::Word)?
                        .to_le_bytes(),
                };
                data.extend_from_slice(&word);
            }
            data
        } else if let Some(s3) = &self.s3 {
            let m = s3.machine();
            let mut data = vec![0; len];
            match space {
                "cpu" => m.observe_range(core, addr, &mut data)?,
                "nor" => m.observe_nor(addr as usize, &mut data)?,
                "psram" => m.observe_psram(addr as usize, &mut data)?,
                _ => return Err("Unknown memory space".into()),
            }
            data
        } else if space == "cpu" {
            self.session.read_ram(addr.into(), len)?
        } else {
            return Err("Memory space unavailable on this target".into());
        };
        Ok(obj([("hex", s(hex_encode(&bytes)))]))
    }
    fn inspect(&mut self, q: &V) -> Result<V> {
        Ok(match string(q, "kind")? {
            kind @ ("uart_status" | "fault_history") => {
                let generation = self.session.generation();
                if q.get("generation").and_then(V::as_u64) != Some(generation) {
                    return Err("session changed: stale monitor request".into());
                }
                let rt = self.session.runtime().ok_or("no active firmware")?;
                if kind == "fault_history" {
                    let image = &self.session.load_config().ok_or("no firmware")?.image;
                    super::monitor::faults(rt, generation, image)
                } else {
                    super::monitor::serial(rt, generation)
                }
            }
            "registers" => {
                let r = self.session.registers()?;
                let V::Object(mut regs) = harness::registers_to_json(&r) else {
                    unreachable!()
                };
                for (i, v) in [r.sp, r.lr, r.pc].into_iter().enumerate() {
                    regs.insert(format!("r{}", 13 + i), n(v.into()));
                }
                V::Object(regs)
            }
            "peek" => {
                let mut out = vec![];
                for v in items(q, "addresses")? {
                    let addr = integer(v.get("addr").ok_or("missing addr")?)?;
                    let w = match opt_num(v, "width", 4)? {
                        1 => Width::Byte,
                        2 => Width::Half,
                        4 => Width::Word,
                        _ => return Err("width must be 1, 2 or 4 bytes".into()),
                    };
                    out.push(obj([
                        ("addr", n(addr)),
                        ("value", n(self.session.peek_scalar(addr, w)?.into())),
                    ]));
                }
                array(out)
            }
            "ram" => {
                let addr = integer(q.get("addr").ok_or("missing addr")?)?;
                let len = opt_num(q, "len", 16)?;
                if len > 1024 * 1024 {
                    return Err("RAM request too large".into());
                }
                obj([(
                    "hex",
                    s(hex_encode(&self.session.read_ram(addr, len as usize)?)),
                )])
            }
            "symbols" => {
                let filter = q.get("query").and_then(V::as_str).unwrap_or("");
                array(
                    self.session
                        .symbols_list(None, 0)?
                        .into_iter()
                        .filter(|v| v.2.contains(filter))
                        .skip(opt_num(q, "offset", 0)?.try_into()?)
                        .take(opt_num(q, "limit", 100)?.try_into()?)
                        .map(|(addr, size, name)| {
                            obj([("name", s(name)), ("addr", n(addr)), ("size", n(size))])
                        }),
                )
            }
            "irqs" => array(
                self.session
                    .irqs()?
                    .iter()
                    .enumerate()
                    .filter(|(_, irq)| irq.active || irq.pending)
                    .map(|(i, v)| harness::irq_to_json(i, v)),
            ),
            "pin_levels" => {
                let mut m = BTreeMap::new();
                for v in items(q, "pins")? {
                    let pin = v.as_str().ok_or("expected pin name")?;
                    m.insert(
                        pin.into(),
                        s(harness::level_to_str(self.session.pin_level(pin)?)),
                    );
                }
                V::Object(m)
            }
            _ => return Err("unknown inspect kind".into()),
        })
    }
    fn input(&mut self, q: &V) -> Result<V> {
        let generation = q.get("generation").map(integer).transpose()?;
        let mut window = None;
        let events = match string(q, "kind")? {
            "ethernet" => vec![InputEvent::from_json(&params(q)?)?],
            "usb_host" => {
                // The outer transport reserves `op`. Convert to the regular
                // replayable input format before scheduling the transaction.
                let V::Object(mut event) = params(q)? else {
                    unreachable!()
                };
                event.insert("op".into(), s(string(q, "transaction")?));
                vec![InputEvent::from_json(&V::Object(event))?]
            }
            kind @ ("press" | "switch" | "toggle_switch" | "part_input") => {
                vec![InputEvent::PartInput {
                    part: string(q, "part")?.into(),
                    input: match kind {
                        "part_input" => custom_input(q)?,
                        "press" => PartInput::Press(flag(q, "value", true)?),
                        "switch" => PartInput::SetSwitch(flag(q, "value", true)?),
                        _ => PartInput::ToggleSwitch,
                    },
                }]
            }
            "uart_rx" => {
                let component = string(q, "component")?;
                if q.get("text").is_some() && q.get("hex").is_some() {
                    return Err("choose text or hex, not both".into());
                }
                let bytes = if q.get("hex").is_some() {
                    harness::parse_hex_bytes(string(q, "hex")?)?
                } else {
                    string(q, "text")?.as_bytes().to_vec()
                };
                match q.get("timing") {
                    // Legacy SDK calls (including Gamepad) keep immediate injection.
                    None => (),
                    Some(v) if v.as_str() == Some("burst") => (),
                    Some(v) if v.as_str() == Some("frame") => {
                        window = Some(
                            self.rt()?
                                .peripherals()
                                .uart_rx_window(component, bytes.len())?,
                        );
                    }
                    _ => return Err("expected UART timing frame or burst".into()),
                }
                bytes
                    .into_iter()
                    .map(|byte| InputEvent::UsartByte {
                        component: component.into(),
                        byte,
                        flags: 0,
                    })
                    .collect()
            }
            _ => return Err("unknown input kind".into()),
        };
        let mut first = None;
        for (index, e) in events.into_iter().enumerate() {
            let receipt = if let Some((first_at, period)) = window {
                self.session.schedule_input(
                    generation,
                    first_at + index as u64 * period,
                    None,
                    e,
                )?
            } else {
                self.session.inject_input_now(generation, None, e)?
            };
            first.get_or_insert(receipt);
        }
        let r = first.ok_or("empty input")?;
        if window.is_some() {
            self.session.arm_external_inputs()?;
        } else {
            self.session.prepare_external_slice(RunBudget {
                instructions: 0,
                positions: 0,
                events: 0,
            })?;
        }
        Ok(obj([
            ("sequence", n(r.seq)),
            ("accepted_position", n(r.position)),
        ]))
    }
    fn step(&mut self, q: &V, inst: bool) -> Result<V> {
        if self.running() {
            return Err("GDB controls execution".into());
        }
        if self.canvas_state != SessionState::Paused || inst {
            let count = opt_num(
                q,
                if inst { "count" } else { "instructions" },
                if inst { 1 } else { 4096 },
            )?;
            if count > MAX_ARM_SLICE_INSTRUCTIONS {
                return Err(format!(
                    "maximum {} instructions per slice",
                    MAX_ARM_SLICE_INSTRUCTIONS
                )
                .into());
            }
            let interactive = !inst && flag(q, "interactive", false)?;
            if !inst {
                self.canvas_state = SessionState::Running;
            }
            let mut left = count;
            loop {
                let default_positions = left
                    .saturating_mul(8)
                    .clamp(100_000, MAX_ARM_SLICE_POSITIONS);
                let default_events = left.clamp(16_384, MAX_ARM_SLICE_EVENTS);
                let budget = self.session.prepare_external_slice(RunBudget {
                    instructions: left,
                    positions: opt_num(q, "positions", default_positions)?
                        .min(MAX_ARM_SLICE_POSITIONS),
                    events: opt_num(q, "events", default_events)?.min(MAX_ARM_SLICE_EVENTS)
                        as usize,
                })?;
                let lift_breakpoint = std::mem::take(&mut self.resume_breakpoint) || inst;
                let rt = self.rt()?;
                let before = rt.executed_instructions();
                let rep = if lift_breakpoint && rt.is_sw_breakpoint(rt.pc()) {
                    rt.continue_from_debug(budget, &Default::default())
                } else if interactive {
                    rt.run_interactive(budget, &Default::default())
                } else {
                    rt.run(budget, &Default::default())
                };
                let done = rep.executed - before;
                left = left.saturating_sub(done);
                self.stop = harness::stop_reason_to_json(&rep.reason);
                if !matches!(
                    rep.reason,
                    StopReason::InstructionBudget
                        | StopReason::LogicalBudget
                        | StopReason::EventBudget
                ) {
                    self.resume_breakpoint = rep.reason == StopReason::Breakpoint;
                    self.canvas_state = SessionState::Paused;
                    break;
                }
                if !inst || left == 0 || done == 0 {
                    break;
                }
            }
        }
        self.state()
    }
    fn breakpoint(&mut self, q: &V) -> Result<V> {
        let action = string(q, "action")?;
        let addr = if matches!(action, "add" | "remove") {
            Some(if let Some(a) = q.get("addr") {
                integer(a)?
            } else {
                self.session.symbol_resolve(string(q, "symbol")?)?
            })
        } else {
            None
        };
        let rt = self.rt()?;
        match action {
            "add" => {
                rt.add_sw_breakpoint(addr.unwrap());
            }
            "remove" => {
                rt.remove_sw_breakpoint(addr.unwrap());
            }
            "clear" => {
                for a in rt.sw_breakpoints() {
                    rt.remove_sw_breakpoint(a);
                }
            }
            "list" => (),
            _ => return Err("unknown breakpoint action".into()),
        }
        Ok(obj([(
            "breakpoints",
            array(rt.sw_breakpoints().into_iter().map(n)),
        )]))
    }
    pub fn call(&mut self, q: &V) -> Result<V> {
        self.dispatch(q, sim_probe::AccelerationConfig::wasi_fast())
    }
    // The transport selects its execution policy. Building the native binary
    // must not change the public reactor's defaults through Cargo feature unification.
    #[cfg(all(feature = "native-host", not(target_arch = "wasm32")))]
    pub(crate) fn call_native(&mut self, q: &V) -> Result<V> {
        part_vm::dispatch(self, q)
    }
    fn dispatch(&mut self, q: &V, fast: sim_probe::AccelerationConfig) -> Result<V> {
        let op = string(q, "op")?;
        if op == "flash" || (op == "reset" && self.s3_boot.is_some()) {
            return self.flash(q, fast);
        }
        if op == "transcript_export" && self.modified_boot {
            return Err(
                "Recording v1 cannot represent this Flash start. Save Flash instead.".into(),
            );
        }
        if matches!(op, "signals_start" | "signals_read" | "signals_stop") {
            return self.signals(op, q);
        }
        match op {
            "describe"
                if q.get("catalog").and_then(V::as_bool) != Some(true)
                    && q.get("target").and_then(V::as_str).is_some_and(|id| {
                        matches!(self.chips.get(id), Some(ChipPack::Esp32S3(_)))
                    }) =>
            {
                return Ok(board::pack_meta(&self.chips[string(q, "target")?]));
            }
            "describe"
                if q.get("catalog").and_then(V::as_bool) == Some(true)
                    || (!self.is_s3()
                        && q.get("target").and_then(V::as_str) != Some("esp32s3")) =>
            {
                // Engine capability, not the current board's execution mode or hit count.
                let jit = fast.jit && sim_probe::session::Capabilities::compiled().acceleration;
                return Ok(board::describe(
                    &self.part_plugins,
                    self.chips.values(),
                    jit,
                ));
            }
            "register_part_plugin" => {
                let handle = q
                    .get("plugin_handle")
                    .and_then(V::as_u64)
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|n| *n > 0)
                    .ok_or("invalid plugin handle")?;
                let source = q
                    .get("source_name")
                    .map(|_| string(q, "source_name"))
                    .transpose()?
                    .unwrap_or("part plugin");
                let meta = PartPluginMeta::parse(
                    string(q, "descriptor_json")?,
                    q.get("sha256")
                        .map(|_| string(q, "sha256"))
                        .transpose()?
                        .unwrap_or(""),
                )
                .map_err(|error| format!("{source}: {error}"))?;
                if self.part_plugins.contains_key(&meta.id) || self.part_plugins.len() >= 256 {
                    return Err("duplicate plugin or registry full".into());
                }
                let part = meta.catalog();
                let backend = host_backend(handle);
                self.part_plugins
                    .insert(meta.id.clone(), PartPlugin::new(meta, backend));
                return Ok(obj([("ok", V::Bool(true)), ("part", part)]));
            }
            "unregister_part_plugin" => {
                let id = string(q, "id")?;
                let plugin = self
                    .part_plugins
                    .get(id)
                    .ok_or("unknown or built-in part")?;
                if Arc::strong_count(plugin) > 1 {
                    return Err("part plugin is in use".into());
                }
                self.part_plugins.remove(id);
                return Ok(obj([("ok", V::Bool(true)), ("id", s(id))]));
            }
            "register_chip" => {
                let source = q
                    .get("source_name")
                    .map(|v| v.as_str().ok_or("expected source_name string"))
                    .transpose()?;
                let p = ChipPack::from_toml_str(string(q, "toml")?)
                    .map_err(|msg| source.map_or_else(|| msg.clone(), |s| format!("{s}: {msg}")))?;
                if self.active_pack.as_ref().is_some_and(|a| a.id == p.id)
                    || self.s3_pack.as_ref().is_some_and(|a| a.id == p.id)
                {
                    return Err("cannot replace the loaded chip".into());
                }
                let board = board::pack_meta(&p);
                let digest = s(&p.recipe_sha256);
                self.chips.insert(p.id.clone(), p);
                return Ok(obj([
                    ("ok", V::Bool(true)),
                    ("board", board),
                    ("recipe_sha256", digest),
                ]));
            }
            "unregister_chip" => {
                let id = string(q, "id")?;
                self.chips.remove(id).ok_or("unknown or built-in chip")?;
                return Ok(obj([("ok", V::Bool(true)), ("id", s(id))]));
            }
            "register_board" | "import_board" | "parse_board_pack" => {
                let p = BoardPack::from_toml_with_registry(
                    string(q, "toml")?,
                    |id| self.chips.get(id),
                    &self.part_plugins,
                )
                .map_err(|e| {
                    format!(
                        "{}: {e}",
                        q.get("source_name").and_then(V::as_str).unwrap_or("board")
                    )
                })?;
                return Ok(obj([
                    ("ok", V::Bool(true)),
                    ("id", s(p.id)),
                    ("name", s(p.name)),
                    ("chip", s(p.chip)),
                    ("board", board::serialize(&p.board, &Default::default())),
                    ("recipe_sha256", s(p.recipe_sha256)),
                ]));
            }
            "validate_board" => {
                let id = string(q, "target")?;
                let res = match self.chips.get(id) {
                    Some(ChipPack::Esp32S3(p)) => board::merge_s3(&self.part_plugins, Some(p), q),
                    _ if id == "esp32s3" => board::merge_s3(&self.part_plugins, None, q),
                    _ => {
                        let (t, p) = self.resolve(q)?;
                        board::merge(&self.part_plugins, t, p.as_deref(), q)
                    }
                };
                let (ok, errors, b) = match res {
                    Ok((_, b)) => (true, vec![], b),
                    Err(e) => (false, vec![s(e)], V::Null),
                };
                return Ok(obj([
                    ("ok", V::Bool(ok)),
                    ("errors", array(errors)),
                    ("merged_board", b),
                ]));
            }
            _ => (),
        }
        if op == "load" {
            return self.load(q, fast);
        }
        if op == "describe"
            && q.get("target").and_then(V::as_str) == Some("esp32s3")
            && self.s3.is_none()
        {
            return Ok(board::s3_profile());
        }
        if matches!(op, "gdb_attach" | "gdb_detach") {
            if op == "gdb_detach" {
                self.detach()?;
            } else if self.gdb.is_none() {
                self.gdb = Some(if let Some(s3) = &mut self.s3 {
                    GdbState::S3(S3GdbServer::new(s3.machine_mut()).state)
                } else {
                    let fpu = matches!(
                        self.target,
                        Some(
                            TargetPreset::Stm32f429zi
                                | TargetPreset::Stm32u585ci
                                | TargetPreset::Stm32h563zi
                        )
                    );
                    GdbState::Arm(GdbServer::new(self.rt()?, fpu).state)
                });
                self.canvas_state = SessionState::Paused;
            }
            return if let Some(active) = &self.s3 {
                Ok(obj([
                    (
                        "target",
                        s(self.s3_pack.as_ref().map_or("esp32s3", |p| &p.id)),
                    ),
                    ("gdb_attached", V::Bool(self.gdb.is_some())),
                    ("cursor", active.cursor()),
                ]))
            } else {
                self.state()
            };
        }
        if op == "inspect" && matches!(string(q, "kind")?, "memory" | "flash_map") {
            if self.running() {
                return Err("GDB controls execution".into());
            }
            if string(q, "kind")? == "flash_map" {
                return self.inspect_flash_map(q);
            }
            return self.inspect_memory(q);
        }
        if self.is_s3()
            && self.running()
            && matches!(
                op,
                "continue" | "step" | "until_retired" | "checkpoint_restore"
            )
        {
            return Err("GDB controls execution".into());
        }
        if let Some(active) = &mut self.s3 {
            if matches!(op, "step" | "continue") && opt_num(q, "cycles", 0)? > MAX_S3_SLICE_CYCLES {
                return Err(format!("maximum {} cycles per slice", MAX_S3_SLICE_CYCLES).into());
            }
            if op == "input" {
                let kind = string(q, "kind")?;
                let input = match kind {
                    "part_input" => custom_input(q)?,
                    "press" => PartInput::Press(flag(q, "value", true)?),
                    "switch" => PartInput::SetSwitch(flag(q, "value", true)?),
                    "toggle_switch" => PartInput::ToggleSwitch,
                    _ => return Err("unsupported S3 part input".into()),
                };
                active
                    .machine_mut()
                    .circuit_input(string(q, "part")?, input)?;
                return Ok(active.cursor());
            }
            let method = match op {
                "describe" => "session.describe",
                "state" => "session.status",
                "cores" => "debug.cores",
                "read_regs" => "debug.read_regs",
                "write_regs" => "debug.write_regs",
                "step" => "debug.step",
                "continue" => "debug.continue",
                "breakpoints" => "debug.breakpoints",
                "peek" => "debug.peek",
                "diagnostic" => "debug.diagnostic",
                "pause" => "run.pause",
                "checkpoint_save" => "snapshot.save",
                "checkpoint_restore" => "snapshot.restore",
                "input.eth_rx" | "observe.eth_tx" => op,
                "input_usb_otg_device" => "input.usb_otg_device",
                "usb_otg_state" => "observe.usb_otg",
                "input_sdmmc_card" => "input.sdmmc_card",
                "sdmmc_state" => "observe.sdmmc",
                "input_usb_serial_attach" => "input.usb_serial_attach",
                "input_usb_serial_rx" => "input.usb_serial_rx",
                "input_usb_serial_ctrl" => "input.usb_serial_ctrl",
                "usb_serial_state" => "observe.usb_serial",
                "usb_serial_tx" => "observe.usb_serial_tx",
                "touch_state" => "observe.touch",
                "input_touch_pad" => "input.touch_pad",
                "input_adc_mv" => "input.adc_mv",
                "input_die_mc" => "input.die_mc",
                "input_pad" => "input.pad",
                "watch_pads" => "observe.watch_pads",
                "pad_level" => "observe.pad",
                "parts" => "observe.parts",
                "outputs" => "observe.outputs",
                "machine" => "observe.machine",
                "order" => "debug.order",
                "until_retired" => "run.until_retired",
                _ => return Err(format!("unsupported esp32s3 operation: {op}").into()),
            };
            let payload;
            let q = if method.contains(".usb_serial")
                || matches!(
                    method,
                    "input.usb_otg_device"
                        | "observe.usb_otg"
                        | "input.sdmmc_card"
                        | "observe.sdmmc"
                        | "input.touch_pad"
                        | "observe.touch"
                ) {
                let mut fields = q
                    .as_object()
                    .ok_or("expected USB operation object")?
                    .clone();
                fields.remove("op");
                payload = V::Object(fields);
                &payload
            } else {
                q
            };
            let mut resp =
                active.request(method, q, self.session.generation(), &Default::default())?;
            if matches!(op, "state" | "describe") {
                if let (Some(p), V::Object(m)) = (&self.s3_pack, &mut resp) {
                    m.insert("target".into(), s(&p.id));
                    m.insert("family".into(), s("esp32s3"));
                    m.insert("board".into(), self.board.clone());
                }
            }
            return Ok(resp);
        }
        match op {
            "step_slice" => self.step(q, false),
            "step_inst" => self.step(q, true),
            "state" => self.state(),
            "pause" => {
                if self.running() {
                    self.interrupt()?;
                }
                self.canvas_state = SessionState::Paused;
                self.state()
            }
            "resume" => {
                self.canvas_state = SessionState::Running;
                self.state()
            }
            "reset" => {
                self.reset()?;
                self.state()
            }
            "input" => self.input(q),
            "inspect" => self.inspect(q),
            "breakpoint" => self.breakpoint(q),
            "transcript_export" => Ok(obj([
                ("part_modules", self.module_digests(&self.board)?),
                ("format_version", n(1)),
                (
                    "recipe_sha256",
                    self.active_pack
                        .as_ref()
                        .map_or(V::Null, |p| s(&p.recipe_sha256)),
                ),
                ("target", s(self.target_id().ok_or("no target")?)),
                (
                    "firmware_sha256",
                    s(self.session.describe().image_sha256.unwrap()),
                ),
                ("board", self.board.clone()),
                (
                    "inputs",
                    self.session
                        .transcript()
                        .to_json_value()
                        .get("entries")
                        .unwrap()
                        .clone(),
                ),
            ])),
            "transcript_load" => {
                let v = q.get("bundle").unwrap_or(q);
                if opt_num(v, "format_version", 0)? != 1 {
                    return Err("unsupported transcript format_version".into());
                }
                if !flag(q, "force", false)? {
                    if self.active_pack.as_ref().map(|p| p.recipe_sha256.as_str())
                        != v.get("recipe_sha256").and_then(V::as_str)
                    {
                        return Err("transcript recipe mismatch".into());
                    }
                    let digests =
                        self.module_digests(v.get("board").ok_or("transcript missing board")?)?;
                    if v.get("part_modules").cloned().unwrap_or_else(|| obj([])) != digests {
                        return Err("transcript part module mismatch".into());
                    }
                    if Some(string(v, "target")?) != self.target_id() {
                        return Err("transcript target mismatch".into());
                    }
                    if Some(string(v, "firmware_sha256")?)
                        != self.session.describe().image_sha256.as_deref()
                    {
                        return Err("transcript firmware_sha256 mismatch".into());
                    }
                }
                let tr = InputTranscript::from_json_value(&obj([(
                    "entries",
                    v.get("inputs").ok_or("missing inputs")?.clone(),
                )]))?;
                let circuit = v.get("board").ok_or("transcript missing board")?;
                if circuit == &self.board {
                    // V1 recordings always start from the original firmware image.
                    self.session.restart_with_flash(None, None)?;
                    self.fresh()?;
                } else {
                    let reference = items(circuit, "parts")?
                        .iter()
                        .any(|p| p.get("locked") == Some(&V::Bool(true)));
                    let (board, json) = board::merge(
                        &self.part_plugins,
                        self.target.ok_or("no firmware loaded")?,
                        self.active_pack.as_deref(),
                        &obj([
                            ("board", circuit.clone()),
                            ("use_reference_board", V::Bool(reference)),
                        ]),
                    )?;
                    let mut cfg = self
                        .session
                        .load_config()
                        .ok_or("no firmware loaded")?
                        .clone();
                    cfg.board = Some(board);
                    self.session.load(cfg)?;
                    self.board = json;
                    self.fresh()?;
                }
                self.session.load_transcript(None, &tr)?;
                // Already timestamped, including historical same-position bursts.
                // Use the same machine deadline queue as live framed input. Keep
                // cross-source order by arming the complete mixed recording.
                if tr
                    .entries
                    .iter()
                    .any(|e| matches!(e.event, InputEvent::UsartByte { .. }))
                {
                    self.session.arm_external_inputs()?;
                }
                self.state()
            }
            op => Err(format!("unknown operation: {op}").into()),
        }
    }
}

#[cfg(test)]
mod pack_tests {
    use super::*;
    #[test]
    fn register_describe_load_debug_unregister() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut kernel = Kernel {
            session: Session::new(root.join("tools/ghidra-patched/Ghidra/Processors")),
            ..Default::default()
        };
        let mut call = |op: &str, fields: Vec<(&str, V)>| {
            let mut m = fields
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v))
                .collect::<BTreeMap<_, _>>();
            m.insert("op".into(), s(op));
            kernel.call(&V::Object(m)).unwrap()
        };
        let target = "stm32f407vg";
        let reg = call(
            "register_chip",
            vec![(
                "toml",
                s(include_str!(
                    "../../../examples/chips/stm32f407vg.chip.toml"
                )),
            )],
        );
        let desc = call("describe", vec![]);
        let b = items(&desc, "boards").unwrap().last().unwrap();
        assert_eq!(Some(b), reg.get("board"));
        assert_eq!(b.get("dynamic"), Some(&V::Bool(true)));
        let pins = items(b, "pins").unwrap();
        assert_eq!(pins.len(), 80);
        assert_eq!(string(&pins[79], "label").unwrap(), "PE15");
        assert_eq!(
            call("validate_board", vec![("target", s(target))]).get("ok"),
            Some(&V::Bool(true))
        );
        assert_eq!(
            string(
                &call(
                    "load",
                    vec![
                        ("target", s(target)),
                        (
                            "firmware_path",
                            s(root
                                .join("tests/firmware/tb_chip/discovery.thumb")
                                .to_str()
                                .unwrap())
                        )
                    ]
                ),
                "target"
            )
            .unwrap(),
            target
        );
        let run = call("step_slice", vec![("instructions", n(20000))]);
        assert_eq!(
            string(&items(&run, "uart_tx").unwrap()[0], "text").unwrap(),
            "F407OK\n"
        );
        call("state", vec![]);
        call("gdb_attach", vec![]);
        assert_eq!(
            kernel
                .with_gdb(|g| g.handle_packet("m10000000,4"), |_| None)
                .unwrap()
                .as_deref(),
            Some("13640710")
        );
        let reply = kernel
            .call(&obj([("op", s("unregister_chip")), ("id", s(target))]))
            .unwrap();
        assert_eq!(reply.get("ok"), Some(&V::Bool(true)));
        assert!(kernel.chips.is_empty());
    }
    #[test]
    fn module_carrier_and_real_xtensa_image() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut kernel = Kernel {
            session: Session::new(root.join("tools/ghidra-patched/Ghidra/Processors")),
            ..Default::default()
        };
        let target = "esp32s3-wroom-n16r8";
        for (src, count, flash, ram) in [
            (
                include_str!("../../../examples/chips/esp32s3-wroom-n16r8.chip.toml"),
                33,
                16,
                8,
            ),
            (
                include_str!("../../../examples/chips/esp32s3-wroom-n8r2.chip.toml"),
                38,
                8,
                2,
            ),
        ] {
            let r = kernel
                .call(&obj([("op", s("register_chip")), ("toml", s(src))]))
                .unwrap();
            let b = r.get("board").unwrap();
            assert_eq!(items(b, "pins").unwrap().len(), count);
            assert_eq!(b.get("flash_size"), Some(&n(flash << 20)));
            assert_eq!(b.get("psram_size"), Some(&n(ram << 20)));
            assert_eq!(b.get("family"), Some(&s("esp32s3")));
            assert_eq!(b.get("dynamic"), Some(&V::Bool(true)));
            assert!(items(
                &kernel.call(&obj([("op", s("describe"))])).unwrap(),
                "boards"
            )
            .unwrap()
            .contains(b));
        }
        let r = kernel
            .call(&obj([
                ("op", s("import_board")),
                (
                    "toml",
                    s(include_str!(
                        "../../../examples/boards/esp32s3-devkitc1-n16r8.board.toml"
                    )),
                ),
            ]))
            .unwrap();
        let b = r.get("board").unwrap();
        assert_eq!(
            kernel
                .call(&obj([
                    ("op", s("validate_board")),
                    ("target", s(target)),
                    ("board", b.clone())
                ]))
                .unwrap()
                .get("ok"),
            Some(&V::Bool(true))
        );
        let load = kernel
            .call(&obj([
                ("op", s("load")),
                ("target", s(target)),
                ("boot_mode", s("ram_elf")),
                ("board", b.clone()),
                ("openeth", V::Bool(true)),
                (
                    "elf",
                    obj([(
                        "path",
                        s(root
                            .join("examples/esp32s3-ram-heartbeat/esp32s3-ram-heartbeat.elf")
                            .to_str()
                            .unwrap()),
                    )]),
                ),
            ]))
            .unwrap();
        assert_eq!(load.get("target"), Some(&s(target)));
        assert_eq!(load.get("board"), Some(b));
        kernel
            .call(&obj([("op", s("continue")), ("cycles", n(50))]))
            .unwrap();
        assert_eq!(
            kernel
                .call(&obj([("op", s("state"))]))
                .unwrap()
                .get("target"),
            Some(&s(target))
        );
        kernel
            .call(&obj([("op", s("unregister_chip")), ("id", s(target))]))
            .unwrap();
    }
}

#[cfg(test)]
mod part_config_tests {
    use super::*;
    #[test]
    fn catalog_and_validation_share_part_geometry() {
        let mut kernel = Kernel::default();
        let desc = kernel.call(&obj([("op", s("describe"))])).unwrap();
        let catalog = items(&desc, "part_catalog").unwrap();
        let params = |kind| {
            catalog
                .iter()
                .find(|p| p.get("type") == Some(&s(kind)))
                .unwrap()
                .get("params")
                .unwrap()
        };
        for (kind, key, label, max) in [
            ("ws2812", "cols", "Matrix columns", 256),
            ("st7789", "width", "Panel width", 320),
        ] {
            let field = params(kind).get(key).unwrap();
            assert_eq!(field.get("label"), Some(&s(label)));
            assert_eq!(field.get("group"), Some(&s("Layout")));
            assert_eq!(field.get("max"), Some(&n(max)));
            assert!(string(field, "description").is_ok());
        }
        assert_eq!(
            items(params("ws2812").get("color_order").unwrap(), "options").unwrap(),
            &["grb", "rgb", "bgr", "brg"].map(s)
        );
        for (kind, config, ok) in [
            (
                "ws2812",
                obj([
                    ("count", n(16)),
                    ("cols", n(4)),
                    ("row_offset", n(1)),
                    ("serpentine", V::Bool(true)),
                    ("color_order", s("rgb")),
                ]),
                true,
            ),
            ("ws2812", obj([("color_order", s("invalid"))]), false),
            (
                "st7789",
                obj([
                    ("width", n(240)),
                    ("height", n(135)),
                    ("col_offset", n(40)),
                    ("row_offset", n(53)),
                    ("ips", V::Bool(true)),
                ]),
                true,
            ),
            ("st7789", obj([("row_offset", n(300))]), false),
        ] {
            let board = obj([(
                "parts",
                array([obj([
                    ("id", s("part")),
                    ("type", s(kind)),
                    ("params", config.clone()),
                ])]),
            )]);
            let result = kernel
                .call(&obj([
                    ("op", s("validate_board")),
                    ("target", s("esp32s3")),
                    ("board", board),
                ]))
                .unwrap();
            assert_eq!(result.get("ok"), Some(&V::Bool(ok)));
            if ok {
                let serialized = items(result.get("merged_board").unwrap(), "parts").unwrap()[0]
                    .get("params")
                    .unwrap();
                for (key, value) in config.as_object().unwrap() {
                    assert_eq!(serialized.get(key), Some(value));
                }
                assert_eq!(
                    serialized.as_object().unwrap().len(),
                    params(kind).as_object().unwrap().len()
                );
            }
        }
    }
}

#[cfg(test)]
mod community_parts {
    use super::*;
    #[test]
    fn registration_catalog_board_and_removal() {
        let schema = include_str!("../../../examples/extensions-pulse-counter/plugin/schema.inc")
            .lines()
            .map(|line| {
                sim_probe::adapters::json::parse_json(line)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect::<String>();
        let descriptor = obj([
            ("abi", n(1)),
            ("id", s("pulse_counter")),
            ("state_version", n(1)),
            (
                "ports",
                array([obj([
                    ("name", s("IN")),
                    ("direction", n(1)),
                    ("kind", n(1)),
                ])]),
            ),
            ("params_schema_json", s(schema)),
        ]);
        let mut k = Kernel::default();
        let r = k
            .call(&obj([
                ("op", s("register_part_plugin")),
                ("plugin_handle", n(7)),
                ("descriptor_json", s(descriptor.to_json_string())),
            ]))
            .unwrap();
        let part = r.get("part").unwrap();
        assert_eq!(part.get("display_name"), Some(&s("Pulse Counter")));
        assert_eq!(part.get("widget"), Some(&s("telemetry")));
        assert_eq!(part.get("dynamic"), Some(&V::Bool(true)));
        assert_eq!(items(part, "presets").unwrap().len(), 3);
        assert_eq!(items(part, "controls").unwrap().len(), 2);
        let describe = k.call(&obj([("op", s("describe"))])).unwrap();
        assert!(items(&describe, "part_catalog").unwrap().contains(part));
        let board = obj([
            (
                "parts",
                array([obj([("id", s("meter")), ("type", s("pulse_counter"))])]),
            ),
            (
                "nets",
                array([obj([("pins", array([s("gpioa.0"), s("meter.IN")]))])]),
            ),
        ]);
        let validate = obj([
            ("op", s("validate_board")),
            ("target", s("stm32f429zi")),
            ("board", board),
        ]);
        assert_eq!(k.call(&validate).unwrap().get("ok"), Some(&V::Bool(true)));
        k.call(&obj([
            ("op", s("unregister_part_plugin")),
            ("id", s("pulse_counter")),
        ]))
        .unwrap();
        assert_eq!(k.call(&validate).unwrap().get("ok"), Some(&V::Bool(false)));
    }
    #[test]
    fn expanded_arm_slice_ceilings_and_guard() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut kernel = Kernel {
            session: Session::new(root.join("tools/ghidra-patched/Ghidra/Processors")),
            ..Default::default()
        };
        kernel
            .call(&obj([
                ("op", s("register_chip")),
                (
                    "toml",
                    s(include_str!(
                        "../../../examples/chips/stm32f407vg.chip.toml"
                    )),
                ),
            ]))
            .unwrap();
        kernel
            .call(&obj([
                ("op", s("load")),
                ("target", s("stm32f407vg")),
                (
                    "firmware_path",
                    s(root
                        .join("tests/firmware/tb_chip/discovery.thumb")
                        .to_str()
                        .unwrap()),
                ),
            ]))
            .unwrap();
        let ok = kernel
            .call(&obj([
                ("op", s("step_slice")),
                ("instructions", n(100_000)),
                ("positions", n(5_000_000)),
                ("events", n(500_000)),
            ]))
            .unwrap();
        assert_eq!(
            string(&items(&ok, "uart_tx").unwrap()[0], "text").unwrap(),
            "F407OK\n"
        );
        kernel.call(&obj([("op", s("resume"))])).unwrap();
        let err = kernel
            .call(&obj([
                ("op", s("step_slice")),
                ("instructions", n(MAX_ARM_SLICE_INSTRUCTIONS + 1)),
            ]))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("maximum 1000000 instructions per slice"),
            "{err}"
        );
    }
    #[test]
    fn arm_spin_ff_enabled_by_default_and_matches_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        // Minimal Cortex-M vector table + `movs r1, #0; b .` at 0x0800_0100.
        let mut bin = vec![0u8; 0x104];
        bin[0..4].copy_from_slice(&0x2001_0000u32.to_le_bytes());
        bin[4..8].copy_from_slice(&0x0800_0101u32.to_le_bytes());
        bin[0x100..0x102].copy_from_slice(&0x2100u16.to_le_bytes()); // movs r1, #0
        bin[0x102..0x104].copy_from_slice(&0xe7feu16.to_le_bytes()); // b .
        let fw_path =
            std::env::temp_dir().join(format!("tb-wasm-spin-ff-{}.bin", std::process::id()));
        std::fs::write(&fw_path, &bin).unwrap();
        let run = |spin_ff: Option<bool>| {
            let mut kernel = Kernel {
                session: Session::new(root.join("tools/ghidra-patched/Ghidra/Processors")),
                ..Default::default()
            };
            let mut req = vec![
                ("op", s("load")),
                ("target", s("stm32f429zi")),
                ("firmware_path", s(fw_path.to_str().unwrap())),
            ];
            if let Some(flag) = spin_ff {
                req.push(("spin_ff", V::Bool(flag)));
            }
            kernel.call(&obj(req)).unwrap();
            let rep = kernel
                .call(&obj([
                    ("op", s("step_slice")),
                    ("instructions", n(500_000)),
                    ("positions", n(500_000)),
                    ("events", n(50_000)),
                ]))
                .unwrap();
            let rt = kernel.rt().unwrap();
            (
                rep.get("executed").cloned(),
                rep.get("position").cloned(),
                rt.pc(),
                rt.spin_ff_enabled(),
                rt.spin_metrics().markers,
            )
        };
        let oracle = run(Some(false));
        let default_fast = run(None);
        let _ = std::fs::remove_file(&fw_path);
        assert!(!oracle.3);
        assert_eq!(oracle.4, 0);
        assert!(default_fast.3);
        assert!(
            default_fast.4 > 495_000,
            "expected WASI default spin_ff to skip >495k instructions, got {}",
            default_fast.4
        );
        assert_eq!(oracle.0, default_fast.0);
        assert_eq!(oracle.1, default_fast.1);
        assert_eq!(oracle.2, default_fast.2);
    }
    #[test]
    fn mpu9250_six_axis_part_input_and_imu3d_widget_schema() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut kernel = Kernel {
            session: Session::new(root.join("tools/ghidra-patched/Ghidra/Processors")),
            ..Default::default()
        };
        let desc = kernel.call(&obj([("op", s("describe"))])).unwrap();
        let imu_schema = items(&desc, "part_catalog")
            .unwrap()
            .iter()
            .find(|p| p.get("type").and_then(V::as_str) == Some("mpu9250"))
            .expect("mpu9250 in part_catalog");
        assert_eq!(imu_schema.get("widget"), Some(&s("imu3d")));
        let mut bin = vec![0u8; 0x104];
        bin[0..4].copy_from_slice(&0x2001_0000u32.to_le_bytes());
        bin[4..8].copy_from_slice(&0x0800_0101u32.to_le_bytes());
        bin[0x100..0x102].copy_from_slice(&0xe7feu16.to_le_bytes());
        let fw_path = std::env::temp_dir().join(format!("tb-wasm-imu-{}.bin", std::process::id()));
        std::fs::write(&fw_path, &bin).unwrap();
        kernel
            .call(&obj([
                ("op", s("load")),
                ("target", s("stm32f429zi")),
                ("firmware_path", s(fw_path.to_str().unwrap())),
                (
                    "board",
                    obj([(
                        "parts",
                        array([obj([("id", s("imu1")), ("type", s("mpu9250"))])]),
                    )]),
                ),
            ]))
            .unwrap();
        let _ = std::fs::remove_file(&fw_path);
        kernel
            .call(&obj([
                ("op", s("input")),
                ("kind", s("part_input")),
                ("part", s("imu1")),
                ("key", s("imu")),
                ("value", s("-500,250,866,10000,-20000,50000")),
            ]))
            .unwrap();
        let st = kernel
            .call(&obj([
                ("op", s("step_slice")),
                ("instructions", n(100)),
                ("positions", n(100)),
                ("events", n(4096)),
            ]))
            .unwrap();
        let view = st
            .get("parts")
            .unwrap()
            .get("imu1")
            .unwrap()
            .get("view")
            .unwrap();
        assert_eq!(view.get("ax_mg").and_then(V::as_i64), Some(-500));
        assert_eq!(view.get("ay_mg").and_then(V::as_i64), Some(250));
        assert_eq!(view.get("az_mg").and_then(V::as_u64), Some(866));
        assert_eq!(view.get("gx_mdps").and_then(V::as_u64), Some(10000));
        assert_eq!(view.get("gy_mdps").and_then(V::as_i64), Some(-20000));
        assert_eq!(view.get("gz_mdps").and_then(V::as_u64), Some(50000));
    }
}

#[cfg(all(feature = "native-host", not(target_arch = "wasm32")))]
mod part_vm;
