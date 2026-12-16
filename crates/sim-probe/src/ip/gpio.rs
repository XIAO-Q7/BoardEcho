//! Register-level STM32-style GPIO digital subset. No peer or chip-name knowledge.
use crate::component::*;
use crate::fabric::digital::{Drive, Level, Pull};

pub const MODER: u32 = 0x00;
pub const OTYPER: u32 = 0x04;
pub const OSPEEDR: u32 = 0x08;
pub const PUPDR: u32 = 0x0c;
pub const IDR: u32 = 0x10;
pub const ODR: u32 = 0x14;
pub const BSRR: u32 = 0x18;
pub const LCKR: u32 = 0x1c;
pub const AFRL: u32 = 0x20;
pub const AFRH: u32 = 0x24;
/// STM32U5 (and F0/F3/L4) bit-reset register at 0x28; reserved (read-0/write-ignore) on F4.
pub const BRR: u32 = 0x28;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GpioParams {
    pub port: u8,
    pub moder_reset: u32,
    pub pupdr_reset: u32,
    pub speed_reset: u32,
    /// True on STM32U5 GPIO ports where offset 0x28 is BRR; false on STM32F4 where 0x28 is reserved.
    pub has_brr: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gpio {
    params: GpioParams,
    moder: u32,
    otyper: u32,
    speed: u32,
    pupdr: u32,
    odr: u32,
    afr_reset: [u32; 2],
    afr: [u32; 2],
    sampled: [Level; 16],
}

impl Gpio {
    pub fn new(params: GpioParams) -> Self {
        Self::with_afr(params, [0; 2])
    }
    pub(crate) fn with_afr(params: GpioParams, afr_reset: [u32; 2]) -> Self {
        Self {
            params,
            moder: params.moder_reset,
            otyper: 0,
            speed: params.speed_reset,
            pupdr: params.pupdr_reset,
            odr: 0,
            afr_reset,
            afr: afr_reset,
            sampled: [Level::Floating; 16],
        }
    }

    pub fn mode(&self, pin: u8) -> u8 {
        ((self.moder >> (2 * pin)) & 3) as u8
    }
    pub fn alternate(&self, pin: u8) -> u8 {
        ((self.afr[usize::from(pin / 8)] >> (4 * (pin % 8))) & 15) as u8
    }
    pub fn pull(&self, pin: u8) -> Pull {
        // Analog mode disables the digital input buffer and the weak pulls (RM0090 §8.3.11).
        if self.mode(pin) == 3 {
            return Pull::None;
        }
        match (self.pupdr >> (2 * pin)) & 3 {
            1 => Pull::Up,
            2 => Pull::Down,
            _ => Pull::None,
        }
    }
    pub fn drive(&self, pin: u8, alternate: Drive) -> Drive {
        let drive = match self.mode(pin) {
            1 if self.odr & (1 << pin) == 0 => Drive::Low,
            1 => Drive::High,
            2 => alternate,
            _ => Drive::HighZ,
        };
        if drive == Drive::High && self.otyper & (1 << pin) != 0 {
            Drive::HighZ
        } else {
            drive
        }
    }
    pub fn sample(&mut self, pin: u8, level: Level) {
        self.sampled[usize::from(pin)] = level;
    }

    fn width_mask(width: Width) -> u32 {
        match width {
            Width::Byte => 0xff,
            Width::Half => 0xffff,
            Width::Word => u32::MAX,
        }
    }

    fn check_access(offset: u32, access: Access) -> Result<(), AccessError> {
        let alignment = match access.width {
            Width::Word => 4,
            Width::Half => 2,
            Width::Byte => 1,
        };
        if !offset.is_multiple_of(alignment) {
            return Err(AccessError::Unaligned);
        }
        Ok(())
    }
}

impl MmioDevice for Gpio {
    fn access_limitation(
        &self,
        offset: u32,
        value: Option<u32>,
        access: Access,
    ) -> Option<AccessLimitation> {
        Self::check_access(offset, access).ok()?;
        if value.is_some_and(|v| v & Self::width_mask(access.width) == 0) {
            return None;
        }
        match offset & !3 {
            IDR if value.is_some() => Some(AccessLimitation::ReadOnlyWriteIgnored),
            BRR if self.params.has_brr => None,
            MODER | OTYPER | OSPEEDR | PUPDR | IDR | ODR | BSRR | AFRL | AFRH => None,
            _ => Some(AccessLimitation::RegisterNotModeled),
        }
    }
    fn digital_effect_phase(&self) -> DigitalEffectPhase {
        DigitalEffectPhase::CpuRetirement
    }
    fn read(&mut self, offset: u32, access: Access) -> Result<u32, AccessError> {
        self.peek(offset, access)
    }
    fn peek(&self, offset: u32, access: Access) -> Result<u32, AccessError> {
        Self::check_access(offset, access)?;
        let value = match offset & !3 {
            MODER => self.moder,
            OTYPER => self.otyper,
            OSPEEDR => self.speed,
            PUPDR => self.pupdr,
            IDR => self
                .sampled
                .iter()
                .enumerate()
                .fold(0, |value, (pin, level)| {
                    value | (u32::from(*level == Level::High && self.mode(pin as u8) != 3) << pin)
                }),
            ODR => self.odr,
            BSRR | LCKR | BRR => 0,
            AFRL => self.afr[0],
            AFRH => self.afr[1],
            _ => 0,
        };
        Ok((value >> (8 * (offset & 3))) & Self::width_mask(access.width))
    }
    fn write(&mut self, offset: u32, value: u32, access: Access) -> Result<Effects, AccessError> {
        Self::check_access(offset, access)?;
        // Legacy bus writes one zero-extended, lane-shifted payload; never read/RMW.
        let value = (value & Self::width_mask(access.width)) << (8 * (offset & 3));
        let offset = offset & !3;
        if offset & !3 == BSRR {
            let bits = value;
            // Set wins if set/reset address the same pin in one transaction (§8.4.7).
            self.odr = (self.odr & !(bits >> 16)) | (bits & 0xffff);
            return Ok(Effects::default());
        }
        match offset {
            MODER => self.moder = value,
            // Keep legacy readback, including reserved storage; only low 16 bits drive pins.
            OTYPER => self.otyper = value,
            OSPEEDR => self.speed = value,
            // Encoding 3 remains stored; pull() treats it as no pull, as in the old model.
            PUPDR => self.pupdr = value,
            ODR => self.odr = value & 0xffff,
            AFRL => self.afr[0] = value,
            AFRH => self.afr[1] = value,
            BRR if self.params.has_brr => self.odr &= !(value & 0xffff),
            // Legacy no-ops. In particular, the LCKK sequence does not lock configuration,
            // and on F4 (has_brr == false) offset 0x28 is reserved and ignored.
            IDR | LCKR | BRR => {}
            _ => {}
        }
        Ok(Effects::default())
    }
}

impl Resettable for Gpio {
    fn reset(&mut self, _position: u64) {
        *self = Self::with_afr(self.params, self.afr_reset);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word() -> Access {
        Access {
            position: 17,
            width: Width::Word,
        }
    }
    fn fresh() -> Gpio {
        Gpio::new(GpioParams::default())
    }

    fn put(gpio: &mut Gpio, offset: u32, value: u32) {
        assert_eq!(gpio.write(offset, value, word()), Ok(Effects::default()));
    }

    #[test]
    fn invalid_gpio_accesses_are_explicit_and_transactional() {
        let mut gpio = fresh();
        put(&mut gpio, LCKR, 0);
        put(&mut gpio, ODR, 0x4567);
        put(&mut gpio, PUPDR, 0x5555_5555);
        let snapshot = gpio.clone();
        for offset in [0x2c, 0x3fc] {
            assert_eq!(gpio.read(offset, word()), Ok(0));
            assert_eq!(gpio.peek(offset, word()), Ok(0));
            assert_eq!(gpio.write(offset, 1, word()), Ok(Effects::default()));
            assert_eq!(gpio, snapshot);
        }
        for (offset, width) in [
            (1, Width::Word),
            (BSRR + 1, Width::Word),
            (BSRR + 2, Width::Word),
            (BSRR + 3, Width::Word),
            (BSRR + 1, Width::Half),
            (BSRR + 3, Width::Half),
        ] {
            let access = Access { position: 0, width };
            assert_eq!(gpio.read(offset, access), Err(AccessError::Unaligned));
            assert_eq!(gpio.peek(offset, access), Err(AccessError::Unaligned));
            assert_eq!(
                gpio.write(offset, u32::MAX, access),
                Err(AccessError::Unaligned)
            );
        }
        assert_eq!(gpio, snapshot);
    }

    #[test]
    fn gpio_otyper_keeps_legacy_reserved_bit_storage() {
        let mut gpio = fresh();
        put(&mut gpio, OTYPER, 0xffff_abcd);
        assert_eq!(gpio.peek(OTYPER, word()), Ok(0xffff_abcd));
    }

    #[test]
    fn gpio_reserved_pull_encoding_keeps_legacy_readback_without_a_new_pull_mode() {
        let mut gpio = fresh();
        // Reserved encoding 3 is stored as in the legacy model, not a modeled pull mode.
        put(&mut gpio, PUPDR, u32::MAX);
        assert_eq!(gpio.peek(PUPDR, word()), Ok(u32::MAX));
        for pin in 0..16 {
            assert_eq!(gpio.pull(pin), Pull::None);
        }
    }

    #[test]
    fn gpio_ignored_writes_do_not_claim_hardware_lock_support() {
        let mut gpio = fresh();
        put(&mut gpio, MODER, 1);
        put(&mut gpio, ODR, 0xabcd);
        gpio.sample(9, Level::High);
        let snapshot = gpio.clone();
        for offset in [IDR, LCKR, 0x28] {
            for (width, lanes) in [
                (Width::Byte, vec![0, 1, 2, 3]),
                (Width::Half, vec![0, 2]),
                (Width::Word, vec![0]),
            ] {
                for lane in lanes {
                    let access = Access { width, ..word() };
                    for value in [0, 1, 0x1_0000, u32::MAX] {
                        assert_eq!(
                            gpio.write(offset + lane, value, access),
                            Ok(Effects::default())
                        );
                        assert_eq!(gpio, snapshot);
                    }
                    let expected = if offset == IDR && lane == 0 && width != Width::Byte {
                        0x200
                    } else if offset == IDR && lane == 1 {
                        2
                    } else {
                        0
                    };
                    assert_eq!(gpio.read(offset + lane, access), Ok(expected));
                    assert_eq!(gpio.peek(offset + lane, access), Ok(expected));
                    assert_eq!(gpio, snapshot);
                }
            }
        }
        // Even the complete LCKK sequence is a compatibility no-op, not a lock.
        for value in [0x1_0001, 1, 0x1_0001] {
            put(&mut gpio, LCKR, value);
        }
        assert_eq!(gpio.read(LCKR, word()), Ok(0));
        assert_eq!(gpio.read(LCKR, word()), Ok(0));
        put(&mut gpio, MODER, 2);
        assert_eq!(gpio.mode(0), 2);
    }

    #[test]
    fn gpio_legal_lanes_read_back_and_dispatch_one_zero_extended_write() {
        // Legacy Mmio::write shifts the payload, but does NOT merge untouched lanes.
        // Preserve that observable contract; this is not a claim about silicon strobes.
        for offset in [MODER, OTYPER, OSPEEDR, PUPDR, ODR, AFRL, AFRH] {
            for (width, lanes, mask) in [
                (Width::Byte, vec![0, 1, 2, 3], 0xff),
                (Width::Half, vec![0, 2], 0xffff),
                (Width::Word, vec![0], u32::MAX),
            ] {
                for lane in lanes {
                    let mut gpio = fresh();
                    put(&mut gpio, offset, 0x5555_aaaa);
                    let access = Access { width, ..word() };
                    let value = 0xaaaa_5555;
                    assert_eq!(
                        gpio.write(offset + lane, value, access),
                        Ok(Effects::default())
                    );
                    let register_mask = if offset == ODR { 0xffff } else { u32::MAX };
                    let expected = ((value & mask) << (8 * lane)) & register_mask;
                    assert_eq!(gpio.peek(offset, word()), Ok(expected));
                    let snapshot = gpio.clone();
                    assert_eq!(
                        gpio.read(offset + lane, access),
                        Ok((expected >> (8 * lane)) & mask)
                    );
                    assert_eq!(
                        gpio.peek(offset + lane, access),
                        gpio.read(offset + lane, access)
                    );
                    assert_eq!(gpio, snapshot);
                }
            }
        }
        let mut gpio = fresh();
        gpio.sample(9, Level::High);
        assert_eq!(
            gpio.read(
                IDR + 1,
                Access {
                    width: Width::Byte,
                    ..word()
                }
            ),
            Ok(2)
        );
        assert_eq!(
            gpio.peek(
                IDR + 2,
                Access {
                    width: Width::Half,
                    ..word()
                }
            ),
            Ok(0)
        );
        assert_eq!(
            gpio.digital_effect_phase(),
            DigitalEffectPhase::CpuRetirement
        );
    }

    #[test]
    fn bsrr_is_atomic_set_priority_and_subword_writes_use_little_endian_lanes() {
        let mut gpio = fresh();
        for pin in 0..16 {
            put(&mut gpio, ODR, 0);
            put(&mut gpio, BSRR, (1 << pin) | (1 << (pin + 16)));
            assert_eq!(gpio.peek(ODR, word()), Ok(1 << pin));
            put(&mut gpio, BSRR, 1 << (pin + 16));
            assert_eq!(gpio.peek(ODR, word()), Ok(0));
        }
        for (lane, width, value, expected) in [
            (0, Width::Byte, 0xffff_0005, 0x0005),
            (1, Width::Byte, 0xffff_00a0, 0xa005),
            (2, Width::Byte, 0xffff_0001, 0xa004),
            (3, Width::Byte, 0xffff_0020, 0x8004),
            (0, Width::Half, 0xffff_0010, 0x8014),
            (2, Width::Half, 0xffff_8000, 0x0014),
        ] {
            let access = Access { position: 5, width };
            assert_eq!(
                gpio.write(BSRR + lane, value, access),
                Ok(Effects::default())
            );
            assert_eq!(gpio.peek(ODR, word()), Ok(expected));
            let snapshot = gpio.clone();
            assert_eq!(gpio.read(BSRR + lane, access), Ok(0));
            assert_eq!(gpio.peek(BSRR + lane, access), Ok(0));
            assert_eq!(gpio, snapshot);
        }
        put(&mut gpio, BSRR, 0xffff_ffff);
        assert_eq!(gpio.peek(ODR, word()), Ok(0xffff));
        put(&mut gpio, BSRR, 0);
        assert_eq!(gpio.peek(ODR, word()), Ok(0xffff));
    }

    #[test]
    fn unknown_and_analog_inputs_read_zero_without_losing_levels_or_peek_purity() {
        let mut gpio = fresh();
        for pin in 0..16 {
            let mut expected = 0;
            for (level, high) in [
                (Level::High, true),
                (Level::Low, false),
                (Level::Floating, false),
                (Level::Conflict, false),
            ] {
                gpio.sample(pin, level);
                if high {
                    expected |= 1 << pin;
                } else {
                    expected &= !(1 << pin);
                }
                assert_eq!(gpio.read(IDR, word()), Ok(expected));
                assert_eq!(gpio.sampled[usize::from(pin)], level);
            }
        }
        put(&mut gpio, ODR, u32::MAX);
        put(&mut gpio, PUPDR, 0x5555_5555);
        for mode in [0, 1, 2, 3] {
            put(&mut gpio, MODER, mode * 0x5555_5555);
            for pin in 0..16 {
                gpio.sample(pin, Level::High);
            }
            let snapshot = gpio.clone();
            for position in [0, 17, u64::MAX] {
                let access = Access {
                    position,
                    width: Width::Word,
                };
                assert_eq!(
                    gpio.peek(IDR, access),
                    Ok(if mode == 3 { 0 } else { 0xffff })
                );
                assert_eq!(gpio.read(IDR, access), gpio.peek(IDR, access));
                for pin in 0..16 {
                    assert_eq!(
                        gpio.pull(pin),
                        if mode == 3 { Pull::None } else { Pull::Up }
                    );
                }
            }
            assert_eq!(gpio, snapshot);
        }
        put(&mut gpio, MODER, 0);
        assert_eq!(gpio.peek(IDR, word()), Ok(0xffff));
        gpio.reset(100);
        assert_eq!(gpio, fresh());
    }

    #[test]
    fn open_drain_release_is_sampled_from_net_not_output_latch() {
        use crate::fabric::digital::resolve;
        let mut gpio = fresh();
        put(&mut gpio, OTYPER, u32::MAX);
        assert_eq!(gpio.read(OTYPER, word()), Ok(u32::MAX));
        for mode in [1, 2] {
            put(&mut gpio, MODER, mode);
            for (pull_bits, pull, released) in [
                (0, Pull::None, Level::Floating),
                (1, Pull::Up, Level::High),
                (2, Pull::Down, Level::Low),
            ] {
                put(&mut gpio, PUPDR, pull_bits);
                assert_eq!(gpio.pull(0), pull);
                put(&mut gpio, ODR, 1);
                assert_eq!(gpio.drive(0, Drive::High), Drive::HighZ);
                let level = resolve(&[gpio.drive(0, Drive::High)], &[gpio.pull(0)]);
                assert_eq!(level, released);
                gpio.sample(0, level);
                assert_eq!(gpio.read(IDR, word()), Ok(u32::from(level == Level::High)));
                put(&mut gpio, ODR, 0);
                let low = gpio.drive(0, Drive::Low);
                assert_eq!(low, Drive::Low);
                gpio.sample(0, resolve(&[low], &[gpio.pull(0)]));
                assert_eq!(gpio.read(IDR, word()), Ok(0));
                assert_eq!(
                    gpio.drive(0, Drive::HighZ),
                    if mode == 2 { Drive::HighZ } else { Drive::Low }
                );
            }
        }
    }

    #[test]
    fn register_modes_choose_odr_or_alternate_drives() {
        let mut gpio = fresh();
        put(&mut gpio, MODER, 0xe4e4_e4e4);
        put(&mut gpio, ODR, 0xffff_aaaa);
        put(&mut gpio, OSPEEDR, 0x1b1b_1b1b);
        put(&mut gpio, AFRL, 0x7654_3210);
        put(&mut gpio, AFRH, 0xfedc_ba98);
        assert_eq!(gpio.peek(ODR, word()), Ok(0xaaaa));
        assert_eq!(gpio.peek(OSPEEDR, word()), Ok(0x1b1b_1b1b));
        for pin in 0..16 {
            assert_eq!(gpio.mode(pin), pin % 4);
            assert_eq!(gpio.alternate(pin), pin);
            for af_drive in [Drive::HighZ, Drive::Low, Drive::High] {
                let expected = match pin % 4 {
                    0 | 3 => Drive::HighZ,
                    1 => Drive::High,
                    2 => af_drive,
                    _ => unreachable!(),
                };
                assert_eq!(gpio.drive(pin, af_drive), expected);
            }
        }
        put(&mut gpio, ODR, 0);
        assert_eq!(gpio.drive(1, Drive::High), Drive::Low);
        gpio.reset(1000);
        assert_eq!(gpio, fresh());
    }

    #[test]
    fn reset_images_come_from_parameters_without_chip_names() {
        for (port, moder_reset, pupdr_reset, speed_reset) in [
            (0, 0xa800_0000, 0x6400_0000, 0x0c00_0000),
            (1, 0x0000_0280, 0x0000_0100, 0x0000_00c0),
            (7, 0x1234_5678, 0x5555_5555, 0x8765_4321),
        ] {
            let params = GpioParams {
                port,
                moder_reset,
                pupdr_reset,
                speed_reset,
                has_brr: false,
            };
            let mut gpio = Gpio::new(params);
            for (offset, expected) in [
                (MODER, moder_reset),
                (PUPDR, pupdr_reset),
                (OSPEEDR, speed_reset),
                (OTYPER, 0),
                (ODR, 0),
                (BSRR, 0),
                (LCKR, 0),
                (AFRL, 0),
                (AFRH, 0),
                (IDR, 0),
            ] {
                assert_eq!(gpio.read(offset, word()), Ok(expected));
                assert_eq!(gpio.peek(offset, word()), Ok(expected));
            }
            gpio.reset(900);
            assert_eq!(gpio, Gpio::new(params));
        }
    }
}
