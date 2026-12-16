//! Rising-edge SPI byte decoder adapted from project-owned legacy parts/decode.rs
//! at 4981cbc20f16e58e5753b6049dd592da37f1f3dc.
/// SPI slave decoder (mode 0/3 sampling on the rising SCK edge, MSB first), 8-bit units, with
/// chip select (active low) and a D/CX-style side signal latched with the 8th bit (ST7789 4-line
/// serial: "D/CX is sampled at the 8th rising SCL edge").
#[derive(Default, Debug, Clone, PartialEq)]
pub struct SpiSlave {
    pub cs: bool,
    pub sck: bool,
    sh: u8,
    n: u8,
    pub bytes: u64,
    /// SCK rising edges while CS is high (ignored by the device, often a CS bug)
    pub clocks_without_cs: u64,
    /// CS released in the middle of a byte
    pub partial_bytes: u64,
    /// shortest SCK period seen (core cycles), for the max-clock check
    pub min_period: Option<u64>,
    pub(super) last_rise: Option<u64>,
}

impl SpiSlave {
    pub fn new() -> Self {
        SpiSlave {
            cs: true,
            ..Default::default()
        }
    }
    /// CS level changed (true = high = deselected). Returns true if a partial byte was dropped.
    pub fn on_cs(&mut self, level: bool) -> bool {
        let partial = !self.cs && level && self.n != 0;
        if self.cs != level {
            self.n = 0;
            self.sh = 0;
            self.last_rise = None;
        }
        if partial {
            self.partial_bytes += 1;
        }
        self.cs = level;
        partial
    }
    pub fn bit_count(&self) -> u8 {
        self.n
    }
    /// Apply `count` whole MSB-first bytes clocked on rising edges of SCK.
    /// Caller guarantees `self.n == 0`, `count > 0`, and `first_rise` is the
    /// timestamp of the 1st rising edge of the 1st byte.
    pub fn fast_clock_bytes(
        &mut self,
        count: usize,
        last_byte: u8,
        first_rise: u64,
        bit_period: u64,
        byte_period: u64,
        final_sck: bool,
    ) {
        if count == 0 {
            return;
        }
        self.sck = final_sck;
        if self.cs {
            self.clocks_without_cs = self.clocks_without_cs.saturating_add(8 * count as u64);
            return;
        }
        if let Some(prev) = self.last_rise {
            let p = first_rise.saturating_sub(prev);
            if p > 0 {
                self.min_period = Some(self.min_period.map_or(p, |m| m.min(p)));
            }
        }
        if bit_period > 0 {
            self.min_period = Some(self.min_period.map_or(bit_period, |m| m.min(bit_period)));
        }
        if count > 1 {
            let inter = byte_period.saturating_sub(7u64.saturating_mul(bit_period));
            if inter > 0 {
                self.min_period = Some(self.min_period.map_or(inter, |m| m.min(inter)));
            }
        }
        let last_rise = first_rise
            .saturating_add(7u64.saturating_mul(bit_period))
            .saturating_add(((count - 1) as u64).saturating_mul(byte_period));
        self.last_rise = Some(last_rise);
        self.sh = last_byte;
        self.n = 0;
        self.bytes = self.bytes.saturating_add(count as u64);
    }
    /// SCK level changed; `sda` = data line level now. Returns a completed byte.
    pub fn on_sck(&mut self, level: bool, sda: bool, now: u64) -> Option<u8> {
        let rising = level && !self.sck;
        self.sck = level;
        if !rising {
            return None;
        }
        if self.cs {
            self.clocks_without_cs += 1;
            return None;
        }
        if let Some(t) = self.last_rise {
            let p = now.saturating_sub(t);
            if p > 0 {
                self.min_period = Some(self.min_period.map_or(p, |m| m.min(p)));
            }
        }
        self.last_rise = Some(now);
        self.sh = (self.sh << 1) | sda as u8;
        self.n += 1;
        if self.n == 8 {
            self.n = 0;
            self.bytes += 1;
            return Some(self.sh);
        }
        None
    }
}
