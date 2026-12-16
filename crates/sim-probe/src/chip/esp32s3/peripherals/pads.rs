use crate::fabric::digital::{resolve, Drive, Level, Pull};
/// Independent output data and enable buses, indexed by GPIO matrix signal.
#[derive(Clone, Copy, Default, PartialEq)]
pub(in crate::chip::esp32s3) struct Signals {
    data: [u64; 4],
    oe: [u64; 4],
}
impl Signals {
    pub fn set(&mut self, signal: u8, data: bool, oe: bool) {
        let i = usize::from(signal / 64);
        let b = 1u64 << (signal % 64);
        self.data[i] = (self.data[i] & !b) | (u64::from(data) * b);
        self.oe[i] = (self.oe[i] & !b) | (u64::from(oe) * b);
    }
    pub(in crate::chip::esp32s3) fn ledc(&mut self, data: u8) {
        self.data[1] |= u64::from(data) << 9;
        self.oe[1] |= 0xff << 9;
    }
    pub(in crate::chip::esp32s3) fn mcpwm(&mut self, data: u16) {
        self.data[2] |= u64::from(data) << 32;
        self.oe[2] |= 0xfff << 32;
    }
    pub(in crate::chip::esp32s3) fn twai(&mut self, (tx, bus_on, clk): (bool, bool, bool)) {
        let v = u64::from(tx) | u64::from(bus_on) << 1 | u64::from(clk) << 2;
        self.data[1] |= v << 52;
        self.oe[1] |= 7 << 52;
    }
    pub(in crate::chip::esp32s3) fn masked(self, mask: [u64; 4]) -> Self {
        Self {
            data: std::array::from_fn(|i| self.data[i] & mask[i]),
            oe: std::array::from_fn(|i| self.oe[i] & mask[i]),
        }
    }
    fn get(&self, signal: u8) -> (bool, bool) {
        let i = usize::from(signal / 64);
        let b = 1u64 << (signal % 64);
        (self.data[i] & b != 0, self.oe[i] & b != 0)
    }
}
// (pad, function, signal). Inputs and outputs are independent even where
// the matrix assigns the same number to UART TX/RX.
const NATIVE_OUT: &[(usize, u32, u8)] = &[
    (43, 0, 12),
    (17, 2, 15),
    (12, 4, 101),
    (11, 4, 103),
    (10, 4, 110),
    (36, 2, 101),
    (35, 2, 103),
    (34, 2, 110),
];
const NATIVE_IN: &[(usize, u32, u8)] = &[(44, 0, 12), (18, 2, 15), (13, 4, 102), (37, 2, 102)];

#[derive(Clone, Default, PartialEq)]
pub(in crate::chip::esp32s3) struct Nets(Vec<(u64, Pull)>);
impl Nets {
    pub(in crate::chip::esp32s3) fn compile(
        config: &[crate::board::NetConfig],
    ) -> Result<Self, String> {
        let mut nets = Vec::new();
        let mut used = 0u64;
        for net in config {
            if net.pins.is_empty() {
                return Err("empty S3 net".into());
            }
            let mut pins = 0;
            for ep in &net.pins {
                let n = ep
                    .strip_prefix("mcu.GPIO")
                    .and_then(|s| s.parse::<usize>().ok())
                    .filter(|&n| Pads::valid(n) && *ep == format!("mcu.GPIO{n}"))
                    .ok_or_else(|| format!("invalid S3 endpoint {ep}"))?;
                if used & (1 << n) != 0 {
                    return Err(format!("duplicate S3 endpoint {ep}"));
                }
                used |= 1 << n;
                pins |= 1 << n;
            }
            nets.push((pins, net.pull));
        }
        nets.sort_by_key(|x| x.0);
        Ok(Self(nets))
    }
    pub(in crate::chip::esp32s3) fn identity(&self) -> String {
        let mut bytes = b"s3-dev-xtal40:nets-v2;flash=spi1;".to_vec();
        for (pins, pull) in &self.0 {
            bytes.extend_from_slice(&pins.to_le_bytes());
            bytes.push(match pull {
                Pull::None => 0,
                Pull::Up => 1,
                Pull::Down => 2,
            });
        }
        crate::adapters::json::sha256_hex(&bytes)
    }
}
const GPIO: u64 = 0x60004000;
const IO: u64 = 0x60009000;
// IO_MUX.PIN_CTRL, S3 SVD reset selectors. Normal four-line SPI board
// keeps GPIO33..37 on VDD3P3_CPU. No clock-output or rail switching model.
const PIN_CTRL_NORMAL: u32 = 0x07ff;
const VALID: u64 = ((1u64 << 49) - 1) & !(0xf << 22);
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
pub(in crate::chip::esp32s3) struct Pads {
    pub(in crate::chip::esp32s3) nets: Nets,
    mux: [u32; 49],
    output: [u16; 49],
    input: [u8; 256],

