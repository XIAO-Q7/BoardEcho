//! Portable physical storage, not a snapshot or an input tape. All validation
//! precedes publication of the new machine. No guest access advances a clock.
use super::{array, base64, n, obj, s, string, Kernel, Result, SessionState, V};
use sim_probe::adapters::json::{encode_base64, sha256_hex};
use std::rc::Rc;

const PAGE: usize = 4096;
const FORMAT: &str = "twinbench.flash";

fn export(identity: V, factory: &[u8], bytes: &[u8]) -> V {
    let pages = bytes
        .chunks(PAGE)
        .zip(factory.chunks(PAGE))
        .enumerate()
        .filter(|(_, (new, old))| new != old)
        .map(|(i, (new, _))| {
            obj([
                ("offset", n((i * PAGE) as u64)),
                ("data", s(encode_base64(new))),
            ])
        });
    obj([
        ("format", s(FORMAT)),
        ("version", n(1)),
        ("identity", identity),
        ("sha256", s(sha256_hex(bytes))),
        ("pages", array(pages)),
    ])
}

fn restore(doc: &V, identity: &V, factory: &[u8]) -> Result<Vec<u8>> {
    if string(doc, "format")? != FORMAT || doc.get("version").and_then(V::as_u64) != Some(1) {
        return Err("Expected BoardEcho Flash v1".into());
    }
    if doc.get("identity") != Some(identity) {
        return Err("Flash identity mismatch: use the original target, firmware and media".into());
    }
    let pages = doc
        .get("pages")
        .and_then(V::as_array)
        .ok_or("Missing Flash pages")?;
    if pages.len() > factory.len().div_ceil(PAGE) {
        return Err("Too many Flash pages".into());
    }
    let mut bytes = factory.to_vec();
    let mut next = 0;
    for p in pages {
        let off = usize::try_from(
            p.get("offset")
                .and_then(V::as_u64)
                .ok_or("Missing page offset")?,
        )?;
        if off < next || off >= bytes.len() || off % PAGE != 0 {
            return Err("Invalid, duplicate or unordered Flash page".into());
        }
        next = (off + PAGE).min(bytes.len());
        let text = string(p, "data")?;
        if text.len() != (next - off).div_ceil(3) * 4 {
            return Err("Wrong page size".into());
        }
        let data = base64(text)?;
        if data.len() != next - off || data == factory[off..next] {
            return Err("Invalid Flash delta".into());
        }
        bytes[off..next].copy_from_slice(&data);
    }
    if sha256_hex(&bytes) != string(doc, "sha256")? {
        return Err("Flash SHA-256 mismatch".into());
    }
    Ok(bytes)
}

impl Kernel {
    pub(super) fn flash(&mut self, q: &V, fast: sim_probe::AccelerationConfig) -> Result<V> {
        if self.gdb.is_some() || self.canvas_state == SessionState::Running {
            return Err("Pause the board and detach GDB first".into());
        }
        let generation = self.session.generation();
        let pos = self.s3.as_ref().map_or_else(
            || self.session.status().position,
            |a| a.machine().cursor().cycle,
        );
        let action = if string(q, "op")? == "reset" {
            "reset"
        } else {
            if q.get("generation").and_then(V::as_u64) != Some(generation)
                || q.get("position").and_then(V::as_u64) != Some(pos)
            {
                return Err("Stale Flash request: session changed".into());
            }
            string(q, "action")?
        };
        let (factory, mut bytes, identity): (Rc<[u8]>, _, _) = if let Some(active) = &self.s3 {
            let m = active.machine();
            let id = m.identity();
            let (original, live) = m.nor_media()?;
            let pack = self.s3_pack.as_ref();
            let key = obj([
                ("target", s(pack.map_or("esp32s3", |p| p.id.as_str()))),
                ("recipe", pack.map_or(V::Null, |p| s(&p.recipe_sha256))),
                ("rom_sha256", s(id.rom.ok_or("Missing ROM")?)),
                ("profile", s(id.nor_profile.ok_or("Missing NOR")?)),
                ("capacity", n(original.len() as u64)),
                ("firmware_sha256", s(id.flash.ok_or("Missing NOR")?)),
            ]);
            (original, live, key)
        } else {
            let live = self.session.committed_flash()?;
            let original = self.session.program_flash(None)?;
            let cfg = self.session.load_config().ok_or("Load firmware first")?;
            let key = obj([
                ("target", s(self.target_id().ok_or("Missing target")?)),
                (
                    "recipe",
                    self.active_pack
                        .as_ref()
                        .map_or(V::Null, |p| s(&p.recipe_sha256)),
                ),
                ("firmware_sha256", s(sha256_hex(&cfg.image))),
                ("load_addr", cfg.load_addr.map_or(V::Null, n)),
                ("factory_sha256", s(sha256_hex(&original))),
                ("capacity", n(original.len() as u64)),
            ]);
            (original.into(), live, key)
        };
        match action {
            "export" => return Ok(export(identity, &factory, &bytes)),
            "restore" => {
                bytes = restore(
                    q.get("media").ok_or("Missing Flash document")?,
                    &identity,
                    &factory,
                )?
            }
            "factory" => bytes.copy_from_slice(&factory),
            "reflash" if self.s3.is_none() => bytes = self.session.program_flash(Some(bytes))?,
            "erase" => {
                let off = q
                    .get("offset")
                    .and_then(V::as_u64)
                    .ok_or("Missing erase offset")?;
                let map = match &self.s3 {
                    Some(a) => a.machine().flash_map(0x8000)?,
                    None => self.session.flash_map()?,
                };
                let unit = map
                    .units
                    .iter()
                    .find(|u| u64::from(u.offset) == off)
                    .ok_or("Select a physical erase unit")?;
                if unit.protected || (self.s3.is_some() && map.locked) {
                    return Err("Protected Flash unit".into());
                }
                bytes[off as usize..off as usize + unit.size as usize].fill(0xff);
            }
            "reset" => (),
            _ => return Err("Unsupported Flash action".into()),
        }
        if let Some(recipe) = self.s3_boot.clone() {
            return self.boot(&recipe, fast, Some(&bytes));
        }
        self.session
            .restart_with_flash(Some(generation), Some(&bytes))?;
        self.fresh()?;
        self.modified_boot = bytes != &factory[..];
        self.state()
    }
}
