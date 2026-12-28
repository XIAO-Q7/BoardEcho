use super::wire::*;
use sim_probe::parts::plugin::Registry;
use sim_probe::{
    board::{BoardConfig, NetConfig},
    chip::{
        esp32s3::PsramProfile, ChipConfig, ChipPack, Esp32S3Pack, ModelConfig, Stm32Pack, Target,
    },
    fabric::digital::Pull,
    harness::{yaml_config::PartSpec, TargetPreset},
    parts::{Part, PartModel},
};
use std::collections::{BTreeMap, BTreeSet};

pub fn target(v: &V) -> Result<TargetPreset, String> {
    match string(v, "target")? {
        "stm32f429zi" => Ok(TargetPreset::Stm32f429zi),
        "stm32u585ci" => Ok(TargetPreset::Stm32u585ci),
        "stm32h563zi" => Ok(TargetPreset::Stm32h563zi),
        t => Err(format!("unsupported target {t}")),
    }
}
pub fn uarts(c: &ChipConfig) -> V {
    array(
        c.instances
            .iter()
            .filter(|i| {
                matches!(
                    i.model,
                    ModelConfig::Usart(_) | ModelConfig::UsartV2 | ModelConfig::Lpuart
                )
            })
            .map(|i| s(&i.name)),
    )
}
fn model(m: &PartModel) -> (&str, V) {
    match m {
        PartModel::SignalGenerator(g) => (
            "signal_generator",
            obj([
                ("wave", s(g.wave.as_str())),
                ("amplitude_mv", n(g.amplitude_mv.into())),
                ("offset_mv", n(g.offset_mv.into())),
                ("hz", n(g.hz.into())),
                ("phase_deg", n(g.phase_deg.into())),
            ]),
        ),
        PartModel::External(cfg) => (
            &cfg.plugin.meta.id,
            sim_probe::adapters::json::parse_json(&cfg.params_json).expect("validated parameters"),
        ),
        PartModel::Led { active_high, color } => (
            "led",
            obj([("active_low", V::Bool(!active_high)), ("color", s(color))]),
        ),
        PartModel::Button {
            active_high,
            bounce_ns,
        } => (
            "button",
            obj([
                ("active_low", V::Bool(!active_high)),
                ("bounce_ns", n(*bounce_ns)),
            ]),
        ),
        PartModel::Switch {
            active_high,
            initial,
        } => (
            "switch",
            obj([
                ("active_low", V::Bool(!active_high)),
                ("initial", V::Bool(*initial)),
            ]),
        ),
        PartModel::Ws2812(c) => (
            "ws2812",
            obj([
                ("count", n(c.count as u64)),
                ("cols", n(c.cols as u64)),
                ("row_offset", n(c.row_offset as u64)),
                ("col_offset", n(c.col_offset as u64)),
                ("serpentine", V::Bool(c.serpentine)),
                ("color_order", s(c.color_order.as_str())),
            ]),
        ),
        PartModel::Mpu9250 { ad0 } => ("mpu9250", obj([("ad0", V::Bool(*ad0))])),
        PartModel::St7789(c) => (
            "st7789",
            obj([
                ("width", n(c.width as u64)),
                ("height", n(c.height as u64)),
                ("row_offset", n(c.row_offset as u64)),
                ("col_offset", n(c.col_offset as u64)),
                ("mirror_x", V::Bool(c.mirror_x)),
                ("mirror_y", V::Bool(c.mirror_y)),
                ("bgr_panel", V::Bool(c.bgr_panel)),
                ("ips", V::Bool(c.ips)),
            ]),
        ),
        PartModel::OctoNor => ("octo_nor", obj([])),
        PartModel::Lan8742a { address, link_up } => (
            "lan8742a",
            obj([
                ("phy_addr", n((*address).into())),
                ("link", s(if *link_up { "up" } else { "down" })),
            ]),
        ),
    }
}
pub fn serialize(b: &BoardConfig, locked: &BoardConfig) -> V {
    obj([
        (
            "parts",
            array(b.parts.iter().map(|p| {
                let (k, params) = model(&p.model);
                obj([
                    ("id", s(&p.name)),
                    ("type", s(k)),
                    ("params", params),
                    (
                        "locked",
                        V::Bool(locked.parts.iter().any(|l| l.name == p.name)),
                    ),
                ])
            })),
        ),
        (
            "nets",
            array(b.nets.iter().enumerate().map(|(i, net)| {
                obj([
                    ("pins", array(net.pins.iter().map(s))),
                    (
                        "pull",
                        s(match net.pull {
                            Pull::Down => "down",
                            Pull::Up => "up",
                            Pull::None => "none",
                        }),
                    ),
                    ("locked", V::Bool(i < locked.nets.len())),
                ])
            })),
        ),
    ])
}
fn parse_part(
    registry: &Registry,
    id: &str,
    kind: &str,
    params: V,
) -> Result<sim_probe::board::PartConfig, String> {
    Ok(PartSpec::from_json_with_registry(
        &obj([
            ("id", s(id)),
            ("kind", s(if kind == "ws2812" { "ws2812b" } else { kind })),
            ("params", params),
        ]),
        registry,
    )?
    .part)
}
const TYPES: [&str; 9] = [
    "octo_nor",
    "signal_generator",
    "led",
    "button",
    "switch",
    "ws2812",
    "st7789",
    "lan8742a",
    "mpu9250",
];
pub fn metadata(t: TargetPreset, pack: Option<&Stm32Pack>) -> V {
    let f = t == TargetPreset::Stm32f429zi;
    let h = t == TargetPreset::Stm32h563zi;
    let mem = pack.map_or_else(
        || {
            if f {
                Target::Stm32f429zi
            } else if h {
                Target::Stm32h563zi
            } else {
                Target::Stm32u585ci
            }
            .main_memory()
        },
        |p| p.memory,
    );
    let c = pack.map_or_else(|| t.peripherals(), |p| p.chip_config.clone());
    let mut af = BTreeMap::<String, Vec<V>>::new();
    let mut bind = |pin: &str, num: u8, per: &str, sig: String| {
        af.entry(pin.into()).or_default().push(obj([
            ("af", n(num.into())),
            ("component", s(per)),
            ("signal", s(sig)),
        ]))
    };
    for b in &c.digital.af {
        bind(&b.pin, b.af, &b.peripheral, format!("{:?}", b.signal));
    }
    for b in &c.digital.eth_af {
        bind(&b.pin, b.af, &b.peripheral, format!("{:?}", b.signal));
    }
    for b in &c.digital.spi_af {
        bind(&b.pin, b.af, &b.peripheral, format!("{:?}", b.signal));
    }
    for b in &c.digital.i2c_af {
        bind(
            &b.pin,
            b.af,
            &b.peripheral,
            if b.port == 0 { "SCL" } else { "SDA" }.into(),
        );
    }
    for b in &c.digital.timer_af {
        bind(
            &b.pin,
            b.af,
            &b.peripheral,
            format!(
                "CH{}{}",
                b.channel + 1,
                if b.complementary { "N" } else { "" }
            ),
        );
    }
    let mut pins = vec![];
    for i in &c.instances {
        if let ModelConfig::Gpio(g) = i.model {
            let port = char::from(b'A' + g.port);
            for idx in 0..16 {
                if c.digital
                    .bonded
                    .get(&g.port)
                    .is_some_and(|mask| mask & (1u16 << idx) == 0)
                {
                    continue;
                }
                let id = format!("{}.{idx}", i.name);
                pins.push(obj([
                    (
                        "adc",
                        V::Bool(c.connections.analog.iter().any(|a| a.pin == id)),
                    ),
                    ("af", array(af.remove(&id).unwrap_or_default())),
                    ("id", s(id)),
                    ("label", s(format!("P{port}{idx}"))),
                    ("port", s(port.to_string())),
                    ("index", n(idx)),
                ]));
            }
        }
    }
    let b = pack.map_or_else(|| t.builtin_board(), |p| p.reference_board.clone());
    let mut meta = obj([
        ("id", s(pack.map_or(t.as_str(), |p| p.id.as_str()))),
        (
            "name",
            s(pack.map_or(
                if f {
                    "NUCLEO-F429ZI"
                } else if h {
                    "NUCLEO-H563ZI"
                } else {
                    "STM32U585CI"
                },
                |p| &p.name,
            )),
        ),
        (
            "mcu",
            s(pack.map_or_else(|| t.as_str().to_uppercase(), |p| p.mcu.clone())),
        ),
        ("family", s("stm32")),
        ("arch", s("arm")),
        ("pins", array(pins)),
        ("reference_board", serialize(&b, &b)),
        ("uarts", uarts(&c)),
        ("default_load_addr", s(format!("0x{:08x}", mem.flash_base))),
        ("flash_base", n(mem.flash_base)),
        ("flash_size", n(mem.flash_size)),
        ("ram_base", n(mem.ram_base)),
        ("ram_size", n(mem.ram_size)),
    ]);
    if let (Some(p), V::Object(m)) = (pack, &mut meta) {
        m.insert("dynamic".into(), V::Bool(true));
        m.insert("extends".into(), s(p.extends.as_str()));
        m.insert("recipe_sha256".into(), s(&p.recipe_sha256));
    }
    meta
}
fn param_schema(kind: &str, key: &str, default: &V) -> V {
    let (label, description, group) = match key {
        "count" => (
            "LED count",
            "Number of addressable LEDs in wire order.",
            "Layout",
        ),
        "cols" => (
            "Matrix columns",
            "LEDs per row; zero selects a strip.",
            "Layout",
        ),
        "width" => (
            "Panel width",
            "Visible columns of the display glass.",
            "Layout",
        ),
        "height" => (
            "Panel height",
            "Visible rows of the display glass.",
            "Layout",
        ),
        "row_offset" => (
            "Row offset",
            "Rows before the active area.",
            "Offset & Orientation",
        ),
        "col_offset" => (
            "Column offset",
            "Columns before the active area.",
            "Offset & Orientation",
        ),
        "serpentine" => (
            "Serpentine rows",
            "Reverse wiring direction on alternate LED rows.",
            "Offset & Orientation",
        ),
        "mirror_x" => (
            "Mirror X",
            "Reverse the horizontal scan direction.",
            "Offset & Orientation",
        ),
        "mirror_y" => (
            "Mirror Y",
            "Reverse the vertical scan direction.",
            "Offset & Orientation",
        ),
        "bgr_panel" => (
            "BGR panel",
            "Swap red and blue on the display glass.",
            "Color & Timing",
        ),
        "ips" => (
            "IPS inversion",
            "Model glass that needs the inversion-on command.",
            "Color & Timing",
        ),
        "color_order" => (
            "Color order",
            "Channel sequence of each 24-bit wire frame.",
            "Color & Timing",
        ),
        "active_low" => (
            "Active low",
            "Use a low signal for the active state.",
            "Electrical",
        ),
        "color" => (
            "LED color",
            "Light emitted when the LED is active.",
            "Color & Timing",
        ),
        "bounce_ns" => (
            "Debounce (ns)",
            "Contact bounce duration in nanoseconds.",
            "Electrical",
        ),
        "initial" => (
            "Initial ON",
            "Start the switch in its closed position.",
            "Electrical",
        ),
        "ad0" => (
            "Address pin high",
            "Select the alternate I²C address.",
            "Electrical",
        ),
        "phy_addr" => (
            "PHY address",
            "Management bus address of the transceiver.",
            "Electrical",
        ),
        "link" => (
            "Initial link",
            "Ethernet link state at power-on.",
            "Electrical",
        ),
        "wave" => ("Waveform", "DC uses the offset alone.", "Output"),
        "amplitude_mv" => (
            "Peak amplitude (mV)",
            "Peak excursion from the offset, not peak-to-peak.",
            "Output",
        ),
        "offset_mv" => (
            "DC offset (mV)",
            "Centre voltage, or DC output level.",
            "Output",
        ),
        "hz" => ("Frequency (Hz)", "Cycles per simulated second.", "Output"),
        "phase_deg" => (
            "Phase (°)",
            "Positive phase advances the waveform.",
            "Output",
        ),
        _ => unreachable!("missing metadata for {kind}.{key}"),
    };
    let mut m = BTreeMap::from([
        ("label".into(), s(label)),
        ("description".into(), s(description)),
        ("group".into(), s(group)),
        ("default".into(), default.clone()),
        (
            "type".into(),
            s(match default {
                V::Bool(_) => "boolean",
                V::String(_) => "string",
                _ => "integer",
            }),
        ),
    ]);
    if let Some((min, max)) = match key {
        "count" => Some((1, 4096)),
        "cols" => Some((0, 256)),
        "width" | "height" => Some((1, 320)),
        "row_offset" | "col_offset" => Some((0, if kind == "ws2812" { 255 } else { 319 })),
        "phy_addr" => Some((0, 31)),
        "offset_mv" | "amplitude_mv" => Some((0, 3300)),
        "phase_deg" => Some((0, 360)),
        "hz" => Some((1, 100000)),
        "bounce_ns" => Some((0, u64::MAX)),
        _ => None,
    } {
        m.extend([
            ("min".into(), n(min)),
            ("max".into(), n(max)),
            ("step".into(), n(1)),
        ]);
    }
    let options: &[&str] = match key {
        "color" => &[
            "red", "green", "blue", "yellow", "orange", "white", "cyan", "purple",
        ],
        "color_order" => &["grb", "rgb", "bgr", "brg"],
        "link" => &["up", "down"],
        "wave" => &["dc", "sine", "square", "triangle", "saw"],
        _ => &[],
    };
    if !options.is_empty() {
        m.insert("options".into(), array(options.iter().copied().map(s)));
    }
    V::Object(m)
}
pub fn describe<'a>(
    registry: &Registry,
    packs: impl Iterator<Item = &'a ChipPack>,
    jit: bool,
) -> V {
    let boards = array(
        [
            TargetPreset::Stm32f429zi,
            TargetPreset::Stm32u585ci,
            TargetPreset::Stm32h563zi,
        ]
        .into_iter()
        .map(|t| metadata(t, None))
        .chain(std::iter::once(s3_metadata(None)))
        .chain(packs.map(pack_meta)),
    );
    let presets = sim_probe::adapters::json::parse_json(include_str!("part-presets.json")).unwrap();
    let catalog = array(
        TYPES
            .into_iter()
            .map(|k| {
                let p = parse_part(registry, "part", k, obj([])).unwrap();
                let (_, params) = model(&p.model);
                let part = Part::new(p.model).unwrap();
                let schema = V::Object(
                    params
                        .as_object()
                        .unwrap()
                        .iter()
                        .map(|(key, v)| (key.clone(), param_schema(k, key, v)))
                        .collect(),
                );
                obj([
                    ("type", s(k)),
                    (
                        "display_name",
                        s(match k {
                            "led" => "LED",
                            "button" => "Button",
                            "switch" => "Switch",
                            "signal_generator" => "Signal generator",
                            "ws2812" => "WS2812",
                            "st7789" => "ST7789",
                            "octo_nor" => "Serial NOR (1 MiB)",
                            "lan8742a" => "LAN8742A",
                            _ => "MPU9250",
                        }),
                    ),
                    (
                        "widget",
                        s(match k {
                            "led" => "indicator",
                            "button" => "button",
                            "switch" => "switch",
                            "ws2812" => "pixel_matrix",
                            "st7789" => "framebuffer",
                            "mpu9250" => "imu3d",
                            _ => "telemetry",
                        }),
                    ),
                    (
                        "presets",
                        presets.get(k).cloned().unwrap_or(V::Array(vec![])),
                    ),
                    ("params", schema),
                    (
                        "pins",
                        array(part.pins().iter().map(|p| {
                            obj([
                                ("name", s(p.name.as_ref())),
                                (
                                    "kind",
                                    s(if k == "signal_generator" {
                                        "analog"
                                    } else {
                                        "digital"
                                    }),
                                ),
                                ("direction", s(format!("{:?}", p.direction).to_lowercase())),
                            ])
                        })),
                    ),
                ])
            })
            .chain(registry.values().map(|p| p.meta.catalog())),
    );
    obj([
        ("protocol_version", n(1)),
        ("kernel_version", s(env!("CARGO_PKG_VERSION"))),
        (
            "features",
            obj([
                ("dynamic_chips", V::Bool(true)),
                ("part_plugins", V::Bool(true)),
                ("board_packs", V::Bool(true)),
                ("esp32s3_chip_packs", V::Bool(true)),
                ("public_demo", V::Bool(true)),
                ("jit", V::Bool(jit)),
                ("advanced_analysis", V::Bool(false)),
                ("fork", V::Bool(false)),
                ("gdb_rsp", V::Bool(true)),
            ]),
        ),
        ("boards", boards),
        ("part_catalog", catalog),
    ])
}