    ext: [Drive; 49],
    pub(in crate::chip::esp32s3) part_drive: [Drive; 49],
    held: [Option<(Drive, u32)>; 49],
    hold_bits: [u32; 2],
    out: u64,
    en: u64,
    pin_cfg: [u32; 49],
    watching: u64,
    enabled: u64,
    previous: [Option<bool>; 49],
    status: u64,
}
impl Default for Pads {
    fn default() -> Self {
        // The native U0TXD/U0RXD pads reset to function 0, drive 2,
        // with pull-up and input enabled (S3 datasheet, Pin Description).
        let mut mux = [0; 49];
        mux[43..=44].fill(0xb00);
        Self {
            nets: Nets::default(),
            mux,
            output: [256; 49],
            input: [0; 256],

            ext: [Drive::HighZ; 49],
            part_drive: [Drive::HighZ; 49],
            held: [None; 49],
            hold_bits: [0; 2],
            out: 0,
            en: 0,
            pin_cfg: [0; 49],
            watching: 0,
            enabled: 0,
            previous: [None; 49],
            status: 0,
        }
    }
}
impl Pads {
    pub(in crate::chip::esp32s3) fn reset(&mut self, rtc: bool) {
        let mut next = Self {
            ext: self.ext,
            part_drive: self.part_drive,
            nets: self.nets.clone(),
            ..Self::default()
        };
        if !rtc {
            next.held = self.held;
            next.hold_bits = self.hold_bits;
        }
        *self = next;
    }
    pub(in crate::chip::esp32s3) fn valid(n: usize) -> bool {
        n < 49 && VALID & (1u64 << n) != 0
    }
    pub(in crate::chip::esp32s3) fn drive(&mut self, n: usize, v: Drive) -> bool {
        if !Self::valid(n) {
            return false;
        }
        self.ext[n] = v;
        true
    }

