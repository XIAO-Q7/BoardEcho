//! Ideal voltage stimulus, evaluated at the ADC conversion event, not a GUI tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Generator {
    pub wave: String,
    pub amplitude_mv: u32,
    pub offset_mv: u32,
    pub hz: u32,
    pub phase_deg: u32,
}
impl Generator {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !matches!(
            self.wave.as_str(),
            "dc" | "sine" | "square" | "triangle" | "saw"
        ) {
            return Err("unknown generator waveform");
        }
        if !(1..=100_000).contains(&self.hz) || self.phase_deg > 360 {
            return Err("frequency must be 1–100000 Hz and phase 0–360 degrees");
        }
        if self.offset_mv > 3300
            || self.amplitude_mv > 3300
            || (self.wave != "dc"
                && (self.amplitude_mv > self.offset_mv
                    || self.amplitude_mv + self.offset_mv > 3300))
        {
            return Err("signal must stay between 0 and 3300 mV (offset ± peak amplitude)");
        }
        Ok(())
    }
    pub fn volts(&self, seconds: f64) -> f64 {
        let p = (seconds * f64::from(self.hz) + f64::from(self.phase_deg) / 360.0).fract();
        let level = match self.wave.as_str() {
            "sine" => (p * std::f64::consts::TAU).sin(),
            "square" => {
                if p < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            "triangle" => 1.0 - 4.0 * (p - 0.5).abs(),
            "saw" => 2.0 * p - 1.0,
            _ => 0.0,
        };
        (f64::from(self.offset_mv) + f64::from(self.amplitude_mv) * level) / 1000.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn waveforms_use_virtual_time_and_phase() {
        let mut g = Generator {
            wave: "dc".into(),
            amplitude_mv: 500,
            offset_mv: 1500,
            hz: 2,
            phase_deg: 0,
        };
        for (w, values) in [
            ("dc", [1.5; 4]),
            ("sine", [1.5, 2., 1.5, 1.]),
            ("square", [2., 2., 1., 1.]),
            ("triangle", [1., 1.5, 2., 1.5]),
            ("saw", [1., 1.25, 1.5, 1.75]),
        ] {
            g.wave = w.into();
            for (i, v) in values.iter().enumerate() {
                g.phase_deg = 0;
                assert!((g.volts(i as f64 / 8.) - v).abs() < 1e-10);
                g.phase_deg = i as u32 * 90;
                assert!((g.volts(0.) - v).abs() < 1e-10);
            }
        }
        g.offset_mv = 100;
        assert!(g.validate().is_err());
    }
}
