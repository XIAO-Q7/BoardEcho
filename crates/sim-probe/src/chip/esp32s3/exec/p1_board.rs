//! Optional S3 daughterboard. Endpoints are physical GPIOs, independent of matrix routing.
use crate::chip::esp32s3::{
    pads::{Nets, Pads, Signals},
    RamMachine,
};
use crate::{
    board::NetConfig,
    fabric::digital::{Level, Pull},
    parts::{Part, PartModel, St7789Config},
};
use std::cell::Ref;

pub const P1_BOARD: &str = "s3-st7789-mpu9250";
pub const P7_BOARD: &str = "s3-st7789-mpu9250-ws2812b";
#[derive(Clone, Debug, PartialEq)]
pub struct P7Wiring {
    pub carrier: P1Wiring,
    pub din: Option<u8>,
    pub count: usize,
}
impl Default for P7Wiring {
    fn default() -> Self {
        Self {
            carrier: Default::default(),
            din: Some(48),
            count: 8,
        }
    }
}

pub(super) const HZ: u64 = 480_000_000;
#[derive(Clone, Debug, PartialEq)]
pub struct P1Wiring {
    /// CS, SCL, SDA, DC, RES, BLK in the ST7789 part's port order.
    pub lcd: [Option<u8>; 6],
    /// SDA, SCL in the MPU9250 part's port order.
    pub imu: [Option<u8>; 2],
    pub ad0: bool,
    /// Optional passive jumper between GPIO7 and GPIO13.
    pub spi_jumper: bool,
}
impl Default for P1Wiring {
    fn default() -> Self {
        Self {
            lcd: [10, 12, 11, 4, 5, 6].map(Some),
            imu: [8, 9].map(Some),
            ad0: false,
            spi_jumper: false,
        }
    }
}
impl P1Wiring {
    fn nets(&self) -> Result<Nets, String> {
        let mut used = 0u64;
        for &pin in self.lcd.iter().chain(&self.imu).flatten() {
            if !Pads::valid(pin.into()) {
                return Err(format!("invalid P1 GPIO{pin}"));
            }
            if used & (1 << pin) != 0 {
                return Err(format!("duplicate P1 GPIO{pin}"));
            }
            used |= 1 << pin;
        }
        // Pulls stay on the carrier when a peripheral cable is unplugged.
        let mut nets = Vec::from([8, 9, 10].map(|n| NetConfig {
            pins: vec![format!("mcu.GPIO{n}")],
            pull: Pull::Up,
        }));
        if self.spi_jumper {
            nets.push(NetConfig {
                pins: vec!["mcu.GPIO7".into(), "mcu.GPIO13".into()],
                pull: Pull::Down,
            });
        }
        Nets::compile(&nets)
    }
    fn identity(&self, nets: &Nets) -> String {
        let mut bytes = nets.identity().into_bytes();
        for p in self.lcd.iter().chain(&self.imu) {
            bytes.push(p.unwrap_or(255));
        }
        bytes.push(self.ad0.into());
        crate::adapters::json::sha256_hex(&bytes)
    }
}
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct Legacy {
    wiring: P1Wiring,
    lcd: Part,
    imu: Part,
    seen: [Level; 8],
    strip: Option<(Option<u8>, Level, Part)>,
}
impl Legacy {
    pub(in crate::chip::esp32s3) fn non_display_inputs(&self) -> u64 {
        self.wiring
            .imu
            .into_iter()
            .flatten()
            .chain(self.strip.as_ref().and_then(|s| s.0))
            .fold(0, |pins, pin| pins | (1 << pin))
    }
    pub(in crate::chip::esp32s3) fn deadline(&self) -> Option<u64> {
        self.strip.as_ref()?.2.next_deadline()
    }
    pub(in crate::chip::esp32s3) fn compatible(&self, other: &Self, now: u64) -> bool {
        self.wiring == other.wiring
            && match (&self.strip, &other.strip) {
                (None, None) => true,
                (Some((a, level, p)), Some((b, _, q))) => {
                    a == b
                        && matches!(p.view().get("count"), Some(count) if Some(count) == q.view().get("count"))
                        && p.next_deadline()
                            .is_none_or(|t| *level != Level::High && t > now && t - now <= 24_000)
                }
                _ => false,
            }
    }
    fn level(pads: &Pads, signals: &Signals, pin: Option<u8>) -> Level {
        pin.and_then(|n| pads.level(n.into(), signals))
            .unwrap_or(Level::Floating)
    }
    pub(in crate::chip::esp32s3) fn settle(
        &mut self,
        pads: &mut Pads,
        signals: &Signals,
        now: u64,
    ) {
        if let Some((din, old, part)) = &mut self.strip {
            if part.next_deadline() == Some(now) {
                part.on_deadline(now, HZ);
            }
            let level = Self::level(pads, signals, *din);
            if level != *old {
                *old = level;
                part.edge(0, level, now, HZ);
            }
        }
        // CS and sidebands/data must be stable when the display samples SCL.
        for p in [0, 4, 5, 3, 2, 1] {
            let level = Self::level(pads, signals, self.wiring.lcd[p]);
            if self.seen[p] != level {
                self.seen[p] = level;
                self.lcd.edge(p as u8, level, now, HZ);
            }
        }
        // Lower SCL before changing data; set data before a rising clock.
        // On a falling edge the target can change its SDA driver. Resolve again
        // before delivering SDA or allowing the master to sample it.
        let clk = Self::level(pads, signals, self.wiring.imu[1]);
        let order = if clk == Level::Low { [1, 0] } else { [0, 1] };
        for p in order {
            let level = Self::level(pads, signals, self.wiring.imu[p]);
            if self.seen[6 + p] != level {
                self.seen[6 + p] = level;
                if self.imu.edge(p as u8, level, now, HZ) {
                    if let Some(n) = self.wiring.imu[0] {
                        pads.part_drive[n as usize] = self.imu.drive(0);
                    }
                }
            }
        }
    }
}
impl RamMachine {
    pub fn with_p7_board(self, w: P7Wiring) -> Result<Self, String> {
        if let Some(pin) = w.din {
            if !Pads::valid(pin.into())
                || (w.carrier.spi_jumper && matches!(pin, 7 | 13))
                || w.carrier
                    .lcd
                    .iter()
                    .chain(&w.carrier.imu)
                    .any(|p| *p == Some(pin))
            {
                return Err("invalid or duplicate WS2812B DIN".into());
            }
        }
        let strip = Part::new(PartModel::ws2812_strip(w.count))?;
        let mut m = self.with_p1_board(w.carrier)?;
        let mut bytes = b"s3-p7-wiring:v1".to_vec();
        bytes.extend((m.signature.wiring.len() as u32).to_le_bytes());
        bytes.extend(m.signature.wiring.as_bytes());
        bytes.push(w.din.unwrap_or(255));
        bytes.extend((w.count as u32).to_le_bytes());
        m.signature.board = P7_BOARD;
        m.signature.wiring = crate::adapters::json::sha256_hex(&bytes);
        m.signature
            .parts
            .push_str(&format!(";ws2812b:v1/{}", w.count));
        let mut d = m.devices.borrow_mut();
        let Some(Board::Legacy(board)) = d.board.as_deref_mut() else {
            unreachable!()
        };
        board.strip = Some((w.din, Level::Floating, strip));
        d.cache_uart_inputs();
        d.refresh_lines(0);
        drop(d);
        Ok(m)
    }
    pub fn with_p1_board(mut self, wiring: P1Wiring) -> Result<Self, String> {
        if self.virtual_quanta() != 0
            || self.signature.sdmmc_sockets != 0
            || self.devices.borrow().board.is_some()
        {
            return Err("P1 board must be assembled once before boot".into());
        }
        let nets = wiring.nets()?;
        let config = St7789Config::default();
        self.signature.board = P1_BOARD;
        self.signature.wiring = wiring.identity(&nets);
        self.signature.parts = format!(
            "st7789:v1:{}x{}+{}+{}:mx{}:my{}:bgr{}:ips{}:hz{:x};mpu9250:v1",
            config.width,
            config.height,
            config.col_offset,
            config.row_offset,
            config.mirror_x,
            config.mirror_y,
            config.bgr_panel,
            config.ips,
            config.max_spi_hz.to_bits()
        );
        let board = Legacy {
            imu: Part::new(PartModel::Mpu9250 { ad0: wiring.ad0 })?,
            lcd: Part::new(PartModel::St7789(config))?,
            wiring,
            seen: [Level::Floating; 8],
            strip: None,
        };
        {
            let mut d = self.devices.borrow_mut();
            d.pads.nets = nets;
            d.board = Some(Box::new(Board::Legacy(Box::new(board))));
            d.cache_uart_inputs();
            d.refresh_lines(0);
        }
        self.rebase_pads();
        Ok(self)
    }
    /// Non-consuming view; does not drive lines, advance time or clear diagnostics.
    pub fn board_part(&self, name: &str) -> Option<Ref<'_, Part>> {
        Ref::filter_map(self.devices.borrow(), |d| {
            let b = match d.board.as_deref()? {
                Board::Legacy(b) => b,
                Board::Circuit(c) => return c.part(name),
            };
            match name {
                "st7789" => Some(&b.lcd),
                "mpu9250" => Some(&b.imu),
                "ws2812b" => Some(&b.strip.as_ref()?.2),
                _ => None,
            }
        })
        .ok()
    }
}

