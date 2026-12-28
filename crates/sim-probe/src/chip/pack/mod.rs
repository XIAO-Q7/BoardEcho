//! Runtime chip and carrier board recipes. Parsing never reads the filesystem.
use super::{ChipConfig, ModelConfig as M, Route, Stm32};
use crate::{
    adapters::json::{sha256_hex, JsonValue as V},
    board::{BoardConfig, NetConfig},
    core::{MemoryLayout, RamBank},
    fabric::digital::Pull,
    harness::yaml_config::PartSpec,
};
use std::collections::{BTreeMap, BTreeSet};
mod board;
mod s3;
pub use board::{validate as validate_pins, BoardPack};
pub use s3::{parse_mac, Esp32S3Pack};
use std::sync::Arc;
mod peripherals;
mod syntax;
pub use peripherals::model_kind;
type Map = BTreeMap<String, V>;
type R<T> = Result<T, String>;
pub const MAX_DOCUMENT: usize = 256 * 1024;
#[derive(Clone, Debug)]
pub struct Identity {
    pub id: String,
    pub name: String,
    pub mcu: String,
    pub recipe_sha256: String,
}
#[derive(Clone, Debug)]
pub enum ChipPack {
    Stm32(Arc<Stm32Pack>),
    Esp32S3(Arc<Esp32S3Pack>),
}
impl std::ops::Deref for ChipPack {
    type Target = Identity;
    fn deref(&self) -> &Identity {
        match self {
            Self::Stm32(p) => p,
            Self::Esp32S3(p) => p,
        }
    }
}
impl ChipPack {
    pub fn reference_board(&self) -> &BoardConfig {
        match self {
            Self::Stm32(p) => &p.reference_board,
            Self::Esp32S3(p) => &p.reference_board,
        }
    }
    pub fn extends(&self) -> &str {
        match self {
            Self::Stm32(p) => p.extends.as_str(),
            Self::Esp32S3(_) => "esp32s3",
        }
    }
}
macro_rules! identity {
    ($t:ty) => {
        impl std::ops::Deref for $t {
            type Target = Identity;
            fn deref(&self) -> &Identity {
                &self.identity
            }
        }
    };
}
identity!(Stm32Pack);
identity!(Esp32S3Pack);
#[derive(Clone, Debug)]
pub struct Stm32Pack {
    pub identity: Identity,
    pub extends: Stm32,
    pub memory: MemoryLayout,
    pub extra_ram: Option<RamBank>,
    pub cpuid: u32,
    pub dbgmcu_idcode: u32,
    pub flash_size_kb: u16,
    pub uid: [u32; 3],
    pub boot_alias: Option<u32>,
    pub hse_hz: u32,
    pub chip_config: ChipConfig,
    pub reference_board: BoardConfig,
}
fn string(m: &mut Map, k: &str) -> R<String> {
    match m.remove(k) {
        Some(V::String(s)) if !s.is_empty() => Ok(s),
        _ => Err(format!("expected string {k}")),
    }
}
fn number<T: TryFrom<u64>>(v: &V, k: &str) -> R<T> {
    v.as_u64()
        .and_then(|v| T::try_from(v).ok())
        .ok_or_else(|| format!("invalid {k}"))
}
fn num<T: TryFrom<u64>>(m: &mut Map, k: &str, n: T) -> R<T> {
    m.remove(k)
        .map(|v| number(&v, k))
        .transpose()
        .map(|x| x.unwrap_or(n))
}
fn flag(m: &mut Map, k: &str, b: bool) -> R<bool> {
    m.remove(k)
        .map(|v| v.as_bool().ok_or_else(|| format!("expected boolean {k}")))
        .transpose()
        .map(|x| x.unwrap_or(b))
}
fn strings(m: &mut Map, k: &str) -> R<Vec<String>> {
    let Some(V::Array(a)) = m.remove(k) else {
        return Err(format!("expected array {k}"));
    };
    a.into_iter()
        .map(|v| match v {
            V::String(s) => Ok(s),
            _ => Err(format!("expected string in {k}")),
        })
        .collect()
}
fn finish(m: Map) -> R<()> {
    if let Some(k) = m.keys().next() {
        Err(format!("unknown or conflicting field {k}"))
    } else {
        Ok(())
    }
}
fn row(doc: &mut syntax::Doc, k: &str) -> Map {
    doc.remove(k).and_then(|mut a| a.pop()).unwrap_or_default()
}
fn owner(s: &str) -> &str {
    s.split('.').next().unwrap_or(s)
}
fn prune(c: &mut ChipConfig, b: &mut BoardConfig, removed: &BTreeSet<String>) {
    let keep = |s: &str| !removed.contains(owner(s));
    c.instances.retain(|i| keep(&i.name));
    c.routes.retain(|r| keep(&r.from) && keep(&r.to));
    c.allowed_triggers.retain(|(a, b)| keep(a) && keep(b));
    let d = &mut c.digital;
    macro_rules! retain {($v:expr,$($f:ident),+)=>{$v.retain(|b|$(keep(&b.$f))&&+) };}
    d.gpio_afr.retain(|name, _| keep(name));
    c.connections.window_sizes.retain(|name, _| keep(name));
    retain!(d.af, pin, peripheral);
    retain!(d.spi_af, pin, peripheral);
    retain!(d.i2c_af, pin, peripheral);
    retain!(d.timer_af, pin, peripheral);
    retain!(d.eth_af, pin, peripheral);
    retain!(d.exti, exti, syscfg);
    d.nets.retain(|n| n.iter().all(|p| keep(p)));
    let t = &mut c.connections;
    retain!(t.clocks, rcc, target);
    retain!(t.dma, controller, source);
    retain!(t.analog, adc, pin);
    retain!(t.dac, dac, pin);
    retain!(t.supplies, source, target);
    retain!(t.ti_clocks, rcc, timer);
    retain!(t.rtc, rcc, pwr, rtc);
    retain!(t.can_pairs, master, slave);
    t.rmii
        .retain(|x| keep(&x.eth) && keep(&x.syscfg) && x.rcc.as_deref().is_none_or(keep));
    if t.adc_f4_group
        .as_ref()
        .is_some_and(|x| !keep(&x.common) || !x.adcs.iter().all(|a| keep(a)))
    {
        t.adc_f4_group = None
    }
    // A partially wired inherited part (e.g. an RMII PHY) is not a valid reference fixture.
    let lost: BTreeSet<_> = b
        .nets
        .iter()
        .filter(|n| n.pins.iter().any(|p| !keep(p)))
        .flat_map(|n| n.pins.iter().map(|p| owner(p).to_owned()))
        .filter(|id| b.parts.iter().any(|p| p.name == *id))
        .collect();
    b.parts.retain(|p| !lost.contains(&p.name));
    b.nets
        .retain(|n| n.pins.iter().all(|p| keep(p) && !lost.contains(owner(p))));
}
impl ChipPack {
    /// Read at most the recipe size limit plus one byte, including on growing files.
    pub fn read(path: &std::path::Path) -> R<Self> {
        use std::io::Read;
        let load = || {
            let mut text = String::new();
            std::fs::File::open(path)
                .and_then(|f| f.take(MAX_DOCUMENT as u64 + 1).read_to_string(&mut text))
                .map_err(|e| e.to_string())?;
            Self::from_toml_str(&text)
        };
        load().map_err(|e| format!("{}: {e}", path.display()))
    }
    pub fn from_toml_str(src: &str) -> R<Self> {
        if src.len() > MAX_DOCUMENT {
            return Err("chip pack exceeds 256 KiB".into());
        }
        let normalized = src.replace("\r\n", "\n");
        let mut doc = syntax::parse(&normalized)?;
        if [
            "ip",
            "reference_board.part",
            "reference_board.net",
            "irq",
            "route",
            "connection",
        ]
        .iter()
        .any(|k| {
            doc.get(*k).is_some_and(|r| {
                r.len()
                    > if *k == "reference_board.part" {
                        64
                    } else {
                        256
                    }
            })
        }) {
            return Err("too many entries in chip pack table".into());
        }
        let mut root = row(&mut doc, "");
        if string(&mut root, "schema")? != "tb-chip/1" {
            return Err("expected schema tb-chip/1".into());
        }
        finish(root)?;
        let mut m = row(&mut doc, "chip");
        let id = string(&mut m, "id")?;
        if !valid_slug(&id) || matches!(id.as_str(), "stm32f429zi" | "stm32u585ci" | "esp32s3") {
            return Err("invalid or reserved chip.id".into());
        }
        let base = string(&mut m, "extends")?;
        let identity = Identity {
            id,
            name: string(&mut m, "name")?,
            mcu: string(&mut m, "mcu")?,
            recipe_sha256: sha256_hex(normalized.as_bytes()),
        };
        finish(m)?;
        if base == "esp32s3" {
            return Ok(Self::Esp32S3(Arc::new(Esp32S3Pack::parse(identity, doc)?)));
        }
        let extends = match base.as_str() {
            "stm32f429zi" => Stm32::Stm32f429zi,
            "stm32u585ci" => Stm32::Stm32u585ci,
            _ => return Err("unsupported chip.extends".into()),
        };
        let mut chip_config = extends.peripherals();
        let mut reference_board = extends.reference_board();
        let mut memory = extends.main_memory();
        let mut extra = extends.extra_ram();
        let mut m = row(&mut doc, "memory");
        macro_rules! fields {($m:expr,$obj:expr,$($k:ident),+)=>{$($obj.$k=num($m,stringify!($k),$obj.$k)?;)+}}
        fields!(&mut m, memory, flash_base, flash_size, ram_base, ram_size);
        let extra_ram = if flag(&mut m, "extra_ram", true)? {
            extra.base = num(&mut m, "extra_ram_base", extra.base)?;
            extra.size = num(&mut m, "extra_ram_size", extra.size)?;
            Some(extra)
        } else {
            None
        };
        let boot_alias = match m.remove("boot_alias") {
            None => extends.boot_alias(),
            Some(V::Bool(false)) => None,
            Some(v) => Some(number(&v, "boot_alias")?),
        };
        finish(m)?;
        let mut regions = vec![
            (memory.flash_base, memory.flash_size),
            (memory.ram_base, memory.ram_size),
        ];
        if let Some(b) = extra_ram {
            regions.push((b.base, b.size))
        }
        if let Some(a) = boot_alias {
            regions.push((u64::from(a), memory.flash_size))
        }
        for &(a, n) in &regions {
            if n == 0
                || n > 64 << 20
                || !(a | n).is_multiple_of(4)
                || a.checked_add(n).is_none_or(|e| e > 1 << 32)
            {
                return Err("unaligned, empty or oversized memory window".into());
            }
        }
        let mut m = row(&mut doc, "factory");
        let cpuid = num(&mut m, "cpuid", extends.cpuid())?;
        let dbgmcu_idcode = num(&mut m, "dbgmcu_idcode", extends.dbgmcu_idcode())?;
        let flash_size_kb = num(&mut m, "flash_size_kb", extends.flash_size_kb())?;
        let mut uid = extends.uid();
        if let Some(v) = m.remove("uid") {
            let a = v
                .as_array()
                .filter(|a| a.len() == 3)
                .ok_or("expected three UID words")?;
            for (w, v) in uid.iter_mut().zip(a) {
                *w = number(v, "uid")?
            }
        }
        finish(m)?;
        let mut m = row(&mut doc, "clock");
        let hse_hz = num(&mut m, "hse_hz", extends.hse_hz())?;
        finish(m)?;
        if !(1..=1_000_000_000).contains(&hse_hz) {
            return Err("invalid hse_hz".into());
        }
        let templates = chip_config.instances.clone();
        let mut m = row(&mut doc, "remove");
        if m.contains_key("instances") {
            let mut removed = BTreeSet::new();
            for id in strings(&mut m, "instances")? {
                if !templates.iter().any(|i| i.name == id) || !removed.insert(id.clone()) {
                    return Err(format!("unknown or duplicate removed instance {id}"));
                }
            }
            prune(&mut chip_config, &mut reference_board, &removed)
        }
        finish(m)?;
        for m in doc.remove("ip").unwrap_or_default() {
            peripherals::install(&templates, &mut chip_config, m)?
        }
        for i in &mut chip_config.instances {
            match &mut i.model {
                M::Rcc(p) => p.hse_hz = hse_hz.into(),
                M::System(p)
                    if matches!(
                        p.kind,
                        crate::ip::sysblock::SysKind::DbgmcuF4
                            | crate::ip::sysblock::SysKind::DbgmcuU5
                    ) =>
                {
                    p.idcode = dbgmcu_idcode
                }
                M::FlashH5 { flash_base }
                | M::FlashF4 { flash_base }
                | M::FlashU5 { flash_base } => *flash_base = memory.flash_base as u32,
                _ => (),
            }
        }
        chip_config.connections.dma_flash =
            Some(memory.flash_base..memory.flash_base + memory.flash_size);
        let default = extends.main_memory();
        if memory.ram_base != default.ram_base
            || memory.ram_size != default.ram_size
            || extra_ram != Some(extends.extra_ram())
        {
            // A resized pack supplies an aperture but no bank topology.
            chip_config.connections.dma_ram.clear();
            chip_config
                .connections
                .dma_ram
                .push(memory.ram_base..memory.ram_base + memory.ram_size);
            if let Some(bank) = extra_ram.filter(|x| x.dma) {
                chip_config
                    .connections
                    .dma_ram
                    .push(bank.base..bank.base + bank.size);
            }
        }
        // These are also mapped by the family-specific core constructor.
        regions.extend([(0xe0001000, 0x1000), (0xe000e000, 0x1000)]);
        match extends {
            Stm32::Stm32f429zi => regions.extend([
                (0x1fff0000, 0x8000),
                (0x1fffc000, 16),
                (0x1ffec000, 16),
                (0x42000000, 0x02000000),
            ]),
            Stm32::Stm32u585ci => regions.push((0x0bfa0000, 2048)),
            Stm32::Stm32h563zi => regions.push((0x08fff000, 4096)),
        }
        for i in &chip_config.instances {
            let n = chip_config.window(i);
            if i.base.checked_add(n).is_none_or(|e| e > 1 << 32) {
                return Err("MMIO outside address space".into());
            }
            regions.push((i.base, n))
        }
        regions.sort_unstable();
        if regions.windows(2).any(|p| p[0].0 + p[0].1 > p[1].0) {
            return Err("overlapping address windows".into());
        }
        for mut m in doc.remove("irq").unwrap_or_default() {
            let from = format!(
                "{}.{}",
                string(&mut m, "component")?,
                string(&mut m, "signal")?
            );
            let irq: u8 = number(&m.remove("irq").ok_or("missing irq")?, "irq")?;
            finish(m)?;
            chip_config
                .routes
                .retain(|r| r.from != from || !r.to.starts_with("irq."));
            chip_config.routes.push(Route {
                from,
                to: format!("irq.{irq}"),
            })
        }
        for mut m in doc.remove("route").unwrap_or_default() {
            let from = string(&mut m, "from")?;
            let to = string(&mut m, "to")?;
            finish(m)?;
            if !to.starts_with("irq.") {
                chip_config
                    .allowed_triggers
                    .push((from.clone(), to.clone()))
            }
            chip_config.routes.retain(|r| r.from != from || r.to != to);
            chip_config.routes.push(Route { from, to })
        }
        for mut m in doc.remove("connection").unwrap_or_default() {
            peripherals::connect(&mut chip_config, &mut m)?;
            finish(m)?
        }
        let defined = doc.keys().any(|k| k.starts_with("reference_board"));
        let mut m = row(&mut doc, "reference_board");
        let default_inherit = m
            .get("replace")
            .and_then(V::as_bool)
            .map_or(!defined, |b| !b);
        let inherit = flag(&mut m, "inherit", default_inherit)?;
        let replace = flag(&mut m, "replace", !inherit)?;
        if replace == inherit {
            return Err("replace conflicts with inherit".into());
        }
        if replace {
            reference_board = Default::default()
        }
        finish(m)?;
        board::populate(
            &mut doc,
            "reference_board.part",
            "reference_board.net",
            &mut reference_board,
        )?;
        reject_tables(&doc)?;
        crate::Machine::with_board(chip_config.clone(), reference_board.clone())
            .map_err(|e| e.to_string())?;
        Ok(Self::Stm32(Arc::new(Stm32Pack {
            identity,
            extends,
            memory,
            extra_ram,
            cpuid,
            dbgmcu_idcode,
            flash_size_kb,
            uid,
            boot_alias,
            hse_hz,
            chip_config,
            reference_board,
        })))
    }
}

