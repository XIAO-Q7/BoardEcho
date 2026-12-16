//! STM32F429 Chrom-ART (RM0090, DMA2D). Each plan describes one aligned
//! bus beat; only a successful commit advances the pixel or CLUT cursor.
use super::{access, gpdma::DmaOperation};
use crate::component::*;

const CR: u32 = 0x00;
const ISR: u32 = 0x04;
const IFCR: u32 = 0x08;
const FGMAR: u32 = 0x0c;
const FGOR: u32 = 0x10;
const BGMAR: u32 = 0x14;
const BGOR: u32 = 0x18;
const FGPFCCR: u32 = 0x1c;
const FGCOLR: u32 = 0x20;
const BGPFCCR: u32 = 0x24;
const BGCOLR: u32 = 0x28;
const FGCMAR: u32 = 0x2c;
const BGCMAR: u32 = 0x30;
const OPFCCR: u32 = 0x34;
const OCOLR: u32 = 0x38;
const OMAR: u32 = 0x3c;
const OOR: u32 = 0x40;
const NLR: u32 = 0x44;
const LWR: u32 = 0x48;
const AMTCR: u32 = 0x4c;

const START: u32 = 1;
const SUSP: u32 = 2;
const ABORT: u32 = 4;
const CLUT_START: u32 = 1 << 5;
const CR_MASK: u32 = 0x0003_3f00;
const PFC_MASK: u32 = 0xff03_ff1f;
const TEIF: u32 = 1;
const TCIF: u32 = 2;
const TWIF: u32 = 4;
const CAEIF: u32 = 8;
const CTCIF: u32 = 16;
const CEIF: u32 = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layer {
    Fg,
    Bg,
}
struct LayerRegs {
    mar: u32,
    offset: u32,
    pfc: u32,
    color: u32,
    cmar: u32,
}

