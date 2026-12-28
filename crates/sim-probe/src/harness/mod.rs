//! Deterministic input, board configuration and replay.
pub mod yaml_config;

use std::{collections::BTreeMap, path::Path};

use crate::{
    adapters::json::{obj, parse_json, JsonValue},
    arch::IrqState,
    board::BoardConfig,
    chip::{CortexM4Minimal, Target},
    core::CpuRegisters,
    diagnostics::{DiagnosticTrap, SoftWarning},
    fabric::digital::{Drive, Level},
    fabric::frame::{CanFrame, FdFlags, FrameInput, UsbHostEvent},
    ip::{adc::AnalogValue, i2c::I2cFault, spi_v1::SpiFault},
    parts::{PartInput, PartValue},
    runtime::{RunReport, Runtime, RuntimeError, StopReason},
    SerialFault,
};

/// Built-in target presets addressable by CLI and Python clients.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetPreset {
    Esp32s3,
    Stm32f429zi,
    Stm32u585ci,
    Stm32h563zi,
    CortexM4Minimal,
    CortexM4Io,
    SystemF429,
    AcquisitionU585,
}

impl TargetPreset {
    pub const ALL: &'static [TargetPreset] = &[
        Self::Stm32f429zi,
        Self::Stm32u585ci,
        Self::Stm32h563zi,
        Self::CortexM4Minimal,
        Self::CortexM4Io,
        Self::Esp32s3,
        Self::SystemF429,
        Self::AcquisitionU585,
    ];

    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "esp32s3" => Ok(Self::Esp32s3),
            "stm32f429zi" | "f429" | "f429zi" => Ok(Self::Stm32f429zi),
            "stm32u585ci" | "u585" | "u585ci" => Ok(Self::Stm32u585ci),
            "stm32h563zi" | "stm32h563zit6" | "h563zi" => Ok(Self::Stm32h563zi),
            "cortex-m4-minimal" | "minimal" => Ok(Self::CortexM4Minimal),
            "cortex-m4-io" | "io" => Ok(Self::CortexM4Io),
            "system-f429" => Ok(Self::SystemF429),
            "acquisition-u585" => Ok(Self::AcquisitionU585),
            other => Err(format!("unknown target preset: {other}")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Esp32s3 => "esp32s3",
            Self::Stm32f429zi => "stm32f429zi",
            Self::Stm32u585ci => "stm32u585ci",
            Self::Stm32h563zi => "stm32h563zi",
            Self::CortexM4Minimal => "cortex-m4-minimal",
            Self::CortexM4Io => "cortex-m4-io",
            Self::SystemF429 => "system-f429",
            Self::AcquisitionU585 => "acquisition-u585",
        }
    }

    pub fn build_runtime(
        self,
        processors: &Path,
        image: &[u8],
        board: Option<BoardConfig>,
        use_reference_board: bool,
    ) -> Result<Runtime, RuntimeError> {
        self.build_runtime_at(
            processors,
            image,
            board,
            use_reference_board,
            Default::default(),
        )
    }
    pub fn builtin_board(self) -> BoardConfig {
        match self {
            Self::Stm32f429zi => Target::Stm32f429zi.reference_board(),
            Self::Stm32u585ci => Target::Stm32u585ci.reference_board(),
            Self::Stm32h563zi => Target::Stm32h563zi.reference_board(),
            _ => Default::default(),
        }
    }
    pub fn peripherals(self) -> crate::chip::ChipConfig {
        match self {
            Self::Stm32f429zi => Target::Stm32f429zi.peripherals(),
            Self::Stm32u585ci => Target::Stm32u585ci.peripherals(),
            Self::Stm32h563zi => Target::Stm32h563zi.peripherals(),
            Self::Esp32s3 => Target::Esp32s3.peripherals(),
            Self::CortexM4Minimal => CortexM4Minimal::peripherals(),
            Self::CortexM4Io => CortexM4Minimal::io_peripherals(),
            Self::SystemF429 => crate::chip::system::f429(),
            Self::AcquisitionU585 => crate::chip::acquisition::u585(),
        }
    }
    pub fn build_runtime_at(
        self,
        processors: &Path,
        image: &[u8],
        board: Option<BoardConfig>,
        use_reference_board: bool,
        placement: crate::core::ImagePlacement,
    ) -> Result<Runtime, RuntimeError> {
        if self == Self::Esp32s3 {
            return Err(RuntimeError::RequiresEsp32s3BootMode);
        }
        let board = board.unwrap_or_else(|| {
            if use_reference_board {
                self.builtin_board()
            } else {
                Default::default()
            }
        });
        match self {
            Self::Stm32f429zi => Runtime::for_target_at(
                processors,
                image,
                Target::Stm32f429zi,
                board,
                None,
                placement,
            ),
            Self::Stm32u585ci => Runtime::for_target_at(
                processors,
                image,
                Target::Stm32u585ci,
                board,
                None,
                placement,
            ),
            Self::Stm32h563zi => Runtime::for_target_at(
                processors,
                image,
                Target::Stm32h563zi,
                board,
                None,
                placement,
            ),
            _ => Runtime::with_board_at(processors, image, self.peripherals(), board, placement),
        }
    }
}

