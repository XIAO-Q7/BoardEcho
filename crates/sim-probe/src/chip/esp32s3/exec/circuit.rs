//! Carrier wiring uses the same pad resolver and part models as built-in carriers.
use super::{Board, Nets, Pads, RamMachine, Signals, HZ};
use crate::{
    board::{BoardConfig, NetConfig},
    fabric::digital::{resolve, Drive, Level, Pull},
    parts::{Part, PartInput},
};
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct Circuit {
    pub(super) identity: String,
    parts: Vec<(String, Part)>,
    // MCU pad (optional), part endpoints, weak pull, last settled level.
    nets: Vec<CircuitNet>,
}
#[derive(Clone, PartialEq)]
struct CircuitNet {
    pad: Option<u8>,
    ends: Vec<(usize, u8)>,
    pull: Pull,
    level: Option<Level>,
}
impl Circuit {
    /// Pads connected to any non-display part (including buttons, IMU, WS2812, and
    /// all external `.part.wasm` plugins). Pads wired solely to receive-only display
    /// parts (ST7789) are excluded so private SPI batching / fast-SPI can activate.
    pub(super) fn non_display_inputs(&self) -> u64 {
        self.nets
            .iter()
            .filter(|n| {
                n.ends
                    .iter()
                    .any(|&(i, _)| !self.parts[i].1.is_display_only_input())
            })
            .filter_map(|n| n.pad)
            .fold(0, |mask, p| mask | 1 << p)
    }
    pub(super) fn fast_spi_display_target(
        &self,
        sck_pad: u8,
        mosi_pad: u8,
    ) -> Option<(usize, u8, u8, usize, usize)> {
        let sck_net = self.nets.iter().position(|n| n.pad == Some(sck_pad))?;
        let mosi_net = self.nets.iter().position(|n| n.pad == Some(mosi_pad))?;
        if self.nets[sck_net].ends.len() != 1 || self.nets[mosi_net].ends.len() != 1 {
            return None;
        }
        let (part_idx, scl_port) = self.nets[sck_net].ends[0];
        let (part_idx2, sda_port) = self.nets[mosi_net].ends[0];
        if part_idx != part_idx2 {
            return None;
        }
        if !self.parts[part_idx]
            .1
            .is_fast_spi_rx_only(scl_port, sda_port)
        {
            return None;
        }
        Some((part_idx, scl_port, sda_port, sck_net, mosi_net))
    }
    pub(super) fn spi_part(&self, part_idx: usize) -> Option<&Part> {
        self.parts.get(part_idx).map(|(_, p)| p)
    }
    // fast_spi_display_target proves this net has exactly one receive-only
    // endpoint. Update the same history used by settle() on the next edge.
    pub(super) fn spi_edge(&mut self, net: usize, level: Level, now: u64) {
        let wire = &mut self.nets[net];
        if wire.level != Some(level) {
            wire.level = Some(level);
            let (part, pin) = wire.ends[0];
            self.parts[part].1.edge(pin, level, now, HZ);
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn deliver_fast_spi(
        &mut self,
        part_idx: usize,
        sck_net: usize,
        mosi_net: usize,
        bytes: &[u8],
        first_rise: u64,
        bit_period: u64,
        byte_period: u64,
        final_sck: bool,
        final_mosi: bool,
    ) -> bool {
        let Some((_, part)) = self.parts.get_mut(part_idx) else {
            return false;
        };
        let ok = part.fast_spi_bytes(
            bytes,
            first_rise,
            bit_period,
            byte_period,
            final_sck,
            final_mosi,
            HZ,
        );
        if ok {
            self.nets[sck_net].level = Some(if final_sck { Level::High } else { Level::Low });
            self.nets[mosi_net].level = Some(if final_mosi { Level::High } else { Level::Low });
        }
        ok
    }
    pub(super) fn deadline(&self) -> Option<u64> {
        self.parts
            .iter()
            .filter_map(|(_, p)| p.deadline_at_hz(HZ))
            .min()
    }
    pub(super) fn part(&self, name: &str) -> Option<&Part> {
        Some(&self.parts.iter().find(|(n, _)| n == name)?.1)
    }
    pub(super) fn settle(&mut self, pads: &mut Pads, signals: &Signals, now: u64) {
        for (_, p) in &mut self.parts {
            if p.deadline_at_hz(HZ).is_some_and(|t| t <= now) {
                p.on_deadline(now, HZ);
            }
        }
        // Feed changed output drives back through the nets at this timestamp.
        for _ in 0..=self.nets.len() {
            let mut changed = false;
            for net in &mut self.nets {
                let mut high = false;
                let mut low = false;
                for &(i, k) in &net.ends {
                    match self.parts[i].1.drive(k) {
                        Drive::High => high = true,
                        Drive::Low => low = true,
                        _ => (),
                    }
                }
                let level = if let Some(n) = net.pad {
                    pads.part_drive[n as usize] = if low {
                        Drive::Low
                    } else if high {
                        Drive::High
                    } else {
                        Drive::HighZ
                    };
                    if high && low {
                        Level::Conflict
                    } else {
                        pads.level(n.into(), signals).unwrap_or(Level::Floating)
                    }
                } else {
                    resolve(
                        &[
                            if high { Drive::High } else { Drive::HighZ },
                            if low { Drive::Low } else { Drive::HighZ },
                        ],
                        &[net.pull],
                    )
                };
                if net.level != Some(level) {
                    net.level = Some(level);
                    for &(i, k) in &net.ends {
                        changed |= self.parts[i].1.edge(k, level, now, HZ);
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }
}
impl RamMachine {
    pub fn mount_circuit(&mut self, b: &BoardConfig) -> Result<(), String> {
        if b.parts.is_empty() && b.nets.is_empty() {
            return Ok(());
        }
        if self.virtual_quanta() != 0
            || self.devices.borrow().board.is_some()
            || self.signature.sdmmc_sockets != 0
        {
            return Err("mount circuit before boot on an empty board".into());
        }
        let media = crate::chip::esp32s3::PsramProfile::parse(self.signature.psram_profile)
            .unwrap_or_default();
        use crate::chip::Esp32S3Pack;
        crate::chip::pack::validate_pins(
            b,
            &Esp32S3Pack::pads(&Esp32S3Pack::default_gpios(media)),
        )?;
        let parts = b
            .parts
            .iter()
            .map(|p| Ok((p.name.clone(), Part::new(p.model.clone())?)))
            .collect::<Result<Vec<_>, String>>()?;
        let mut nets = Vec::new();
        let mut pad_nets = Vec::new();
        for n in &b.nets {
            let mut pad = None;
            let mut ends = Vec::new();
            for pin in &n.pins {
                if let Some(v) = pin.strip_prefix("gpio.") {
                    if pad
                        .replace(v.parse::<u8>().map_err(|_| "invalid GPIO")?)
                        .is_some()
                    {
                        return Err("short between MCU pads".into());
                    }
                } else {
                    let (id, k) = pin.split_once('.').ok_or("invalid part pin")?;
                    let i = parts
                        .iter()
                        .position(|(name, _)| name == id)
                        .ok_or("unknown part")?;
                    let k = parts[i]
                        .1
                        .pins()
                        .iter()
                        .position(|p| p.name == k)
                        .ok_or("unknown part pin")?;
                    ends.push((i, k as u8));
                }
            }
            if let Some(nr) = pad {
                pad_nets.push(NetConfig {
                    pins: vec![format!("mcu.GPIO{nr}")],
                    pull: n.pull,
                });
            }
            nets.push(CircuitNet {
                pad,
                ends,
                pull: n.pull,
                level: None,
            });
        }
        let wiring = Nets::compile(&pad_nets)?;
        let identity = crate::adapters::json::sha256_hex(format!("{b:?}").as_bytes());
        self.signature.board = "tb-board/1";
        self.signature.wiring = identity.clone();
        {
            let mut d = self.devices.borrow_mut();
            d.pads.nets = wiring;
            d.board = Some(Box::new(Board::Circuit(Circuit {
                identity,
                parts,
                nets,
            })));
            d.cache_uart_inputs();
            d.refresh_lines(0);
        }
        self.rebase_pads();
        Ok(())
    }
    pub fn circuit_parts(&self) -> Option<Vec<String>> {
        let d = self.devices.borrow();
        let Board::Circuit(c) = d.board.as_deref()? else {
            return None;
        };
        Some(c.parts.iter().map(|p| p.0.clone()).collect())
    }
    pub fn circuit_input(&mut self, id: &str, input: PartInput) -> Result<(), String> {
        let now = self.virtual_quanta();
        let mut d = self.devices.borrow_mut();
        let Some(Board::Circuit(c)) = d.board.as_deref_mut() else {
            return Err("no circuit mounted".into());
        };
        c.parts
            .iter_mut()
            .find(|p| p.0 == id)
            .ok_or("unknown part")?
            .1
            .input(input, now, HZ)?;
        d.refresh_lines(now);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        chip::{esp32s3::wave7_tests::machine, ChipPack},
        parts::PartValue,
    };
    #[test]
    fn configured_reference_strip_replays_a_pending_latch() {
        let recipe = r#"schema = "tb-chip/1"
[chip]
id = "test-matrix"
name = "Matrix"
mcu = "ESP32-S3"
extends = "esp32s3"
[[reference_board.part]]
id = "strip"
type = "ws2812"
params = { count = 16, cols = 4, row_offset = 1, col_offset = 2, serpentine = true, color_order = "brg" }
[[reference_board.part]]
id = "signal"
type = "switch"
[[reference_board.net]]
pins = ["signal.OUT", "strip.DIN"]
pull = "down"
"#;
        let pack = ChipPack::from_toml_str(recipe).unwrap();
        let mut m = machine(&[6, 255, 255]);
        m.mount_circuit(pack.reference_board()).unwrap();
        m.circuit_input("signal", PartInput::SetSwitch(true))
            .unwrap();
        m.run_budget(200, u64::MAX).unwrap();
        m.circuit_input("signal", PartInput::SetSwitch(false))
            .unwrap();
        let cp = m.checkpoint();
        let view = |m: &RamMachine| m.board_part("strip").unwrap().view();
        let pending = view(&m);
        assert_eq!(pending["frames"], PartValue::Int(0));
        assert_eq!(pending["color_order"], PartValue::Text("brg".into()));
        m.run_budget(26_000, u64::MAX).unwrap();
        let latched = view(&m);
        assert_eq!(latched["frames"], PartValue::Int(1));
        m.restore(&cp).unwrap();
        assert_eq!(view(&m), pending);
        m.run_budget(26_000, u64::MAX).unwrap();
        assert_eq!(view(&m), latched);
    }
}
