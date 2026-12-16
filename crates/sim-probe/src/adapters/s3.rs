//! Shared JSON contract for the LX7 machine. Each adapter owns its session.
mod p1;
mod sdmmc;
mod usb;
mod usb_otg;
use crate::{
    adapters::json::{decode_base64, obj, sha256_hex, JsonValue as V},
    chip::{esp32s3::*, Target},
    native::NativeSession,
    runtime::CancellationToken,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    path::Path,
    rc::Rc,
};
fn num(v: u64) -> V {
    V::Uint(v)
}
fn string(s: impl Into<String>) -> V {
    V::String(s.into())
}
fn number(p: &V, k: &str) -> Result<u64, String> {
    p.get(k)
        .and_then(V::as_u64)
        .ok_or_else(|| format!("expected unsigned integer: {k}"))
}
fn word(p: &V, k: &str) -> Result<u32, String> {
    number(p, k)?
        .try_into()
        .map_err(|_| format!("{k} exceeds 32 bits"))
}
fn core(p: &V) -> Result<usize, String> {
    let i = number(p, "core_id")?;
    if i > 1 {
        Err("invalid core_id".into())
    } else {
        Ok(i as usize)
    }
}
fn medium(p: &V, k: &str) -> Result<Vec<u8>, String> {
    let m = p
        .get(k)
        .and_then(V::as_object)
        .ok_or_else(|| format!("missing {k} medium"))?;
    if m.len() != 1 {
        return Err(format!("{k} requires exactly one path or base64"));
    }
    let max: usize = match k {
        "rom" => 384 * 1024,
        "flash" => 16 << 20,
        _ => 64 << 20,
    };
    let bytes = if let Some(path) = m.get("path").and_then(V::as_str) {
        use std::io::Read;
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(max as u64 + 1).read_to_end(&mut bytes))
            .map_err(|e| format!("{k}: {e}"))?;
        bytes
    } else if let Some(b) = m.get("base64").and_then(V::as_str) {
        if b.len() > 4 * max.div_ceil(3) {
            return Err(format!("{k} exceeds media size limit"));
        }
        decode_base64(b)?
    } else {
        return Err(format!("invalid {k} medium"));
    };
    if bytes.len() > max {
        return Err(format!("{k} exceeds media size limit"));
    }
    Ok(bytes)
}
fn efuse_keys(v: &V) -> Result<Vec<EfuseKey>, String> {
    let error = "invalid eFuse key provisioning";
    let entries = v.as_array().filter(|v| v.len() <= 6).ok_or(error)?;
    entries
        .iter()
        .map(|v| {
            if v.as_object().is_none_or(|o| o.len() != 4) {
                return Err(error.into());
            }
            let field = |name| {
                v.get(name)
                    .and_then(V::as_u64)
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or(error)
            };
            let hex = v
                .get("key_hex")
                .and_then(V::as_str)
                .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
                .ok_or(error)?;
            let mut key = [0; 32];
            for (i, b) in key.iter_mut().enumerate() {
                *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| error)?;
            }
            Ok(EfuseKey {
                slot: field("slot")?,
                purpose: field("purpose")?,
                read_disable: v.get("read_disable").and_then(V::as_bool).ok_or(error)?,
                key,
            })
        })
        .collect()
}
fn cursor(c: Cursor) -> V {
    obj([
        ("quanta", num(c.quanta)),
        ("cycle", num(c.cycle)),
        ("phase", string(format!("{:?}", c.phase))),
        ("sequence", num(c.sequence)),
        ("next_core", c.next_core.map_or(V::Null, |i| num(i as u64))),
    ])
}
fn view(c: CoreView) -> V {
    obj([
        ("core_id", num(c.core_id as u64)),
        ("pc", num(c.pc.into())),
        ("cursor", cursor(c.cursor)),
        ("state", string(format!("{:?}", c.state))),
    ])
}
fn diagnostic(d: Diagnostic) -> V {
    obj([
        ("core_id", num(d.core_id as u64)),
        ("pc", num(d.pc.into())),
        ("quanta", num(d.quanta)),
        ("cycle", num(d.cycle)),
        ("phase", string(format!("{:?}", d.phase))),
        ("sequence", num(d.sequence)),
        (
            "access",
            d.access.map_or(V::Null, |v| string(format!("{v:?}"))),
        ),
        ("addr", d.addr.map_or(V::Null, |v| num(v.into()))),
        ("width", d.width.map_or(V::Null, |v| num(v as u64))),
        (
            "cause",
            match d.cause {
                Cause::GuestVector(n) => obj([("guest_vector", num(n.into()))]),
                Cause::WindowVector(pc) => obj([("window_vector", num(pc.into()))]),
                Cause::UnmappedMemory => string("unmapped_memory"),
                Cause::Peripheral(reason) => obj([("peripheral", string(reason))]),
                Cause::UnimplementedMmio => string("unimplemented_mmio"),
                Cause::UnimplementedPie { mnemonic, bytes } => obj([
                    ("unimplemented_pie", string(mnemonic)),
                    (
                        "bytes",
                        V::Array(bytes.into_iter().map(|b| num(b.into())).collect()),
                    ),
                ]),
                Cause::UnimplementedInstruction => string("unimplemented_instruction"),
            },
        ),
    ])
}
fn report(r: StepReport) -> V {
    let stop = match r.stop {
        DebugStop::Breakpoint { core_id, pc } => obj([
            ("reason", string("breakpoint")),
            ("core_id", num(core_id as u64)),
            ("pc", num(pc.into())),
        ]),
        DebugStop::Diagnostic(d) => obj([
            ("reason", string("diagnostic")),
            ("diagnostic", diagnostic(d)),
        ]),
        DebugStop::Blocked(s) => obj([
            ("reason", string("blocked")),
            ("state", string(format!("{s:?}"))),
        ]),
        s => obj([("reason", string(format!("{s:?}").to_lowercase()))]),
    };
    obj([
        ("before", cursor(r.before)),
        ("after", cursor(r.after)),
        ("retired", V::Array(r.retired.map(num).into())),
        ("stop", stop),
    ])
}
pub struct S3Session {
    module: Option<(String, usize, PsramProfile)>,
    output: Rc<RefCell<Output>>,
    pins: Vec<usize>,
    m: Box<RamMachine>,
    snapshots: BTreeMap<String, (Checkpoint, Output, Vec<usize>)>,
}
impl S3Session {
    pub fn start_signals(&mut self, names: &[&str], uart: bool) -> Result<(), String> {
        if self.output.borrow().probe.is_some() || !self.pins.is_empty() {
            return Err("pad watcher already active".into());
        }
        let mut pins = Vec::new();
        let mut levels = Vec::new();
        for &name in names {
            let pin = name
                .strip_prefix("gpio.")
                .and_then(|s| s.parse::<usize>().ok())
                .filter(|&n| n < 49 && name == format!("gpio.{n}"))
                .ok_or("expected gpio.N pad")?;
            levels.push(self.m.pad_level(pin).ok_or("invalid pad")?);
            pins.push(pin);
        }
        let mut probe = crate::signals::Probe::new(
            pins.iter()
                .zip(names)
                .map(|(&pin, &name)| (pin, name.to_owned()))
                .collect(),
            uart,
        );
        let c = self.m.cursor();
        for (name, level) in names.iter().zip(levels) {
            probe.push(
                c.cycle,
                c.quanta as f64 / 480_000_000.0,
                name,
                crate::signals::Value::Pin(level),
            );
        }
        self.m.watch_pads(&pins)?;
        self.output.borrow_mut().probe = Some(probe);
        Ok(())
    }
    pub fn drain_signals(&mut self) -> Option<crate::signals::Batch> {
        self.output.borrow_mut().probe.as_mut().map(|p| p.drain())
    }
    pub fn stop_signals(&mut self) -> Result<(), String> {
        if self.output.borrow_mut().probe.take().is_some() {
            self.m.watch_pads(&self.pins)?;
        }
        Ok(())
    }
    pub fn machine(&self) -> &RamMachine {
        &self.m
    }
    pub fn machine_mut(&mut self) -> &mut RamMachine {
        &mut self.m
    }
    pub fn mount_board(&mut self, b: &crate::board::BoardConfig) -> Result<(), String> {
        self.m.mount_circuit(b)
    }
    pub fn cursor(&self) -> V {
        cursor(self.m.cursor())
    }
    pub fn load(processors: &Path, p: &V) -> Result<Self, String> {
        Self::load_module(processors, p, None)
    }
    pub fn load_module(
        processors: &Path,
        p: &V,
        pack: Option<&crate::chip::Esp32S3Pack>,
    ) -> Result<Self, String> {
        let fields = p.as_object().ok_or("expected load parameters")?;
        let mode = p
            .get("boot_mode")
            .and_then(V::as_str)
            .ok_or("missing S3 boot_mode")?;
        let allowed: &[&str] = match mode {
            "ram_elf" | "ram_download" => &["target", "boot_mode", "elf", "fast"],
            "flash_boot" => &[
                "target",
                "boot_mode",
                "rom",
                "flash",
                "flash_profile",
                "psram_profile",
                "fast",
            ],
            _ => return Err("unknown S3 boot_mode".into()),
        };
        if let Some(k) = fields.keys().find(|k| {
            !allowed.contains(&k.as_str())
                && !matches!(
                    k.as_str(),
                    "board"
                        | "wiring"
                        | "sdmmc_wiring"
                        | "efuse_keys"
                        | "execution_mode"
                        | "strict_spi"
                        | "strict_pins"
                        | "openeth"
                        | "openeth_mac"
                )
        }) {
            return Err(format!("invalid {mode} field: {k}"));
        }
        let fast = match p.get("fast") {
            None => false,
            Some(v) => v.as_bool().ok_or("fast must be a boolean")?,
        };
        let execution_mode = match p.get("execution_mode").map(V::as_str) {
            None if fast => ExecutionMode::Fast,
            None => pack.and_then(|p| p.execution_mode).unwrap_or_default(),
            Some(v) => v
                .and_then(ExecutionMode::parse)
                .ok_or("unknown S3 execution_mode")?,
        };
        let wiring = p1::wiring(p)?;
        let mut m = Box::new(if mode == "ram_elf" {
            RamMachine::load(processors, &medium(p, "elf")?)?
        } else if mode == "ram_download" {
            RamMachine::load_download(processors, &medium(p, "elf")?)?
        } else {
            let profile = NorProfile::parse(
                p.get("flash_profile")
                    .map(|v| v.as_str().unwrap_or(""))
                    .unwrap_or_else(|| pack.map_or("dev-nor-ro", |p| p.flash_profile.name())),
            )
            .ok_or("unknown flash_profile")?;
            let psram = PsramProfile::parse(
                p.get("psram_profile")
                    .map(|v| v.as_str().unwrap_or(""))
                    .unwrap_or_else(|| pack.map_or("none", |p| p.psram_profile.name())),
            )
            .ok_or("unknown psram_profile")?;
            NativeSession::flash_machine(
                processors,
                &medium(p, "rom")?,
                if let Some(pack) = pack {
                    pack.pad_flash(medium(p, "flash")?)?
                } else {
                    medium(p, "flash")?
                },
                profile,
                psram,
            )?
        });
        if let Some(keys) = p.get("efuse_keys") {
            m = Box::new(m.with_efuse_keys(efuse_keys(keys)?)?);
        }
        if sdmmc::wiring(p)? {
            if wiring.is_some() {
                return Err("incompatible board wiring".into());
            }
            m = Box::new(m.with_sdmmc_wiring(2)?);
        }
        m.set_execution_mode(execution_mode);
        let strict_spi = p
            .get("strict_spi")
            .or_else(|| p.get("strict_pins"))
            .and_then(V::as_bool)
            .unwrap_or(false);
        if strict_spi {
            m.set_fast_spi(false);
        }
        if let Some(w) = wiring {
            m = Box::new(match w {
                p1::Wiring::P1(w) => m.with_p1_board(w)?,
                p1::Wiring::P7(w) => m.with_p7_board(w)?,
            });
        }
        if p.get("openeth")
            .map(|v| v.as_bool().ok_or("openeth requires boolean"))
            .transpose()?
            .unwrap_or_else(|| pack.is_some_and(|p| p.openeth))
        {
            let mac = p
                .get("openeth_mac")
                .map(|v| v.as_str().ok_or("invalid openeth_mac"))
                .transpose()?
                .or_else(|| pack.and_then(|p| p.openeth_mac.as_deref()))
                .map(crate::chip::pack::parse_mac)
                .transpose()?
                .unwrap_or([2, 0x53, 0x33, 0, 0, 1]);
            m.enable_openeth(mac)?;
        } else if p.get("openeth_mac").is_some() {
            return Err("openeth_mac requires openeth".into());
        }
        let output = Rc::new(RefCell::new(Output::default()));
        let log = output.clone();
        m.observe_transitions(move |c, e| log.borrow_mut().push(c, e));
        if let Some(p) = pack {
            m.bind_module(p);
        }
        let module = pack.map(|p| {
            (
                p.id.clone(),
                p.flash_size,
                if mode != "flash_boot" {
                    p.psram_profile
                } else {
                    PsramProfile::parse(m.identity().psram_profile).unwrap_or_default()
                },
            )
        });
        Ok(Self {
            module,
            output,
            pins: vec![],
            m,
            snapshots: Default::default(),
        })
    }
    pub fn inherit_checkpoints(&mut self, old: Self) {
        self.snapshots = old.snapshots;
    }
    fn media_fields(m: &RamMachine) -> [(&'static str, V); 18] {
        let id = m.identity();
        let state = m.nor_state();
        let ram = m.psram_state();
        [
            ("psram_profile", string(id.psram_profile)),
            ("psram_capacity", num(id.psram_capacity as u64)),
            ("psram_qpi", V::Bool(ram.as_ref().is_some_and(|r| r.qpi))),
            (
                "psram_delta_pages",
                num(ram.as_ref().map_or(0, |r| r.pages as u64)),
            ),
            (
                "psram_delta_sha256",
                ram.as_ref().map_or(V::Null, |r| string(&r.physical)),
            ),
            (
                "psram_cache_lines",
                num(ram.as_ref().map_or(0, |r| r.lines as u64)),
            ),
            (
                "psram_dirty_lines",
                num(ram.as_ref().map_or(0, |r| r.dirty as u64)),
            ),
            (
                "psram_cache_sha256",
                ram.map_or(V::Null, |r| string(r.cache)),
            ),
            ("flash_profile", id.nor_profile.map_or(V::Null, string)),
            ("nor_capacity", num(id.nor_length.unwrap_or(0) as u64)),
            (
                "flash_writable",
                V::Bool(id.nor_profile == Some("dev-nor-rw")),
            ),
            ("nor_sha256", id.flash.map_or(V::Null, string)),
            (
                "nor_wip",
                state
                    .as_ref()
                    .map_or(V::Null, |n| V::Bool(n.deadline.is_some())),
            ),
            (
                "nor_deadline_q",
                state.as_ref().and_then(|n| n.deadline).map_or(V::Null, num),
            ),
            (
                "nor_delta_pages",
                state.as_ref().map_or(V::Null, |n| num(n.pages as u64)),
            ),
            (
                "nor_generation",
                state.as_ref().map_or(V::Null, |n| num(n.generation)),
            ),
            (
                "nor_power_loss_interrupted",
                state.as_ref().map_or(V::Null, |n| V::Bool(n.interrupted)),
            ),
            (
                "nor_delta_sha256",
                state.map_or(V::Null, |n| string(n.digest)),
            ),
        ]
    }
    pub fn describe(&self, generation: u64) -> V {
        let id = self.m.identity();
        let mut v = obj([
            ("target", string("esp32s3")),
            ("generation", num(generation)),
            ("openeth", V::Bool(self.m.openeth_enabled())),
            ("execution_mode", string(self.m.execution_mode().name())),
            ("executed", num(self.m.retirement_counts().iter().sum())),
            ("board", string(id.board)),
            ("wiring_sha256", string(id.wiring)),
            ("state", string("paused")),
            ("core_count", num(2)),
            (
                "boot_mode",
                string(match id.boot_mode {
                    BootMode::RamElf => "ram_elf",
                    BootMode::RamDownload => "ram_download",
                    BootMode::FlashBoot => "flash_boot",
                }),
            ),
            ("cursor", self.cursor()),
            ("rom_sha256", id.rom.map_or(V::Null, string)),
            (
                "flash_profiles",
                V::Array(vec![string("dev-nor-ro"), string("dev-nor-rw")]),
            ),
            ("default_psram_profile", string("none")),
            (
                "psram_profiles",
                V::Array(
                    PsramProfile::ALL
                        .into_iter()
                        .map(|p| string(p.name()))
                        .collect(),
                ),
            ),
            (
                "psram_capacities",
                obj(PsramProfile::ALL.map(|p| (p.name(), num(p.capacity() as u64)))),
            ),
            ("default_flash_profile", string("dev-nor-ro")),
            ("elf_sha256", id.ram_image.map_or(V::Null, string)),
            (
                "capabilities",
                obj([
                    ("gdb_rsp", V::Bool(Target::Esp32s3.gdb_rsp())),
                    ("multicore_debug", V::Bool(true)),
                    (
                        "usb_serial",
                        obj([
                            ("max_write", num(4096)),
                            ("max_pending_packets", num(256)),
                            ("capture_packets", num(1024)),
                            ("max_page", num(256)),
                        ]),
                    ),
                ]),
            ),
        ]
        .into_iter()
        .chain(Self::media_fields(&self.m)));
        if let (Some((id, flash, ram)), V::Object(fields)) = (&self.module, &mut v) {
            fields.insert("target".into(), string(id));
            fields.insert("family".into(), string("esp32s3"));
            fields.insert("flash_size".into(), num(*flash as u64));
            fields.insert("psram_size".into(), num(ram.capacity() as u64));
            fields.insert("psram_profile".into(), string(ram.name()));
        }
        v
    }
    pub fn request(
        &mut self,
        method: &str,
        p: &V,
        generation: u64,
        cancel: &CancellationToken,
    ) -> Result<V, String> {
        if let Some(g) = p.get("generation") {
            if g.as_u64() != Some(generation) {
                return Err("stale S3 session generation".into());
            }
        }
        let m = &mut self.m;
        Ok(match method {
            "session.describe" | "session.status" => self.describe(generation),
            "debug.cores" => V::Array(m.cores().map(view).into()),
            "debug.read_regs" | "observe.registers" => {
                let (c, r) = m.read_regs(core(p)?)?;
                obj([
                    ("core", view(c)),
                    (
                        "registers",
                        V::Object(r.into_iter().map(|(k, v)| (k, num(v.into()))).collect()),
                    ),
                ])
            }
            "debug.write_regs" => {
                let regs = p
                    .get("registers")
                    .and_then(V::as_object)
                    .ok_or("missing registers")?;
                let updates = regs
                    .iter()
                    .map(|(k, v)| {
                        Ok((
                            k.as_str(),
                            v.as_u64()
                                .and_then(|v| u32::try_from(v).ok())
                                .ok_or("invalid register value")?,
                        ))
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                m.write_regs(core(p)?, &updates)?;
                view(m.cores()[core(p)?].clone())
            }
            "debug.breakpoints" => {
                let list = p
                    .get("sites")
                    .and_then(V::as_array)
                    .ok_or("missing sites")?;
                let sites = list
                    .iter()
                    .map(|s| Ok((core(s)?, word(s, "pc")?)))
                    .collect::<Result<Vec<_>, String>>()?;
                m.breakpoints(&sites)?;
                num(sites.len() as u64)
            }
            "debug.step" | "debug.continue" => {
                let selected = (method == "debug.step").then(|| core(p)).transpose()?;
                let cycles = if selected.is_some() && p.get("cycles").is_none() {
                    RamMachine::DEFAULT_STEP_CYCLES
                } else {
                    number(p, "cycles")?
                };
                report(m.debug_run(selected, cycles, cancel)?)
            }
            "run.pause" | "run.cancel" => cursor(m.pause()),
            "debug.peek" => {
                let (i, a) = (core(p)?, word(p, "addr")?);
                num(match number(p, "width")? {
                    1 => m.peek::<1>(i, a)?[0].into(),
                    2 => u16::from_le_bytes(m.peek(i, a)?).into(),
                    4 => u32::from_le_bytes(m.peek(i, a)?).into(),
                    _ => return Err("unsupported peek width".into()),
                })
            }
            "debug.diagnostic" => m.diagnostic().map_or(V::Null, diagnostic),
            "observe.parts" => p1::parts(m, p)?,
            "observe.machine" => {
                let ram = m.ram_bytes()?;
                let inputs = m.input_cursor();
                obj([
                    ("cursor", cursor(m.cursor())),
                    ("retired", V::Array(m.retirement_counts().map(num).into())),
                    (
                        "reset_causes",
                        V::Array(m.reset_causes().map(|v| num(v.into())).into()),
                    ),
                    (
                        "irq_levels",
                        V::Array(m.irq_levels().map(|v| num(v.into())).into()),
                    ),
                    (
                        "register_sha256",
                        V::Array(m.register_bytes().map(|v| string(sha256_hex(&v))).into()),
                    ),
                    ("ram_sha256", string(sha256_hex(&ram))),
                    ("ram_bytes", num(ram.len() as u64)),
                    ("input_cursor", V::Array(vec![num(inputs.0), num(inputs.1)])),
                    ("output_first", num(self.output.borrow().first)),
                    (
                        "output_end",
                        num(self.output.borrow().first + self.output.borrow().events.len() as u64),
                    ),
                ]
                .into_iter()
                .chain(Self::media_fields(m)))
            }
            "observe.watch_pads" | "snapshot.save" | "snapshot.restore"
                if self.output.borrow().probe.is_some() =>
            {
                return Err("stop signal capture first".into())
            }
            "observe.watch_pads" => {
                let pins = p.get("pins").and_then(V::as_array).ok_or("expected pins")?;
                if pins.len() > 49 {
                    return Err("too many watched pads".into());
                }
                let pins = pins
                    .iter()
                    .map(|v| {
                        v.as_u64()
                            .and_then(|v| usize::try_from(v).ok())
                            .ok_or("invalid pad")
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                m.watch_pads(&pins)?;
                self.pins = pins;
                cursor(m.cursor())
            }
            "observe.outputs" => self.output.borrow().read(number(p, "from")?, 4096)?,
            "observe.pad" => string(format!(
                "{:?}",
                m.pad_level(word(p, "pin")? as usize).ok_or("invalid pad")?
            )),
            "debug.order" => {
                let first = |p: &V| match number(p, "first")? {
                    0 => Ok(First::Pro),
                    1 => Ok(First::App),
                    _ => Err("invalid first core".to_string()),
                };
                let cuts = p
                    .get("cuts")
                    .and_then(V::as_array)
                    .ok_or("expected cuts")?
                    .iter()
                    .map(|v| Ok((number(v, "cycle")?, first(v)?)))
                    .collect::<Result<Vec<_>, String>>()?;
                m.set_order(first(p)?, &cuts)?;
                cursor(m.cursor())
            }
            "run.until_retired" => {
                let site = (core(p)?, word(p, "pc")?);
                let mut hit = false;
                let cycles = number(p, "cycles")?;
                if cycles > 10_000_000 {
                    return Err("maximum 10000000 cycles per slice".into());
                }
                m.run_watched(cycles, u64::MAX, true, &Watch::new(&[site]), |_, _, _| {
                    hit = true;
                    Ok(true)
                })?;
                obj([("hit", V::Bool(hit)), ("cursor", cursor(m.cursor()))])
            }
            "input.usb_otg_device" | "observe.usb_otg" => usb_otg::request(m, method, p)?,
            "input.sdmmc_card" | "observe.sdmmc" => sdmmc::request(m, method, p)?,
            op if op.starts_with("input.usb_serial") || op.starts_with("observe.usb_serial") => {
                usb::request(m, op, p)?
            }
            "input.eth_rx" => {
                let bytes = p
                    .get("bytes")
                    .and_then(V::as_array)
                    .filter(|b| (14..=1518).contains(&b.len()))
                    .ok_or("expected Ethernet bytes (14..1518)")?
                    .iter()
                    .map(|b| {
                        b.as_u64()
                            .and_then(|n| u8::try_from(n).ok())
                            .ok_or("invalid Ethernet byte")
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                m.openeth_receive(bytes, false)?;
                cursor(m.cursor())
            }
            "observe.eth_tx" => V::Array(
                m.take_openeth_tx()?
                    .into_iter()
                    .map(|(q, b)| {
                        obj([
                            ("quanta", num(q)),
                            (
                                "bytes",
                                V::Array(b.into_iter().map(|v| num(v.into())).collect()),
                            ),
                        ])
                    })
                    .collect(),
            ),
            "observe.touch" => {
                if !p.as_object().is_some_and(|o| o.is_empty()) {
                    return Err("observe.touch requires an empty object".into());
                }
                m.touch_state()
            }
            "input.touch_pad" => {
                if !p.as_object().is_some_and(|o| o.len() == 2) {
                    return Err("input.touch_pad requires channel and count".into());
                }
                m.set_touch_pad_count(word(p, "channel")? as usize, word(p, "count")?)?;
                cursor(m.cursor())
            }
            "input.adc_mv" => {
                let pin = word(p, "pin")? as usize;
                let mv = match p.get("mv") {
                    Some(V::Null) => None,
                    _ => Some(word(p, "mv")?),
                };
                m.set_adc_pad_mv(pin, mv)?;
                cursor(m.cursor())
            }
            "input.die_mc" => {
                let mc = p
                    .get("mc")
                    .and_then(V::as_i64)
                    .and_then(|v| i32::try_from(v).ok())
                    .ok_or("expected signed 32-bit mc")?;
                m.set_die_temperature_mc(mc)?;
                cursor(m.cursor())
            }
            "input.pad" => {
                use crate::fabric::digital::Drive;
                let drive = match p.get("drive").and_then(V::as_str) {
                    Some("high") => Drive::High,
                    Some("low") => Drive::Low,
                    Some("high_z") => Drive::HighZ,
                    _ => return Err("invalid pin drive".into()),
                };
                num(m.queue_pad(number(p, "cycle")?, word(p, "pin")? as usize, drive)?)
            }
            "snapshot.save" | "snapshot.restore" => {
                let name = p
                    .get("snapshot_id")
                    .and_then(V::as_str)
                    .ok_or("missing snapshot_id")?;
                if method == "snapshot.save" {
                    self.snapshots.insert(
                        name.into(),
                        (
                            m.checkpoint(),
                            self.output.borrow().clone(),
                            self.pins.clone(),
                        ),
                    );
                } else {
                    let (cp, out, pins) = self.snapshots.get(name).ok_or("unknown snapshot_id")?;
                    m.restore(cp)?;
                    self.pins.clone_from(pins);
                    m.watch_pads(pins)
                        .expect("checkpoint contains previously validated pins");
                    self.output.replace(out.clone());
                }
                cursor(m.cursor())
            }
            _ => return Err(format!("unsupported S3 operation {method}")),
        })
    }
}

/// A cursor indexes transitions independently of status reads or CPU sequence.
#[derive(Clone, Default)]
struct Output {
    probe: Option<crate::signals::Probe>,
    first: u64,
    events: VecDeque<(Cursor, Event)>,
}
impl Output {
    fn push(&mut self, c: Cursor, e: Event) {
        if let Some(p) = &mut self.probe {
            let seconds = c.quanta as f64 / 480_000_000.0;
            match e {
                Event::Pad { pin, level } => p.edge(c.cycle, seconds, pin, level),
                Event::UartTx { port, high } if p.uart => p.push(
                    c.cycle,
                    seconds,
                    &format!("uart{port}"),
                    crate::signals::Value::UartLine(high),
                ),
                _ => {}
            }
        }
        if self.events.len() == 65536 {
            self.events.pop_front();
            self.first += 1;
        }
        self.events.push_back((c, e));
    }
    fn read(&self, from: u64, limit: u64) -> Result<V, String> {
        let end = self.first + self.events.len() as u64;
        if !(self.first..=end).contains(&from) {
            return Err(format!("output cursor outside {}..={end}", self.first));
        }
        let count = (end - from).min(limit.min(4096));
        let events = self
            .events
            .iter()
            .skip((from - self.first) as usize)
            .take(count as usize)
            .enumerate()
            .map(|(i, &(c, e))| {
                let detail = match e {
                    Event::Pad { pin, level } => obj([
                        ("kind", string("pad")),
                        ("pin", num(pin as u64)),
                        ("level", string(format!("{level:?}"))),
                    ]),
                    Event::UartTx { port, high } => obj([
                        ("kind", string("uart_tx")),
                        ("port", num(port as u64)),
                        ("high", V::Bool(high)),
                    ]),
                    Event::Interrupt { core, level, epc } => obj([
                        ("kind", string("irq")),
                        ("core_id", num(core as u64)),
                        ("level", num(level.into())),
                        ("epc", num(epc.into())),
                    ]),
                    Event::Fault { core, pc } => obj([
                        ("kind", string("fault")),
                        ("core_id", num(core as u64)),
                        ("pc", num(pc.into())),
                    ]),
                    Event::Reset { mask, cause } => obj([
                        ("kind", string("reset")),
                        ("mask", num(mask.into())),
                        ("cause", num(cause.into())),
                    ]),
                    Event::AppResetAsserted => obj([("kind", string("app_reset"))]),
                    Event::Retired { .. } => unreachable!(),
                };
                obj([
                    ("sequence", num(from + i as u64)),
                    ("cursor", cursor(c)),
                    ("event", detail),
                ])
            })
            .collect();
        Ok(obj([
            ("events", V::Array(events)),
            ("next", num(from + count)),
            ("end", num(end)),
        ]))
    }
}