/// Unified typed external stimulus accepted by Harness & Session.
#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    Pin {
        pin: String,
        drive: Drive,
    },
    Voltage {
        pin: String,
        /// `Some(volts)` drives an analog voltage; `None` disconnects (High-Z).
        volts: Option<f64>,
    },
    PartInput {
        part: String,
        input: PartInput,
    },
    UsartByte {
        component: String,
        byte: u8,
        /// Bit 1 = framing error, bit 2 = noise error (matching `Machine::schedule_usart_byte`).
        flags: u32,
    },
    CanFrame {
        component: String,
        id: u32,
        extended: bool,
        rtr: bool,
        dlc: u8,
        data: Vec<u8>,
    },
    CanFdFrame {
        component: String,
        id: u32,
        extended: bool,
        brs: bool,
        esi: bool,
        dlc: u8,
        data: Vec<u8>,
    },
    Ethernet {
        component: String,
        frame: crate::fabric::frame::EthernetFrame,
    },
    UsbHost {
        component: String,
        event: UsbHostEvent,
    },
    SerialFault {
        component: String,
        fault: SerialFault,
    },
}

impl InputEvent {
    pub fn apply(&self, position: u64, rt: &mut Runtime) -> Result<(), String> {
        let mut m = rt.peripherals_mut();
        match self {
            Self::Pin { pin, drive } => m
                .schedule_pin(position, pin, *drive)
                .map_err(|e| format!("schedule_pin({pin}): {e:?}")),
            Self::Voltage { pin, volts } => {
                let val = match volts {
                    Some(v) => AnalogValue::Volts(*v),
                    None => AnalogValue::Floating,
                };
                m.schedule_voltage(position, pin, val)
                    .map_err(|e| format!("schedule_voltage({pin}): {e:?}"))
            }
            Self::PartInput { part, input } => {
                let id = m
                    .part_id(part)
                    .map_err(|e| format!("part_id({part}): {e:?}"))?;
                m.schedule_part_input(position, id, input.clone())
                    .map_err(|e| format!("schedule_part_input({part}): {e:?}"))
            }
            Self::UsartByte {
                component,
                byte,
                flags,
            } => {
                let id = m
                    .component_id(component)
                    .ok_or_else(|| format!("unknown component {component}"))?;
                m.schedule_usart_byte(position, id, *byte, *flags)
                    .map_err(|e| format!("schedule_usart_byte({component}): {e:?}"))
            }
            Self::CanFrame {
                component,
                id,
                extended,
                rtr,
                dlc,
                data,
            } => {
                let target = m
                    .component_id(component)
                    .ok_or_else(|| format!("unknown component {component}"))?;
                let frame = CanFrame::new(*id, *extended, *rtr, *dlc, data.clone())?;
                m.schedule_frame(position, target, FrameInput::Can(frame))
                    .map_err(|e| format!("schedule_frame({component}): {e:?}"))
            }
            Self::CanFdFrame {
                component,
                id,
                extended,
                brs,
                esi,
                dlc,
                data,
            } => {
                let target = m
                    .component_id(component)
                    .ok_or_else(|| format!("unknown component {component}"))?;
                let frame = CanFrame::fd(
                    *id,
                    *extended,
                    FdFlags {
                        brs: *brs,
                        esi: *esi,
                    },
                    *dlc,
                    data.clone(),
                )?;
                m.schedule_frame(position, target, FrameInput::Can(frame))
                    .map_err(|e| format!("schedule_frame({component}): {e:?}"))
            }
            Self::Ethernet { component, frame } => {
                let id = m
                    .component_id(component)
                    .ok_or_else(|| format!("unknown component {component}"))?;
                m.schedule_frame(position, id, FrameInput::Ethernet(frame.clone()))
                    .map_err(|e| format!("schedule_frame({component}): {e:?}"))
            }
            Self::UsbHost { component, event } => {
                let target = m
                    .component_id(component)
                    .ok_or_else(|| format!("unknown component {component}"))?;
                event.validate().map_err(str::to_owned)?;
                m.schedule_frame(position, target, FrameInput::Usb(event.clone()))
                    .map_err(|e| format!("schedule_frame({component}): {e:?}"))
            }
            Self::SerialFault { component, fault } => {
                let id = m
                    .component_id(component)
                    .ok_or_else(|| format!("unknown component {component}"))?;
                m.schedule_serial_fault(position, id, *fault)
                    .map_err(|e| format!("schedule_serial_fault({component}): {e:?}"))
            }
        }
    }

