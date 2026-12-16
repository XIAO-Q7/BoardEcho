use super::*;
use crate::chip::esp32s3::{valid_nor_size, ExecutionMode, NorProfile, PsramProfile};
#[derive(Clone, Debug)]
pub struct Esp32S3Pack {
    pub identity: Identity,
    pub flash_size: usize,
    pub flash_profile: NorProfile,
    pub psram_profile: PsramProfile,
    pub openeth: bool,
    pub openeth_mac: Option<String>,
    pub execution_mode: Option<ExecutionMode>,
    pub exposed_gpios: BTreeSet<u8>,
    pub reference_board: BoardConfig,
}
pub fn parse_mac(s: &str) -> R<[u8; 6]> {
    let mut mac = [0; 6];
    let mut words = s.split(':');
    for b in &mut mac {
        let v = words
            .next()
            .filter(|v| v.len() == 2 && v.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or("invalid openeth_mac")?;
        *b = u8::from_str_radix(v, 16).map_err(|_| "invalid openeth_mac")?
    }
    if words.next().is_some() {
        return Err("invalid openeth_mac".into());
    }
    Ok(mac)
}
impl Esp32S3Pack {
    pub fn default_gpios(p: PsramProfile) -> BTreeSet<u8> {
        (0..=21)
            .chain((if p.is_octal() { 38 } else { 33 })..=48)
            .collect()
    }
    pub fn pads(g: &BTreeSet<u8>) -> BTreeSet<String> {
        g.iter().map(|n| format!("gpio.{n}")).collect()
    }
    pub fn validate_board(&self, b: &BoardConfig) -> R<()> {
        board::validate(b, &Self::pads(&self.exposed_gpios))
    }
    pub fn pad_flash(&self, mut image: Vec<u8>) -> R<Vec<u8>> {
        if image.is_empty() || image.len() > self.flash_size {
            return Err(format!(
                "{} flash image is {} bytes; expected 1..={} bytes",
                self.id,
                image.len(),
                self.flash_size
            ));
        }
        image.resize(self.flash_size, 0xff);
        Ok(image)
    }
    pub(super) fn parse(identity: Identity, mut doc: syntax::Doc) -> R<Self> {
        let mut m = row(&mut doc, "memory");
        let flash_size = num(&mut m, "flash_size", 4 << 20)?;
        if !valid_nor_size(flash_size) {
            return Err("flash_size must be 2, 4, 8 or 16 MiB".into());
        }
        if num(&mut m, "ram_size", 524288u64)? != 524288 {
            return Err("ESP32-S3 internal SRAM is fixed at 512 KiB; configure external RAM via psram_profile".into());
        }
        let flash_profile = m
            .remove("flash_profile")
            .map(|v| {
                v.as_str()
                    .and_then(NorProfile::parse)
                    .ok_or("invalid flash_profile")
            })
            .transpose()?
            .unwrap_or(NorProfile::Ro);
        let psram_profile = m
            .remove("psram_profile")
            .map(|v| {
                v.as_str()
                    .and_then(PsramProfile::parse)
                    .ok_or("invalid psram_profile")
            })
            .transpose()?
            .unwrap_or_default();
        finish(m)?;
        let mut m = row(&mut doc, "clock");
        if num(&mut m, "xtal_hz", 40_000_000u32)? != 40_000_000 {
            return Err("xtal_hz must be 40000000".into());
        }
        finish(m)?;
        let mut m = row(&mut doc, "esp32s3");
        let openeth = flag(&mut m, "openeth", false)?;
        let openeth_mac = m
            .remove("openeth_mac")
            .map(|v| -> R<String> {
                if !openeth {
                    return Err("openeth_mac requires openeth".into());
                }
                let s = v.as_str().ok_or("invalid openeth_mac")?;
                parse_mac(s)?;
                Ok(s.to_ascii_lowercase())
            })
            .transpose()?;
        let execution_mode = m
            .remove("execution_mode")
            .map(|v| {
                v.as_str()
                    .and_then(ExecutionMode::parse)
                    .ok_or("invalid execution_mode")
            })
            .transpose()?;
        let allowed = Self::default_gpios(psram_profile);
        let exposed_gpios = if let Some(v) = m.remove("exposed_gpios") {
            let mut pins = BTreeSet::new();
            for v in v.as_array().ok_or("expected exposed_gpios array")? {
                let n = number(v, "GPIO")?;
                if !allowed.contains(&n) || !pins.insert(n) {
                    return Err(format!("invalid, duplicate or SPI-reserved GPIO{n}"));
                }
            }
            pins
        } else {
            allowed
        };
        finish(m)?;
        let mut reference_board = BoardConfig::default();
        finish(row(&mut doc, "reference_board"))?;
        board::populate(
            &mut doc,
            "reference_board.part",
            "reference_board.net",
            &mut reference_board,
        )?;
        reject_tables(&doc)?;
        let p = Self {
            identity,
            flash_size,
            flash_profile,
            psram_profile,
            openeth,
            openeth_mac,
            execution_mode,
            exposed_gpios,
            reference_board,
        };
        p.validate_board(&p.reference_board)?;
        Ok(p)
    }
}
