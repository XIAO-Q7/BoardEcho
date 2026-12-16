// Read shadows of BLOCK0 and BLOCK1 for the fixed, unprovisioned SPI-boot
// reference board. IDF v5.5 efuse_reg.h; default Espressif QEMU S3 reports
// wafer minor 3 in RD_MAC_SPI_SYS_3[20:18]. No burn controller.
const PUBLIC_EFUSE: [u32; 12] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 3 << 18, 0, 0];
pub(in crate::chip::esp32s3) fn wdt_delay_sel() -> u32 {
    (PUBLIC_EFUSE[2] >> 16) & 3 // RD_REPEAT_DATA1
}
pub(in crate::chip::esp32s3) fn read(keys: Option<&Keys>, off: u64) -> Option<u32> {
    if off & 3 != 0 {
        return None;
    }
    let slots = keys.map(|k| &k.0);
    match off {
        0x30 => Some(slots.map_or(0, |s| {
            s.iter().enumerate().fold(0, |v, (i, k)| {
                v | (u32::from(k.as_ref().is_some_and(|k| k.read_disable)) << i)
            })
        })),
        0x34 | 0x38 => {
            let mut v = PUBLIC_EFUSE[((off - 0x2c) / 4) as usize];
            if let Some(slots) = slots {
                for (i, key) in slots.iter().enumerate() {
                    let bit = 24 + 4 * i;
                    if off == 0x34 + 4 * (bit / 32) as u64 {
                        v |= u32::from(key.as_ref().map_or(0, |k| k.purpose)) << (bit % 32);
                    }
                }
            }
            Some(v)
        }
        0x9c..=0x158 => {
            let pos = (off - 0x9c) as usize;
            Some(
                slots
                    .and_then(|s| s[pos / 32].as_ref())
                    .filter(|k| !k.read_disable)
                    .map_or(0, |k| {
                        u32::from_le_bytes(k.key[pos % 32..][..4].try_into().unwrap())
                    }),
            )
        }
        0x2c..=0x58 => Some(PUBLIC_EFUSE[((off - 0x2c) / 4) as usize]),
        0x6c => Some(0), // BLOCK2 ADC calibration version of the unprovisioned board
        0x17c | 0x180 | 0x184 | 0x188 | 0x190 | 0x1c0 | 0x1c4 => Some(0), // no coding errors in frozen shadows
        _ => None,
    }
}

/// Immutable load-time input. Intentionally has no Debug or serialization implementation.
#[derive(Clone, PartialEq, Eq)]
pub struct EfuseKey {
    pub slot: u8,
    pub purpose: u8,
    pub read_disable: bool,
    pub key: [u8; 32],
}
impl Drop for EfuseKey {
    fn drop(&mut self) {
        self.key.fill(0);
        std::hint::black_box(&mut self.key);
    }
}
#[derive(Default, PartialEq, Eq)]
pub(in crate::chip::esp32s3) struct Keys([Option<EfuseKey>; 6]);
impl Keys {
    pub(in crate::chip::esp32s3) fn get(&self, slot: u8) -> Option<&EfuseKey> {
        self.0.get(slot as usize)?.as_ref()
    }
}
impl crate::chip::esp32s3::RamMachine {
    pub fn with_efuse_keys(self, entries: Vec<EfuseKey>) -> Result<Self, String> {
        if self.cursor().cycle != 0
            || self.cursor().sequence != 0
            || self.devices.borrow().keys.is_some()
        {
            return Err("eFuse provisioning requires a fresh machine".into());
        }
        self.devices.borrow_mut().provision_efuse(entries)?;
        Ok(self)
    }
}
impl crate::chip::esp32s3::devices::Devices {
    fn provision_efuse(&mut self, entries: Vec<EfuseKey>) -> Result<(), String> {
        let mut keys = Keys::default();
        for entry in entries {
            let slot = entry.slot as usize;
            if slot >= 6 || entry.purpose > 11 || keys.0[slot].is_some() {
                return Err("invalid eFuse key slot or purpose".into());
            }
            keys.0[slot] = Some(entry);
        }
        if keys.0.iter().any(Option::is_some) {
            self.keys = Some(std::rc::Rc::new(keys));
        }
        Ok(())
    }
}
