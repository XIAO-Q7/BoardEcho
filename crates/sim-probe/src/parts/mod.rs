//! External parts have digital ports, not MCU register windows. Their state
//! machines do not borrow Machine, GPIO, IRQs, or other parts.
use crate::fabric::digital::{Drive, Level};
use std::collections::BTreeMap;
pub mod plugin;
use plugin::{Event, External, ExternalPartConfig};
mod decode;
mod generator;
pub use generator::Generator;
pub(crate) mod lan8742a;
mod mpu9250;
pub(crate) mod octo_nor;
mod st7789;
mod ws2812;
pub use st7789::St7789Config;
pub use ws2812::{Ws2812ColorOrder, Ws2812Config};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PartDiagnosticKind {
    PhyMdcTiming,
    Ws2812Timing,
    Ws2812Bits,
    DisplayCommandTiming,
    DisplayWindow,
    DisplayParams,
    DisplayNotShown,
    DisplaySpiClock,
    DisplayUnknownCommand,
}
impl PartDiagnosticKind {
    pub fn legacy_kind(self) -> &'static str {
        match self {
            Self::PhyMdcTiming => "phy_mdc_timing",
            Self::Ws2812Timing => "ws2812_timing",
            Self::Ws2812Bits => "ws2812_bits",
            Self::DisplayCommandTiming => "display_cmd_timing",
            Self::DisplayWindow => "display_window",
            Self::DisplayParams => "display_params",
            Self::DisplayNotShown => "display_not_shown",
            Self::DisplaySpiClock => "display_spi_clock",
            Self::DisplayUnknownCommand => "display_unknown_cmd",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartDiagnostic {
    pub position: u64,
    pub kind: PartDiagnosticKind,
    pub message: String,
}
#[derive(Default)]
struct PartContext {
    now: u64,
    hz: u64,
    drive_changed: bool,
    log: Vec<String>,
    diag: Vec<(PartDiagnosticKind, String)>,
    time_exhausted: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PartModel {
    SignalGenerator(Generator),
    External(ExternalPartConfig),
    Mpu9250 { ad0: bool },
    OctoNor,
    Lan8742a { address: u8, link_up: bool },
    St7789(St7789Config),
    Ws2812(Ws2812Config),
    Led { active_high: bool, color: String },
    Button { active_high: bool, bounce_ns: u64 },
    Switch { active_high: bool, initial: bool },
}
impl PartModel {
    pub fn pins(&self) -> &[PinDef] {
        match self {
            PartModel::External(cfg) => &cfg.plugin.pins,
            PartModel::OctoNor => octo_nor::PINS,
            PartModel::Lan8742a { .. } => lan8742a::PINS,
            PartModel::St7789(_) => st7789::PINS,
            PartModel::Mpu9250 { .. } => mpu9250::PINS,
            PartModel::Ws2812(_) => {
                const P: &[PinDef] = &[
                    PinDef {
                        name: std::borrow::Cow::Borrowed("DIN"),
                        direction: PinDirection::Input,
                    },
                    PinDef {
                        name: std::borrow::Cow::Borrowed("DOUT"),
                        direction: PinDirection::Output,
                    },
                ];
                P
            }
            PartModel::Led { .. } => {
                const P: &[PinDef] = &[PinDef {
                    name: std::borrow::Cow::Borrowed("IN"),
                    direction: PinDirection::Input,
                }];
                P
            }
            _ => {
                const P: &[PinDef] = &[PinDef {
                    name: std::borrow::Cow::Borrowed("OUT"),
                    direction: PinDirection::Output,
                }];
                P
            }
        }
    }

    pub fn ws2812_strip(count: usize) -> Self {
        Self::Ws2812(Ws2812Config {
            count,
            ..Default::default()
        })
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PartInput {
    Custom { key: String, value: PartValue },
    Link(bool),
    Press(bool),
    SetSwitch(bool),
    ToggleSwitch,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PartValue {
    Bool(bool),
    Int(u64),
    Text(String),
    Signed(i64),
    Number(u64),
}
impl PartValue {
    pub fn from_json(v: &crate::adapters::json::JsonValue) -> Result<Self, &'static str> {
        use crate::adapters::json::JsonValue as V;
        Ok(match v {
            V::Bool(b) => Self::Bool(*b),
            V::String(s) => Self::Text(s.clone()),
            V::Float(f) => Self::Number(f.to_bits()),
            V::Int(i) if *i < 0 => Self::Signed(*i),
            _ => Self::Int(v.as_u64().ok_or("expected scalar")?),
        })
    }
}
/// Pure display observation, row-major RGB888. Not a network frame transport.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RgbFrame {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<[u8; 3]>,
}
impl RgbFrame {
    pub fn ppm(&self) -> Vec<u8> {
        let mut bytes = format!("P6\n{} {}\n255\n", self.width, self.height).into_bytes();
        bytes.extend_from_slice(self.rgb.as_flattened());
        bytes
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinDirection {
    Input,
    Bidirectional,
    Output,
    Power,
}
#[derive(Clone, Debug)]
pub struct PinDef {
    pub name: std::borrow::Cow<'static, str>,
    pub direction: PinDirection,
}
#[derive(Clone, Debug, PartialEq)]
enum State {
    SignalGenerator,
    External(Box<External>),
    Mpu9250(mpu9250::Mpu9250),
    OctoNor(octo_nor::Nor),
    Lan8742a(lan8742a::Lan8742a),
    St7789(Box<st7789::St7789>),
    Ws2812(ws2812::Ws2812),
    Led {
        lit: bool,
        known: bool,
        toggles: u64,
        last_change: u64,
    },
    Button {
        pressed: bool,
        closed: bool,
        left: u32,
        next: Option<u64>,
        presses: u64,
    },
    Switch {
        on: bool,
        flips: u64,
    },
}
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    model: PartModel,
    state: State,
    logs: Vec<(u64, String)>,
    diagnostics: Vec<PartDiagnostic>,
    time_exhausted: bool,
}
fn bounce_deadline(now: u64, ns: u64, hz: u64) -> Option<u64> {
    let ticks = (u128::from(ns) * u128::from(hz) / 4_000_000_000).max(1);
    u64::try_from(ticks)
        .ok()
        .and_then(|ticks| now.checked_add(ticks))
}
impl Part {
    pub fn new(model: PartModel) -> Result<Self, &'static str> {
        Self::construct(model, Some((0, 1)))
    }
    pub(crate) fn construct(
        mut model: PartModel,
        start: Option<(u64, u64)>,
    ) -> Result<Self, &'static str> {
        if let PartModel::External(cfg) = &mut model {
            if cfg.params_json.len() > plugin::LIMIT {
                return Err("plugin parameters exceed 1 MiB");
            }
            let v = crate::adapters::json::parse_json_strict(&cfg.params_json)
                .map_err(|_| "invalid plugin parameter JSON")?;
            cfg.params_json = cfg
                .plugin
                .meta
                .params(v.as_object().ok_or("expected plugin parameter object")?)
                .map_err(|_| "invalid plugin parameters")?;
        }
        let state = match model {
            PartModel::SignalGenerator(ref source) => {
                source.validate()?;
                State::SignalGenerator
            }
            PartModel::External(ref cfg) => State::External(Box::new(External::new(cfg, start)?)),
            PartModel::Mpu9250 { ad0 } => State::Mpu9250(mpu9250::Mpu9250::new(ad0)),
            PartModel::OctoNor => State::OctoNor(Default::default()),
            PartModel::Lan8742a { address, link_up } => {
                State::Lan8742a(lan8742a::Lan8742a::new(address, link_up)?)
            }
            PartModel::St7789(ref config) => State::St7789(Box::new(st7789::St7789::new(config)?)),
            PartModel::Ws2812(ref config) => State::Ws2812(ws2812::Ws2812::new(config)?),
            PartModel::Led { .. } => State::Led {
                lit: false,
                known: false,
                toggles: 0,
                last_change: 0,
            },
            PartModel::Button { .. } => State::Button {
                pressed: false,
                closed: false,
                left: 0,
                next: None,
                presses: 0,
            },
            PartModel::Switch { initial, .. } => State::Switch {
                on: initial,
                flips: 0,
            },
        };
        Ok(Self {
            model,
            state,
            logs: Vec::new(),
            diagnostics: Vec::new(),
            time_exhausted: false,
        })
    }
    pub fn pins(&self) -> &[PinDef] {
        self.model.pins()
    }
    pub(crate) fn external_config(&self) -> Option<&ExternalPartConfig> {
        if let PartModel::External(cfg) = &self.model {
            Some(cfg)
        } else {
            None
        }
    }
    pub(crate) fn prepare_restore(&mut self) -> plugin::R<()> {
        if let State::External(e) = &mut self.state {
            e.materialize(true)?
        }
        Ok(())
    }
    pub(crate) fn clock_change(&mut self, t: u64, old: u64, new: u64) {
        if let State::External(e) = &mut self.state {
            e.clock_change(t, old, new)
        } else if let Some(n) = self.nor_mut() {
            n.clock(t, old, new)
        }
    }
    pub(crate) fn deadline_at_hz(&self, hz: u64) -> Option<u64> {
        if let State::External(e) = &self.state {
            e.deadline_at_hz(hz)
        } else {
            self.next_deadline()
        }
    }
    pub fn kind(&self) -> &str {
        match self.model {
            PartModel::SignalGenerator(_) => "signal_generator",
            PartModel::External(ref cfg) => &cfg.plugin.meta.id,
            PartModel::OctoNor => "octo_nor",
            PartModel::Lan8742a { .. } => "lan8742a",
            PartModel::St7789(_) => "st7789",
            PartModel::Mpu9250 { .. } => "mpu9250",
            PartModel::Ws2812(_) => "ws2812b",
            PartModel::Led { .. } => "led",
            PartModel::Button { .. } => "button",
            PartModel::Switch { .. } => "switch",
        }
    }
    pub fn supports_input(&self, input: &PartInput) -> bool {
        matches!(
            (&self.model, input),
            (
                PartModel::External(_) | PartModel::Mpu9250 { .. },
                PartInput::Custom { .. }
            ) | (PartModel::Button { .. }, PartInput::Press(_))
                | (PartModel::Lan8742a { .. }, PartInput::Link(_))
                | (
                    PartModel::Switch { .. },
                    PartInput::SetSwitch(_) | PartInput::ToggleSwitch
                )
        )
    }
    pub(crate) fn generator(&self) -> Option<&Generator> {
        match &self.model {
            PartModel::SignalGenerator(g) => Some(g),
            _ => None,
        }
    }
    pub fn drive(&self, port: u8) -> Drive {
        if let State::External(e) = &self.state {
            return e.drive(port);
        }
        if let State::Mpu9250(m) = &self.state {
            return m.drive(port);
        }
        if let State::Lan8742a(phy) = &self.state {
            return phy.drive(usize::from(port));
        }
        if matches!(self.state, State::Ws2812(_)) && port == 1 {
            return Drive::Low;
        }
        if port != 0 {
            return Drive::HighZ;
        }
        let level = match (&self.model, &self.state) {
            (PartModel::Button { active_high, .. }, State::Button { closed: true, .. })
            | (PartModel::Switch { active_high, .. }, State::Switch { on: true, .. }) => {
                Some(*active_high)
            }
            _ => None,
        };
        match level {
            Some(true) => Drive::High,
            Some(false) => Drive::Low,
            None => Drive::HighZ,
        }
    }
    pub fn edge(&mut self, port: u8, level: Level, now: u64, hz: u64) -> bool {
        if let State::External(e) = &mut self.state {
            let result = e.call(
                now,
                hz,
                Event::Digital(
                    port.into(),
                    match level {
                        Level::Low => 0,
                        Level::High => 1,
                        Level::Floating => 2,
                        Level::Conflict => 3,
                    },
                ),
            );
            return self.plugin_effect(now, result);
        }
        if let State::Mpu9250(m) = &mut self.state {
            return m.edge(port, level);
        }
        if let State::Lan8742a(phy) = &mut self.state {
            if let Some(level) = level.as_bool() {
                let mut cx = PartContext {
                    now,
                    hz,
                    ..Default::default()
                };
                phy.edge(usize::from(port), level, &mut cx);
                let changed = cx.drive_changed;
                self.absorb(cx);
                return changed;
            }
            return false;
        }
        if let State::St7789(display) = &mut self.state {
            if usize::from(port) < st7789::PINS.len() {
                if let Some(level) = level.as_bool() {
                    let mut cx = PartContext {
                        now,
                        hz,
                        ..Default::default()
                    };
                    display.edge(usize::from(port), level, &mut cx);
                    self.absorb(cx);
                }
            }
            return false;
        }
        if port != 0 {
            return false;
        }
        let Some(level) = level.as_bool() else {
            return false;
        };
        if let State::Ws2812(strip) = &mut self.state {
            let mut cx = PartContext {
                now,
                hz,
                ..Default::default()
            };
            strip.edge(level, &mut cx);
            self.absorb(cx);
            return false;
        }
        if let (
            PartModel::Led { active_high, .. },
            State::Led {
                lit,
                known,
                toggles,
                last_change,
            },
        ) = (&self.model, &mut self.state)
        {
            let next = level == *active_high;
            if *known && next != *lit {
                *toggles = toggles.saturating_add(1);
            }
            if !*known || next != *lit {
                self.logs
                    .push((now, if next { "on" } else { "off" }.into()));
                *last_change = now;
            }
            *lit = next;
            *known = true;
        }
        false
    }
    pub(crate) fn is_fast_spi_rx_only(&self, scl_port: u8, sda_port: u8) -> bool {
        matches!(self.state, State::St7789(_)) && scl_port == 1 && sda_port == 2
    }
    pub(crate) fn is_display_only_input(&self) -> bool {
        matches!(self.state, State::St7789(_))
    }
    pub(crate) fn can_fast_spi(&self, idle_sck: bool) -> bool {
        match &self.state {
            State::St7789(display) => display.can_fast_spi(idle_sck),
            _ => false,
        }
    }
    pub(crate) fn can_batch_pixels(&self, first: u64, period: u64, hz: u64) -> bool {
        matches!(&self.state, State::St7789(d) if d.can_batch_pixels(first, period, hz))
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn fast_spi_bytes(
        &mut self,
        bytes: &[u8],
        first_rise: u64,
        bit_period: u64,
        byte_period: u64,
        final_sck: bool,
        final_mosi: bool,
        hz: u64,
    ) -> bool {
        if let State::St7789(display) = &mut self.state {
            let mut cx = PartContext {
                now: first_rise,
                hz,
                ..Default::default()
            };
            display.fast_spi_bytes(
                bytes,
                first_rise,
                bit_period,
                byte_period,
                final_sck,
                final_mosi,
                &mut cx,
            );
            self.absorb(cx);
            return true;
        }
        false
    }
    pub fn input(&mut self, input: PartInput, now: u64, hz: u64) -> Result<bool, &'static str> {
        if let (State::Lan8742a(phy), PartInput::Link(up)) = (&mut self.state, &input) {
            let mut cx = PartContext {
                now,
                hz,
                ..Default::default()
            };
            phy.set_link(*up, &mut cx);
            self.absorb(cx);
            return Ok(false);
        }
        match (&self.model, &mut self.state, input) {
            (_, State::External(e), PartInput::Custom { key, value }) => {
                use crate::adapters::json::{obj, JsonValue as V};
                let msg = obj([
                    ("key", V::String(key)),
                    ("value", crate::harness::part_value_to_json(&value)),
                ])
                .to_json_string();
                e.call(now, hz, Event::Input(msg.as_bytes()))
            }
            (_, State::Mpu9250(m), PartInput::Custom { key, value }) => {
                m.set_input(&key, &value)?;
                Ok(false)
            }

            (
                PartModel::Button { bounce_ns, .. },
                State::Button {
                    pressed,
                    closed,
                    left,
                    next,
                    presses,
                },
                PartInput::Press(value),
            ) => {
                if value == *pressed {
                    return Ok(false);
                }
                *pressed = value;
                if value {
                    *presses = presses.saturating_add(1);
                }
                self.logs
                    .push((now, if value { "pressed" } else { "released" }.into()));
                if *bounce_ns > 0 && hz > 0 {
                    *left = 4;
                    *closed = !*closed;
                    *next = bounce_deadline(now, *bounce_ns, hz);
                    self.time_exhausted |= next.is_none();
                } else {
                    *closed = value;
                }
                Ok(true)
            }
            (
                PartModel::Switch { .. },
                State::Switch { on, flips },
                command @ (PartInput::SetSwitch(_) | PartInput::ToggleSwitch),
            ) => {
                let value = match command {
                    PartInput::SetSwitch(value) => value,
                    _ => !*on,
                };
                if value == *on {
                    return Ok(false);
                }
                *on = value;
                *flips = flips.saturating_add(1);
                self.logs
                    .push((now, if value { "on" } else { "off" }.into()));
                Ok(true)
            }
            _ => Err("input is not supported by this part kind"),
        }
    }
    pub(crate) fn nor_mut(&mut self) -> Option<&mut octo_nor::Nor> {
        if let State::OctoNor(n) = &mut self.state {
            Some(n)
        } else {
            None
        }
    }
    pub(crate) fn nor(&self) -> Option<&octo_nor::Nor> {
        if let State::OctoNor(n) = &self.state {
            Some(n)
        } else {
            None
        }
    }
    pub fn next_deadline(&self) -> Option<u64> {
        match &self.state {
            State::OctoNor(n) => n.due(),
            State::External(e) => e.deadline(),
            State::Ws2812(strip) => strip.deadline(),
            State::Button { next, .. } => *next,
            _ => None,
        }
    }
    pub fn on_deadline(&mut self, now: u64, hz: u64) -> bool {
        if let Some(n) = self.nor_mut() {
            n.commit(now);
            return false;
        }
        if let State::External(e) = &mut self.state {
            let r = e.timer(now, hz);
            return self.plugin_effect(now, r);
        }
        if let State::Ws2812(strip) = &mut self.state {
            let mut cx = PartContext {
                now,
                hz,
                ..Default::default()
            };
            strip.timer(&mut cx);
            self.absorb(cx);
            return false;
        }
        if let (
            PartModel::Button { bounce_ns, .. },
            State::Button {
                pressed,
                closed,
                left,
                next,
                ..
            },
        ) = (&self.model, &mut self.state)
        {
            if *next != Some(now) {
                return false;
            }
            *left = left.saturating_sub(1);
            if *left == 0 {
                *closed = *pressed;
                *next = None;
            } else {
                *closed = !*closed;
                *next = bounce_deadline(now, *bounce_ns, hz);
                self.time_exhausted |= next.is_none();
            }
            return true;
        }
        false
    }
    fn plugin_effect(&mut self, now: u64, result: plugin::R<bool>) -> bool {
        result.unwrap_or_else(|e| {
            self.logs.push((now, e.into()));
            false
        })
    }
    fn absorb(&mut self, cx: PartContext) {
        self.logs.extend(cx.log.into_iter().map(|s| (cx.now, s)));
        self.diagnostics
            .extend(cx.diag.into_iter().map(|(kind, message)| PartDiagnostic {
                position: cx.now,
                kind,
                message,
            }));
        self.time_exhausted |= cx.time_exhausted;
    }
    pub fn take_diagnostics(&mut self) -> Vec<PartDiagnostic> {
        std::mem::take(&mut self.diagnostics)
    }
    pub fn take_log(&mut self) -> Vec<(u64, String)> {
        std::mem::take(&mut self.logs)
    }
    pub fn take_time_exhausted(&mut self) -> bool {
        std::mem::take(&mut self.time_exhausted)
    }
    pub fn phy_line(&self) -> Option<crate::fabric::frame::PhyLine> {
        match &self.state {
            State::Lan8742a(phy) => Some(phy.phy_line()),
            _ => None,
        }
    }
    pub fn gram(&self) -> Option<&[[u8; 3]]> {
        match &self.state {
            State::St7789(d) => Some(&d.ram),
            _ => None,
        }
    }
    pub fn register(&self, reg: u8) -> Option<u8> {
        match &self.state {
            State::Mpu9250(m) => m.register(reg),
            _ => None,
        }
    }
    pub fn diagnostics(&self) -> &[PartDiagnostic] {
        &self.diagnostics
    }
    pub fn frame(&self) -> Option<RgbFrame> {
        match &self.state {
            State::St7789(display) => Some(display.frame()),
            _ => None,
        }
    }
    pub fn view(&self) -> BTreeMap<String, PartValue> {
        if let State::External(e) = &self.state {
            return e.view();
        }
        match (&self.model, &self.state) {
            (_, State::SignalGenerator) => BTreeMap::new(),
            (_, State::OctoNor(n)) => {
                BTreeMap::from([("status".into(), PartValue::Int(n.status().into()))])
            }
            (_, State::Lan8742a(phy)) => phy.view(),
            (_, State::St7789(display)) => display.view(),
            (_, State::Mpu9250(m)) => m.view(),
            (_, State::Ws2812(strip)) => strip.view(),
            (
                PartModel::Led { color, .. },
                State::Led {
                    lit,
                    toggles,
                    last_change,
                    ..
                },
            ) => BTreeMap::from([
                ("on", PartValue::Bool(*lit)),
                ("color", PartValue::Text(color.clone())),
                ("toggles", PartValue::Int(*toggles)),
                ("last_change", PartValue::Int(*last_change)),
            ]),
            (
                _,
                State::Button {
                    pressed, presses, ..
                },
            ) => BTreeMap::from([
                ("pressed", PartValue::Bool(*pressed)),
                ("presses", PartValue::Int(*presses)),
            ]),
            (_, State::Switch { on, flips }) => BTreeMap::from([
                ("on", PartValue::Bool(*on)),
                ("flips", PartValue::Int(*flips)),
            ]),
            _ => unreachable!("part state created for its immutable model kind"),
        }
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect()
    }
}