    fn local_driver(&self, n: usize, tx: &Signals) -> (Drive, u32) {
        let mux = self.mux[n];
        let sel = self.output[n];
        let func = (mux >> 12) & 7;
        let bit = 1u64 << n;
        let (data, mut oe) = if func == 1 {
            if sel & 511 == 256 {
                (self.out & bit != 0, self.en & bit != 0)
            } else if sel & 511 < 256 {
                tx.get(sel as u8)
            } else {
                (false, false)
            }
        } else {
            NATIVE_OUT
                .iter()
                .find(|&&(pin, f, _)| pin == n && f == func)
                .map_or((false, false), |&(_, _, sig)| tx.get(sig))
        };
        if func == 1 && sel & 1024 != 0 {
            oe = self.en & bit != 0;
        }
        let enabled = if func == 1 {
            oe ^ (sel & 2048 != 0)
        } else {
            oe
        };
        let logic = data ^ (func == 1 && sel & 512 != 0);
        let mcu = if !enabled || (logic && self.pin_cfg[n] & 4 != 0) {
            Drive::HighZ
        } else if logic {
            Drive::High
        } else {
            Drive::Low
        };
        (mcu, mux)
    }
    pub(in crate::chip::esp32s3) fn hold_register(&self, bank: usize) -> u32 {
        self.hold_bits[bank]
    }
    pub(in crate::chip::esp32s3) fn set_hold(&mut self, bank: usize, value: u32, tx: &Signals) {
        let old = self.hold_bits[bank];
        for n in 0..49 {
            if !Self::valid(n) || (n > 21) != (bank == 1) {
                continue;
            }
            let b = 1u32 << if bank == 0 { n } else { n - 21 };
            if (old ^ value) & b != 0 {
                self.held[n] = if value & b != 0 {
                    Some(self.local_driver(n, tx))
                } else {
                    None
                };
            }
        }
        self.hold_bits[bank] = value;
    }
    pub(in crate::chip::esp32s3) fn level(&self, n: usize, tx: &Signals) -> Option<Level> {
        self.resolve_pad(n, tx, |_| None)
    }
    pub(in crate::chip::esp32s3) fn resolve_pad(
        &self,
        n: usize,
        tx: &Signals,
        rtc: impl Fn(usize) -> Option<(u32, Drive)>,
    ) -> Option<Level> {
        if !Self::valid(n) {
            return None;
        }
        let net = self.nets.0.iter().find(|(mask, _)| mask & (1 << n) != 0);
        let (mut pins, pull) = net.copied().unwrap_or((1 << n, Pull::None));
        let mut low = Drive::HighZ;
        let mut high = Drive::HighZ;
        let mut up = Pull::None;
        let mut down = Pull::None;
        while pins != 0 {
            let pin = pins.trailing_zeros() as usize;
            pins &= pins - 1;
            let (mcu, mux) = if let Some((cfg, drive)) = rtc(pin) {
                (drive, ((cfg >> 27 & 1) << 8) | ((cfg >> 28 & 1) << 7))
            } else {
                self.held[pin].unwrap_or_else(|| self.local_driver(pin, tx))
            };

            for d in [mcu, self.ext[pin], self.part_drive[pin]] {
                match d {
                    Drive::High => high = d,
                    Drive::Low => low = d,
                    Drive::HighZ => (),
                }
            }
            if mux & 256 != 0 {
                up = Pull::Up;
            }
            if mux & 128 != 0 {
                down = Pull::Down;
            }
        }
        Some(resolve(&[low, high], &[up, down, pull]))
    }
    pub(in crate::chip::esp32s3) fn wired(&self) -> bool {
        !self.nets.0.is_empty()
    }
    // Computed only when the GPIO routing, external drives or wiring change.
    // Reject shared nets and every enabled matrix/native input on a driven pad.
    pub(in crate::chip::esp32s3) fn private_spi(&self, port: usize, board_inputs: u64) -> bool {
        if self.watching_irqs() {
            return false;
        }
        let shared = |n: usize| {
            self.ext[n] != Drive::HighZ
                || board_inputs & (1 << n) != 0
                || self
                    .nets
                    .0
                    .iter()
                    .any(|(m, _)| m & (1 << n) != 0 && m.count_ones() > 1)
        };
        let miso = super::gp_spi::MISO[port];
        let sel = self.input[usize::from(miso)];
        let pin = if sel & 128 != 0 {
            Some(usize::from(sel & 63))
        } else {
            NATIVE_IN
                .iter()
                .find(|&&(n, f, s)| s == miso && self.mux[n] >> 12 & 7 == f)
                .map(|p| p.0)
        };
        if pin.filter(|&n| Self::valid(n)).is_some_and(shared) {
            return false;
        }
        let mut inputs = board_inputs;
        for &sel in &self.input {
            if sel & 128 != 0 {
                inputs |= 1u64 << (sel & 63);
            }
        }
        for &(n, f, _) in NATIVE_IN {
            if self.mux[n] >> 12 & 7 == f {
                inputs |= 1 << n;
            }
        }
        for n in 0..self.mux.len() {
            let f = self.mux[n] >> 12 & 7;
            let source = if f == 1 {
                self.output[n] & 511
            } else {
                NATIVE_OUT
                    .iter()
                    .find(|&&(pin, func, _)| pin == n && func == f)
                    .map_or(256, |x| u16::from(x.2))
            };
            let driven = if port == 0 {
                matches!(source, 101 | 103 | 110..=115)
            } else {
                matches!(source, 66 | 68 | 71 | 72 | 127)
            };
            if driven && (shared(n) || self.mux[n] & 512 != 0 && inputs & (1 << n) != 0) {
                return false;
            }
        }
        true
    }
    /// Return the unique `(sck_pad, mosi_pad)` driven cleanly (unheld, push-pull, non-inverted,
    /// output-enabled) by GP-SPI `port`, or `None` if routed to zero/multiple/special pads.
    pub(in crate::chip::esp32s3) fn spi_fast_pads(&self, port: usize) -> Option<(u8, u8)> {
        let (sck_sig, mosi_sig) = [(101u8, 103u8), (66u8, 68u8)][port];
        let mut sck: Option<u8> = None;
        let mut mosi: Option<u8> = None;
        for n in 0..self.mux.len() {
            if !Self::valid(n) {
                continue;
            }
            let f = (self.mux[n] >> 12) & 7;
            let source = if f == 1 {
                self.output[n] & 511
            } else {
                NATIVE_OUT
                    .iter()
                    .find(|&&(pin, func, _)| pin == n && func == f)
                    .map_or(256, |x| u16::from(x.2))
            };
            let is_sck = source == u16::from(sck_sig);
            let is_mosi = source == u16::from(mosi_sig);
            if !is_sck && !is_mosi {
                continue;
            }
            if self.held[n].is_some()
                || self.pin_cfg[n] & 4 != 0
                || self.ext[n] != Drive::HighZ
                || self.part_drive[n] != Drive::HighZ
            {
                return None;
            }
            if f == 1 {
                let sel = self.output[n];
                if sel & (512 | 2048) != 0 || (sel & 1024 != 0 && self.en & (1u64 << n) == 0) {
                    return None;
                }
            }
            if is_sck {
                if sck.replace(n as u8).is_some() {
                    return None;
                }
            } else if mosi.replace(n as u8).is_some() {
                return None;
            }
        }
        Some((sck?, mosi?))
    }
    // A disconnected receiver or a GPIO-only pad is constant between GPIO
    // writes and external drives. Other matrix outputs need live resolution.
    pub(in crate::chip::esp32s3) fn static_uart(
        &self,
        sig: u8,
        board_inputs: u64,
    ) -> Option<Option<bool>> {
        let sel = self.input[usize::from(sig)];
        let pin = if sel & 128 == 0 {
            NATIVE_IN
                .iter()
                .find(|&&(n, f, s)| s == sig && self.mux[n] >> 12 & 7 == f)
                .map(|x| x.0)
        } else {
            Some(usize::from(sel & 63))
        };
        if let Some(n) = pin.filter(|&n| Self::valid(n)) {
            // A part or a second pad on *this* net can change between writes.
            // Legacy boards may also drive pins outside their explicit nets.
            if board_inputs & (1 << n) != 0
                || self.nets.0.iter().any(|(mask, _)| mask & (1 << n) != 0)
            {
                return None;
            }
            let func = self.mux[n] >> 12 & 7;
            if self.held[n].is_none()
                && self.mux[n] & 512 != 0
                && (func == 1 && self.output[n] & 511 < 256
                    || NATIVE_OUT.iter().any(|&(pin, f, _)| pin == n && f == func))
            {
                return None;
            }
        }
        Some(self.input_level(sig, &Signals::default()).as_bool())
    }
    /// Output drivers that can reach this matrix input, including through board nets.
    pub(in crate::chip::esp32s3) fn input_drivers(&self, sig: u8, mask: &mut [u64; 4]) {
        let sel = self.input[usize::from(sig)];
        let pin = usize::from(sel & 63);
        if sel & 128 == 0 || !Self::valid(pin) || self.mux[pin] & 512 == 0 {
            return;
        }
        let bit = 1u64 << pin;
        let mut members = self
            .nets
            .0
            .iter()
            .find(|(mask, _)| mask & bit != 0)
            .map_or(bit, |n| n.0);
        while members != 0 {
            let n = members.trailing_zeros() as usize;
            members &= members - 1;
            if self.held[n].is_some() {
                continue;
            }
            let func = self.mux[n] >> 12 & 7;
            let source = if func == 1 {
                u8::try_from(self.output[n] & 511).ok()
            } else {
                NATIVE_OUT
                    .iter()
                    .find(|&&(p, f, _)| p == n && f == func)
                    .map(|t| t.2)
            };
            if let Some(s) = source {
                mask[usize::from(s / 64)] |= 1 << (s % 64);
            }
        }
    }
    pub(in crate::chip::esp32s3) fn matrix_input(
        &self,
        sig: u8,
        signals: &Signals,
    ) -> Option<bool> {
        if self.input[usize::from(sig)] & 128 == 0 {
            Some(false)
        } else {
            self.input_level(sig, signals).as_bool()
        }
    }

