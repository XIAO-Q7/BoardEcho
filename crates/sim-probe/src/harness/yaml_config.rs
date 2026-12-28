//! The CLI, worker and MCP share one board schema and one conversion to the fabric.
mod subset;
use super::{parse_drive, InputEvent, TargetPreset};
use crate::{
    adapters::json::JsonValue as V,
    board::{BoardConfig, NetConfig, PartConfig},
    core::{fpu::FP_ERR_NAMES, parse_u64},
    diagnostics::{DiagnosticAction, DIAGNOSTIC_KINDS},
    fabric::digital::Pull,
    parts::{PartModel, St7789Config, Ws2812Config},
    session::LoadConfig,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    str::FromStr,
};

fn string(v: &V) -> Result<&str, String> {
    v.as_str().ok_or_else(|| "expected string".into())
}
fn object(v: &V) -> Result<&BTreeMap<String, V>, String> {
    v.as_object().ok_or_else(|| "expected mapping".into())
}
fn array(v: &V) -> Result<&[V], String> {
    v.as_array().ok_or_else(|| "expected list".into())
}
fn integer(v: &V) -> Result<u64, String> {
    v.as_u64().map(Ok).unwrap_or_else(|| parse_u64(string(v)?))
}
fn boolean(v: &V) -> Result<bool, String> {
    match v {
        V::Bool(b) => Ok(*b),
        V::String(s) => s.parse().map_err(|_| format!("invalid boolean {s}")),
        _ => Err("expected boolean".into()),
    }
}
fn pull(s: &str) -> Result<Pull, String> {
    match s {
        "up" => Ok(Pull::Up),
        "down" => Ok(Pull::Down),
        "none" => Ok(Pull::None),
        _ => Err(format!("invalid pull: {s}")),
    }
}