#[cfg(test)]
mod snapshot_tests {
    use super::super::wave7_tests::{machine, same};
    use super::*;
    #[test]
    fn strip_profile_and_corrupt_part_rejected_before_commit() {
        let base = || machine(&[6, 255, 255]);
        let board = || base().with_p7_board(P7Wiring::default()).unwrap();
        let mut m = board();
        let mut reference = board();
        let mut wrong = board();
        {
            let mut d = wrong.devices.borrow_mut();
            let Some(Board::Legacy(b)) = d.board.as_deref_mut() else {
                unreachable!()
            };
            b.strip.as_mut().unwrap().2 = Part::new(PartModel::Mpu9250 { ad0: false }).unwrap();
        }
        for (cp, field) in [
            (wrong.checkpoint(), "board payload"),
            (
                base()
                    .with_p1_board(P1Wiring::default())
                    .unwrap()
                    .checkpoint(),
                "board",
            ),
        ] {
            assert_eq!(m.restore(&cp).unwrap_err().field, field);
            same(&mut m, &mut reference);
        }
    }
}

#[path = "circuit.rs"]
mod circuit;
use circuit::Circuit;
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) enum Board {
    Legacy(Box<Legacy>),
    Circuit(Circuit),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::chip::esp32s3) enum S3FastSpiTarget {
    Legacy,
    Circuit {
        part_idx: usize,
        sck_net: usize,
        mosi_net: usize,
    },
}

