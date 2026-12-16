use super::*;
#[derive(Clone, PartialEq, Default)]
pub(super) struct Receiver {
    pub(super) run: bool,
    pub(super) cfg: CamConfig,
    pub(super) seed: bool,
    previous: [Option<bool>; 4],
    qualified: bool,
    frame_sync: bool,
    line_sync: bool,
    line: bool,
    lines: u8,
    count: u32,
    held: Option<u8>,
    pub(super) filter: Option<u64>,
    pub(super) fifo: VecDeque<(u8, bool)>,
}
impl Receiver {
    pub(super) fn start(&mut self, cfg: CamConfig) {
        *self = Self {
            cfg,
            run: true,
            seed: true,
            ..Self::default()
        }
    }
    pub(super) fn flush(&mut self) {
        self.fifo.clear();
        self.count = 0;
        self.held = None;
    }
    pub(super) fn stop(&mut self) {
        self.run = false;
        self.filter = None;
        self.held = None;
        self.count = 0
    }
    fn vsync(&mut self, raw: &mut u32) {
        self.qualified = true;
        self.frame_sync = true;
        self.line_sync = false;
        self.line = false;
        self.lines = 0;
        *raw |= 4;
        if let Some(b) = self.held.take() {
            self.fifo.push_back((b, true));
            self.count = 0
        }
    }
    fn store(&mut self, b: u8) {
        if bit(self.cfg.ctrl, 8) {
            if let Some(prev) = self.held.replace(b) {
                self.fifo.push_back((prev, false))
            }
        } else {
            self.count += 1;
            let eof = self.count == (self.cfg.cfg & 65535) + 1;
            self.fifo.push_back((b, eof));
            if eof {
                self.count = 0
            }
        }
    }
    pub(super) fn sample(&mut self, pads: &Pads, s: &Signals, now: u64, pll: u64, raw: &mut u32) {
        let c = self.cfg;
        let pins = [(149, 22), (150, 25), (151, 26), (152, 27)]
            .map(|(i, b)| pads.matrix_input(i, s).map(|p| p ^ bit(c.cfg, b)));
        let [pclk, de, hs, vs] = pins;
        let old = std::mem::replace(&mut self.previous, pins);
        if std::mem::take(&mut self.seed) {
            self.qualified = vs == Some(true);
            return;
        }
        if vs != Some(true) {
            self.filter = None;
            self.qualified = false
        }
        if vs == Some(true) && old[3] == Some(false) && !self.qualified {
            if bit(c.cfg, 23) {
                let (n, d) = ratio(c.ctrl, pll, false).unwrap();
                self.filter = Some(now + (2 * n * (1 + u64::from(c.ctrl >> 1 & 7))).div_ceil(d))
            } else {
                self.vsync(raw)
            }
        }
        if self.filter == Some(now) {
            self.filter = None;
            self.vsync(raw)
        }
        if hs == Some(true) && old[2] == Some(false) {
            self.line_sync = true
        }
        if de == Some(false) && self.line {
            self.line = false;
            self.lines = self.lines.saturating_add(1).min(65);
            if bit(c.ctrl, 7) && u32::from(self.lines) == (c.cfg >> 16 & 63) + 1 {
                *raw |= 8
            }
            if bit(c.cfg, 28) {
                self.line_sync = false
            }
        }
        if old[0] != Some(false)
            || pclk != Some(true)
            || de != Some(true)
            || bit(c.cfg, 28)
                && (!self.frame_sync || !self.line_sync || hs != Some(false) || vs != Some(false))
        {
            return;
        }
        let width = c.width();
        let mut bytes = [0u8; 2];
        for (i, b) in bytes[..width].iter_mut().enumerate() {
            for j in 0..8 {
                let Some(v) = pads.matrix_input((133 + i * 8 + j) as u8, s) else {
                    return;
                };
                *b |= u8::from(v) << j;
            }
            if bit(c.ctrl, 6) {
                *b = b.reverse_bits()
            }
        }
        self.line = true;
        if self.fifo.len() + usize::from(self.held.is_some()) + width > 16 * width + 1 {
            if bit(c.ctrl, 0) {
                self.stop()
            }
            return;
        }
        if width == 2 && bit(c.ctrl, 5) {
            bytes.swap(0, 1)
        }
        for &b in &bytes[..width] {
            self.store(b)
        }
    }
    pub(super) fn valid(&self, pll: u64) -> bool {
        self.cfg.masked()
            && (!self.run || !bit(self.cfg.conv, 31) && ratio(self.cfg.ctrl, pll, false).is_some())
            && self.lines <= 65
            && self.fifo.len() <= 16 * self.cfg.width() + 1
            && self.count <= self.cfg.cfg & 65535
            && (self.held.is_none() || self.run && bit(self.cfg.ctrl, 8))
            && (self.filter.is_none()
                || self.run
                    && bit(self.cfg.cfg, 23)
                    && !self.qualified
                    && self.previous[3] == Some(true))
    }
}
