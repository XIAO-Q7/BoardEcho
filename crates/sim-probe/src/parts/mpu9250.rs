//! MPU-9250 I2C 6-axis IMU register model (`WHO_AM_I`, `PWR_MGMT_1`,
//! `GYRO_CONFIG`, `ACCEL_CONFIG`, and `ACCEL/TEMP/GYRO` 14-byte burst output).
//! SDA is only driven low, and only changes drive on falling SCL edges.
use super::{PartValue, PinDef, PinDirection};
use crate::fabric::digital::{Drive, Level};
use std::collections::BTreeMap;

pub(super) const PINS: &[PinDef] = &[
    PinDef {
        name: std::borrow::Cow::Borrowed("SDA"),
        direction: PinDirection::Bidirectional,
    },
    PinDef {
        name: std::borrow::Cow::Borrowed("SCL"),
        direction: PinDirection::Input,
    },
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Idle,
    Address,
    Pointer,
    Write,
    Read,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Mpu9250 {
    address: u8,
    pub pointer: u8,
    power: u8,
    gyro_config: u8,
    accel_config: u8,
    /// Total acceleration in milli-g along sensor body axes `[x, y, z]`.
    accel_mg: [i32; 3],
    /// Angular rate in milli-deg/s along sensor body axes `[x, y, z]`.
    gyro_mdps: [i32; 3],
    /// Die temperature in centi-deg C (default 25.00 C).
    temp_cdeg: i32,
    phase: Phase,
    lines: [Level; 2],
    bits: u8,
    byte: u8,
    ack: bool,
    drive: Drive,
}
impl Mpu9250 {
    pub fn new(ad0: bool) -> Self {
        Self {
            address: 0x68 | u8::from(ad0),
            pointer: 0,
            power: 1,
            gyro_config: 0,
            accel_config: 0,
            accel_mg: [0, 0, 1000],
            gyro_mdps: [0, 0, 0],
            temp_cdeg: 2500,
            phase: Phase::Idle,
            lines: [Level::Floating; 2],
            bits: 0,
            byte: 0,
            ack: false,
            drive: Drive::HighZ,
        }
    }
    fn accel_fs_g(&self) -> u32 {
        match (self.accel_config >> 3) & 3 {
            0 => 2,
            1 => 4,
            2 => 8,
            _ => 16,
        }
    }
    fn gyro_fs_dps(&self) -> u32 {
        match (self.gyro_config >> 3) & 3 {
            0 => 250,
            1 => 500,
            2 => 1000,
            _ => 2000,
        }
    }
    fn scale_accel(&self, mg: i32) -> i16 {
        if self.power & 0x40 != 0 {
            return 0;
        }
        let lsb_per_g: i64 = match (self.accel_config >> 3) & 3 {
            0 => 16384,
            1 => 8192,
            2 => 4096,
            _ => 2048,
        };
        let raw = (i64::from(mg) * lsb_per_g) / 1000;
        raw.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
    }
    fn scale_gyro(&self, mdps: i32) -> i16 {
        if self.power & 0x40 != 0 {
            return 0;
        }
        // Standard MPU-9250 sensitivity: 131.0, 65.5, 32.8, 16.4 LSB / (deg/s).
        let lsb_x10_per_dps: i64 = match (self.gyro_config >> 3) & 3 {
            0 => 1310,
            1 => 655,
            2 => 328,
            _ => 164,
        };
        let raw = (i64::from(mdps) * lsb_x10_per_dps) / 10_000;
        raw.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
    }
    fn scale_temp(&self) -> i16 {
        if self.power & 0x40 != 0 {
            return 0;
        }
        // TEMP_degC = (TEMP_OUT / 333.87) + 21.0
        let raw = (i64::from(self.temp_cdeg - 2100) * 33387) / 10_000;
        raw.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
    }
    fn word_byte(word: i16, low: bool) -> u8 {
        let bytes = word.to_be_bytes();
        bytes[usize::from(low)]
    }
    pub fn register(&self, reg: u8) -> Option<u8> {
        match reg {
            0x1b => Some(self.gyro_config),
            0x1c => Some(self.accel_config),
            0x3b..=0x40 => {
                let axis = usize::from((reg - 0x3b) / 2);
                Some(Self::word_byte(
                    self.scale_accel(self.accel_mg[axis]),
                    (reg - 0x3b) % 2 == 1,
                ))
            }
            0x41 | 0x42 => Some(Self::word_byte(self.scale_temp(), reg == 0x42)),
            0x43..=0x48 => {
                let axis = usize::from((reg - 0x43) / 2);
                Some(Self::word_byte(
                    self.scale_gyro(self.gyro_mdps[axis]),
                    (reg - 0x43) % 2 == 1,
                ))
            }
            0x75 => Some(0x71),
            0x6b => Some(self.power),
            _ => None,
        }
    }
    fn scalar_to_f64(value: &PartValue) -> Option<f64> {
        match value {
            PartValue::Int(v) => Some(*v as f64),
            PartValue::Signed(v) => Some(*v as f64),
            PartValue::Number(bits) => {
                let f = f64::from_bits(*bits);
                f.is_finite().then_some(f)
            }
            PartValue::Text(s) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()),
            PartValue::Bool(_) => None,
        }
    }
    pub fn set_input(&mut self, key: &str, value: &PartValue) -> Result<(), &'static str> {
        if key == "imu" {
            let PartValue::Text(spec) = value else {
                return Err("imu expects 'ax_mg,ay_mg,az_mg,gx_mdps,gy_mdps,gz_mdps'");
            };
            let mut vals = [0i32; 6];
            let mut count = 0usize;
            for part in spec.split(',') {
                if count >= 6 {
                    return Err("imu expects 6 comma-separated integers");
                }
                vals[count] = part
                    .trim()
                    .parse::<i32>()
                    .map_err(|_| "invalid integer in imu payload")?;
                count += 1;
            }
            if count != 6 {
                return Err("imu expects 6 comma-separated integers");
            }
            self.accel_mg = [
                vals[0].clamp(-16_000, 16_000),
                vals[1].clamp(-16_000, 16_000),
                vals[2].clamp(-16_000, 16_000),
            ];
            self.gyro_mdps = [
                vals[3].clamp(-2_000_000, 2_000_000),
                vals[4].clamp(-2_000_000, 2_000_000),
                vals[5].clamp(-2_000_000, 2_000_000),
            ];
            return Ok(());
        }
        let n = Self::scalar_to_f64(value).ok_or("expected numeric IMU input")?;
        let clamp_mg = |v: f64| (v.round() as i32).clamp(-16_000, 16_000);
        let clamp_mdps = |v: f64| (v.round() as i32).clamp(-2_000_000, 2_000_000);
        match key {
            "ax_mg" => self.accel_mg[0] = clamp_mg(n),
            "ay_mg" => self.accel_mg[1] = clamp_mg(n),
            "az_mg" => self.accel_mg[2] = clamp_mg(n),
            "ax" => self.accel_mg[0] = clamp_mg(n * 1000.0),
            "ay" => self.accel_mg[1] = clamp_mg(n * 1000.0),
            "az" => self.accel_mg[2] = clamp_mg(n * 1000.0),
            "gx_mdps" => self.gyro_mdps[0] = clamp_mdps(n),
            "gy_mdps" => self.gyro_mdps[1] = clamp_mdps(n),
            "gz_mdps" => self.gyro_mdps[2] = clamp_mdps(n),
            "gx" => self.gyro_mdps[0] = clamp_mdps(n * 1000.0),
            "gy" => self.gyro_mdps[1] = clamp_mdps(n * 1000.0),
            "gz" => self.gyro_mdps[2] = clamp_mdps(n * 1000.0),
            "temp_c" => self.temp_cdeg = ((n * 100.0).round() as i32).clamp(-4000, 12500),
            _ => return Err("unknown mpu9250 input key"),
        }
        Ok(())
    }
    pub fn view(&self) -> BTreeMap<&'static str, PartValue> {
        let signed = |v: i32| {
            if v < 0 {
                PartValue::Signed(i64::from(v))
            } else {
                PartValue::Int(v as u64)
            }
        };
        BTreeMap::from([
            ("pointer", PartValue::Int(self.pointer.into())),
            ("who_am_i", PartValue::Int(0x71)),
            ("pwr_mgmt_1", PartValue::Int(self.power.into())),
            ("ax_mg", signed(self.accel_mg[0])),
            ("ay_mg", signed(self.accel_mg[1])),
            ("az_mg", signed(self.accel_mg[2])),
            ("gx_mdps", signed(self.gyro_mdps[0])),
            ("gy_mdps", signed(self.gyro_mdps[1])),
            ("gz_mdps", signed(self.gyro_mdps[2])),
            ("accel_fs_g", PartValue::Int(self.accel_fs_g().into())),
            ("gyro_fs_dps", PartValue::Int(self.gyro_fs_dps().into())),
        ])
    }
    pub fn drive(&self, port: u8) -> Drive {
        if port == 0 {
            self.drive
        } else {
            Drive::HighZ
        }
    }
    fn finish_byte(&mut self) {
        use Phase::*;
        self.phase = match self.phase {
            Address if self.byte >> 1 != self.address => Idle,
            Address if self.byte & 1 == 0 => Pointer,
            Address => Read,
            Pointer => {
                self.pointer = self.byte;
                Write
            }
            Write => {
                if self.pointer == 0x6b && self.byte & 0x80 != 0 {
                    self.power = 1;
                    self.gyro_config = 0;
                    self.accel_config = 0;
                    self.pointer = 0;
                } else {
                    match self.pointer {
                        0x1b => self.gyro_config = self.byte & 0xfb,
                        0x1c => self.accel_config = self.byte & 0xf8,
                        0x6b => self.power = self.byte & 0x7f,
                        _ => {}
                    }
                    self.pointer = self.pointer.wrapping_add(1);
                }
                Write
            }
            Read => {
                self.pointer = self.pointer.wrapping_add(1);
                if self.ack {
                    Read
                } else {
                    Idle
                }
            }
            Idle => Idle,
        };
        self.byte = 0;
        self.bits = 0;
    }
    pub fn edge(&mut self, port: u8, level: Level) -> bool {
        let Some(line) = self.lines.get_mut(usize::from(port)) else {
            return false;
        };
        let old = std::mem::replace(line, level);
        let before = self.drive;
        if port == 1 && level.as_bool().is_none() {
            self.phase = Phase::Idle;
            self.drive = Drive::HighZ;
        } else if port == 0 && self.lines[1] == Level::High {
            if old == Level::High && level == Level::Low {
                self.phase = Phase::Address;
                self.bits = 0;
                self.byte = 0;
            } else if old == Level::Low && level == Level::High {
                self.phase = Phase::Idle;
            }
        } else if port == 1 && self.phase != Phase::Idle {
            if old == Level::Low && level == Level::High {
                if let Some(bit) = self.lines[0].as_bool() {
                    if self.bits < 8 {
                        self.byte = self.byte << 1 | u8::from(bit);
                    } else {
                        self.ack = !bit;
                    }
                    self.bits += 1;
                } else {
                    self.phase = Phase::Idle;
                    self.drive = Drive::HighZ;
                }
            } else if old == Level::High && level == Level::Low {
                if self.bits == 9 {
                    self.finish_byte();
                }
                let low = if self.bits == 8 {
                    match self.phase {
                        Phase::Address => self.byte >> 1 == self.address,
                        Phase::Pointer | Phase::Write => true,
                        _ => false,
                    }
                } else {
                    self.phase == Phase::Read
                        && self.register(self.pointer).unwrap_or(0) & (0x80 >> self.bits) == 0
                };
                self.drive = if low { Drive::Low } else { Drive::HighZ };
            }
        }
        before != self.drive
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mpu9250_six_axis_registers_and_atomic_input() {
        let mut m = Mpu9250::new(false);
        // Default resting state: +1g on Z => +16384 at +/-2g FS.
        let az = i16::from_be_bytes([m.register(0x3f).unwrap(), m.register(0x40).unwrap()]);
        assert_eq!(az, 16384);
        assert_eq!(m.register(0x75), Some(0x71));

        // Atomic 6-axis update.
        m.set_input(
            "imu",
            &PartValue::Text("-500,250,866,10000,-20000,50000".into()),
        )
        .unwrap();
        let ax = i16::from_be_bytes([m.register(0x3b).unwrap(), m.register(0x3c).unwrap()]);
        let ay = i16::from_be_bytes([m.register(0x3d).unwrap(), m.register(0x3e).unwrap()]);
        let gx = i16::from_be_bytes([m.register(0x43).unwrap(), m.register(0x44).unwrap()]);
        let gy = i16::from_be_bytes([m.register(0x45).unwrap(), m.register(0x46).unwrap()]);
        let gz = i16::from_be_bytes([m.register(0x47).unwrap(), m.register(0x48).unwrap()]);
        assert_eq!(ax, -8192);
        assert_eq!(ay, 4096);
        assert_eq!(gx, 1310);
        assert_eq!(gy, -2620);
        assert_eq!(gz, 6550);
    }
}
