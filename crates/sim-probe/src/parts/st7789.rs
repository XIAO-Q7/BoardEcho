//! Adapted from project-owned legacy parts/st7789.rs at
//! 4981cbc20f16e58e5753b6049dd592da37f1f3dc; no old Bus/Part trait linked.
//! ST7789V TFT controller, 4-line serial interface (Sitronix ST7789V datasheet V1.3, 2014/03,
//! resources/datasheets/ST7789V.pdf): CSX (active low), SCL (data sampled on the rising edge,
//! MSB first), SDA, D/CX (sampled with the 8th bit: 0 = command, 1 = parameter / pixel data),
//! RESX (legacy immediate falling-edge reset; pulse qualification unmodelled), BLK (backlight on/off, logic level).
//!
//! Frame memory 240 x 320 x RGB666 (kept as RGB888 here); random content at power-on, unchanged
//! by SWRESET / RESX (datasheet: "Contents of memory is set randomly" / "not cleared").
//! Commands: NOP 00, SWRESET 01, SLPIN 10, SLPOUT 11, PTLON 12, NORON 13, INVOFF 20, INVON 21,
//! DISPOFF 28, DISPON 29, CASET 2A, RASET 2B, RAMWR 2C, MADCTL 36, IDMOFF/IDMON 38/39, COLMOD 3A,
//! RAMWRC 3C, plus the panel tuning commands (B0-B7, BA-BB, C0-C6, D0, E0-E1, ...) that only take
//! parameters. Read commands need SDO/SDA turnaround: reported as not modelled.
//! Pixel formats: COLMOD control-interface bits 011 (12 bpp), 101 (16 bpp RGB565), 110 (18 bpp).
//! MADCTL: MY / MX / MV address order, RGB/BGR; ML / MH (refresh order) do not change the image.
//! The controller shows frame memory (0,0) at the top-left of the glass (datasheet §8.13). How a
//! module mounts its glass is module data, given as part parameters: `mirror_x`, `mirror_y` (glass
//! scan direction), `bgr_panel` (BGR sub-pixel order), `ips` (normally-black IPS glass: the image
//! is inverted unless the firmware sends INVON -- why IPS modules need INVON), plus the visible
//! size and its offset in the 240x320 frame memory.
//!
//! Detectors (`display_*`):
//!   display_cmd_timing  command < 5 ms after SWRESET / RESX, sleep command < 120 ms after the
//!                       last SLPOUT/SLPIN, < 5 ms after SLPOUT any command
//!   display_window      CASET/RASET start > end or beyond the frame memory
//!   display_params      wrong number of parameters for a command
//!   display_not_shown   pixel data written while still in sleep / display off (first time only)
//!   display_spi_clock   SCL faster than the write clock limit (TSCYCW 66 ns = 15.2 MHz)
//!   display_unknown_cmd command not in the table
use std::cell::Cell;
use std::collections::BTreeMap;

/// Non-semantic CRC-32 cache for `St7789::view()`; ignored by equality and canonical state.
#[derive(Clone, Default)]
struct ChecksumCache(Cell<Option<u32>>);
impl std::fmt::Debug for ChecksumCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ChecksumCache")
    }
}
impl PartialEq for ChecksumCache {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}
impl ChecksumCache {
    fn invalidate(&self) {
        self.0.set(None);
    }
    fn get_or_compute(&self, f: impl FnOnce() -> u32) -> u32 {
        if let Some(v) = self.0.get() {
            return v;
        }
        let v = f();
        self.0.set(Some(v));
        v
    }
}

use super::{
    decode::SpiSlave, PartContext as PartCtx, PartDiagnosticKind, PartValue as Value, PinDef,
    PinDirection, RgbFrame,
};

/// Module geometry and optical mounting; not MCU configuration.
#[derive(Clone, Debug, PartialEq)]
pub struct St7789Config {
    pub width: usize,
    pub height: usize,
    pub col_offset: usize,
    pub row_offset: usize,
    pub mirror_x: bool,
    pub mirror_y: bool,
    pub bgr_panel: bool,
    pub ips: bool,
    pub max_spi_hz: f64,
}
impl Default for St7789Config {
    fn default() -> Self {
        Self {
            width: 240,
            height: 240,
            col_offset: 0,
            row_offset: 0,
            mirror_x: false,
            mirror_y: false,
            bgr_panel: false,
            ips: false,
            max_spi_hz: 15_151_515.0,
        }
    }
}

