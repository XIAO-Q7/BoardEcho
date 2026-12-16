//! Board-owned external devices and typed handles. Wiring is compiled by the
//! existing digital Fabric; Board itself is not a second electrical resolver.
mod machine;
use crate::{
    diagnostics::{SoftWarningKind, SoftWarnings, WarningSource},
    fabric::digital::{Drive, Level, Pull},
    parts::{Part, PartModel, PartValue, PinDirection},
    ConfigError, Error,
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PartId {
    pub(crate) generation: u64,
    pub(crate) index: usize,
}
#[derive(Clone, Debug)]
pub struct PartConfig {
    pub name: String,
    pub model: PartModel,
}
#[derive(Clone, Debug)]
pub struct NetConfig {
    pub pins: Vec<String>,
    pub pull: Pull,
}
#[derive(Clone, Debug, Default)]
pub struct BoardConfig {
    pub parts: Vec<PartConfig>,
    pub nets: Vec<NetConfig>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardLog {
    pub part: PartId,
    pub name: String,
    pub position: u64,
    pub message: String,
}
#[derive(Clone, Debug)]
pub(crate) struct NamedPart {
    pub name: String,
    pub model: Part,
    seen: Vec<Option<Level>>,
}
#[derive(Clone, Debug, Default)]
pub(crate) struct Board {
    pub generation: u64,
    pub parts: Vec<NamedPart>,
    names: BTreeMap<String, usize>,
}
impl Board {
    pub fn new(config: &BoardConfig, generation: u64) -> Result<Self, ConfigError> {
        Self::construct(config, generation, Some((0, 1)))
    }
    pub(crate) fn construct(
        config: &BoardConfig,
        generation: u64,
        start: Option<(u64, u64)>,
    ) -> Result<Self, ConfigError> {
        let mut board = Self {
            generation,
            ..Self::default()
        };
        for (i, c) in config.parts.iter().enumerate() {
            if c.name.is_empty()
                || c.name == "mcu"
                || !c
                    .name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
                || board.names.contains_key(&c.name)
            {
                return Err(ConfigError::new(
                    format!("board.parts[{i}].name"),
                    "invalid, reserved or duplicate part name",
                ));
            }
            let model = Part::construct(c.model.clone(), start)
                .map_err(|message| ConfigError::new(format!("board.parts[{i}]"), message))?;
            let seen = vec![None; model.pins().len()];
            board.names.insert(c.name.clone(), i);
            board.parts.push(NamedPart {
                name: c.name.clone(),
                model,
                seen,
            });
        }
        Ok(board)
    }
    pub fn id(&self, name: &str) -> Option<PartId> {
        self.names.get(name).map(|index| PartId {
            generation: self.generation,
            index: *index,
        })
    }
    pub fn get(&self, id: PartId) -> Result<&Part, Error> {
        if id.generation != self.generation {
            return Err(Error::StalePart(id));
        }
        self.parts
            .get(id.index)
            .map(|p| &p.model)
            .ok_or(Error::StalePart(id))
    }
    pub fn get_mut(&mut self, id: PartId) -> Result<&mut Part, Error> {
        if id.generation != self.generation {
            return Err(Error::StalePart(id));
        }
        self.parts
            .get_mut(id.index)
            .map(|p| &mut p.model)
            .ok_or(Error::StalePart(id))
    }
    pub fn endpoint(&self, name: &str) -> Result<(PartId, u8), ConfigError> {
        let (owner, pin) = name
            .split_once('.')
            .ok_or_else(|| ConfigError::new("board.net", "expected part.PIN or mcu.PAn"))?;
        let id = self
            .id(owner)
            .ok_or_else(|| ConfigError::new("board.net", format!("unknown part {owner}")))?;
        let port = self.parts[id.index]
            .model
            .pins()
            .iter()
            .position(|p| p.name == pin)
            .ok_or_else(|| ConfigError::new("board.net", format!("unknown part pin {name}")))?;
        if self.parts[id.index]
            .model
            .external_config()
            .is_some_and(|cfg| cfg.plugin.meta.ports[port].kind != 1)
        {
            return Err(ConfigError::new(
                "board.net",
                format!("non-digital port {name} on a digital net"),
            ));
        }
        Ok((
            id,
            u8::try_from(port).map_err(|_| ConfigError::new("board.net", "too many part ports"))?,
        ))
    }
    pub fn drive(&self, id: PartId, port: u8) -> Drive {
        self.get(id).map_or(Drive::HighZ, |p| p.drive(port))
    }
    pub fn deadlines(&self, hz: u64) -> impl Iterator<Item = (PartId, u64)> + '_ {
        self.parts.iter().enumerate().filter_map(move |(index, p)| {
            p.model.deadline_at_hz(hz).map(|at| {
                (
                    PartId {
                        generation: self.generation,
                        index,
                    },
                    at,
                )
            })
        })
    }
    pub fn view(&self, id: PartId) -> Result<BTreeMap<String, PartValue>, Error> {
        Ok(self.get(id)?.view())
    }
    pub fn deliver(
        &mut self,
        id: PartId,
        port: u8,
        level: Level,
        now: u64,
        hz: u64,
        warnings: &mut SoftWarnings,
    ) -> bool {
        if id.generation != self.generation {
            return false;
        }
        let p = &mut self.parts[id.index];
        let old = p.seen[usize::from(port)];
        p.seen[usize::from(port)] = Some(level);
        if !matches!(
            p.model.pins()[usize::from(port)].direction,
            PinDirection::Input | PinDirection::Bidirectional
        ) {
            return false;
        }
        if level.as_bool().is_none() {
            if old != Some(level) {
                warnings.record(
                    now,
                    WarningSource::Part(id),
                    SoftWarningKind::UnknownPartInput { port, level },
                );
            }
            if p.model.external_config().is_none() {
                return false;
            }
        }
        if old == Some(level) {
            return false;
        }
        p.model.edge(port, level, now, hz)
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn deliver_fast_spi(
        &mut self,
        id: PartId,
        scl_port: u8,
        sda_port: u8,
        bytes: &[u8],
        first_rise: u64,
        bit_period: u64,
        byte_period: u64,
        final_sck: bool,
        final_mosi: bool,
        hz: u64,
    ) -> bool {
        if id.generation != self.generation {
            return false;
        }
        let Some(p) = self.parts.get_mut(id.index) else {
            return false;
        };
        let ok = p.model.fast_spi_bytes(
            bytes,
            first_rise,
            bit_period,
            byte_period,
            final_sck,
            final_mosi,
            hz,
        );
        if ok {
            p.seen[usize::from(scl_port)] = Some(if final_sck { Level::High } else { Level::Low });
            p.seen[usize::from(sda_port)] = Some(if final_mosi { Level::High } else { Level::Low });
        }
        ok
    }
}

impl BoardConfig {
    /// Resolve the same electrical fabric as a live machine without executing plugin code.
    pub fn validate_wiring(&self, chip: crate::chip::ChipConfig) -> Result<(), ConfigError> {
        let board = Board::construct(self, 1, None)?;
        let mut assembly = chip.assemble()?;
        assembly
            .pins
            .configure_board(self, &board, &assembly.domains.analog)?;
        Ok(())
    }
}
