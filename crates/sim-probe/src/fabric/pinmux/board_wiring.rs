use super::{Net, PinId, PinMux};
use crate::{
    board::{Board, BoardConfig, PartId},
    fabric::digital::{Level, Pull},
    ConfigError,
};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Endpoint {
    Mcu(PinId),
    Part(PartId, u8),
}
struct Group {
    pins: Vec<PinId>,
    parts: Vec<(PartId, u8)>,
    pulls: Vec<Pull>,
}
impl PinMux {
    fn board_endpoint(&self, name: &str, board: &Board) -> Result<Endpoint, ConfigError> {
        if let Some(pin) = self.names.get(name) {
            return Ok(Endpoint::Mcu(*pin));
        }
        if let Some(label) = name.strip_prefix("mcu.") {
            let bytes = label.as_bytes();
            if !label.is_ascii()
                || bytes.len() < 3
                || bytes[0] != b'P'
                || !(b'A'..=b'P').contains(&bytes[1])
            {
                return Err(ConfigError::new(
                    "board.net",
                    format!("invalid MCU pin {name}"),
                ));
            }
            let index = label[2..]
                .parse::<u8>()
                .ok()
                .filter(|n| *n < 16)
                .ok_or_else(|| ConfigError::new("board.net", format!("invalid MCU pin {name}")))?;
            let port = bytes[1] - b'A';
            return self
                .pins
                .iter()
                .position(|p| p.port == port && p.index == index)
                .map(|i| Endpoint::Mcu(PinId(i)))
                .ok_or_else(|| {
                    ConfigError::new("board.net", format!("MCU pin absent from chip: {name}"))
                });
        }
        let (part, port) = board.endpoint(name)?;
        Ok(Endpoint::Part(part, port))
    }
    pub(crate) fn configure_board(
        &mut self,
        config: &BoardConfig,
        board: &Board,
        analog: &[(crate::ComponentId, u8, PinId)],
    ) -> Result<Vec<usize>, ConfigError> {
        let mut groups: Vec<_> = self
            .chip_nets
            .iter()
            .map(|pins| Group {
                pins: pins.clone(),
                parts: Vec::new(),
                pulls: Vec::new(),
            })
            .collect();
        let mut seen = BTreeSet::new();
        for (i, net) in config.nets.iter().enumerate() {
            if net.pins.is_empty() {
                return Err(ConfigError::new(
                    format!("board.nets[{i}]"),
                    "net needs an endpoint",
                ));
            }
            let mut group = Group {
                pins: Vec::new(),
                parts: Vec::new(),
                pulls: vec![net.pull],
            };
            for name in &net.pins {
                let endpoint = self.board_endpoint(name, board)?;
                if !seen.insert(endpoint) {
                    return Err(ConfigError::new(
                        format!("board.nets[{i}]"),
                        "endpoint belongs to more than one board net",
                    ));
                }
                match endpoint {
                    Endpoint::Mcu(pin) => group.pins.push(pin),
                    Endpoint::Part(part, port) => group.parts.push((part, port)),
                }
            }
            let overlaps: Vec<_> = groups
                .iter()
                .enumerate()
                .filter_map(|(i, g)| g.pins.iter().any(|p| group.pins.contains(p)).then_some(i))
                .collect();
            for index in overlaps.into_iter().rev() {
                let other = groups.remove(index);
                group.pins.extend(other.pins);
                group.parts.extend(other.parts);
                group.pulls.extend(other.pulls);
            }
            group.pins.sort();
            group.pins.dedup();
            groups.push(group);
        }
        let previous: Vec<_> = self.pins.iter().map(|p| self.nets[p.net].level).collect();
        let mut nets = Vec::new();
        for group in groups {
            if group
                .parts
                .iter()
                .any(|&(id, _)| board.get(id).is_ok_and(|p| p.generator().is_some()))
                && (group.parts.len() != 1
                    || group.pins.len() != 1
                    || !analog.iter().any(|&(_, _, pin)| pin == group.pins[0])
                    || group.pulls.iter().any(|p| *p != Pull::None))
            {
                return Err(ConfigError::new(
                    "board.net",
                    "Connect one signal generator directly to an ADC pin without a pull resistor",
                ));
            }
            let level = group
                .pins
                .first()
                .map(|p| previous[p.0])
                .filter(|level| group.pins.iter().all(|p| previous[p.0] == *level))
                .unwrap_or(Level::Floating);
            for &pin in &group.pins {
                self.pins[pin.0].net = nets.len();
            }
            nets.push(Net {
                pins: group.pins,
                parts: group.parts,
                board_pulls: group.pulls,
                level,
                dirty: false,
                strong_conflict: false,
            });
        }
        self.nets = nets;
        let mut dirty = Vec::new();
        for i in 0..self.nets.len() {
            self.dirty(i, &mut dirty);
        }
        Ok(dirty)
    }
    pub(crate) fn part_changed(&mut self, id: PartId) -> Vec<usize> {
        let mut dirty = Vec::new();
        for i in 0..self.nets.len() {
            if self.nets[i].parts.iter().any(|(part, _)| *part == id) {
                self.dirty(i, &mut dirty);
            }
        }
        dirty
    }
}

impl crate::Machine {
    pub(crate) fn wired_pin_level(&self, name: &str) -> Result<Level, crate::Error> {
        if let Ok(level) = self.pin_level(name) {
            return Ok(level);
        }
        if let Ok(endpoint) = self.board.endpoint(name) {
            if let Some(net) = self.pins.nets.iter().find(|n| n.parts.contains(&endpoint)) {
                return Ok(net.level);
            }
        }
        Err(crate::Error::UnknownPin(name.into()))
    }

    /// Snapshot the resolved levels at named GPIOs and connected board endpoints.
    pub(crate) fn wired_pin_levels(&self) -> Vec<(String, Level)> {
        let mut levels = Vec::new();
        for (name, &id) in &self.pins.names {
            let pin = &self.pins.pins[id.0];
            levels.push((
                format!("{name} (mcu.P{}{})", char::from(b'A' + pin.port), pin.index),
                self.pins.level(id),
            ));
        }
        for net in &self.pins.nets {
            for &(id, port) in &net.parts {
                let part = &self.board.parts[id.index];
                levels.push((
                    format!("{}.{}", part.name, part.model.pins()[port as usize].name),
                    net.level,
                ));
            }
        }
        levels
    }
}