impl St7789Config {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        let w = self.col_offset.checked_add(self.width);
        let h = self.row_offset.checked_add(self.height);
        let fits = |cols, rows| w.is_some_and(|x| x <= cols) && h.is_some_and(|y| y <= rows);
        if self.width == 0 || self.height == 0 || !(fits(RAM_W, RAM_H) || fits(RAM_H, RAM_W)) {
            return Err("panel dimensions and offsets must fit the 240x320 GRAM (320x240 landscape) and be nonempty");
        }
        if !self.max_spi_hz.is_finite() || self.max_spi_hz <= 0.0 {
            return Err("max_spi_hz must be finite and positive");
        }
        Ok(())
    }
}
const RAM_W: usize = 240;
const RAM_H: usize = 320;

pub(super) const PINS: &[PinDef] = &[
    PinDef {
        name: std::borrow::Cow::Borrowed("CS"),
        direction: PinDirection::Input,
    },
    PinDef {
        name: std::borrow::Cow::Borrowed("SCL"),
        direction: PinDirection::Input,
    },
    PinDef {
        name: std::borrow::Cow::Borrowed("SDA"),
        direction: PinDirection::Input,
    },
    PinDef {
        name: std::borrow::Cow::Borrowed("DC"),
        direction: PinDirection::Input,
    },
    PinDef {
        name: std::borrow::Cow::Borrowed("RES"),
        direction: PinDirection::Input,
    },
    PinDef {
        name: std::borrow::Cow::Borrowed("BLK"),
        direction: PinDirection::Input,
    },
];
const P_CS: usize = 0;
const P_SCL: usize = 1;
const P_SDA: usize = 2;
const P_DC: usize = 3;
const P_RES: usize = 4;
const P_BLK: usize = 5;

/// Parameter count per command (None = any number, e.g. RAMWR; Some(n) = exactly n).
fn params(cmd: u8) -> Option<Option<usize>> {
    Some(match cmd {
        0x00 | 0x01 | 0x10 | 0x11 | 0x12 | 0x13 | 0x20 | 0x21 | 0x28 | 0x29 | 0x38 | 0x39
        | 0x34 => Some(0),
        0x2a | 0x2b => Some(4),
        0x2c | 0x3c => None,
        0x36 | 0x3a | 0x35 | 0x26 | 0x51 | 0x53 | 0x55 | 0x5e => Some(1),
        0x30 => Some(4),
        0x33 => Some(6),
        0x37 => Some(2),
        0x44 => Some(2),
        // panel / power tuning (System Function Command Table 2): parameters stored only
        0xb0 => Some(2),
        0xb1 => Some(3),
        0xb2 => Some(5),
        0xb3 => Some(3),
        0xb7 => Some(1),
        0xba => Some(1),
        0xbb => Some(1),
        0xc0 => Some(1),
        0xc2 => Some(2),
        0xc3 => Some(1),
        0xc4 => Some(1),
        0xc5 => Some(1),
        0xc6 => Some(1),
        0xc7 => Some(1),
        0xc8 => Some(1),
        0xca => Some(1),
        0xcc => Some(1),
        0xd0 => Some(2),
        0xd2 => Some(1),
        0xd6 => Some(1),
        0xdf => Some(2),
        0xe0 | 0xe1 => Some(14),
        0xe2 | 0xe3 => Some(64),
        0xe4 => Some(3),
        0xe7 => Some(1),
        0xe8 => Some(1),
        0xe9 => Some(3),
        0xec => Some(1),
        0xfa => Some(4),
        0xfc => Some(2),
        0xb5 => Some(3),
        0xb4 => Some(1),
        0xb8 => Some(3),
        0xb9 => Some(1),
        0xbc..=0xbf => None,
        _ => return None,
    })
}