pub fn merge(
    registry: &Registry,
    t: TargetPreset,
    pack: Option<&Stm32Pack>,
    req: &V,
) -> Result<(BoardConfig, V), String> {
    let locked = if flag(req, "use_reference_board", true)? {
        pack.map_or_else(|| t.builtin_board(), |p| p.reference_board.clone())
    } else {
        BoardConfig::default()
    };
    let chip = pack.map_or_else(|| t.peripherals(), |p| p.chip_config.clone());
    let mcu_pins: BTreeSet<_> = chip
        .instances
        .iter()
        .filter(|i| matches!(i.model, ModelConfig::Gpio(_)))
        .flat_map(|i| (0..16).map(move |pin| format!("{}.{pin}", i.name)))
        .collect();
    let (b, json) = merge_parts(registry, locked, mcu_pins, req)?;
    b.validate_wiring(chip).map_err(|e| e.to_string())?;
    Ok((b, json))
}
pub fn merge_s3(
    registry: &Registry,
    pack: Option<&Esp32S3Pack>,
    req: &V,
) -> Result<(BoardConfig, V), String> {
    let locked = if flag(req, "use_reference_board", true)? {
        pack.map(|p| p.reference_board.clone()).unwrap_or_default()
    } else {
        Default::default()
    };
    let pads = Esp32S3Pack::pads(
        &pack
            .map(|p| p.exposed_gpios.clone())
            .unwrap_or_else(|| Esp32S3Pack::default_gpios(Default::default())),
    );
    let (b, json) = merge_parts(registry, locked, pads.clone(), req)?;
    if b.parts
        .iter()
        .any(|p| matches!(p.model, PartModel::SignalGenerator(_)))
    {
        return Err("Signal generator requires an STM32 ADC binding".into());
    }
    sim_probe::chip::pack::validate_pins(&b, &pads)?;
    Ok((b, json))
}
fn merge_parts(
    registry: &Registry,
    locked: BoardConfig,
    mcu_pins: BTreeSet<String>,
    req: &V,
) -> Result<(BoardConfig, V), String> {
    let mut b = locked.clone();
    if let Some(v) = req.get("board") {
        v.as_object().ok_or("expected board object")?;
        let mut seen = BTreeSet::new();
        for p in items(v, "parts")? {
            let id = string(p, "id")?;
            if !seen.insert(id) {
                return Err(format!("duplicate part id: {id}"));
            }
            let existing = b.parts.iter_mut().find(|e| e.name == id);
            let (base_kind, mut params) = existing
                .as_ref()
                .map(|p| model(&p.model))
                .unwrap_or(("", obj([])));
            let kind = p
                .get("type")
                .or(p.get("kind"))
                .and_then(V::as_str)
                .unwrap_or(base_kind);
            if existing.is_some() && kind != base_kind {
                return Err(format!("cannot change locked part {id}"));
            }
            if existing.is_none() && !TYPES.contains(&kind) && !registry.contains_key(kind) {
                return Err(format!("unknown part type: {kind}"));
            }
            if flag(p, "remove", false)? {
                return Err(format!("cannot remove {id}"));
            }
            if let Some(over) = p.get("params") {
                if let V::Object(m) = &mut params {
                    m.extend(over.as_object().ok_or("expected params object")?.clone());
                }
            }
            let part = parse_part(registry, id, kind, params)?;
            if let Some(e) = existing {
                *e = part;
            } else {
                b.parts.push(part);
            }
        }
        let mut locked_seen = BTreeSet::new();
        for net in items(v, "nets")? {
            let pins = items(net, "pins")?
                .iter()
                .map(|p| p.as_str().map(str::to_owned).ok_or("expected pin name"))
                .collect::<Result<Vec<_>, _>>()?;
            if pins.len() < 2
                || pins
                    .iter()
                    .filter(|p| mcu_pins.contains(*p) || p.starts_with("mcu."))
                    .count()
                    > 1
            {
                return Err("net needs two endpoints and at most one MCU pin".into());
            }
            let pull = match net
                .get("pull")
                .map(|v| v.as_str().ok_or("expected net pull string"))
                .transpose()?
                .unwrap_or("none")
            {
                "up" => Pull::Up,
                "down" => Pull::Down,
                "none" => Pull::None,
                _ => return Err("invalid net pull".into()),
            };
            if flag(net, "remove", false)? {
                return Err("cannot remove a net".into());
            }
            if let Some(idx) = locked
                .nets
                .iter()
                .position(|l| l.pins.iter().all(|p| pins.contains(p)) && l.pull == pull)
            {
                if !locked_seen.insert(idx) {
                    return Err("duplicate reference net".into());
                }
                // Retain every locked endpoint; extra part pins can tap that same net.
                b.nets[idx].pins = pins;
                continue;
            }
            b.nets.push(NetConfig { pins, pull });
        }
    }

    let json = serialize(&b, &locked);
    Ok((b, json))
}

