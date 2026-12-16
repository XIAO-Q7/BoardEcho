//! WS2812B pulse/latch semantics adapted from the project's legacy
//! parts/{decode,ws2812b}.rs at 4981cbc20f16e58e5753b6049dd592da37f1f3dc.
//! DOUT remains idle low: downstream waveform regeneration is not implemented.
use super::{PartContext, PartDiagnosticKind, PartValue};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ws2812ColorOrder {
    #[default]
    Grb,
    Rgb,
    Bgr,
    Brg,
}

impl Ws2812ColorOrder {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Grb => "grb",
            Self::Rgb => "rgb",
            Self::Bgr => "bgr",
            Self::Brg => "brg",
        }
    }
}

impl std::str::FromStr for Ws2812ColorOrder {
    type Err = &'static str;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "grb" => Ok(Self::Grb),
            "rgb" => Ok(Self::Rgb),
            "bgr" => Ok(Self::Bgr),
            "brg" => Ok(Self::Brg),
            _ => Err("color_order must be grb, rgb, bgr or brg"),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ws2812Config {
    pub count: usize,
    pub cols: usize,
    pub row_offset: usize,
    pub col_offset: usize,
    pub serpentine: bool,
    pub color_order: Ws2812ColorOrder,
}
impl Default for Ws2812Config {
    fn default() -> Self {
        Self {
            count: 1,
            cols: 0,
            row_offset: 0,
            col_offset: 0,
            serpentine: false,
            color_order: Default::default(),
        }
    }
}
impl Ws2812Config {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        if !(1..=4096).contains(&self.count) {
            return Err("WS2812 count must be 1..4096");
        }
        if self.cols > 256 {
            return Err("WS2812 cols must be 0..256");
        }
        if self.row_offset > 255 || self.col_offset > 255 {
            return Err("WS2812 row_offset and col_offset must be 0..255");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ws2812 {
    config: Ws2812Config,
    leds: Vec<[u8; 3]>,
    bits: Vec<bool>,
    level: bool,
    rise: Option<u64>,
    fall: Option<u64>,
    due: Option<u64>,
    frames: u64,
    bad_timing: u64,
    overflow_bits: u64,
    reported_bits: bool,
}
impl Ws2812 {
    pub fn new(config: &Ws2812Config) -> Result<Self, &'static str> {
        config.validate()?;
        Ok(Self {
            config: config.clone(),
            leds: vec![[0; 3]; config.count],
            bits: Vec::new(),
            level: false,
            rise: None,
            fall: None,
            due: None,
            frames: 0,
            bad_timing: 0,
            overflow_bits: 0,
            reported_bits: false,
        })
    }
    fn ns(ticks: u64, hz: u64) -> f64 {
        ticks as f64 * 1e9 / hz.max(1) as f64
    }
    fn bad(&mut self, cx: &mut PartContext, message: String) {
        self.bad_timing = self.bad_timing.saturating_add(1);
        if self.bad_timing <= 3 {
            cx.diag.push((PartDiagnosticKind::Ws2812Timing, message));
        }
    }
    pub fn edge(&mut self, level: bool, cx: &mut PartContext) {
        if level && self.due.is_some_and(|t| t <= cx.now) {
            let now = cx.now;
            cx.now = self.due.unwrap();
            self.latch(cx);
            cx.now = now;
        }
        if level == self.level {
            return;
        }
        self.level = level;
        if level {
            if let (Some(rise), Some(fall)) = (self.rise, self.fall) {
                let low = Self::ns(cx.now.saturating_sub(fall), cx.hz);
                let period = Self::ns(cx.now.saturating_sub(rise), cx.hz);
                if low < 50_000.0 && !(650.0..=1850.0).contains(&period) {
                    self.bad(
                        cx,
                        format!(
                            "bit {} period {period:.0} ns outside 1250+-600 ns",
                            self.bits.len()
                        ),
                    );
                }
            }
            self.rise = Some(cx.now);
            self.due = None;
        } else {
            self.fall = Some(cx.now);
            if let Some(rise) = self.rise {
                let width = Self::ns(cx.now.saturating_sub(rise), cx.hz);
                let bit = width > 600.0;
                self.bits.push(bit);
                if !(250.0..=550.0).contains(&width) && !(650.0..=950.0).contains(&width) {
                    self.bad(
                        cx,
                        format!(
                            "bit {} high pulse {width:.0} ns outside both valid windows",
                            self.bits.len() - 1
                        ),
                    );
                }
            }
            if !self.bits.is_empty() {
                let ticks = u128::from(cx.hz).div_ceil(20_000).max(1);
                self.due = u64::try_from(ticks)
                    .ok()
                    .and_then(|n| cx.now.checked_add(n));
                cx.time_exhausted |= self.due.is_none();
            }
        }
    }
    pub fn deadline(&self) -> Option<u64> {
        self.due
    }
    pub fn timer(&mut self, cx: &mut PartContext) {
        if self.due == Some(cx.now) {
            self.latch(cx);
        }
    }
    fn latch(&mut self, cx: &mut PartContext) {
        self.due = None;
        self.rise = None;
        let bits = std::mem::take(&mut self.bits);
        if bits.is_empty() {
            return;
        }
        let full = (bits.len() / 24).min(self.leds.len());
        for (i, led) in self.leds.iter_mut().take(full).enumerate() {
            let byte = |k: usize| {
                bits[i * 24 + k * 8..i * 24 + k * 8 + 8]
                    .iter()
                    .fold(0u8, |v, b| (v << 1) | u8::from(*b))
            };
            *led = match self.config.color_order {
                Ws2812ColorOrder::Grb => [byte(1), byte(0), byte(2)],
                Ws2812ColorOrder::Rgb => [byte(0), byte(1), byte(2)],
                Ws2812ColorOrder::Bgr => [byte(2), byte(1), byte(0)],
                Ws2812ColorOrder::Brg => [byte(1), byte(2), byte(0)],
            };
        }
        self.frames = self.frames.saturating_add(1);
        self.overflow_bits = bits.len().saturating_sub(self.leds.len() * 24) as u64;
        cx.log.push(format!(
            "latch frame {} ({} bits, {full} LEDs updated)",
            self.frames,
            bits.len()
        ));
        if (!bits.len().is_multiple_of(24) || self.overflow_bits != 0) && !self.reported_bits {
            self.reported_bits = true;
            cx.diag.push((
                PartDiagnosticKind::Ws2812Bits,
                format!(
                    "frame of {} bits for {} LEDs; {} overflow bits are not regenerated on DOUT",
                    bits.len(),
                    self.leds.len(),
                    self.overflow_bits
                ),
            ));
        }
    }
    pub fn view(&self) -> BTreeMap<&'static str, PartValue> {
        BTreeMap::from([
            ("count", PartValue::Int(self.leds.len() as u64)),
            ("cols", PartValue::Int(self.config.cols as u64)),
            ("row_offset", PartValue::Int(self.config.row_offset as u64)),
            ("col_offset", PartValue::Int(self.config.col_offset as u64)),
            ("serpentine", PartValue::Bool(self.config.serpentine)),
            (
                "color_order",
                PartValue::Text(self.config.color_order.as_str().into()),
            ),
            ("frames", PartValue::Int(self.frames)),
            (
                "rgb",
                PartValue::Text(
                    self.leds
                        .iter()
                        .map(|[r, g, b]| format!("{r:02x}{g:02x}{b:02x}"))
                        .collect::<Vec<_>>()
                        .join(","),
                ),
            ),
            ("bad_timing", PartValue::Int(self.bad_timing)),
            ("overflow_bits", PartValue::Int(self.overflow_bits)),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_latch_replays_with_layout_and_channel_order() {
        for (order, expected) in [
            ("grb", "341256"),
            ("rgb", "123456"),
            ("bgr", "563412"),
            ("brg", "345612"),
        ] {
            let config = Ws2812Config {
                count: 2,
                cols: 2,
                row_offset: 1,
                col_offset: 3,
                serpentine: true,
                color_order: order.parse().unwrap(),
            };
            let mut strip = Ws2812::new(&config).unwrap();
            let mut cx = PartContext {
                hz: 1_000_000_000,
                ..Default::default()
            };
            for i in (0..24).rev() {
                let t = (23 - i) * 1250;
                cx.now = t;
                strip.edge(true, &mut cx);
                cx.now += if 0x123456 & (1 << i) != 0 { 800 } else { 400 };
                strip.edge(false, &mut cx);
            }
            // Native checkpoints own a clone of peripheral state, including pending timers.
            let snapshot = strip.clone();
            cx.now = strip.deadline().unwrap();
            strip.timer(&mut cx);
            let mut restored = snapshot;
            restored.timer(&mut cx);
            assert_eq!(strip, restored);

            let view = strip.view();
            assert_eq!(view["rgb"], PartValue::Text(format!("{expected},000000")));
            for (key, n) in [
                ("count", 2),
                ("cols", 2),
                ("row_offset", 1),
                ("col_offset", 3),
                ("frames", 1),
                ("bad_timing", 0),
                ("overflow_bits", 0),
            ] {
                assert_eq!(view[key], PartValue::Int(n));
            }
            assert_eq!(view["serpentine"], PartValue::Bool(true));
            assert_eq!(view["color_order"], PartValue::Text(order.into()));
        }
    }
    #[test]
    fn invalid_config() {
        for (count, cols, row_offset, col_offset) in [
            (0, 0, 0, 0),
            (5000, 0, 0, 0),
            (1, 300, 0, 0),
            (1, 0, 300, 0),
            (1, 0, 0, 256),
        ] {
            assert!(Ws2812::new(&Ws2812Config {
                count,
                cols,
                row_offset,
                col_offset,
                ..Default::default()
            })
            .is_err());
        }
        assert!("gbr".parse::<Ws2812ColorOrder>().is_err());
    }
}