fn reject_tables(doc: &syntax::Doc) -> R<()> {
    if let Some(k) = doc.keys().next() {
        Err(format!("unexpected table {k}"))
    } else {
        Ok(())
    }
}
impl Stm32Pack {
    pub fn builtin(base: Stm32) -> Self {
        let id = base.as_str();
        Self {
            identity: Identity {
                id: id.into(),
                name: id.into(),
                mcu: id.to_uppercase(),
                recipe_sha256: sha256_hex(id.as_bytes()),
            },
            extends: base,
            memory: base.main_memory(),
            extra_ram: Some(base.extra_ram()),
            cpuid: base.cpuid(),
            dbgmcu_idcode: base.dbgmcu_idcode(),
            flash_size_kb: base.flash_size_kb(),
            uid: base.uid(),
            boot_alias: base.boot_alias(),
            hse_hz: base.hse_hz(),
            chip_config: base.peripherals(),
            reference_board: base.reference_board(),
        }
    }
    fn stm32(p: ChipPack) -> R<Self> {
        match p {
            ChipPack::Stm32(a) => Ok(Arc::unwrap_or_clone(a)),
            _ => Err("expected an STM32 recipe".into()),
        }
    }
    pub fn from_toml_str(src: &str) -> R<Self> {
        Self::stm32(ChipPack::from_toml_str(src)?)
    }
    pub fn read(path: &std::path::Path) -> R<Self> {
        Self::stm32(ChipPack::read(path)?)
    }
}

fn valid_slug(id: &str) -> bool {
    let slug = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    (2..=48).contains(&id.len())
        && slug(id.as_bytes()[0])
        && id.bytes().all(|b| slug(b) || b == b'_' || b == b'-')
}