/// Explicit capability discovery leaves the original ARM board catalogue intact.
pub fn s3_profile() -> V {
    obj([
        ("target", s("esp32s3")),
        ("core_count", n(2)),
        (
            "execution_modes",
            array([s("scalar"), s("bounded_batch"), s("fast"), s("relaxed")]),
        ),
        (
            "boot_modes",
            array([s("ram_elf"), s("flash_boot"), s("ram_download")]),
        ),
        ("flash_profiles", array([s("dev-nor-ro"), s("dev-nor-rw")])),
        ("default_psram_profile", s("none")),
        (
            "psram_profiles",
            array(PsramProfile::ALL.map(|p| s(p.name()))),
        ),
        (
            "psram_capacities",
            obj(PsramProfile::ALL.map(|p| (p.name(), n(p.capacity() as u64)))),
        ),
        ("default_flash_profile", s("dev-nor-ro")),
        (
            "boards",
            array([
                s("s3-dev-xtal40"),
                s(sim_probe::chip::esp32s3::P1_BOARD),
                s(sim_probe::chip::esp32s3::P7_BOARD),
            ]),
        ),
        (
            "capabilities",
            obj([
                ("gdb_rsp", V::Bool(true)),
                ("openeth", V::Bool(true)),
                ("multicore_debug", V::Bool(true)),
                ("rmt_tx_rx", V::Bool(true)),
                ("ws2812b_board", V::Bool(true)),
            ]),
        ),
        ("processors", s("esp32s3-processors.json")),
        ("pads", array((0..=21).chain(26..=48).map(n))),
        ("routing", s("IO_MUX/GPIO Matrix")),
        (
            "uart0",
            obj([
                ("iomux_tx", n(43)),
                ("iomux_rx", n(44)),
                ("matrix_tx", n(12)),
                ("matrix_rx", n(12)),
            ]),
        ),
    ])
}