    pub fn to_json(&self) -> JsonValue {
        match self {
            Self::Pin { pin, drive } => obj([
                ("kind", JsonValue::String("pin".into())),
                ("pin", JsonValue::String(pin.clone())),
                ("drive", JsonValue::String(drive_to_str(*drive).into())),
            ]),
            Self::Voltage { pin, volts } => obj([
                ("kind", JsonValue::String("voltage".into())),
                ("pin", JsonValue::String(pin.clone())),
                ("volts", volts.map_or(JsonValue::Null, JsonValue::Float)),
            ]),
            Self::PartInput { part, input } => {
                let (action, value) = match *input {
                    PartInput::Link(b) => ("link", JsonValue::Bool(b)),
                    PartInput::Press(b) => ("press", JsonValue::Bool(b)),
                    PartInput::SetSwitch(b) => ("set", JsonValue::Bool(b)),
                    PartInput::Custom { ref key, ref value } => (
                        "custom",
                        obj([
                            ("key", JsonValue::String(key.clone())),
                            ("value", part_value_to_json(value)),
                        ]),
                    ),
                    PartInput::ToggleSwitch => ("toggle", JsonValue::Null),
                };
                obj([
                    ("kind", JsonValue::String("part".into())),
                    ("part", JsonValue::String(part.clone())),
                    ("action", JsonValue::String(action.into())),
                    ("value", value),
                ])
            }
            Self::UsartByte {
                component,
                byte,
                flags,
            } => obj([
                ("kind", JsonValue::String("usart_byte".into())),
                ("component", JsonValue::String(component.clone())),
                ("byte", JsonValue::Uint(u64::from(*byte))),
                ("flags", JsonValue::Uint(u64::from(*flags))),
            ]),
            Self::CanFrame {
                component,
                id,
                extended,
                rtr,
                dlc,
                data,
            } => obj([
                ("kind", JsonValue::String("can_frame".into())),
                ("component", JsonValue::String(component.clone())),
                ("id", JsonValue::Uint(u64::from(*id))),
                ("extended", JsonValue::Bool(*extended)),
                ("rtr", JsonValue::Bool(*rtr)),
                ("dlc", JsonValue::Uint(u64::from(*dlc))),
                (
                    "data",
                    JsonValue::Array(
                        data.iter()
                            .map(|&b| JsonValue::Uint(u64::from(b)))
                            .collect(),
                    ),
                ),
            ]),
            Self::CanFdFrame {
                component,
                id,
                extended,
                brs,
                esi,
                dlc,
                data,
            } => obj([
                ("kind", JsonValue::String("can_fd_frame".into())),
                ("component", JsonValue::String(component.clone())),
                ("id", JsonValue::Uint(u64::from(*id))),
                ("extended", JsonValue::Bool(*extended)),
                ("brs", JsonValue::Bool(*brs)),
                ("esi", JsonValue::Bool(*esi)),
                ("dlc", JsonValue::Uint(u64::from(*dlc))),
                (
                    "data",
                    JsonValue::Array(
                        data.iter()
                            .map(|&b| JsonValue::Uint(u64::from(b)))
                            .collect(),
                    ),
                ),
            ]),
            Self::Ethernet { component, frame } => {
                use crate::fabric::frame::EthernetFault;
                obj([
                    ("kind", JsonValue::String("ethernet".into())),
                    ("component", JsonValue::String(component.clone())),
                    (
                        "hex",
                        JsonValue::String(
                            frame.bytes().iter().map(|b| format!("{b:02x}")).collect(),
                        ),
                    ),
                    (
                        "fault",
                        JsonValue::String(
                            match frame.fault() {
                                EthernetFault::None => "none",
                                EthernetFault::BadFcs => "crc",
                                EthernetFault::PhyReceiveError => "rx_er",
                            }
                            .into(),
                        ),
                    ),
                ])
            }
            Self::UsbHost { component, event } => {
                let mut fields = vec![
                    ("kind", JsonValue::String("usb_host".into())),
                    ("component", JsonValue::String(component.clone())),
                ];
                match event {
                    UsbHostEvent::Reset => {
                        fields.push(("op", JsonValue::String("reset".into())));
                    }
                    UsbHostEvent::Sof { number } => {
                        fields.push(("op", JsonValue::String("sof".into())));
                        fields.push(("number", JsonValue::Uint(u64::from(*number))));
                    }
                    UsbHostEvent::Setup { endpoint, data } => {
                        fields.push(("op", JsonValue::String("setup".into())));
                        fields.push(("endpoint", JsonValue::Uint(u64::from(*endpoint))));
                        fields.push((
                            "data",
                            JsonValue::Array(
                                data.iter()
                                    .map(|&b| JsonValue::Uint(u64::from(b)))
                                    .collect(),
                            ),
                        ));
                    }
                    UsbHostEvent::Out { endpoint, data } => {
                        fields.push(("op", JsonValue::String("out".into())));
                        fields.push(("endpoint", JsonValue::Uint(u64::from(*endpoint))));
                        fields.push((
                            "data",
                            JsonValue::Array(
                                data.iter()
                                    .map(|&b| JsonValue::Uint(u64::from(b)))
                                    .collect(),
                            ),
                        ));
                    }
                    UsbHostEvent::In { endpoint } => {
                        fields.push(("op", JsonValue::String("in".into())));
                        fields.push(("endpoint", JsonValue::Uint(u64::from(*endpoint))));
                    }
                }
                obj(fields)
            }
            Self::SerialFault { component, fault } => obj([
                ("kind", JsonValue::String("serial_fault".into())),
                ("component", JsonValue::String(component.clone())),
                (
                    "fault",
                    JsonValue::String(serial_fault_to_str(*fault).into()),
                ),
            ]),
        }
    }