fn is_read(cmd: u8) -> bool {
    matches!(cmd, 0x04 | 0x09 | 0x0a..=0x0f | 0x2e | 0x3e | 0x45 | 0x52 | 0x54 | 0x56 | 0x5f | 0x68 | 0xda..=0xdc)
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct St7789 {
    /// visible panel (e.g. 240x240) and its position in the frame memory (row/col offset)
    width: usize,
    height: usize,
    col_off: usize,
    row_off: usize,
    mirror_x: bool,
    mirror_y: bool,
    bgr_panel: bool,
    ips: bool,
    spi: SpiSlave,
    pins: [bool; 6],
    pub ram: Vec<[u8; 3]>,
    cmd: Option<u8>,
    args: Vec<u8>,
    // state
    sleep: bool,
    disp_on: bool,
    inverted: bool,
    idle: bool,
    madctl: u8,
    colmod: u8,
    xs: usize,
    xe: usize,
    ys: usize,
    ye: usize,
    x: usize,
    y: usize,
    pix: Vec<u8>,
    writing: bool,
    // Observation-only guards may extend beyond the schedulable u64 range.
    busy_until: u128,
    sleep_cmd_after: u128,
    hz: u64,
    // stats
    pub frames: u64,
    pub pixels: u64,
    pub commands: u64,
    pub resets: u64,
    pub dirty: Option<(usize, usize, usize, usize)>,
    reported: BTreeMap<PartDiagnosticKind, u32>,
    max_hz: f64,
    checksum_cache: ChecksumCache,
}

impl St7789 {
    pub fn new(c: &St7789Config) -> Result<Self, &'static str> {
        let (width, height) = (c.width, c.height);
        let (col_off, row_off) = (c.col_offset, c.row_offset);
        c.validate()?;
        // power-on frame memory: random (deterministic pattern so runs are reproducible)
        let mut seed: u32 = 0x1234_5678;
        let ram = (0..RAM_W * RAM_H)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                [
                    (seed & 0xfc) as u8,
                    ((seed >> 8) & 0xfc) as u8,
                    ((seed >> 16) & 0xfc) as u8,
                ]
            })
            .collect();
        let (mirror_x, mirror_y, bgr_panel, ips) = (c.mirror_x, c.mirror_y, c.bgr_panel, c.ips);
        let mut s = St7789 {
            width,
            height,
            col_off,
            row_off,
            mirror_x,
            mirror_y,
            bgr_panel,
            ips,
            spi: SpiSlave::new(),
            pins: [true, false, false, false, true, false],
            ram,
            cmd: None,
            args: vec![],
            sleep: true,
            disp_on: false,
            inverted: false,
            idle: false,
            madctl: 0,
            colmod: 0x66,
            xs: 0,
            xe: RAM_W - 1,
            ys: 0,
            ye: RAM_H - 1,
            x: 0,
            y: 0,
            pix: vec![],
            writing: false,
            busy_until: 0,
            sleep_cmd_after: 0,
            hz: 1,
            frames: 0,
            pixels: 0,
            commands: 0,
            resets: 0,
            dirty: None,
            reported: BTreeMap::new(),
            max_hz: c.max_spi_hz,
            checksum_cache: ChecksumCache::default(),
        };
        s.reset_regs();
        Ok(s)
    }

    /// Register defaults after power-on / SWRESET / RESX (datasheet "Default" tables): sleep in,
    /// display off, normal mode, MADCTL 00, COLMOD 66h (18 bpp), CASET 0..EFh, RASET 0..13Fh.
    fn reset_regs(&mut self) {
        self.sleep = true;
        self.disp_on = false;
        self.inverted = false;
        self.idle = false;
        self.madctl = 0;
        self.colmod = 0x66;
        self.xs = 0;
        self.xe = RAM_W - 1;
        self.ys = 0;
        self.ye = RAM_H - 1;
        self.writing = false;
        self.cmd = None;
        self.args.clear();
        self.pix.clear();
        self.checksum_cache.invalidate();
    }

    fn guard_after_ms(&self, cx: &mut PartCtx, ms: u64) -> u128 {
        let deadline = u128::from(cx.now) + u128::from(ms) * u128::from(self.hz) / 1000;
        cx.time_exhausted |= deadline > u128::from(u64::MAX);
        deadline
    }

    fn report(&mut self, cx: &mut PartCtx, kind: PartDiagnosticKind, msg: String) {
        let n = self.reported.entry(kind).or_insert(0);
        *n += 1;
        if *n <= 3 {
            cx.diag.push((kind, msg));
        }
    }

    /// Columns / rows of the address counter in frame-memory coordinates (MV swaps them).
    fn limits(&self) -> (usize, usize) {
        if self.madctl & 0x20 != 0 {
            (RAM_H, RAM_W)
        } else {
            (RAM_W, RAM_H)
        }
    }

    fn put_pixel(&mut self, rgb: [u8; 3]) {
        if !self.writing {
            return;
        }
        let (mut c, mut r) = (self.x, self.y);
        let (cols, rows) = self.limits();
        if c >= cols || r >= rows {
            self.advance();
            return; // outside the frame memory: data ignored (datasheet CASET restriction)
        }
        if self.madctl & 0x40 != 0 {
            c = cols - 1 - c;
        } // MX
        if self.madctl & 0x80 != 0 {
            r = rows - 1 - r;
        } // MY
        let (col, row) = if self.madctl & 0x20 != 0 {
            (r, c)
        } else {
            (c, r)
        }; // MV
        let rgb = if self.madctl & 0x08 != 0 {
            [rgb[2], rgb[1], rgb[0]]
        } else {
            rgb
        };
        self.ram[row * RAM_W + col] = rgb;
        self.pixels += 1;
        self.checksum_cache.invalidate();
        let d = self.dirty.get_or_insert((col, row, col, row));
        *d = (d.0.min(col), d.1.min(row), d.2.max(col), d.3.max(row));
        self.advance();
    }

    fn advance(&mut self) {
        self.x += 1;
        if self.x > self.xe {
            self.x = self.xs;
            self.y += 1;
            if self.y > self.ye {
                self.y = self.ys;
                self.frames += 1;
            }
        }
    }

    fn pixel_byte(&mut self, b: u8) {
        self.pix.push(b);
        let fmt = self.colmod & 7;
        match fmt {
            5 if self.pix.len() == 2 => {
                let v = u16::from_be_bytes([self.pix[0], self.pix[1]]);
                let (r, g, bl) = ((v >> 11) as u8, ((v >> 5) & 0x3f) as u8, (v & 0x1f) as u8);
                self.pix.clear();
                self.put_pixel([r << 3 | r >> 2, g << 2 | g >> 4, bl << 3 | bl >> 2]);
            }
            6 | 7 if self.pix.len() == 3 => {
                let p = [self.pix[0] & 0xfc, self.pix[1] & 0xfc, self.pix[2] & 0xfc];
                self.pix.clear();
                self.put_pixel(p);
            }
            3 if self.pix.len() == 3 => {
                // two pixels in 3 bytes: RRRRGGGG BBBBRRRR GGGGBBBB
                let (a, b2, c) = (self.pix[0], self.pix[1], self.pix[2]);
                self.pix.clear();
                let e = |n: u8| n << 4 | n;
                self.put_pixel([e(a >> 4), e(a & 15), e(b2 >> 4)]);
                self.put_pixel([e(b2 & 15), e(c >> 4), e(c & 15)]);
            }
            _ => {}
        }
    }

    fn command(&mut self, c: u8, cx: &mut PartCtx) {
        // finish the previous command (parameter count check)
        self.end_command(cx);
        self.commands += 1;
        let now = u128::from(cx.now);
        if now < self.busy_until {
            let ms = (self.busy_until - now) as f64 * 1000.0 / self.hz as f64;
            self.report(
                cx,
                PartDiagnosticKind::DisplayCommandTiming,
                format!(
                    "command {c:02X}h {ms:.2} ms too early (wait 5 ms after SWRESET/RESX/SLPOUT)"
                ),
            );
        }
        if matches!(c, 0x10 | 0x11) && now < self.sleep_cmd_after {
            self.report(
                cx,
                PartDiagnosticKind::DisplayCommandTiming,
                format!(
                    "{} sent less than 120 ms after the previous SLPIN/SLPOUT",
                    if c == 0x10 { "SLPIN" } else { "SLPOUT" }
                ),
            );
        }
        if is_read(c) {
            self.report(
                cx,
                PartDiagnosticKind::DisplayUnknownCommand,
                format!(
                    "read command {c:02X}h: SDA turnaround / SDO not modelled (no data returned)"
                ),
            );
        } else if params(c).is_none() {
            self.report(
                cx,
                PartDiagnosticKind::DisplayUnknownCommand,
                format!("unknown command {c:02X}h"),
            );
        }
        self.writing = false;
        self.pix.clear();
        self.cmd = Some(c);
        self.args.clear();
        match c {
            0x01 => {
                let was_sleep = self.sleep;
                self.reset_regs();
                self.busy_until = self.guard_after_ms(cx, 5);
                if was_sleep {
                    self.sleep_cmd_after = self.sleep_cmd_after.max(self.guard_after_ms(cx, 120));
                }
                self.resets += 1;
                cx.log.push("SWRESET".into());
            }
            0x10 => {
                self.sleep = true;
                self.checksum_cache.invalidate();
                self.sleep_cmd_after = self.guard_after_ms(cx, 120);
                self.busy_until = self.guard_after_ms(cx, 5);
            }
            0x11 => {
                self.sleep = false;
                self.checksum_cache.invalidate();
                self.sleep_cmd_after = self.guard_after_ms(cx, 120);
                self.busy_until = self.guard_after_ms(cx, 5);
                cx.log.push("SLPOUT".into());
            }
            0x20 => {
                self.inverted = false;
                self.checksum_cache.invalidate();
            }
            0x21 => {
                self.inverted = true;
                self.checksum_cache.invalidate();
            }
            0x28 => {
                self.disp_on = false;
                self.checksum_cache.invalidate();
            }
            0x29 => {
                self.disp_on = true;
                self.checksum_cache.invalidate();
                cx.log.push("DISPON".into());
            }
            0x38 => {
                self.idle = false;
                self.checksum_cache.invalidate();
            }
            0x39 => {
                self.idle = true;
                self.checksum_cache.invalidate();
            }
            0x2c | 0x3c => {
                if c == 0x2c {
                    self.x = self.xs;
                    self.y = self.ys;
                }
                self.writing = true;
            }
            _ => {}
        }
    }

    fn end_command(&mut self, cx: &mut PartCtx) {
        let Some(c) = self.cmd.take() else { return };
        if let Some(Some(n)) = params(c) {
            if self.args.len() != n && !(n == 64 && !self.args.is_empty()) {
                let got = self.args.len();
                self.report(
                    cx,
                    PartDiagnosticKind::DisplayParams,
                    format!("command {c:02X}h got {got} parameter byte(s), expects {n}"),
                );
            }
        }
    }

    fn param(&mut self, b: u8, cx: &mut PartCtx) {
        let Some(c) = self.cmd else {
            self.report(
                cx,
                PartDiagnosticKind::DisplayParams,
                format!("data byte {b:02X}h without a command"),
            );
            return;
        };
        if self.writing {
            if (self.sleep || !self.disp_on)
                && self.pixels == 0
                && !self
                    .reported
                    .contains_key(&PartDiagnosticKind::DisplayNotShown)
            {
                let why = if self.sleep {
                    "the controller is in sleep mode (no SLPOUT)"
                } else {
                    "the display is off (no DISPON)"
                };
                self.report(
                    cx,
                    PartDiagnosticKind::DisplayNotShown,
                    format!("pixel data written while {why}: nothing is visible"),
                );
            }
            self.pixel_byte(b);
            return;
        }
        self.args.push(b);
        let a = &self.args;
        match (c, a.len()) {
            (0x2a, 4) | (0x2b, 4) => {
                let s = u16::from_be_bytes([a[0], a[1]]) as usize;
                let e = u16::from_be_bytes([a[2], a[3]]) as usize;
                let (cols, rows) = self.limits();
                let lim = if c == 0x2a { cols } else { rows };
                if s > e || e >= lim {
                    self.report(cx, PartDiagnosticKind::DisplayWindow, format!("{} {s}..{e}: start > end or end beyond {} (frame memory {cols}x{rows}, MV={})",
                        if c == 0x2a { "CASET" } else { "RASET" }, lim - 1, (self.madctl >> 5) & 1));
                }
                if c == 0x2a {
                    self.xs = s;
                    self.xe = e.max(s);
                } else {
                    self.ys = s;
                    self.ye = e.max(s);
                }
            }
            (0x36, 1) => self.madctl = a[0],
            (0x3a, 1) => {
                self.colmod = a[0];
                if !matches!(a[0] & 7, 3 | 5 | 6 | 7) {
                    self.report(
                        cx,
                        PartDiagnosticKind::DisplayParams,
                        format!(
                            "COLMOD {:02X}h: control-interface format {:03b} not defined",
                            a[0],
                            a[0] & 7
                        ),
                    );
                }
            }
            _ => {}
        }
    }

    /// Visible panel as RGB888, with inversion / sleep / display off / backlight applied
    /// (what a person would see): row-major width x height.
    pub fn visible(&self) -> Vec<[u8; 3]> {
        let mut out = Vec::with_capacity(self.width * self.height);
        let on = !self.sleep && self.disp_on && self.pins[P_BLK];
        let inv = self.inverted != self.ips;
        // Preserve portrait mounting whenever it fits. A wider window uses
        // exchanged GRAM axes, independently of the current MADCTL write mode.
        let landscape = self.width + self.col_off > RAM_W;
        for r in 0..self.height {
            for c in 0..self.width {
                let rr = if self.mirror_y {
                    self.height - 1 - r
                } else {
                    r
                };
                let cc = if self.mirror_x { self.width - 1 - c } else { c };
                let (x, y) = (cc + self.col_off, rr + self.row_off);
                let idx = if landscape {
                    x * RAM_W + y
                } else {
                    y * RAM_W + x
                };
                let mut p = self.ram[idx];
                if self.bgr_panel {
                    p = [p[2], p[1], p[0]];
                }
                out.push(if !on {
                    [0, 0, 0]
                } else if inv {
                    [!p[0], !p[1], !p[2]]
                } else {
                    p
                });
            }
        }
        out
    }
}

