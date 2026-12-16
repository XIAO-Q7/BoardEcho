//! Architecture dispatch at the native media boundary. ARM callers can keep
//! using Session and LoadConfig directly. No S3 load enters an ARM loader.
use crate::{
    chip::{
        esp32s3::{valid_nor_size, ExecutionMode, NorProfile, PsramProfile, RamMachine},
        Target,
    },
    harness::TargetPreset,
    session::{LoadConfig, Session},
};
use std::path::Path;
pub const REV0_ROM_SHA256: &str =
    "b5c7090cc22efce51c1323cef31ca96fcd673a5b1d1b1017e219d393f2659913";

pub enum BootImage<'a> {
    CortexM(&'a [u8]),
    RamElf(&'a [u8]),
    FlashBoot { rom: &'a [u8], flash: Vec<u8> },
}
pub enum NativeSession {
    Arm(Box<Session>),
    Esp32s3(Box<RamMachine>),
}
impl NativeSession {
    pub fn load(processors: &Path, target: Target, media: BootImage<'_>) -> Result<Self, String> {
        let machine = match (target, media) {
            (Target::Esp32s3, BootImage::RamElf(elf)) => RamMachine::load(processors, elf)?,
            (Target::Esp32s3, BootImage::FlashBoot { rom, flash }) => {
                Self::flash_machine(processors, rom, flash, NorProfile::Ro, PsramProfile::None)?
            }
            (Target::Stm32f429zi | Target::Stm32u585ci, BootImage::CortexM(bytes)) => {
                let mut session = Session::new(processors.into());
                let preset = if target == Target::Stm32f429zi {
                    TargetPreset::Stm32f429zi
                } else {
                    TargetPreset::Stm32u585ci
                };
                session
                    .load(LoadConfig::new(preset, bytes.to_vec()))
                    .map_err(|e| e.to_string())?;
                return Ok(Self::Arm(Box::new(session)));
            }
            _ => return Err("media and explicit boot mode do not match target".into()),
        };
        Ok(Self::Esp32s3(Box::new(machine)))
    }
    /// Instance-scoped S3 execution policy. The ordinary loader always uses Scalar.
    pub fn load_s3(
        processors: &Path,
        media: BootImage<'_>,
        mode: ExecutionMode,
    ) -> Result<Self, String> {
        let mut session = Self::load(processors, Target::Esp32s3, media)?;
        if let Self::Esp32s3(m) = &mut session {
            m.set_execution_mode(mode);
        }
        Ok(session)
    }
    pub(crate) fn flash_machine(
        processors: &Path,
        rom: &[u8],
        flash: Vec<u8>,
        profile: NorProfile,
        psram: PsramProfile,
    ) -> Result<RamMachine, String> {
        if rom.len() != 384 * 1024 || crate::adapters::json::sha256_hex(rom) != REV0_ROM_SHA256 {
            return Err("flash_boot requires the 384 KiB ESP32-S3 rev0 ROM".into());
        }
        if !valid_nor_size(flash.len()) {
            return Err("flash_boot requires the complete 2, 4, 8, or 16 MiB NOR".into());
        }
        RamMachine::from_rom_media(processors, rom, flash, profile, psram)
    }
    pub fn reload(
        &mut self,
        processors: &Path,
        target: Target,
        media: BootImage<'_>,
    ) -> Result<(), String> {
        *self = Self::load(processors, target, media)?;
        Ok(())
    }
}