    pub fn from_json(v: &JsonValue) -> Result<Self, String> {
        let kind = v
            .get("kind")
            .and_then(JsonValue::as_str)
            .ok_or("input event missing string field 'kind'")?;
        match kind {
            "pin" => {
                let pin = req_str(v, "pin")?.to_owned();
                let drive = parse_drive(req_str(v, "drive")?)?;
                Ok(Self::Pin { pin, drive })
            }
            "voltage" => {
                let pin = req_str(v, "pin")?.to_owned();
                let volts = match v.get("volts") {
                    None | Some(JsonValue::Null) => None,
                    Some(x) => Some(x.as_f64().ok_or("voltage 'volts' must be number or null")?),
                };
                Ok(Self::Voltage { pin, volts })
            }
            "part" => {
                let part = req_str(v, "part")?.to_owned();
                let action = req_str(v, "action")?;
                let input = match action {
                    "link" => PartInput::Link(
                        v.get("value")
                            .and_then(JsonValue::as_bool)
                            .ok_or("part link requires bool 'value'")?,
                    ),
                    "press" => PartInput::Press(
                        v.get("value")
                            .and_then(JsonValue::as_bool)
                            .ok_or("part press requires bool 'value'")?,
                    ),
                    "set" | "set_switch" => PartInput::SetSwitch(
                        v.get("value")
                            .and_then(JsonValue::as_bool)
                            .ok_or("part set requires bool 'value'")?,
                    ),
                    "custom" => {
                        let data = v.get("value").ok_or("missing custom input")?;
                        PartInput::Custom {
                            key: req_str(data, "key")?.into(),
                            value: PartValue::from_json(
                                data.get("value").ok_or("missing custom value")?,
                            )?,
                        }
                    }
                    "toggle" | "toggle_switch" => PartInput::ToggleSwitch,
                    other => return Err(format!("unknown part action {other}")),
                };
                Ok(Self::PartInput { part, input })
            }
            "usart_byte" => {
                let component = req_str(v, "component")?.to_owned();
                let byte = u8::try_from(
                    v.get("byte")
                        .and_then(JsonValue::as_u64)
                        .ok_or("usart_byte requires u8 'byte'")?,
                )
                .map_err(|_| "byte out of 0..=255 range")?;
                let flags = v.get("flags").and_then(JsonValue::as_u64).unwrap_or(0) as u32;
                Ok(Self::UsartByte {
                    component,
                    byte,
                    flags,
                })
            }
            "can_frame" => {
                let component = req_str(v, "component")?.to_owned();
                let id = v
                    .get("id")
                    .and_then(JsonValue::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or("invalid CAN id")?;
                let boolean = |k| {
                    v.get(k)
                        .and_then(JsonValue::as_bool)
                        .ok_or_else(|| format!("missing CAN bool '{k}'"))
                };
                let extended = boolean("extended")?;
                let rtr = boolean("rtr")?;
                let bytes = v
                    .get("data")
                    .and_then(JsonValue::as_array)
                    .ok_or("missing CAN data")?;
                if bytes.len() > 8 {
                    return Err("CAN payload exceeds 8 bytes".into());
                }
                let byte = |v: &JsonValue| {
                    v.as_u64()
                        .and_then(|n| u8::try_from(n).ok())
                        .ok_or("invalid CAN byte")
                };
                let data = bytes.iter().map(byte).collect::<Result<Vec<_>, _>>()?;
                let dlc = match v.get("dlc") {
                    Some(n) => byte(n)?,
                    None if !rtr => data.len() as u8,
                    None => return Err("CAN remote request requires DLC".into()),
                };
                CanFrame::validate(id, extended, rtr, dlc, &data)?;
                Ok(Self::CanFrame {
                    component,
                    id,
                    extended,
                    rtr,
                    dlc,
                    data,
                })
            }
            "can_fd_frame" => {
                const FD_LENS: [usize; 16] =
                    [0, 1, 2, 3, 4, 5, 6, 7, 8, 12, 16, 20, 24, 32, 48, 64];
                let component = req_str(v, "component")?.to_owned();
                let id = v
                    .get("id")
                    .and_then(JsonValue::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or("invalid CAN FD id")?;
                let extended = v
                    .get("extended")
                    .and_then(JsonValue::as_bool)
                    .unwrap_or(false);
                let brs = v.get("brs").and_then(JsonValue::as_bool).unwrap_or(false);
                let esi = v.get("esi").and_then(JsonValue::as_bool).unwrap_or(false);
                let bytes = v
                    .get("data")
                    .and_then(JsonValue::as_array)
                    .ok_or("missing CAN FD data")?;
                if bytes.len() > 64 {
                    return Err("CAN FD payload exceeds 64 bytes".into());
                }
                let byte = |v: &JsonValue| {
                    v.as_u64()
                        .and_then(|n| u8::try_from(n).ok())
                        .ok_or("invalid CAN FD byte")
                };
                let data = bytes.iter().map(byte).collect::<Result<Vec<_>, _>>()?;
                let dlc = match v.get("dlc") {
                    Some(n) => byte(n)?,
                    None => FD_LENS
                        .iter()
                        .position(|&l| l == data.len())
                        .map(|i| i as u8)
                        .ok_or("CAN FD data length must be one of 0..=8,12,16,20,24,32,48,64")?,
                };
                CanFrame::fd(id, extended, FdFlags { brs, esi }, dlc, data.clone())?;
                Ok(Self::CanFdFrame {
                    component,
                    id,
                    extended,
                    brs,
                    esi,
                    dlc,
                    data,
                })
            }
            "ethernet" => {
                use crate::fabric::frame::{EthernetFault, EthernetFrame};
                let component = req_str(v, "component")?.to_owned();
                let fault = match v
                    .get("fault")
                    .map(|_| req_str(v, "fault"))
                    .transpose()?
                    .unwrap_or("none")
                {
                    "none" => EthernetFault::None,
                    "crc" => EthernetFault::BadFcs,
                    "rx_er" => EthernetFault::PhyReceiveError,
                    _ => return Err("invalid Ethernet fault".into()),
                };
                let hex = req_str(v, "hex")?;
                if hex.len() > 8192 {
                    return Err("oversize Ethernet input".into());
                }
                Ok(Self::Ethernet {
                    component,
                    frame: EthernetFrame::new(parse_hex_bytes(hex)?, fault)?,
                })
            }
            "usb_host" => {
                let component = req_str(v, "component")?.to_owned();
                let op = req_str(v, "op")?;
                let parse_ep = || -> Result<u8, String> {
                    let ep = match v.get("endpoint") {
                        Some(value) => value.as_u64().ok_or("invalid USB endpoint number")?,
                        None => 0,
                    };
                    u8::try_from(ep).map_err(|_| "USB endpoint out of range".to_owned())
                };
                let parse_bytes = |limit: usize| -> Result<Vec<u8>, String> {
                    let arr = v
                        .get("data")
                        .and_then(JsonValue::as_array)
                        .ok_or("missing USB 'data' byte array")?;
                    if arr.len() > limit {
                        return Err(format!("USB payload exceeds {limit} bytes"));
                    }
                    arr.iter()
                        .map(|x| {
                            x.as_u64()
                                .and_then(|n| u8::try_from(n).ok())
                                .ok_or_else(|| "invalid USB byte".to_owned())
                        })
                        .collect()
                };
                let event = match op {
                    "reset" => UsbHostEvent::Reset,
                    "sof" => UsbHostEvent::Sof {
                        number: v
                            .get("number")
                            .and_then(JsonValue::as_u64)
                            .and_then(|n| u16::try_from(n).ok())
                            .ok_or("invalid USB frame number")?,
                    },
                    "setup" => {
                        let endpoint = parse_ep()?;
                        let raw = parse_bytes(8)?;
                        let data: [u8; 8] = raw
                            .try_into()
                            .map_err(|_| "USB setup packet requires exactly 8 bytes".to_owned())?;
                        UsbHostEvent::Setup { endpoint, data }
                    }
                    "out" => {
                        let endpoint = parse_ep()?;
                        let data = parse_bytes(1023)?;
                        UsbHostEvent::Out { endpoint, data }
                    }
                    "in" => UsbHostEvent::In {
                        endpoint: parse_ep()?,
                    },
                    other => return Err(format!("unknown USB host op {other}")),
                };
                event.validate().map_err(str::to_owned)?;
                Ok(Self::UsbHost { component, event })
            }
            "serial_fault" => {
                let component = req_str(v, "component")?.to_owned();
                let fault = parse_serial_fault(req_str(v, "fault")?)?;
                Ok(Self::SerialFault { component, fault })
            }
            other => Err(format!("unknown input event kind {other}")),
        }
    }
}

fn req_str<'a>(v: &'a JsonValue, key: &str) -> Result<&'a str, String> {
    v.get(key)
        .and_then(JsonValue::as_str)
        .ok_or_else(|| format!("missing string field '{key}'"))
}