pub fn pack_meta(p: &ChipPack) -> V {
    match p {
        ChipPack::Stm32(p) => metadata(p.extends.preset(), Some(p)),
        ChipPack::Esp32S3(p) => s3_metadata(Some(p)),
    }
}
pub fn s3_metadata(p: Option<&Esp32S3Pack>) -> V {
    let profile = p.map(|p| p.psram_profile).unwrap_or_default();
    let pins = p
        .map(|p| p.exposed_gpios.clone())
        .unwrap_or_else(|| Esp32S3Pack::default_gpios(profile));
    let b = p.map(|p| p.reference_board.clone()).unwrap_or_default();
    let mut v = obj([
        ("id", s(p.map_or("esp32s3", |p| &p.id))),
        ("name", s(p.map_or("ESP32-S3", |p| &p.name))),
        ("mcu", s(p.map_or("ESP32-S3", |p| &p.mcu))),
        ("family", s("esp32s3")),
        ("arch", s("xtensa")),
        ("dynamic", V::Bool(p.is_some())),
        ("flash_base", n(0)),
        ("flash_size", n(p.map_or(4 << 20, |p| p.flash_size) as u64)),
        ("ram_base", n(0x3fc88000)),
        ("ram_size", n(524288)),
        (
            "flash_profile",
            s(p.map_or("dev-nor-ro", |p| p.flash_profile.name())),
        ),
        ("psram_profile", s(profile.name())),
        ("psram_size", n(profile.capacity() as u64)),
        ("openeth", V::Bool(p.is_some_and(|p| p.openeth))),
        (
            "openeth_mac",
            p.and_then(|p| p.openeth_mac.as_deref()).map_or(V::Null, s),
        ),
        (
            "execution_mode",
            s(p.and_then(|p| p.execution_mode).unwrap_or_default().name()),
        ),
        ("default_load_addr", s("0x0")),
        (
            "pins",
            array(pins.into_iter().map(|i| {
                obj([
                    ("id", s(format!("gpio.{i}"))),
                    ("label", s(format!("GPIO{i}"))),
                    ("port", s("GPIO")),
                    ("index", n(i.into())),
                    ("af", array([])),
                ])
            })),
        ),
        ("reference_board", serialize(&b, &b)),
        ("uarts", array(["uart0", "uart1", "uart2"].map(s))),
        (
            "psram_profiles",
            array(PsramProfile::ALL.map(|p| s(p.name()))),
        ),
        (
            "psram_capacities",
            obj(PsramProfile::ALL.map(|p| (p.name(), n(p.capacity() as u64)))),
        ),
    ]);
    if let (Some(p), V::Object(m)) = (p, &mut v) {
        m.insert("extends".into(), s("esp32s3"));
        m.insert("recipe_sha256".into(), s(&p.recipe_sha256));
    }
    v
}
