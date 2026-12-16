//! Replayable oscillator jitter / disconnected ADC input. A read observes the
//! last sample; elapsed source edges, not the number of debugger reads, select it.
const ADC: u64 = 0x60040000;
const SENS: u64 = 0x60008800;
const DESCR: &[(u64, u32, u32)] = &[
    (ADC, 0x407f8240, 0x007ffff9),
    (ADC + 4, 0xa1fe, 0x1ffffff),
    (ADC + 0x18, 0, 0xffffff),
    (ADC + 0x28, 0, 0xffffff),
    (ADC + 0x38, 0x900, 0x1ffc),
    (ADC + 0x3c, 0x6b4000, 0xffc000),
    (ADC + 0x70, 4, 0x7000ff),
    (SENS + 0x10, 0, 1 << 31),
    (SENS + 0x34, 0, 0xf0000000),
    (SENS + 0x3c, 0, 0xe0000000),
    (SENS + 0x104, 0, 1 << 30),
];
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
pub(in crate::chip::esp32s3) struct Entropy {
    cfg: [u32; 11],
    pub(in crate::chip::esp32s3) wifi_clk: u32,
    rc: u64,
    sar: u64,
    rc_phase: u64,
    sar_phase: u64,
}
impl Default for Entropy {
    fn default() -> Self {
        Self {
            cfg: std::array::from_fn(|i| DESCR[i].1),
            wifi_clk: 0xfffce030,
            rc: 0,
            sar: 0,
            rc_phase: 0,
            sar_phase: 0,
        }
    }
}
impl Entropy {
    pub(in crate::chip::esp32s3) fn legacy_mask(a: u64) -> u32 {
        DESCR.iter().find(|r| r.0 == a).map_or(0, |r| r.2)
    }
    pub(in crate::chip::esp32s3) fn valid(&self) -> bool {
        // A stopped source can retain a remainder from an older divisor.
        self.sar_phase < 96 * 256 * 4095
            && self.rc_phase < 192
            && self
                .cfg
                .iter()
                .zip(DESCR)
                .all(|(&v, &(_, reset, mask))| (v ^ reset) & !mask == 0)
    }
    pub(in crate::chip::esp32s3) fn handles(a: u64) -> bool {
        matches!(a, 0x60026014 | 0x6003507c)
    }
    pub(in crate::chip::esp32s3) fn tick(
        &mut self,
        q: u64,
        apb48: u64,
        clk: u32,
        reset: bool,
        reference: bool,
    ) {
        if self.wifi_clk & (1 << 15) == 0 {
            return;
        }
        if clk & (1 << 10) != 0 && clk & (1 << 6) == 0 {
            self.rc_phase += q * 7;
            self.rc += self.rc_phase / 192;
            self.rc_phase %= 192
        }
        if !reset
            && reference
            && self.cfg[0] & 0x79 == 0x48
            && self.cfg[1] & 0x1000800 == 0x1000800
            && self.cfg[2] == 0xafffff
            && self.cfg[3] == 0xafffff
            && self.cfg[6] >> 20 == 5
            && self.cfg[7] >> 31 != 0
            && self.cfg[8] >> 31 == 0
            && self.cfg[9] >> 29 & 3 == 3
        {
            let period = 96
                * (u64::from(self.cfg[6] & 255) + 1)
                * u64::from(self.cfg[1] >> 12 & 4095).max(1);
            self.sar_phase += apb48;
            self.sar += self.sar_phase / period;
            self.sar_phase %= period;
        }
    }
    pub(in crate::chip::esp32s3) fn reset(&mut self, rtc: bool) {
        let mut next = Self::default();
        if !rtc {
            next.cfg[7..].copy_from_slice(&self.cfg[7..]);
        }
        *self = next;
    }
    pub(in crate::chip::esp32s3) fn reset_adc(&mut self) {
        for (slot, &(_, reset, _)) in self.cfg[..7].iter_mut().zip(DESCR) {
            *slot = reset
        }
        self.sar_phase = 0
    }
    pub(in crate::chip::esp32s3) fn read(&self, a: u64) -> Option<u32> {
        match a {
            0x60026014 => Some(self.wifi_clk),
            0x6003507c if self.wifi_clk & (1 << 15) != 0 => {
                let mut x = self.rc.wrapping_mul(0x9e3779b97f4a7c15)
                    ^ self.sar.wrapping_mul(0xd1342543de82ef95);
                x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
                x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
                Some((x ^ (x >> 31)) as u32)
            }
            _ => DESCR.iter().position(|e| e.0 == a).map(|i| self.cfg[i]),
        }
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, a: u64, v: u32) -> bool {
        if a == 0x60026014 {
            self.wifi_clk = v;
            return true;
        }
        let Some(i) = DESCR.iter().position(|e| e.0 == a) else {
            return false;
        };
        let mask = DESCR[i].2;
        if (self.cfg[i] ^ v) & !mask != 0 {
            return false;
        }
        self.cfg[i] = v;
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn peek_does_not_clock_entropy_and_gate_freezes_source() {
        let mut e = Entropy::default();
        e.wifi_clk |= 1 << 15;
        e.tick(192, 0, 1 << 10, true, false);
        let a = e.read(0x6003507c);
        assert!(a.is_some());
        assert_eq!(a, e.read(0x6003507c));
        e.tick(192, 0, 0, true, false);
        assert_eq!(a, e.read(0x6003507c));
        e.tick(192, 0, 1 << 10, true, false);
        assert_ne!(a, e.read(0x6003507c));
    }
}