impl Board {
    pub(in crate::chip::esp32s3) fn non_display_inputs(&self) -> u64 {
        match self {
            Self::Legacy(b) => b.non_display_inputs(),
            Self::Circuit(c) => c.non_display_inputs(),
        }
    }
    pub(in crate::chip::esp32s3) fn fast_spi_display_target(
        &self,
        sck_pad: u8,
        mosi_pad: u8,
    ) -> Option<S3FastSpiTarget> {
        match self {
            Self::Legacy(b) => {
                if b.wiring.lcd[1] == Some(sck_pad) && b.wiring.lcd[2] == Some(mosi_pad) {
                    Some(S3FastSpiTarget::Legacy)
                } else {
                    None
                }
            }
            Self::Circuit(c) => {
                let (part_idx, _, _, sck_net, mosi_net) =
                    c.fast_spi_display_target(sck_pad, mosi_pad)?;
                Some(S3FastSpiTarget::Circuit {
                    part_idx,
                    sck_net,
                    mosi_net,
                })
            }
        }
    }
    pub(in crate::chip::esp32s3) fn spi_edge(
        &mut self,
        target: S3FastSpiTarget,
        clock: bool,
        high: bool,
        now: u64,
    ) {
        let level = if high { Level::High } else { Level::Low };
        match (self, target) {
            (Self::Legacy(b), S3FastSpiTarget::Legacy) => {
                let pin = if clock { 1 } else { 2 };
                if b.seen[pin] != level {
                    b.seen[pin] = level;
                    b.lcd.edge(pin as u8, level, now, HZ);
                }
            }
            (
                Self::Circuit(c),
                S3FastSpiTarget::Circuit {
                    sck_net, mosi_net, ..
                },
            ) => {
                c.spi_edge(if clock { sck_net } else { mosi_net }, level, now);
            }
            _ => unreachable!("display route does not match the mounted board"),
        }
    }
    pub(in crate::chip::esp32s3) fn can_fast_spi(
        &self,
        target: S3FastSpiTarget,
        idle_sck: bool,
        first: u64,
        period: u64,
    ) -> bool {
        let part = match (self, target) {
            (Self::Legacy(b), S3FastSpiTarget::Legacy) => Some(&b.lcd),
            (Self::Circuit(c), S3FastSpiTarget::Circuit { part_idx, .. }) => c.spi_part(part_idx),
            _ => None,
        };
        part.is_some_and(|p| p.can_fast_spi(idle_sck) && p.can_batch_pixels(first, period, HZ))
    }
    #[allow(clippy::too_many_arguments)]
    pub(in crate::chip::esp32s3) fn deliver_fast_spi(
        &mut self,
        target: S3FastSpiTarget,
        bytes: &[u8],
        first_rise: u64,
        bit_period: u64,
        byte_period: u64,
        final_sck: bool,
        final_mosi: bool,
    ) -> bool {
        match (self, target) {
            (Self::Legacy(b), S3FastSpiTarget::Legacy) => {
                let ok = b.lcd.fast_spi_bytes(
                    bytes,
                    first_rise,
                    bit_period,
                    byte_period,
                    final_sck,
                    final_mosi,
                    HZ,
                );
                if ok {
                    b.seen[1] = if final_sck { Level::High } else { Level::Low };
                    b.seen[2] = if final_mosi { Level::High } else { Level::Low };
                }
                ok
            }
            (
                Self::Circuit(c),
                S3FastSpiTarget::Circuit {
                    part_idx,
                    sck_net,
                    mosi_net,
                },
            ) => c.deliver_fast_spi(
                part_idx,
                sck_net,
                mosi_net,
                bytes,
                first_rise,
                bit_period,
                byte_period,
                final_sck,
                final_mosi,
            ),
            _ => false,
        }
    }
    pub(in crate::chip::esp32s3) fn deadline(&self) -> Option<u64> {
        match self {
            Self::Legacy(b) => b.deadline(),
            Self::Circuit(c) => c.deadline(),
        }
    }
    pub(in crate::chip::esp32s3) fn compatible(&self, other: &Self, now: u64) -> bool {
        match (self, other) {
            (Self::Legacy(b), Self::Legacy(c)) => b.compatible(c, now),
            (Self::Circuit(b), Self::Circuit(c)) => b.identity == c.identity,
            _ => false,
        }
    }
    pub(in crate::chip::esp32s3) fn settle(
        &mut self,
        pads: &mut Pads,
        signals: &Signals,
        now: u64,
    ) {
        match self {
            Self::Legacy(b) => b.settle(pads, signals, now),
            Self::Circuit(c) => c.settle(pads, signals, now),
        }
    }
}