    pub(in crate::chip::esp32s3) fn twai_rx(&self, tx: &Signals) -> Option<bool> {
        if self.input[116] & 128 == 0 {
            Some(true)
        } else {
            self.input_level(116, tx).as_bool()
        }
    }
    pub(in crate::chip::esp32s3) fn sd_pin(
        &self,
        n: usize,
        sig: u8,
        input: bool,
        tx: &Signals,
    ) -> bool {
        if self.mux[n] >> 12 & 7 != 1
            || self.held[n].is_some()
            || self.output[n] & 1023 != u16::from(sig)
            || (self.output[n] & 1024 == 0 || self.en & (1 << n) != 0)
                == (self.output[n] & 2048 != 0)
            || input && (self.mux[n] & 512 == 0 || self.input[usize::from(sig)] != (128 | n as u8))
        {
            return false;
        }
        // Both symbols must propagate; a stuck external drive or contention prevents framing.
        [false, true].into_iter().all(|bit| {
            let mut bus = *tx;
            bus.set(sig, bit, true);
            self.level(n, &bus).and_then(|v| v.as_bool()) == Some(bit)
        })
    }
    pub(in crate::chip::esp32s3) fn exposes(&self, sig: u16) -> bool {
        self.output.iter().enumerate().any(|(i, &s)| {
            s & 511 == sig
                && Self::valid(i)
                && self.held[i].is_none()
                && self.mux[i] >> 12 & 7 == 1
                && ((s & 1024 == 0 || self.en & (1 << i) != 0) ^ (s & 2048 != 0))
        })
    }
    fn sample(&self, n: usize, tx: &Signals) -> Option<bool> {
        if !Self::valid(n) || self.held[n].map_or(self.mux[n], |(_, mux)| mux) & (1 << 9) == 0 {
            return None;
        }
        self.level(n, tx)?.as_bool()
    }
    pub(in crate::chip::esp32s3) fn input_level(&self, sig: u8, tx: &Signals) -> Level {
        let sel = self.input[usize::from(sig)];
        let (pin, invert) = if sel & 128 == 0 {
            let Some(&(n, _, _)) = NATIVE_IN
                .iter()
                .find(|&&(n, f, s)| s == sig && self.mux[n] >> 12 & 7 == f)
            else {
                return Level::Floating;
            };
            (n, false)
        } else {
            let invert = sel & 64 != 0;
            match sel & 63 {
                x @ (0x38 | 0x3c) => {
                    return if (x == 0x38) ^ invert {
                        Level::High
                    } else {
                        Level::Low
                    }
                }
                n => (usize::from(n), invert),
            }
        };
        if !Self::valid(pin) || self.held[pin].map_or(self.mux[pin], |(_, m)| m) & 512 == 0 {
            return Level::Floating;
        }
        match (self.level(pin, tx).unwrap(), invert) {
            (Level::Low, true) => Level::High,
            (Level::High, true) => Level::Low,
            (level, _) => level,
        }
    }
    pub(in crate::chip::esp32s3) fn irq(&self) -> bool {
        self.status & self.enabled != 0
    }
    pub(in crate::chip::esp32s3) fn watching_irqs(&self) -> bool {
        self.watching != 0
    }
    pub(in crate::chip::esp32s3) fn sample_irqs(&mut self, tx: &Signals) {
        let mut watch = self.watching;
        while watch != 0 {
            let n = watch.trailing_zeros() as usize;
            watch &= watch - 1;
            let old = self.previous[n];
            let new = self.sample(n, tx);
            self.previous[n] = new;
            let fire = match (self.pin_cfg[n] >> 7) & 7 {
                1 => old == Some(false) && new == Some(true),
                2 => old == Some(true) && new == Some(false),
                3 => old.zip(new).is_some_and(|(a, b)| a != b),
                4 => new == Some(false),
                5 => new == Some(true),
                _ => false,
            };
            if fire {
                self.status |= 1u64 << n;
            }
        }
    }
    fn in_word(&self, high: bool, tx: &Signals) -> u32 {
        let start = if high { 32 } else { 0 };
        let mut v = 0;
        for i in start..(start + 32).min(49) {
            if self.sample(i, tx) == Some(true) {
                v |= 1 << (i - start)
            }
        }
        v
    }
    pub(in crate::chip::esp32s3) fn handles(addr: u64) -> bool {
        (GPIO..GPIO + 0x1000).contains(&addr) || (IO..IO + 0x1000).contains(&addr)
    }
    pub(in crate::chip::esp32s3) fn cs1_connected(&self) -> bool {
        self.held[26].is_none() && self.mux[26] >> 12 & 7 == 0
    }
    fn mux_pad(addr: u64) -> Option<usize> {
        let off = addr.checked_sub(IO + 4)?;
        let n = (off / 4) as usize;
        (off % 4 == 0 && Self::valid(n)).then_some(n)
    }
    pub(in crate::chip::esp32s3) fn read(&self, addr: u64, tx: &Signals) -> Option<u32> {
        if addr == IO {
            return Some(PIN_CTRL_NORMAL);
        }
        if addr >= IO {
            return self.mux.get(Self::mux_pad(addr)?).copied();
        }
        let off = addr - GPIO;
        Some(match off {
            4 => self.out as u32,
            0x10 => (self.out >> 32) as u32,
            0x20 => self.en as u32,
            0x2c => (self.en >> 32) as u32,
            // IDF gpio_ll_output_enable/disable and set_level assign a 17-bit
            // field on GPIO32..48: the compiler reads the WO strobe before writing.
            0x14 | 0x18 | 0x30 | 0x34 | 0x54 | 0x58 => 0,
            0x3c => self.in_word(false, tx),
            // Fixed normal SPI-boot board straps; sampled at power-on, not a live GPIO read.
            0x38 => 4,
            0x40 => self.in_word(true, tx),
            0x44 => self.status as u32,
            0x50 => (self.status >> 32) as u32,
            0x5c => (self.status & self.enabled) as u32,
            0x68 => ((self.status & self.enabled) >> 32) as u32,
            0x74..=0x134 => self.pin_cfg[((off - 0x74) / 4) as usize],
            0x154..=0x550 => u32::from(self.input[((off - 0x154) / 4) as usize]),
            0x554..=0x614 => u32::from(self.output[((off - 0x554) / 4) as usize]),
            _ => return None,
        })
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, addr: u64, v: u32) -> bool {
        if addr == IO {
            return v & 0xffff == PIN_CTRL_NORMAL;
        }
        if addr >= IO {
            let Some(n) = Self::mux_pad(addr) else {
                return false;
            };
            self.mux[n] = v & 0x7fff;
            return true;
        }
        let off = addr - GPIO;
        match off {
            0x44..=0x58 => {
                let shift = if off >= 0x50 { 32 } else { 0 };
                let bits = (u64::from(v) << shift) & VALID;
                match (off - 0x44) % 12 {
                    0 => self.status = (self.status & !(0xffff_ffffu64 << shift)) | bits,
                    4 => self.status |= bits,
                    8 => self.status &= !bits,
                    _ => return false,
                }
            }
            0x74..=0x134 => {
                let n = ((off - 0x74) / 4) as usize;
                let mode = (v >> 7) & 7;
                if !Self::valid(n) || mode > 5 || v & (0x1e << 13) != 0 {
                    return false;
                }
                let bit = 1u64 << n;
                if self.pin_cfg[n] & 0x380 != v & 0x380 {
                    self.previous[n] = None
                }
                self.pin_cfg[n] = v;
                self.watching = (self.watching & !bit) | if mode != 0 { bit } else { 0 };
                self.enabled = (self.enabled & !bit) | if v & (1 << 13) != 0 { bit } else { 0 };
            }
            4..=0x18 | 0x20..=0x34 => {
                let (dst, n) = if off >= 0x20 {
                    (&mut self.en, off - 0x20)
                } else {
                    (&mut self.out, off - 4)
                };
                let shift = if n >= 12 { 32 } else { 0 };
                let val = (u64::from(v) << shift) & VALID;
                match n % 12 {
                    0 => *dst = (*dst & !(0xffffffffu64 << shift)) | val,
                    4 => *dst |= val,
                    8 => *dst &= !val,
                    _ => return false,
                }
            }
            0x154..=0x550 => self.input[((off - 0x154) / 4) as usize] = v as u8,
            0x554..=0x614 => self.output[((off - 0x554) / 4) as usize] = (v & 4095) as u16,
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::NetConfig;
    #[test]
    fn wired_pads_resolve_enable_open_drain_hold_and_independent_input() {
        let net = NetConfig {
            pins: vec!["mcu.GPIO2".into(), "mcu.GPIO4".into()],
            pull: Pull::Up,
        };
        let mut p = Pads {
            nets: Nets::compile(&[net]).unwrap(),
            ..Pads::default()
        };
        let mut s = Signals::default();
        p.write(IO + 4 * 3, 1 << 12);
        p.write(IO + 4 * 5, (1 << 12) | 512);
        p.write(GPIO + 0x154 + 4 * 90, 128 | 64 | 4);
        p.write(GPIO + 0x554 + 4 * 2, 201 | 512);
        p.write(GPIO + 0x74 + 4 * 2, 4);
        s.set(201, true, true);
        assert_eq!(p.input_level(90, &s), Level::High);
        p.set_hold(0, 4, &s);
        s.set(201, false, true);
        assert_eq!(p.level(4, &s), Some(Level::Low));
        p.set_hold(0, 0, &s);
        assert_eq!(p.level(4, &s), Some(Level::High));
        p.drive(4, Drive::Low);
        assert_eq!(p.level(2, &s), Some(Level::Low)); // high was released, not driven
        p.write(GPIO + 0x74 + 4 * 2, 0);
        assert_eq!(p.input_level(90, &s), Level::Conflict);
        p.write(GPIO + 0x554 + 4 * 2, 201 | 512 | 1024);
        assert_eq!(p.level(2, &s), Some(Level::Low));
        p.write(GPIO + 0x554 + 4 * 2, 201 | 512 | 1024 | 2048);
        assert_eq!(p.level(2, &s), Some(Level::Conflict));
        p.write(IO + 4 * 5, 1 << 12);
        assert_eq!(p.input_level(90, &s), Level::Floating);
    }
    #[test]
    fn wiring_identity_is_canonical_and_rejects_bad_endpoints() {
        let net = |pins: &[&str], pull| NetConfig {
            pins: pins.iter().map(|s| s.to_string()).collect(),
            pull,
        };
        let a = net(&["mcu.GPIO4", "mcu.GPIO3"], Pull::Up);
        let b = net(&["mcu.GPIO8"], Pull::Down);
        let x = Nets::compile(&[a.clone(), b.clone()]).unwrap().identity();
        assert_eq!(
            x,
            Nets::compile(&[b, net(&["mcu.GPIO3", "mcu.GPIO4"], Pull::Up)])
                .unwrap()
                .identity()
        );
        assert_ne!(x, Nets::default().identity());
        assert!(Nets::compile(&[a.clone(), a]).is_err());
        for ep in ["mcu.GPIO22", "mcu.GPIO49", "mcu.PA3", "mcu.GPIO03"] {
            assert!(Nets::compile(&[net(&[ep], Pull::None)]).is_err());
        }
    }
}