#[derive(Clone, Debug)]
pub struct PartSpec {
    pub part: PartConfig,
    pub pull: Pull,
}
impl PartSpec {
    pub fn from_json(v: &V) -> Result<Self, String> {
        Self::from_json_with_registry(v, &Default::default())
    }
    pub fn from_json_with_registry(
        v: &V,
        registry: &crate::parts::plugin::Registry,
    ) -> Result<Self, String> {
        let mut opts = object(v)?.clone();
        let name = opts
            .remove("id")
            .or_else(|| opts.remove("name"))
            .ok_or("part requires id or name")?;
        let kind = opts.remove("kind").ok_or("part requires kind")?;
        if let Some(params) = opts.remove("params") {
            for (k, v) in object(&params)? {
                if opts.insert(k.clone(), v.clone()).is_some() {
                    return Err(format!("duplicate part option {k}"));
                }
            }
        }
        let mut net_pull = Pull::None;
        let model = match string(&kind)? {
            "signal_generator" => PartModel::SignalGenerator(crate::parts::Generator {
                wave: opts
                    .remove("wave")
                    .as_ref()
                    .map(string)
                    .transpose()?
                    .unwrap_or("sine")
                    .to_owned(),
                amplitude_mv: number(&mut opts, "amplitude_mv", 500)?,
                offset_mv: number(&mut opts, "offset_mv", 1650)?,
                hz: number(&mut opts, "hz", 50)?,
                phase_deg: number(&mut opts, "phase_deg", 0)?,
            }),
            k @ ("led" | "button" | "switch") => {
                let active_high = if let Some(v) = opts.remove("active_low") {
                    !boolean(&v)?
                } else if let Some(v) = opts.remove("active_high") {
                    boolean(&v)?
                } else if let Some(v) = opts.remove("active") {
                    match string(&v)? {
                        "low" => false,
                        "high" => true,
                        _ => return Err("active must be low or high".into()),
                    }
                } else {
                    true
                };
                match k {
                    "led" => PartModel::Led {
                        active_high,
                        color: opts
                            .remove("color")
                            .as_ref()
                            .map(string)
                            .transpose()?
                            .unwrap_or("red")
                            .into(),
                    },
                    "button" => {
                        net_pull = opts
                            .remove("pull")
                            .as_ref()
                            .map(|v| pull(string(v)?))
                            .transpose()?
                            .unwrap_or(Pull::None);
                        PartModel::Button {
                            active_high,
                            bounce_ns: opts
                                .remove("bounce_ns")
                                .as_ref()
                                .map(integer)
                                .transpose()?
                                .unwrap_or(0),
                        }
                    }
                    _ => PartModel::Switch {
                        active_high,
                        initial: opts
                            .remove("initial")
                            .as_ref()
                            .map(boolean)
                            .transpose()?
                            .unwrap_or(false),
                    },
                }
            }
            "st7789" => PartModel::St7789(St7789Config {
                width: number(&mut opts, "width", 240)?,
                height: number(&mut opts, "height", 240)?,
                col_offset: number(&mut opts, "col_offset", 0)?,
                row_offset: number(&mut opts, "row_offset", 0)?,
                mirror_x: flag(&mut opts, "mirror_x")?,
                mirror_y: flag(&mut opts, "mirror_y")?,
                bgr_panel: flag(&mut opts, "bgr_panel")?,
                ips: flag(&mut opts, "ips")?,
                ..Default::default()
            }),
            "ws2812" | "ws2812b" => PartModel::Ws2812(Ws2812Config {
                count: number(&mut opts, "count", 1)?,
                cols: number(&mut opts, "cols", 0)?,
                row_offset: number(&mut opts, "row_offset", 0)?,
                col_offset: number(&mut opts, "col_offset", 0)?,
                serpentine: flag(&mut opts, "serpentine")?,
                color_order: opts
                    .remove("color_order")
                    .as_ref()
                    .map(string)
                    .transpose()?
                    .unwrap_or("grb")
                    .parse()?,
            }),
            "mpu9250" => PartModel::Mpu9250 {
                ad0: opts
                    .remove("ad0")
                    .as_ref()
                    .map(boolean)
                    .transpose()?
                    .unwrap_or(false),
            },
            "octo_nor" => PartModel::OctoNor,
            "lan8742a" => PartModel::Lan8742a {
                address: number(&mut opts, "phy_addr", 0)?,
                link_up: match opts
                    .remove("link")
                    .as_ref()
                    .map(string)
                    .transpose()?
                    .unwrap_or("up")
                {
                    "up" => true,
                    "down" => false,
                    _ => return Err("link must be up or down".into()),
                },
            },
            k => {
                let plugin = registry
                    .get(k)
                    .ok_or_else(|| format!("unknown part kind {k}"))?
                    .clone();
                let params_json = plugin.meta.params(&std::mem::take(&mut opts))?;
                PartModel::External(crate::parts::plugin::ExternalPartConfig {
                    plugin,
                    params_json,
                })
            }
        };
        match &model {
            PartModel::SignalGenerator(g) => g.validate()?,
            PartModel::St7789(c) => c.validate()?,
            PartModel::Ws2812(c) => c.validate()?,
            _ => (),
        }
        if let Some(k) = opts.keys().next() {
            return Err(format!("unknown option {k} for {}", string(&kind)?));
        }
        Ok(Self {
            part: PartConfig {
                name: string(&name)?.into(),
                model,
            },
            pull: net_pull,
        })
    }
}
fn flag(opts: &mut BTreeMap<String, V>, key: &str) -> Result<bool, String> {
    Ok(opts
        .remove(key)
        .as_ref()
        .map(boolean)
        .transpose()?
        .unwrap_or(false))
}
fn number<T: TryFrom<u64>>(
    opts: &mut BTreeMap<String, V>,
    k: &str,
    default: u64,
) -> Result<T, String> {
    opts.remove(k)
        .as_ref()
        .map(integer)
        .transpose()?
        .unwrap_or(default)
        .try_into()
        .map_err(|_| format!("{k} out of range"))
}
impl FromStr for PartSpec {
    type Err = String;
    fn from_str(spec: &str) -> Result<Self, String> {
        let mut fields = spec.splitn(3, ':');
        let kind = fields.next().unwrap();
        let id = fields
            .next()
            .ok_or("part syntax: kind:id[:key=value,...]")?;
        let mut map = BTreeMap::from([
            ("kind".into(), V::String(kind.into())),
            ("id".into(), V::String(id.into())),
        ]);
        if let Some(opts) = fields.next() {
            for item in opts.split(',') {
                let (k, v) = item.split_once('=').ok_or("expected key=value")?;
                if map.insert(k.into(), V::String(v.into())).is_some() {
                    return Err(format!("duplicate part option {k}"));
                }
            }
        }
        Self::from_json(&V::Object(map))
    }
}
#[derive(Default, Debug)]
pub struct BoardFile {
    pub target: Option<TargetPreset>,
    pub firmware: Option<PathBuf>,
    pub parts: Vec<PartSpec>,
    pub nets: Vec<NetConfig>,
    pub pins: Vec<InputEvent>,
    pub diag: BTreeMap<String, DiagnosticAction>,
    pub fp_diag: BTreeMap<String, DiagnosticAction>,
}
impl BoardFile {
    pub fn read(path: &Path) -> Result<Self, String> {
        Self::read_with(path, |p| {
            fs::canonicalize(p).map_err(|e| format!("{}: {e}", p.display()))
        })
    }
    /// Resolve every board include through the caller's path policy (also for MCP).
    pub fn read_with(
        path: &Path,
        resolve: impl Fn(&Path) -> Result<PathBuf, String>,
    ) -> Result<Self, String> {
        fn visit(
            path: &Path,
            resolve: &impl Fn(&Path) -> Result<PathBuf, String>,
            seen: &mut BTreeSet<PathBuf>,
        ) -> Result<BoardFile, String> {
            let path = resolve(path)?;
            if seen.len() >= 16 || !seen.insert(path.clone()) {
                return Err(format!(
                    "board include cycle or depth limit: {}",
                    path.display()
                ));
            }
            let src = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let doc = subset::parse(&src).map_err(|e| format!("{}: {e}", path.display()))?;
            let dir = path.parent().unwrap_or(Path::new("."));
            let mut board = if let Some(p) = doc.get("board") {
                visit(&dir.join(string(p)?), resolve, seen)?
            } else {
                BoardFile::default()
            };
            let map = object(&doc)?;
            for key in map.keys() {
                if !matches!(
                    key.as_str(),
                    "board"
                        | "name"
                        | "chip"
                        | "chip_features"
                        | "target"
                        | "firmware"
                        | "elf"
                        | "parts"
                        | "nets"
                        | "pins"
                        | "diag"
                        | "fp_diag"
                ) {
                    return Err(format!("unknown board/project field {key}"));
                }
            }
            if let Some(t) = doc.get("target") {
                board.target = Some(TargetPreset::parse(string(t)?)?);
            } else if let Some(t) = doc.get("chip") {
                let chip = Path::new(string(t)?)
                    .file_stem()
                    .and_then(|v| v.to_str())
                    .ok_or("invalid chip")?;
                board.target = Some(TargetPreset::parse(match chip {
                    "stm32f429zi-nucleo" => "stm32f429zi",
                    "stm32u585-weact" => "stm32u585ci",
                    s => s,
                })?);
            }
            if let Some(f) = doc.get("firmware").or_else(|| doc.get("elf")) {
                board.firmware = Some(dir.join(string(f)?));
            }
            board.add_wiring(&doc, false)?;
            if let Some(pins) = doc.get("pins") {
                for (pin, level) in object(pins)? {
                    board.pins.push(InputEvent::Pin {
                        pin: pin.clone(),
                        drive: parse_drive(string(level)?)?,
                    });
                }
            }
            for (key, names, actions) in [
                ("diag", DIAGNOSTIC_KINDS, &mut board.diag),
                ("fp_diag", FP_ERR_NAMES.as_slice(), &mut board.fp_diag),
            ] {
                if let Some(items) = doc.get(key) {
                    for (k, v) in object(items)? {
                        if k != "all" && !names.contains(&k.as_str()) {
                            return Err(format!("unknown {key} kind {k}"));
                        }
                        actions.insert(k.clone(), DiagnosticAction::parse(string(v)?)?);
                    }
                }
            }
            Ok(board)
        }
        visit(path, &resolve, &mut BTreeSet::new())
    }
    fn add_wiring(&mut self, doc: &V, skip_empty: bool) -> Result<(), String> {
        if let Some(parts) = doc.get("parts") {
            for p in array(parts)? {
                self.parts.push(PartSpec::from_json(p)?);
            }
        }
        if let Some(nets) = doc.get("nets") {
            for net in array(nets)? {
                let pins = array(net.get("pins").unwrap_or(net))?
                    .iter()
                    .map(|v| Ok(string(v)?.to_owned()))
                    .collect::<Result<_, String>>()?;
                if skip_empty && matches!(net,V::Array(items) if items.is_empty()) {
                    continue;
                }
                self.nets.push(NetConfig {
                    pins,
                    pull: net
                        .get("pull")
                        .map(|v| pull(string(v)?))
                        .transpose()?
                        .unwrap_or(Pull::None),
                });
            }
        }
        Ok(())
    }
    fn board(&self, mut board: BoardConfig) -> Result<BoardConfig, String> {
        board.nets.extend(self.nets.clone());
        for spec in &self.parts {
            board.parts.push(spec.part.clone());
            if spec.pull != Pull::None {
                let pin = format!("{}.OUT", spec.part.name);
                if let Some(net) = board.nets.iter_mut().find(|n| n.pins.contains(&pin)) {
                    if net.pull != Pull::None && net.pull != spec.pull {
                        return Err(format!("conflicting pulls on {pin}"));
                    }
                    net.pull = spec.pull;
                } else {
                    board.nets.push(NetConfig {
                        pins: vec![pin],
                        pull: spec.pull,
                    });
                }
            }
        }
        Ok(board)
    }
    pub fn validate(&self) -> Result<(), String> {
        let t = self.target.ok_or("missing target or chip")?;
        if t == TargetPreset::Esp32s3 {
            return Err("S3 uses the native board profile".into());
        }
        let machine = crate::Machine::with_board(t.peripherals(), self.board(Default::default())?)
            .map_err(|e| format!("{e:?}"))?;
        for pin in &self.pins {
            if let InputEvent::Pin { pin, .. } = pin {
                machine.pin_id(pin).map_err(|e| format!("{pin}: {e:?}"))?;
            }
        }
        Ok(())
    }
    pub fn apply(&self, cfg: &mut LoadConfig) -> Result<(), String> {
        if self.target.is_some_and(|t| t != cfg.target) {
            return Err("board target differs from load target".into());
        }
        let base = cfg.board.take().unwrap_or_else(|| {
            if cfg.use_reference_board {
                cfg.chip_pack.as_ref().map_or_else(
                    || cfg.target.builtin_board(),
                    |p| p.reference_board().clone(),
                )
            } else {
                Default::default()
            }
        });
        cfg.board = Some(self.board(base)?);
        cfg.diagnostic_actions.extend(self.diag.clone());
        cfg.fp_actions.extend(self.fp_diag.clone());
        cfg.initial_inputs.extend(self.pins.clone());
        Ok(())
    }
}
/// Apply the transport-independent session.load fields.
pub fn apply_load_options(cfg: &mut LoadConfig, mut board: BoardFile, p: &V) -> Result<(), String> {
    board.add_wiring(p, true)?;
    board.apply(cfg)?;
    cfg.load_addr = p.get("load_addr").map(integer).transpose()?;
    cfg.boot_vtor = p.get("boot_vtor").map(integer).transpose()?;
    cfg.null_guard = p
        .get("null_guard")
        .filter(|v| **v != V::Null)
        .map(integer)
        .transpose()?;
    cfg.stack_budget = p
        .get("stack_budget")
        .filter(|v| **v != V::Null)
        .map(integer)
        .transpose()?;
    if let Some(bounds) = p.get("stack_guard").filter(|v| **v != V::Null) {
        let [lo, hi] = array(bounds)? else {
            return Err("stack_guard requires [lo, hi]".into());
        };
        cfg.stack_guard = Some((integer(lo)?, integer(hi)?));
    }
    cfg.fp_exact = p.get("fp_exact").map(boolean).transpose()?.unwrap_or(false);
    if let Some(symbols) = p.get("symbols") {
        for (k, v) in object(symbols)? {
            cfg.symbols.insert(k.clone(), integer(v)?);
        }
    }
    Ok(())
}