impl St7789 {
    pub fn edge(&mut self, idx: usize, level: bool, cx: &mut PartCtx) {
        self.hz = cx.hz.max(1);
        let prev = self.pins[idx];
        self.pins[idx] = level;
        match idx {
            P_CS => {
                if self.spi.on_cs(level) {
                    self.report(
                        cx,
                        PartDiagnosticKind::DisplayParams,
                        "CS released in the middle of a byte (bits lost)".into(),
                    );
                }
            }
            P_SCL => {
                if self.pins[P_RES] {
                    if let Some(b) = self.spi.on_sck(level, self.pins[P_SDA], cx.now) {
                        if self.pins[P_DC] {
                            self.param(b, cx)
                        } else {
                            self.command(b, cx)
                        }
                    }
                    if let Some(p) = self.spi.min_period {
                        let hz = self.hz as f64 / p as f64;
                        if hz > self.max_hz
                            && !self
                                .reported
                                .contains_key(&PartDiagnosticKind::DisplaySpiClock)
                        {
                            self.report(cx, PartDiagnosticKind::DisplaySpiClock, format!("SCL {:.1} MHz exceeds the write clock limit ({:.1} MHz, TSCYCW 66 ns)", hz / 1e6, self.max_hz / 1e6));
                        }
                    }
                }
            }
            P_RES => {
                if !level && prev {
                    self.end_command(cx);
                    self.reset_regs();
                    self.resets += 1;
                    cx.log.push("RESX low (hardware reset)".into());
                } else if level && !prev {
                    self.busy_until = self.guard_after_ms(cx, 5);
                }
            }
            P_BLK => {
                if level != prev {
                    self.checksum_cache.invalidate();
                }
            }
            _ => {}
        }
    }
    pub fn can_fast_spi(&self, idle_sck: bool) -> bool {
        self.spi.bit_count() == 0 && self.spi.sck == idle_sck
    }
    /// A batch shares one diagnostic timestamp. Commands, arguments and
    /// a possible first clock/visibility warning need the individual edges.
    pub fn can_batch_pixels(&self, first: u64, period: u64, hz: u64) -> bool {
        let shortest = self
            .spi
            .last_rise
            .map_or(period, |last| period.min(first.saturating_sub(last)));
        self.pins[P_RES]
            && !self.pins[P_CS]
            && self.pins[P_DC]
            && self.writing
            && self.cmd.is_some()
            && !self.sleep
            && self.disp_on
            && shortest != 0
            && hz as f64 / shortest as f64 <= self.max_hz
    }
    /// Transaction-level SPI byte delivery equivalent to 8 rising/falling SCK edges per byte.
    /// `first_rise` is the timestamp of the 1st rising SCK edge of `bytes[0]`.
    pub fn fast_spi_bytes(
        &mut self,
        bytes: &[u8],
        first_rise: u64,
        bit_period: u64,
        byte_period: u64,
        final_sck: bool,
        final_mosi: bool,
        cx: &mut PartCtx,
    ) {
        if bytes.is_empty() {
            return;
        }
        self.hz = cx.hz.max(1);
        self.pins[P_SCL] = final_sck;
        self.pins[P_SDA] = final_mosi;
        if !self.pins[P_RES] {
            return;
        }
        let last_byte = *bytes.last().unwrap();
        self.spi.fast_clock_bytes(
            bytes.len(),
            last_byte,
            first_rise,
            bit_period,
            byte_period,
            final_sck,
        );
        if let Some(p) = self.spi.min_period {
            let hz = self.hz as f64 / p as f64;
            if hz > self.max_hz
                && !self
                    .reported
                    .contains_key(&PartDiagnosticKind::DisplaySpiClock)
            {
                self.report(
                    cx,
                    PartDiagnosticKind::DisplaySpiClock,
                    format!(
                        "SCL {:.1} MHz exceeds the write clock limit ({:.1} MHz, TSCYCW 66 ns)",
                        hz / 1e6,
                        self.max_hz / 1e6
                    ),
                );
            }
        }
        if self.pins[P_CS] {
            return;
        }
        if !self.pins[P_DC] {
            let first_eighth = first_rise.saturating_add(7u64.saturating_mul(bit_period));
            for (i, &b) in bytes.iter().enumerate() {
                cx.now = first_eighth.saturating_add((i as u64).saturating_mul(byte_period));
                self.command(b, cx);
            }
            return;
        }
        // Hot path: streaming RGB565 pixel bytes directly into GRAM.
        if self.cmd.is_some() && self.writing && (self.colmod & 7) == 5 {
            if (self.sleep || !self.disp_on)
                && self.pixels == 0
                && !self
                    .reported
                    .contains_key(&PartDiagnosticKind::DisplayNotShown)
            {
                let why = if self.sleep {
                    "the controller is in sleep mode (no SLPOUT)"
                } else {
                    "the display is off (no DISPON)"
                };
                self.report(
                    cx,
                    PartDiagnosticKind::DisplayNotShown,
                    format!("pixel data written while {why}: nothing is visible"),
                );
            }
            let mut slice = bytes;
            if !self.pix.is_empty() {
                self.pixel_byte(slice[0]);
                slice = &slice[1..];
            }
            let mut chunks = slice.chunks_exact(2);
            let (cols, rows) = self.limits();
            let mx = self.madctl & 0x40 != 0;
            let my = self.madctl & 0x80 != 0;
            let mv = self.madctl & 0x20 != 0;
            let bgr = self.madctl & 0x08 != 0;
            let mut dirty = self.dirty;
            let mut wrote_any = false;
            for pair in &mut chunks {
                let v = u16::from_be_bytes([pair[0], pair[1]]);
                let (r, g, bl) = ((v >> 11) as u8, ((v >> 5) & 0x3f) as u8, (v & 0x1f) as u8);
                let mut rgb = [r << 3 | r >> 2, g << 2 | g >> 4, bl << 3 | bl >> 2];
                let (mut c, mut rr) = (self.x, self.y);
                if c < cols && rr < rows {
                    if mx {
                        c = cols - 1 - c;
                    }
                    if my {
                        rr = rows - 1 - rr;
                    }
                    let (col, row) = if mv { (rr, c) } else { (c, rr) };
                    if bgr {
                        rgb = [rgb[2], rgb[1], rgb[0]];
                    }
                    self.ram[row * RAM_W + col] = rgb;
                    self.pixels += 1;
                    wrote_any = true;
                    dirty = Some(match dirty {
                        Some(d) => (d.0.min(col), d.1.min(row), d.2.max(col), d.3.max(row)),
                        None => (col, row, col, row),
                    });
                }
                self.advance();
            }
            if wrote_any {
                self.dirty = dirty;
                self.checksum_cache.invalidate();
            }
            if let Some(&rem) = chunks.remainder().first() {
                self.pixel_byte(rem);
            }
            return;
        }
        let first_eighth = first_rise.saturating_add(7u64.saturating_mul(bit_period));
        for (i, &b) in bytes.iter().enumerate() {
            cx.now = first_eighth.saturating_add((i as u64).saturating_mul(byte_period));
            self.param(b, cx);
        }
    }
    pub fn view(&self) -> BTreeMap<&'static str, Value> {
        let state = if self.sleep {
            "sleep"
        } else if !self.disp_on {
            "display-off"
        } else if !self.pins[P_BLK] {
            "backlight-off"
        } else {
            "on"
        };
        BTreeMap::from([
            (
                "size",
                Value::Text(format!("{}x{}", self.width, self.height)),
            ),
            ("state", Value::Text(state.into())),
            ("inverted", Value::Bool(self.inverted)),
            ("madctl", Value::Text(format!("{:02x}", self.madctl))),
            ("colmod", Value::Text(format!("{:02x}", self.colmod))),
            ("pixels", Value::Int(self.pixels)),
            ("commands", Value::Int(self.commands)),
            (
                "checksum",
                Value::Text(format!(
                    "{:08x}",
                    self.checksum_cache
                        .get_or_compute(|| crc32(&self.visible()))
                )),
            ),
        ])
    }
    pub fn frame(&self) -> RgbFrame {
        RgbFrame {
            width: self.width,
            height: self.height,
            rgb: self.visible(),
        }
    }
}