impl Layer {
    fn regs(self) -> LayerRegs {
        match self {
            Self::Fg => LayerRegs {
                mar: FGMAR,
                offset: FGOR,
                pfc: FGPFCCR,
                color: FGCOLR,
                cmar: FGCMAR,
            },
            Self::Bg => LayerRegs {
                mar: BGMAR,
                offset: BGOR,
                pfc: BGPFCCR,
                color: BGCOLR,
                cmar: BGCMAR,
            },
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Phase {
    Foreground,
    Background { foreground: u32 },
    // Raw four-bit copy: preserve the adjacent destination pixel.
    ReadOtherNibble { nibble: u32 },
    Output { pixel: u32 },
}
#[derive(Clone, Copy, Debug)]
enum Job {
    Idle,
    Load { layer: Layer, index: u32 },
    Pixel { x: u32, y: u32, phase: Phase },
}

#[derive(Clone, Debug)]
pub struct Dma2d {
    clock: bool,
    regs: [u32; 20],
    clut: [[u32; 256]; 2],
    job: Job,
    // Bytes already transferred for the current pixel/entry.
    bytes_done: u8,
    assembled: u32,
    ready_at: Option<u64>,
    position: u64,
}

impl Default for Dma2d {
    fn default() -> Self {
        Self::new()
    }
}

fn bits_per_pixel(cm: u32) -> u32 {
    match cm {
        0 => 32,
        1 => 24,
        2..=4 | 7 => 16,
        5 | 6 | 9 => 8,
        8 | 10 => 4,
        _ => unreachable!("validated color mode"),
    }
}

fn argb(a: u32, r: u32, g: u32, b: u32) -> u32 {
    a << 24 | r << 16 | g << 8 | b
}

// Replicate the most significant bits into the vacated low bits.
fn expand5(x: u32) -> u32 {
    let x = x & 31;
    x << 3 | x >> 2
}
fn expand6(x: u32) -> u32 {
    let x = x & 63;
    x << 2 | x >> 4
}

fn convert(raw: u32, pfc: u32, color: u32, clut: &[u32; 256]) -> u32 {
    let cm = pfc & 15;
    let c = match cm {
        0 => raw,
        1 => 0xff00_0000 | raw,
        2 => argb(255, expand5(raw >> 11), expand6(raw >> 5), expand5(raw)),
        3 => argb(
            255 * (raw >> 15),
            expand5(raw >> 10),
            expand5(raw >> 5),
            expand5(raw),
        ),
        4 => argb(
            (raw >> 12) * 17,
            (raw >> 8 & 15) * 17,
            (raw >> 4 & 15) * 17,
            (raw & 15) * 17,
        ),
        5..=8 => {
            let i = if cm == 6 || cm == 8 {
                raw & 15
            } else {
                raw & 255
            };
            let entry = clut[i as usize];
            let alpha = match cm {
                6 => (raw >> 4) * 17,
                7 => raw >> 8,
                _ if pfc & 16 != 0 => 255,
                _ => entry >> 24,
            };
            alpha << 24 | (entry & 0x00ff_ffff)
        }
        9 => raw << 24 | color,
        10 => (raw * 17) << 24 | color,
        _ => unreachable!(),
    };
    let constant = pfc >> 24;
    let a = match pfc >> 16 & 3 {
        1 => constant,
        2 => (c >> 24) * constant / 255,
        _ => c >> 24,
    };
    a << 24 | (c & 0x00ff_ffff)
}

fn pack(c: u32, cm: u32) -> u32 {
    let [b, g, r, a] = c.to_le_bytes().map(u32::from);
    match cm {
        0 => c,
        1 => c & 0x00ff_ffff,
        2 => (r >> 3) << 11 | (g >> 2) << 5 | b >> 3,
        3 => (a >> 7) << 15 | (r >> 3) << 10 | (g >> 3) << 5 | b >> 3,
        4 => (a >> 4) << 12 | (r >> 4) << 8 | (g >> 4) << 4 | b >> 4,
        _ => unreachable!(),
    }
}

fn blend(fg: u32, bg: u32) -> u32 {
    let af = fg >> 24;
    let ab = bg >> 24;
    // Source-over in 8-bit alpha units: subtract the truncated overlap from
    // the background. Truncating the surviving background instead loses a unit.
    let bg_weight = ab - af * ab / 255;
    let out_alpha = af + bg_weight;
    if out_alpha == 0 {
        return 0;
    }
    let channel = |shift: u32| {
        let cf = (fg >> shift) & 255;
        let cb = (bg >> shift) & 255;
        (cf * af + cb * bg_weight) / out_alpha
    };
    argb(out_alpha, channel(16), channel(8), channel(0))
}

#[derive(Clone, Copy)]
struct Item {
    address: u32,
    bytes: u8,
    // The leftmost four-bit pixel occupies the high nibble.
    shift: u32,
}

impl Item {
    fn pixel(base: u32, index: u32, cm: u32) -> Self {
        let bits = bits_per_pixel(cm);
        let byte_offset = u64::from(index) * u64::from(bits) / 8;
        Self {
            address: base.wrapping_add(byte_offset as u32),
            bytes: bits.div_ceil(8) as u8,
            shift: if bits == 4 && index & 1 == 0 { 4 } else { 0 },
        }
    }

    fn beat(self, done: u8, write: Option<u32>) -> DmaOperation {
        let address = self.address.wrapping_add(u32::from(done));
        let left = self.bytes - done;
        let width = if left >= 4 && address & 3 == 0 {
            4
        } else if left >= 2 && address & 1 == 0 {
            2
        } else {
            1
        };
        match write {
            Some(v) => DmaOperation::Write {
                address,
                width,
                value: (v >> (8 * done)) & byte_mask(width),
            },
            None => DmaOperation::Read { address, width },
        }
    }
}
fn byte_mask(width: u8) -> u32 {
    u32::MAX >> (8 * (4 - width))
}

impl Dma2d {
    pub fn new() -> Self {
        Self {
            clock: true,
            regs: [0; 20],
            clut: [[0; 256]; 2],
            job: Job::Idle,
            assembled: 0,
            bytes_done: 0,
            ready_at: None,
            position: 0,
        }
    }
    pub fn set_clock(&mut self, on: bool) {
        self.clock = on;
    }
    pub(crate) fn is_idle(&self) -> bool {
        matches!(self.job, Job::Idle) && self.ready_at.is_none()
    }
    fn reg(&self, o: u32) -> u32 {
        self.regs[(o / 4) as usize]
    }
    fn put(&mut self, o: u32, value: u32) {
        self.regs[(o / 4) as usize] = value;
    }
    fn flag(&mut self, flag: u32) {
        self.put(ISR, self.reg(ISR) | flag);
    }
    fn mode(&self) -> u32 {
        self.reg(CR) >> 16
    }
    fn cm(&self, layer: Layer) -> u32 {
        self.reg(layer.regs().pfc) & 15
    }
    fn out_cm(&self) -> u32 {
        if self.mode() == 0 {
            self.cm(Layer::Fg)
        } else {
            self.reg(OPFCCR)
        }
    }
    fn input_valid(&self, layer: Layer) -> bool {
        let LayerRegs { mar, pfc, .. } = layer.regs();
        let cm = self.cm(layer);
        cm <= 10 && (self.mode() == 0 || self.reg(pfc) >> 16 & 3 != 3) && aligned(self.reg(mar), cm)
    }
    fn initial_phase(&self) -> Phase {
        if self.mode() == 3 {
            Phase::Output {
                pixel: self.reg(OCOLR),
            }
        } else {
            Phase::Foreground
        }
    }
    fn start(&mut self) {
        let mode = self.mode();
        if !matches!(self.job, Job::Idle)
            || self.reg(NLR) >> 16 == 0
            || self.reg(NLR) & 0xffff == 0
            || (mode != 3 && !self.input_valid(Layer::Fg))
            || (mode == 2 && !self.input_valid(Layer::Bg))
            || (mode != 0 && self.reg(OPFCCR) > 4)
            || !aligned(self.reg(OMAR), self.out_cm())
        {
            self.stop(CEIF);
        } else {
            self.job = Job::Pixel {
                x: 0,
                y: 0,
                phase: self.initial_phase(),
            };
        }
    }
    fn start_load(&mut self, layer: Layer) {
        let LayerRegs { pfc, cmar, .. } = layer.regs();
        if !matches!(self.job, Job::Idle) || (self.reg(pfc) & 16 == 0 && self.reg(cmar) & 3 != 0) {
            self.stop(CEIF);
        } else {
            self.job = Job::Load { layer, index: 0 };
        }
    }
    fn stop(&mut self, flag: u32) {
        self.job = Job::Idle;
        self.put(CR, self.reg(CR) & !SUSP);
        self.bytes_done = 0;
        self.assembled = 0;
        self.ready_at = None;
        self.flag(flag);
    }
    fn input(&self, layer: Layer, x: u32, y: u32) -> Item {
        let LayerRegs { mar, offset, .. } = layer.regs();
        let index = y * ((self.reg(NLR) >> 16) + self.reg(offset)) + x;
        Item::pixel(self.reg(mar), index, self.cm(layer))
    }
    fn output(&self, x: u32, y: u32) -> Item {
        let index = y * ((self.reg(NLR) >> 16) + self.reg(OOR)) + x;
        Item::pixel(self.reg(OMAR), index, self.out_cm())
    }
    fn decode_input(&self, layer: Layer, raw: u32, shift: u32) -> u32 {
        let LayerRegs { pfc, color, .. } = layer.regs();
        let raw = if bits_per_pixel(self.cm(layer)) == 4 {
            raw >> shift & 15
        } else {
            raw
        };
        if self.mode() == 0 {
            raw
        } else {
            convert(
                raw,
                self.reg(pfc),
                self.reg(color),
                &self.clut[layer as usize],
            )
        }
    }
    fn current_item(&self) -> Option<(Item, Option<u32>)> {
        Some(match self.job {
            Job::Idle => return None,
            Job::Load { layer, index } => {
                let LayerRegs { pfc, cmar, .. } = layer.regs();
                (
                    Item::pixel(self.reg(cmar), index, (self.reg(pfc) >> 4) & 1),
                    None,
                )
            }
            Job::Pixel { x, y, phase } => match phase {
                Phase::Foreground => (self.input(Layer::Fg, x, y), None),
                Phase::Background { .. } => (self.input(Layer::Bg, x, y), None),
                Phase::ReadOtherNibble { .. } => (self.output(x, y), None),
                Phase::Output { pixel } => (self.output(x, y), Some(pixel)),
            },
        })
    }
    pub fn dma_plan(&self) -> Option<DmaOperation> {
        if !self.clock || self.reg(CR) & SUSP != 0 || self.ready_at.is_some() {
            return None;
        }
        let (item, write) = self.current_item()?;
        Some(item.beat(self.bytes_done, write))
    }
    pub(crate) fn dma_commit_at(&mut self, op: DmaOperation, result: Result<u32, ()>, now: u64) {
        self.position = now;
        self.dma_commit(op, result);
    }
    pub fn dma_commit(&mut self, op: DmaOperation, result: Result<u32, ()>) {
        // A DMA write may itself target this peripheral (including ABORT).
        if self.dma_plan() != Some(op) {
            return;
        }
        let Ok(value) = result else {
            self.stop(TEIF);
            return;
        };
        let (item, _) = self.current_item().unwrap();
        let width = match op {
            DmaOperation::Read { width, .. } => {
                self.assembled |= (value & byte_mask(width)) << (8 * self.bytes_done);
                width
            }
            DmaOperation::Write { width, .. } => width,
            DmaOperation::Boundary => unreachable!(),
        };
        self.bytes_done += width;
        if self.bytes_done == item.bytes {
            self.bytes_done = 0;
            let raw = std::mem::take(&mut self.assembled);
            self.finish_item(raw, item.shift);
        }
        let amtcr = self.reg(AMTCR);
        if !matches!(self.job, Job::Idle) && amtcr & 1 != 0 && amtcr >> 8 != 0 {
            self.ready_at = self.position.checked_add(u64::from(amtcr >> 8));
        }
    }

    fn finish_item(&mut self, raw: u32, shift: u32) {
        let Job::Pixel { x, y, phase } = self.job else {
            if let Job::Load { layer, index } = self.job {
                self.clut[layer as usize][index as usize] = raw;
                if index == self.reg(layer.regs().pfc) >> 8 & 255 {
                    self.stop(CTCIF);
                } else {
                    self.job = Job::Load {
                        layer,
                        index: index + 1,
                    };
                }
            }
            return;
        };
        let next = match phase {
            Phase::Foreground => {
                let fg = self.decode_input(Layer::Fg, raw, shift);
                match self.mode() {
                    0 if bits_per_pixel(self.out_cm()) == 4 => {
                        Phase::ReadOtherNibble { nibble: fg }
                    }
                    0 => Phase::Output { pixel: fg },
                    1 => Phase::Output {
                        pixel: pack(fg, self.out_cm()),
                    },
                    _ => Phase::Background { foreground: fg },
                }
            }
            Phase::Background { foreground } => {
                let bg = self.decode_input(Layer::Bg, raw, shift);
                Phase::Output {
                    pixel: pack(blend(foreground, bg), self.out_cm()),
                }
            }
            Phase::ReadOtherNibble { nibble } => Phase::Output {
                pixel: (raw & !(15 << shift)) | (nibble << shift),
            },
            Phase::Output { .. } => {
                let (mut x, mut y) = (x + 1, y);
                if x == self.reg(NLR) >> 16 {
                    x = 0;
                    y += 1;
                    if y == self.reg(LWR) {
                        self.flag(TWIF);
                    }
                    if y == self.reg(NLR) & 0xffff {
                        self.stop(TCIF);
                        return;
                    }
                }
                self.job = Job::Pixel {
                    x,
                    y,
                    phase: self.initial_phase(),
                };
                return;
            }
        };
        self.job = Job::Pixel { x, y, phase: next };
    }

    fn clut_busy(&self, layer: Layer) -> bool {
        match self.job {
            Job::Load { layer: loading, .. } => loading == layer,
            Job::Pixel { .. } => {
                (self.mode() == 2 || (self.mode() == 1 && layer == Layer::Fg))
                    && matches!(self.cm(layer), 5..=8)
            }
            Job::Idle => false,
        }
    }
    fn value(&self, o: u32) -> u32 {
        if !self.clock {
            return 0;
        }
        if let Some((layer, index)) = clut_address(o) {
            return self.clut[layer as usize][index];
        }
        match o {
            CR => self.reg(CR) | u32::from(matches!(self.job, Job::Pixel { .. })),
            FGPFCCR | BGPFCCR => {
                self.reg(o)
                    | if matches!(self.job, Job::Load {layer,..} if layer.regs().pfc == o) {
                        CLUT_START
                    } else {
                        0
                    }
            }
            _ if o <= AMTCR => self.reg(o),
            _ => 0,
        }
    }
}

fn aligned(address: u32, cm: u32) -> bool {
    match bits_per_pixel(cm) {
        32 => address & 3 == 0,
        16 => address & 1 == 0,
        _ => true,
    }
}
fn clut_address(o: u32) -> Option<(Layer, usize)> {
    let layer = match o {
        0x400..0x800 => Layer::Fg,
        0x800..0xc00 => Layer::Bg,
        _ => return None,
    };
    Some((layer, ((o & 0x3ff) / 4) as usize))
}

impl Timed for Dma2d {
    fn next_deadline(&self) -> Option<u64> {
        self.ready_at
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(t) = self.ready_at.take() {
            self.position = t;
        }
        Effects::default()
    }
}
impl Resettable for Dma2d {
    fn reset(&mut self, position: u64) {
        *self = Self {
            clock: self.clock,
            position,
            ..Self::new()
        };
    }
}
impl IrqSource for Dma2d {
    fn irq_level(&self) -> bool {
        self.clock && self.reg(ISR) & (self.reg(CR) >> 8) != 0
    }
}
impl MmioDevice for Dma2d {
    fn dma_effect_phase(&self) -> DmaEffectPhase {
        DmaEffectPhase::CpuRetirement
    }
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0xc00)?;
        Ok(access::extract(self.value(o & !3), o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        let value = self.peek(o, a)?;
        if self.clock && clut_address(o).is_some_and(|(l, _)| self.clut_busy(l)) {
            self.flag(CAEIF);
            return Ok(0);
        }
        Ok(value)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(o, a, 0xc00)?;
        if !self.clock {
            return Ok(Effects::default());
        }
        self.position = a.position;
        let bits = access::payload(v, o, a.width);
        let lanes = access::payload(u32::MAX, o, a.width);
        let o = o & !3;
        let v = self.value(o) & !lanes | bits;
        if let Some((layer, i)) = clut_address(o) {
            if self.clut_busy(layer) {
                self.flag(CAEIF);
            } else {
                self.clut[layer as usize][i] = v;
            }
            return Ok(Effects::default());
        }
        let idle = matches!(self.job, Job::Idle);
        match o {
            CR => {
                let mode = if idle { v } else { self.reg(CR) } & 0x30000;
                self.put(CR, mode | (v & ((CR_MASK & !0x30000) | SUSP)));
                if bits & ABORT != 0 {
                    self.stop(0);
                } else if bits & START != 0 && !matches!(self.job, Job::Pixel { .. }) {
                    self.start();
                }
            }
            IFCR => self.put(ISR, self.reg(ISR) & !(bits & 0x3f)),
            FGPFCCR | BGPFCCR => {
                if idle {
                    self.put(o, v & PFC_MASK);
                }
                let layer = if o == FGPFCCR { Layer::Fg } else { Layer::Bg };
                if bits & CLUT_START != 0
                    && !matches!(self.job, Job::Load { layer: l, .. } if l == layer)
                {
                    self.start_load(layer);
                }
            }
            LWR => self.put(o, v & 0xffff),
            AMTCR => self.put(o, v & 0xff01),
            _ if idle => {
                let mask = match o {
                    FGMAR | BGMAR | FGCMAR | BGCMAR | OCOLR | OMAR => u32::MAX,
                    FGOR | BGOR | OOR => 0x3fff,
                    FGCOLR | BGCOLR => 0x00ff_ffff,
                    OPFCCR => 7,
                    NLR => 0x3fff_ffff,
                    _ => return Ok(Effects::default()),
                };
                self.put(o, v & mask);
            }
            _ => {}
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, o: u32, v: Option<u32>, _: Access) -> Option<AccessLimitation> {
        if !self.clock && v.is_some() {
            Some(AccessLimitation::ClockDisabledWrite)
        } else if o & !3 == ISR && v.is_some() {
            Some(AccessLimitation::ReadOnlyWriteIgnored)
        } else if (0x50..0x400).contains(&o) {
            Some(AccessLimitation::RegisterNotModeled)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{chip::Target, dma::DmaMemory, Error, EventKind, Machine};

    const WORD: Access = Access {
        width: Width::Word,
        position: 0,
    };
    const BYTE: Access = Access {
        width: Width::Byte,
        ..WORD
    };
    const RAM: u32 = 0x2000_0000;
    struct Ram([u8; 256]);
    impl DmaMemory for Ram {
        fn read(&mut self, address: u32, width: u8) -> Option<u32> {
            assert!(matches!(width, 1 | 2 | 4) && address.is_multiple_of(width.into()));
            let i = address.checked_sub(RAM)? as usize;
            let mut bytes = [0; 4];
            bytes[..width as usize].copy_from_slice(self.0.get(i..i + width as usize)?);
            Some(u32::from_le_bytes(bytes))
        }
        fn write(&mut self, address: u32, width: u8, v: u32) -> bool {
            assert!(matches!(width, 1 | 2 | 4) && address.is_multiple_of(width.into()));
            let i = address.wrapping_sub(RAM) as usize;
            if let Some(dest) = self.0.get_mut(i..i + width as usize) {
                dest.copy_from_slice(&v.to_le_bytes()[..width as usize]);
                true
            } else {
                false
            }
        }
    }
    fn run(d: &mut Dma2d, mem: &mut Ram) {
        for _ in 0..1024 {
            let Some(op) = d.dma_plan() else { return };
            assert_eq!(d.dma_plan(), Some(op), "planning must be pure");
            let r = match op {
                DmaOperation::Read { address, width } => mem.read(address, width).ok_or(()),
                DmaOperation::Write {
                    address,
                    width,
                    value,
                } => mem.write(address, width, value).then_some(0).ok_or(()),
                DmaOperation::Boundary => panic!("unexpected empty beat"),
            };
            d.dma_commit(op, r);
        }
        panic!("transfer did not terminate");
    }
    fn writes(d: &mut Dma2d, regs: &[(u32, u32)]) {
        for &(o, v) in regs {
            d.write(o, v, WORD).unwrap();
        }
    }
    fn pixel_regs(d: &mut Dma2d) {
        writes(
            d,
            &[
                (FGMAR, RAM),
                (BGMAR, RAM + 64),
                (OMAR, RAM + 128),
                (NLR, 0x10001),
            ],
        );
    }

    #[test]
    fn reset_lanes_masks_and_gating() {
        let mut d = Dma2d::new();
        for o in (0..0xc00).step_by(4) {
            assert_eq!(d.read(o, WORD), Ok(0));
        }
        for (o, mask) in [
            (CR, CR_MASK),
            (FGMAR, u32::MAX),
            (BGMAR, u32::MAX),
            (FGCMAR, u32::MAX),
            (BGCMAR, u32::MAX),
            (OMAR, u32::MAX),
            (OCOLR, u32::MAX),
            (FGOR, 0x3fff),
            (BGOR, 0x3fff),
            (OOR, 0x3fff),
            (FGPFCCR, PFC_MASK),
            (BGPFCCR, PFC_MASK),
            (FGCOLR, 0xffffff),
            (BGCOLR, 0xffffff),
            (OPFCCR, 7),
            (NLR, 0x3fff_ffff),
            (LWR, 65535),
            (AMTCR, 0xff01),
            (ISR, 0),
            (IFCR, 0),
            (0x50, 0),
        ] {
            let v = match o {
                CR => !7,
                FGPFCCR | BGPFCCR => !CLUT_START,
                _ => u32::MAX,
            };
            d.write(o, v, WORD).unwrap();
            assert_eq!(d.read(o, WORD), Ok(mask), "offset {o:#x}");
        }
        writes(&mut d, &[(0xbfc, 0x1234_5678)]);
        d.write(0xbfe, 0xef, BYTE).unwrap();
        assert_eq!(d.peek(0xbfc, WORD), Ok(0x12ef_5678));
        assert_eq!(d.peek(0xbfd, BYTE), Ok(0x56));
        assert_eq!(d.peek(1, WORD), Err(AccessError::Unaligned));
        assert!(d.peek(0xc00, BYTE).is_err());
        d.set_clock(false);
        assert_eq!(d.peek(0xbfc, WORD), Ok(0));
        d.write(0xbfc, 0, WORD).unwrap();
        assert_eq!(
            d.access_limitation(0xbfc, Some(0), WORD),
            Some(AccessLimitation::ClockDisabledWrite)
        );
        d.set_clock(true);
        assert_eq!(d.peek(0xbfc, WORD), Ok(0x12ef_5678));
        d.reset(10);
        for o in (0..0xc00).step_by(4) {
            assert_eq!(d.peek(o, WORD), Ok(0));
        }
    }

    #[test]
    fn fill_stride_watermark_irq_suspend_resume_abort() {
        let mut d = Dma2d::new();
        let control = 3 << 16 | (TCIF | TWIF) << 8;
        writes(
            &mut d,
            &[
                (OMAR, RAM),
                (NLR, 0x20002),
                (OOR, 1),
                (LWR, 1),
                (OCOLR, 0xabcd_1357),
                (OPFCCR, 2),
                (CR, control | START),
            ],
        );
        let mut mem = Ram([0xa5; 256]);
        for offset in [0, 2] {
            let op = d.dma_plan().unwrap();
            assert_eq!(
                op,
                DmaOperation::Write {
                    address: RAM + offset,
                    width: 2,
                    value: 0x1357
                }
            );
            mem.write(RAM + offset, 2, 0x1357);
            d.dma_commit(op, Ok(0));
        }
        assert_eq!(d.read(ISR, WORD), Ok(TWIF));
        assert!(d.irq_level());
        d.write(IFCR, TWIF, WORD).unwrap();
        d.write(CR, SUSP, BYTE).unwrap();
        assert_eq!(d.read(CR, WORD), Ok(control | SUSP | START));
        assert!(!d.irq_level());
        assert_eq!(d.dma_plan(), None);
        d.write(CR, 0, BYTE).unwrap();
        run(&mut d, &mut mem);
        assert_eq!(
            &mem.0[..12],
            &[0x57, 0x13, 0x57, 0x13, 0xa5, 0xa5, 0x57, 0x13, 0x57, 0x13, 0xa5, 0xa5]
        );
        assert_eq!(d.read(ISR, WORD), Ok(TCIF));
        assert!(d.irq_level());
        writes(&mut d, &[(IFCR, TCIF), (CR, control | START)]);
        let stale = d.dma_plan().unwrap();
        d.write(CR, ABORT, BYTE).unwrap();
        d.dma_commit(stale, Ok(0));
        assert_eq!(d.read(CR, WORD), Ok(control));
        assert_eq!(d.dma_plan(), None);
        assert_eq!(d.read(ISR, WORD), Ok(0));
    }

    #[test]
    fn raw_rgb888_independent_strides_ignore_pfc_and_leave_padding_intact() {
        let mut d = Dma2d::new();
        let mut mem = Ram([0xcc; 256]);
        mem.0[..32].copy_from_slice(&std::array::from_fn::<_, 32, _>(|i| i as u8));
        writes(
            &mut d,
            &[
                (FGMAR, RAM + 1),
                (FGPFCCR, 0x2201_0001),
                (FGOR, 2),
                (OMAR, RAM + 65),
                (OPFCCR, 7),
                (OOR, 1),
                (NLR, 0x20002),
                (CR, START),
            ],
        );
        run(&mut d, &mut mem);
        assert_eq!(
            &mem.0[64..81],
            &[0xcc, 1, 2, 3, 4, 5, 6, 0xcc, 0xcc, 0xcc, 13, 14, 15, 16, 17, 18, 0xcc]
        );
        assert_eq!(d.read(ISR, WORD), Ok(TCIF));
    }

    #[test]
    fn pfc_expands_all_inputs_and_applies_layer_alpha() {
        // Palette entry 3 and the input color register deliberately differ.
        for (cm, pixel, extra, expected) in [
            (0, 0xab34_5678, 0, 0xab34_5678),
            (1, 0x123456, 0, 0xff12_3456),
            (2, 0xabcd, 0, 0xffad_796b),
            (3, 0x423f, 0, 0x0084_8cff),
            (4, 0x812f, 0, 0x8811_22ff),
            (5, 3, 0, 0x7244_5566),
            (5, 3, 16, 0xff44_5566),
            (6, 0xc3, 0, 0xcc44_5566),
            (7, 0xdf03, 0, 0xdf44_5566),
            (8, 0x3e, 0, 0x7244_5566),
            (9, 0x78, 0, 0x7812_ab89),
            (10, 0xe3, 0, 0xee12_ab89),
            (0, 0x8934_5678, 0x7601_0000, 0x7634_5678),
            (0, 0x8934_5678, 0x7602_0000, 0x3f34_5678),
        ] {
            let mut d = Dma2d::new();
            let mut mem = Ram([0; 256]);
            mem.write(RAM, 4, pixel);
            pixel_regs(&mut d);
            writes(
                &mut d,
                &[
                    (0x40c, 0x7244_5566),
                    (FGCOLR, 0x12ab89),
                    (FGPFCCR, cm | extra),
                    (CR, 0x10001),
                ],
            );
            run(&mut d, &mut mem);
            assert_eq!(
                mem.read(RAM + 128, 4),
                Some(expected),
                "CM={cm}, extra={extra:x}"
            );
            assert_eq!(d.read(ISR, WORD), Ok(TCIF));
        }
    }

    #[test]
    fn output_pfc_takes_most_significant_bits_without_overwriting_neighbors() {
        for (cm, bytes) in [
            (0, &[0x56, 0x34, 0x12, 0xab][..]),
            (1, &[0x56, 0x34, 0x12]),
            (2, &[0xaa, 0x11]),
            (3, &[0xca, 0x88]),
            (4, &[0x35, 0xa1]),
        ] {
            let mut d = Dma2d::new();
            let mut mem = Ram([0xff; 256]);
            mem.write(RAM, 4, 0xab12_3456);
            pixel_regs(&mut d);
            writes(&mut d, &[(OPFCCR, cm), (CR, 0x10001)]);
            run(&mut d, &mut mem);
            assert_eq!(&mem.0[128..128 + bytes.len()], bytes, "CM={cm}");
            assert_eq!(mem.0[128 + bytes.len()], 0xff);
        }
    }

    #[test]
    fn blend_independent_palettes_alpha_and_background_stride() {
        let mut d = Dma2d::new();
        let mut mem = Ram([0; 256]);
        mem.0[0] = 0x11;
        mem.0[64] = 2;
        mem.0[67] = 3;
        pixel_regs(&mut d);
        writes(
            &mut d,
            &[
                (FGPFCCR, 8),
                (0x404, 0x80ff_0000),
                (BGPFCCR, 0x8002_0005),
                (0x808, 0xff00_00ff),
                (0x80c, 0x0000_ff00),
                (BGOR, 2),
                (NLR, 0x10002),
                (CR, 0x20001),
            ],
        );
        run(&mut d, &mut mem);
        assert_eq!(mem.read(RAM + 128, 4), Some(0xc0aa_0055));
        assert_eq!(mem.read(RAM + 132, 4), Some(0x80ff_0000));
        assert_eq!(d.read(ISR, WORD), Ok(TCIF));
    }

    #[test]
    fn blend_matches_f429_probe_buffers() {
        let backdrop = [0xab12_3456, 0xffcc_2255, 0x7133_e177, 0x0859_17bd];
        // Foreground pixels, input PFCs, output format and the board's FNV-1a.
        for (fg, fg_pfc, bg_pfc, out_cm, expected) in [
            (
                [0x00f1_3896, 0x4009_67a5, 0x80d3_2571, 0xff28_b6c3],
                0,
                0,
                0,
                0xc6df_4044,
            ),
            (
                [0x001f, 0xa514, 0x1234, 0xc618],
                0x6001_0002,
                0xc002_0000,
                2,
                0x15cb_5272,
            ),
        ] {
            let mut d = Dma2d::new();
            let mut mem = Ram([0; 256]);
            let width = (bits_per_pixel(fg_pfc & 15) / 8) as u8;
            for (i, (f, b)) in (0..).zip(fg.into_iter().zip(backdrop)) {
                assert!(mem.write(RAM + i * u32::from(width), width, f));
                assert!(mem.write(RAM + 64 + i * 4, 4, b));
            }
            pixel_regs(&mut d);
            writes(
                &mut d,
                &[
                    (FGPFCCR, fg_pfc),
                    (BGPFCCR, bg_pfc),
                    (OPFCCR, out_cm),
                    (NLR, 4 << 16 | 1),
                    (CR, 2 << 16 | START),
                ],
            );
            run(&mut d, &mut mem);
            assert_eq!(d.read(ISR, WORD), Ok(TCIF));
            let len = 4 * bits_per_pixel(out_cm) as usize / 8;
            let hash = mem.0[128..128 + len].iter().fold(0x811c_9dc5u32, |h, &b| {
                (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
            });
            assert_eq!(hash, expected, "FGPFCCR={fg_pfc:#010x}");
        }
    }

    #[test]
    fn blend_zero_alpha() {
        assert_eq!(blend(0x0012_3456, 0x8076_5432), 0x8076_5432);
        assert_eq!(blend(0x0012_3456, 0x0076_5432), 0);
    }

    #[test]
    fn raw_four_bit_copy_preserves_other_nibbles() {
        let mut d = Dma2d::new();
        let mut mem = Ram([0x99; 256]);
        mem.0[..3].copy_from_slice(&[0x12, 0x3f, 0x45]);
        pixel_regs(&mut d);
        writes(
            &mut d,
            &[
                (FGPFCCR, 10),
                (NLR, 0x30002),
                (FGOR, 1),
                (OOR, 2),
                (CR, START),
            ],
        );
        run(&mut d, &mut mem);
        assert_eq!(&mem.0[128..132], &[0x12, 0x39, 0x94, 0x59]);
    }

    #[test]
    fn clut_loads_packed_entries_and_faults_only_on_access_not_peek() {
        for (pfc, cmar, bank, ccm) in [(FGPFCCR, FGCMAR, 0x400, 0), (BGPFCCR, BGCMAR, 0x800, 16)] {
            let mut d = Dma2d::new();
            let mut mem = Ram([0; 256]);
            mem.0[..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
            writes(
                &mut d,
                &[
                    (CR, (CTCIF | CAEIF) << 8),
                    (bank, 42),
                    (cmar, RAM),
                    (pfc, 0x100 | ccm | CLUT_START),
                ],
            );
            assert_eq!(d.read(pfc, WORD), Ok(0x120 | ccm));
            assert_eq!(d.peek(bank, WORD), Ok(42));
            assert!(!d.irq_level());
            d.read(bank, WORD).unwrap();
            assert!(d.irq_level());
            writes(&mut d, &[(IFCR, CAEIF), (bank, 17)]);
            assert_eq!(d.peek(bank, WORD), Ok(42));
            assert_eq!(d.read(ISR, WORD), Ok(CAEIF));
            d.write(IFCR, CAEIF, WORD).unwrap();
            run(&mut d, &mut mem);
            assert_eq!(d.read(pfc, WORD), Ok(0x100 | ccm));
            assert_eq!(d.read(ISR, WORD), Ok(CTCIF));
            assert!(d.irq_level());
            let expected = if ccm == 0 {
                [0x0403_0201, 0x0807_0605]
            } else {
                [0x0003_0201, 0x0006_0504]
            };
            assert_eq!(d.read(bank, WORD), Ok(expected[0]));
            assert_eq!(d.read(bank + 4, WORD), Ok(expected[1]));
            assert_eq!(d.read(bank + 8, WORD), Ok(0));
        }
        let mut d = Dma2d::new();
        pixel_regs(&mut d);
        writes(&mut d, &[(FGPFCCR, 5), (CR, 0x10001)]);
        d.write(0x400, 17, WORD).unwrap();
        assert_eq!(d.read(ISR, WORD), Ok(CAEIF));
        assert_eq!(d.peek(0x400, WORD), Ok(0));
    }

    #[test]
    fn maximum_palette_load_survives_gating_and_is_private_to_each_instance() {
        let mut d = Dma2d::new();
        writes(&mut d, &[(FGCMAR, RAM), (FGPFCCR, 0xff05 | CLUT_START)]);
        for index in 0..256 {
            let op = DmaOperation::Read {
                address: RAM + 4 * index,
                width: 4,
            };
            assert_eq!(d.dma_plan(), Some(op));
            if index == 255 {
                let mut other = d.clone();
                other.reset(0);
                assert_eq!(other.read(0x7f8, WORD), Ok(0));
                assert_eq!(other.dma_plan(), None);
                d.set_clock(false);
                assert_eq!(d.dma_plan(), None);
                d.set_clock(true);
                assert_eq!(d.peek(0x7f8, WORD), Ok(0xabcd_ef00 | 254));
            }
            assert_eq!(d.read(ISR, WORD), Ok(0));
            d.dma_commit(op, Ok(0xabcd_ef00 | index));
        }
        assert_eq!(d.dma_plan(), None);
        assert_eq!(d.read(ISR, WORD), Ok(CTCIF));
        let mut mem = Ram([0; 256]);
        mem.0[0] = 255;
        pixel_regs(&mut d);
        d.write(CR, 0x10001, WORD).unwrap();
        run(&mut d, &mut mem);
        assert_eq!(mem.read(RAM + 128, 4), Some(0xabcd_efff));
        assert_eq!(d.read(ISR, WORD), Ok(CTCIF | TCIF));
    }

    #[test]
    fn consecutive_rgb888_beats_suspend_fault_and_restart_cleanly() {
        let mut d = Dma2d::new();
        let mut mem = Ram([0xcc; 256]);
        pixel_regs(&mut d);
        writes(&mut d, &[(FGPFCCR, 1), (CR, 0x10001)]);
        let first = d.dma_plan().unwrap();
        assert_eq!(
            first,
            DmaOperation::Read {
                address: RAM,
                width: 2
            }
        );
        d.dma_commit(first, Ok(0x2211));
        d.write(CR, SUSP, BYTE).unwrap();
        assert_eq!(d.dma_plan(), None);
        d.write(CR, 0, BYTE).unwrap();
        let last = d.dma_plan().unwrap();
        assert_eq!(
            last,
            DmaOperation::Read {
                address: RAM + 2,
                width: 1
            }
        );
        d.dma_commit(last, Err(()));
        assert_eq!(d.read(ISR, WORD), Ok(TEIF));
        assert_eq!(d.dma_plan(), None);
        mem.0[..3].copy_from_slice(&[0x44, 0x55, 0x66]);
        writes(&mut d, &[(IFCR, TEIF), (CR, 0x10001)]);
        run(&mut d, &mut mem);
        assert_eq!(mem.read(RAM + 128, 4), Some(0xff66_5544));
        assert_eq!(d.read(ISR, WORD), Ok(TCIF));
    }

    #[test]
    fn invalid_config_and_bus_faults_do_not_complete() {
        for (mode, o, v) in [
            (1, OPFCCR, 5),
            (2, BGPFCCR, 11),
            (0, FGPFCCR, 11),
            (3, OMAR, RAM + 2),
            (0, FGMAR, RAM + 1),
            (2, BGMAR, RAM + 2),
            (1, FGPFCCR, 3 << 16),
            (3, NLR, 1),
            (3, NLR, 1 << 16),
        ] {
            let mut d = Dma2d::new();
            pixel_regs(&mut d);
            writes(&mut d, &[(o, v), (CR, mode << 16 | CEIF << 8 | START)]);
            assert_eq!(d.read(CR, WORD).unwrap() & START, 0);
            assert_eq!(d.dma_plan(), None);
            assert_eq!(d.read(ISR, WORD), Ok(CEIF));
            assert!(d.irq_level());
            d.write(IFCR, CEIF, WORD).unwrap();
            assert!(!d.irq_level());
        }
        for kind in 0..3 {
            let mut d = Dma2d::new();
            let mut mem = Ram([0x43; 256]);
            pixel_regs(&mut d);
            writes(&mut d, &[(CR, TEIF << 8)]);
            match kind {
                0 => writes(&mut d, &[(FGMAR, RAM + 256), (CR, TEIF << 8 | START)]),
                1 => writes(&mut d, &[(OMAR, RAM + 256), (CR, TEIF << 8 | START)]),
                _ => writes(&mut d, &[(FGCMAR, RAM + 256), (FGPFCCR, CLUT_START)]),
            }
            run(&mut d, &mut mem);
            assert_eq!(d.read(ISR, WORD), Ok(TEIF));
            assert_eq!(d.read(CR, WORD).unwrap() & START, 0);
            assert_eq!(d.read(FGPFCCR, WORD).unwrap() & CLUT_START, 0);
            assert_eq!(mem.0, [0x43; 256]);
            assert!(d.irq_level());
        }
    }

    #[test]
    fn f429_machine_rcc_retirement_dead_time_irq90_and_reset() {
        let mut m = Machine::new(Target::Stm32f429zi.peripherals()).unwrap();
        let mut mem = Ram([0; 256]);
        let base = 0x4002_b000u64;
        let rcc = 0x4002_3800u64;
        let w = Width::Word;
        m.advance_to(0, 4096).unwrap();
        m.write(base + u64::from(NLR), 0x20001, w).unwrap();
        assert_eq!(m.read(base + u64::from(NLR), w), Ok(0));
        m.write(rcc + 0x30, 1 << 23, w).unwrap();
        m.advance_to(0, 4096).unwrap();
        for (o, v) in [
            (NLR, 0x20001),
            (OMAR, RAM),
            (OCOLR, 0x1234_5678),
            (AMTCR, 0x301),
        ] {
            m.write(base + u64::from(o), v, w).unwrap();
        }
        m.advance_to(0, 4096).unwrap();
        m.begin_cpu_instruction();
        m.write(base, 0x30201, w).unwrap();
        m.finish_cpu_instruction(1);
        for t in [1, 3, 4] {
            loop {
                match m.advance_with_memory(t, 1, &mut mem) {
                    Ok(_) => break,
                    Err(Error::BudgetExceeded { .. }) => continue,
                    Err(e) => panic!("{e:?}"),
                }
            }
            assert_eq!(mem.read(RAM, 4), Some(0x1234_5678));
            assert_eq!(
                mem.read(RAM + 4, 4),
                Some(if t < 4 { 0 } else { 0x1234_5678 })
            );
            assert_eq!(m.irq_level(90), Some(t == 4));
        }
        let controller = m.component_id("dma2d").unwrap();
        let trace: Vec<_> = m
            .take_trace()
            .into_iter()
            .filter_map(|e| match e.kind {
                EventKind::Dma {
                    controller: id,
                    channel: 0,
                    operation,
                    success: true,
                } if id == controller => Some((e.position, operation)),
                _ => None,
            })
            .collect();
        assert_eq!(
            trace,
            [
                (
                    1,
                    DmaOperation::Write {
                        address: RAM,
                        width: 4,
                        value: 0x1234_5678
                    }
                ),
                (
                    4,
                    DmaOperation::Write {
                        address: RAM + 4,
                        width: 4,
                        value: 0x1234_5678
                    }
                )
            ]
        );
        assert_eq!(m.read(base + 4, w), Ok(TCIF));
        m.write(base + 8, TCIF, w).unwrap();
        m.advance_to(4, 4096).unwrap();
        assert_eq!(m.irq_level(90), Some(false));
        m.write(base, 0x30201, w).unwrap();
        m.write(rcc + 0x10, 1 << 23, w).unwrap();
        m.advance_with_memory(5, 4096, &mut mem).unwrap();
        m.write(rcc + 0x10, 0, w).unwrap();
        m.advance_to(5, 4096).unwrap();
        assert_eq!(m.read(base, w), Ok(0));
        assert_eq!(m.read(base + u64::from(OCOLR), w), Ok(0));
        assert_eq!(m.irq_level(90), Some(false));
    }
}