pub fn drive_to_str(d: Drive) -> &'static str {
    match d {
        Drive::High => "high",
        Drive::Low => "low",
        Drive::HighZ => "hiz",
    }
}

pub fn parse_drive(s: &str) -> Result<Drive, String> {
    match s.to_ascii_lowercase().as_str() {
        "1" | "h" | "high" => Ok(Drive::High),
        "0" | "l" | "low" => Ok(Drive::Low),
        "z" | "hiz" | "float" | "release" => Ok(Drive::HighZ),
        other => Err(format!(
            "drive must be high|low|hiz (or 1|0|Z), got {other}"
        )),
    }
}

pub fn level_to_str(l: Level) -> &'static str {
    match l {
        Level::High => "high",
        Level::Low => "low",
        Level::Floating => "floating",
        Level::Conflict => "conflict",
    }
}

fn serial_fault_to_str(f: SerialFault) -> &'static str {
    match f {
        SerialFault::Spi(SpiFault::ModeFault) => "spi_mode_fault",
        SerialFault::Spi(SpiFault::Overrun) => "spi_overrun",
        SerialFault::I2c(I2cFault::Nack) => "i2c_nack",
        SerialFault::I2c(I2cFault::ArbitrationLost) => "i2c_arbitration_lost",
    }
}