const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut bit = 0;
        while bit < 8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xEDB8_8320
            } else {
                c >> 1
            };
            bit += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

/// CRC-32 (IEEE) of the visible image, for scripted checks.
pub fn crc32(px: &[[u8; 3]]) -> u32 {
    let mut c: u32 = !0;
    for p in px {
        c = (c >> 8) ^ CRC32_TABLE[((c ^ p[0] as u32) & 0xff) as usize];
        c = (c >> 8) ^ CRC32_TABLE[((c ^ p[1] as u32) & 0xff) as usize];
        c = (c >> 8) ^ CRC32_TABLE[((c ^ p[2] as u32) & 0xff) as usize];
    }
    !c
}

#[cfg(test)]
mod geometry_tests {
    use super::*;
    use crate::{
        adapters::json::parse_json, chip::BoardPack, harness::yaml_config::PartSpec,
        parts::PartModel,
    };
    #[test]
    fn supported_panel_extents_and_overflow() {
        for (width, height, col_offset, row_offset) in [
            (240, 240, 0, 0),
            (240, 240, 0, 80),
            (240, 135, 40, 53),
            (135, 240, 52, 40),
            (240, 320, 0, 0),
        ] {
            let c = St7789Config {
                width,
                height,
                col_offset,
                row_offset,
                ..Default::default()
            };
            assert_eq!(St7789::new(&c).unwrap().visible().len(), width * height);
        }
        for (width, height, col_offset, row_offset) in [
            (0, 1, 0, 0),
            (1, 0, 0, 0),
            (320, 320, 0, 0),
            (240, 240, 0, 81),
            (240, 135, usize::MAX, 0),
        ] {
            let c = St7789Config {
                width,
                height,
                col_offset,
                row_offset,
                ..Default::default()
            };
            assert!(St7789::new(&c).is_err());
        }
    }
    #[test]
    fn landscape_window_in_json_and_board_pack() {
        let p = PartSpec::from_json(&parse_json(r#"{"kind":"st7789","id":"lcd","params":{"width":240,"height":135,"col_offset":40,"row_offset":53,"mirror_x":true,"mirror_y":true,"bgr_panel":true,"ips":true}}"#).unwrap()).unwrap();
        let toml = r#"schema = "tb-board/1"
[board]
id = "test-panel"
name = "Landscape panel"
chip = "esp32s3"
[[part]]
type = "st7789"
id = "lcd"
params = { width = 240, height = 135, col_offset = 40, row_offset = 53, mirror_x = true, mirror_y = true, bgr_panel = true, ips = true }
"#;
        let pack = BoardPack::from_toml_str(toml, |_| None).unwrap();
        assert_eq!(pack.board.parts[0].model, p.part.model);
        let PartModel::St7789(c) = p.part.model else {
            panic!()
        };
        assert!(c.mirror_x && c.mirror_y && c.ips && c.bgr_panel);
        let mut panel = St7789::new(&c).unwrap();
        panel.sleep = false;
        panel.disp_on = true;
        panel.pins[P_BLK] = true;
        panel.inverted = true;
        panel.ram[(40 + 239) * RAM_W + 53 + 134] = [12, 34, 56];
        assert_eq!(panel.visible()[0], [56, 34, 12]);
        assert!(BoardPack::from_toml_str(
            &toml.replace("row_offset = 53", "row_offset = 300"),
            |_| None
        )
        .is_err());
    }
}