fn parse_serial_fault(s: &str) -> Result<SerialFault, String> {
    match s {
        "spi_mode_fault" => Ok(SerialFault::Spi(SpiFault::ModeFault)),
        "spi_overrun" => Ok(SerialFault::Spi(SpiFault::Overrun)),
        "i2c_nack" => Ok(SerialFault::I2c(I2cFault::Nack)),
        "i2c_arbitration_lost" => Ok(SerialFault::I2c(I2cFault::ArbitrationLost)),
        other => Err(format!("unknown serial fault {other}")),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecordedInput {
    pub position: u64,
    pub seq: u64,
    pub event: InputEvent,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InputTranscript {
    pub version: u32,
    pub entries: Vec<RecordedInput>,
}

impl Default for InputTranscript {
    fn default() -> Self {
        Self {
            version: 1,
            entries: Vec::new(),
        }
    }
}

impl InputTranscript {
    pub fn to_json_value(&self) -> JsonValue {
        obj([
            ("version", JsonValue::Uint(u64::from(self.version))),
            (
                "entries",
                JsonValue::Array(
                    self.entries
                        .iter()
                        .map(|e| {
                            obj([
                                ("position", JsonValue::Uint(e.position)),
                                ("seq", JsonValue::Uint(e.seq)),
                                ("event", e.event.to_json()),
                            ])
                        })
                        .collect(),
                ),
            ),
        ])
    }

    pub fn to_json(&self) -> String {
        self.to_json_value().to_json_string()
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let root = parse_json(text)?;
        Self::from_json_value(&root)
    }

    pub fn from_json_value(root: &JsonValue) -> Result<Self, String> {
        let version = root.get("version").and_then(JsonValue::as_u64).unwrap_or(1) as u32;
        if version != 1 {
            return Err(format!("unsupported transcript version {version}"));
        }
        let arr = root
            .get("entries")
            .and_then(JsonValue::as_array)
            .ok_or("transcript missing array 'entries'")?;
        let mut entries = Vec::with_capacity(arr.len());
        for (i, item) in arr.iter().enumerate() {
            let position = item
                .get("position")
                .and_then(JsonValue::as_u64)
                .ok_or_else(|| format!("entry[{i}] missing u64 'position'"))?;
            let seq = item
                .get("seq")
                .and_then(JsonValue::as_u64)
                .unwrap_or(i as u64 + 1);
            let ev_val = item
                .get("event")
                .ok_or_else(|| format!("entry[{i}] missing 'event'"))?;
            let event = InputEvent::from_json(ev_val)?;
            entries.push(RecordedInput {
                position,
                seq,
                event,
            });
        }
        Ok(Self { version, entries })
    }
}

pub fn registers_to_json(regs: &CpuRegisters) -> JsonValue {
    let mut map = BTreeMap::new();
    for (i, &val) in regs.r.iter().enumerate() {
        map.insert(format!("r{i}"), JsonValue::Uint(u64::from(val)));
    }
    map.insert("sp".into(), JsonValue::Uint(u64::from(regs.sp)));
    map.insert("lr".into(), JsonValue::Uint(u64::from(regs.lr)));
    map.insert("pc".into(), JsonValue::Uint(u64::from(regs.pc)));
    map.insert("xpsr".into(), JsonValue::Uint(u64::from(regs.xpsr)));
    map.insert("msp".into(), JsonValue::Uint(u64::from(regs.msp)));
    map.insert("psp".into(), JsonValue::Uint(u64::from(regs.psp)));
    map.insert("primask".into(), JsonValue::Uint(u64::from(regs.primask)));
    map.insert("basepri".into(), JsonValue::Uint(u64::from(regs.basepri)));
    map.insert(
        "faultmask".into(),
        JsonValue::Uint(u64::from(regs.faultmask)),
    );
    map.insert("control".into(), JsonValue::Uint(u64::from(regs.control)));
    map.insert("msplim".into(), JsonValue::Uint(u64::from(regs.msplim)));
    map.insert("psplim".into(), JsonValue::Uint(u64::from(regs.psplim)));
    JsonValue::Object(map)
}

pub fn irq_to_json(index: usize, irq: &IrqState) -> JsonValue {
    obj([
        ("irq", JsonValue::Uint(index as u64)),
        ("enabled", JsonValue::Bool(irq.enabled)),
        ("pending", JsonValue::Bool(irq.pending)),
        ("active", JsonValue::Bool(irq.active)),
        ("source_level", JsonValue::Bool(irq.source_level)),
        ("priority", JsonValue::Uint(u64::from(irq.priority))),
    ])
}

pub fn diagnostic_trap_to_json(t: &DiagnosticTrap) -> JsonValue {
    obj([
        ("kind", JsonValue::String(t.kind.into())),
        ("action", JsonValue::String(t.action.as_str().into())),
        ("position", JsonValue::Uint(t.position)),
        ("occurrences", JsonValue::Uint(t.warning.occurrences)),
        ("detail", JsonValue::String(format!("{:?}", t.warning.kind))),
    ])
}

pub fn stop_reason_to_json(reason: &StopReason) -> JsonValue {
    match reason {
        StopReason::Idle => obj([("kind", JsonValue::String("Idle".into()))]),
        StopReason::InstructionBudget => {
            obj([("kind", JsonValue::String("InstructionBudget".into()))])
        }
        StopReason::LogicalBudget => obj([("kind", JsonValue::String("LogicalBudget".into()))]),
        StopReason::EventBudget => obj([("kind", JsonValue::String("EventBudget".into()))]),
        StopReason::Cancelled => obj([("kind", JsonValue::String("Cancelled".into()))]),
        StopReason::Breakpoint => obj([("kind", JsonValue::String("Breakpoint".into()))]),
        StopReason::Watchpoint { address, kind } => obj([
            ("kind", JsonValue::String("Watchpoint".into())),
            ("address", JsonValue::Uint(*address)),
            ("watch_kind", JsonValue::String(format!("{kind:?}"))),
        ]),
        StopReason::DiagnosticPause(t) => obj([
            ("kind", JsonValue::String("DiagnosticPause".into())),
            ("trap", diagnostic_trap_to_json(t)),
        ]),
        StopReason::DiagnosticStop(t) => obj([
            ("kind", JsonValue::String("DiagnosticStop".into())),
            ("trap", diagnostic_trap_to_json(t)),
        ]),
        StopReason::NoProgress => obj([("kind", JsonValue::String("NoProgress".into()))]),
        StopReason::ExecutionError(msg) => obj([
            ("kind", JsonValue::String("ExecutionError".into())),
            ("message", JsonValue::String(msg.clone())),
        ]),
    }
}

pub fn run_report_to_json(rep: &RunReport) -> JsonValue {
    obj([
        ("stop_reason", stop_reason_to_json(&rep.reason)),
        ("executed", JsonValue::Uint(rep.executed)),
        ("position", JsonValue::Uint(rep.position)),
        ("clock_hz", JsonValue::Uint(rep.clock_hz)),
        (
            "simulated_seconds",
            JsonValue::Float(rep.elapsed_model_seconds),
        ),
        (
            "wall_elapsed_ms",
            JsonValue::Float(rep.wall_elapsed.as_secs_f64() * 1000.0),
        ),
        (
            "events_processed",
            JsonValue::Uint(rep.events_processed as u64),
        ),
        ("pending_events", JsonValue::Uint(rep.pending_events as u64)),
        ("stable_boundary", JsonValue::Bool(rep.stable_boundary)),
        ("sleeping", JsonValue::Bool(rep.sleeping)),
        (
            "validation_limited",
            JsonValue::Bool(rep.validation_limited),
        ),
        (
            "soft_warning_records",
            JsonValue::Uint(rep.soft_warning_records as u64),
        ),
    ])
}

pub fn soft_warning_to_json(w: &SoftWarning) -> JsonValue {
    obj([
        ("kind", JsonValue::String(w.kind.legacy_kind().into())),
        ("detail", JsonValue::String(format!("{:?}", w.kind))),
        ("source", JsonValue::String(format!("{:?}", w.source))),
        ("first_position", JsonValue::Uint(w.first_position)),
        ("last_position", JsonValue::Uint(w.last_position)),
        ("occurrences", JsonValue::Uint(w.occurrences)),
        (
            "continuation_rule",
            JsonValue::String(w.kind.continuation_rule().into()),
        ),
    ])
}

pub fn part_value_to_json(v: &PartValue) -> JsonValue {
    match v {
        PartValue::Bool(b) => JsonValue::Bool(*b),
        PartValue::Int(u) => JsonValue::Uint(*u),
        PartValue::Signed(i) => JsonValue::Int(*i),
        PartValue::Number(bits) => JsonValue::Float(f64::from_bits(*bits)),
        PartValue::Text(s) => JsonValue::String(s.clone()),
    }
}

pub fn parse_hex_bytes(s: &str) -> Result<Vec<u8>, String> {
    let trimmed = s.trim();
    let body = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    let clean: String = body.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if !clean.len().is_multiple_of(2) {
        return Err(format!("odd-length hex string: {s:?}"));
    }
    let mut out = Vec::with_capacity(clean.len() / 2);
    let (chunks, _) = clean.as_bytes().as_chunks::<2>();
    for chunk in chunks {
        let pair = std::str::from_utf8(chunk).map_err(|_| format!("non-utf8 hex: {s:?}"))?;
        let byte = u8::from_str_radix(pair, 16)
            .map_err(|_| format!("invalid hex byte {pair:?} in {s:?}"))?;
        out.push(byte);
    }
    Ok(out)
}
