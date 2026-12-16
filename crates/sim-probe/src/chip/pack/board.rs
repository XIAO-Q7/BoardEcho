use super::*;
pub(super) fn populate(
    doc: &mut syntax::Doc,
    part: &str,
    net: &str,
    reference_board: &mut BoardConfig,
) -> R<()> {
    populate_with_registry(doc, part, net, reference_board, &Default::default())
}
fn populate_with_registry(
    doc: &mut syntax::Doc,
    part: &str,
    net: &str,
    reference_board: &mut BoardConfig,
    registry: &crate::parts::plugin::Registry,
) -> R<()> {
    if doc.get(part).is_some_and(|r| r.len() > 64) || doc.get(net).is_some_and(|r| r.len() > 256) {
        return Err("too many parts or nets".into());
    }
    let mut ids = BTreeSet::new();
    for mut m in doc.remove(part).unwrap_or_default() {
        if let Some(k) = m.remove("type") {
            if m.insert("kind".into(), k).is_some() {
                return Err("duplicate part kind".into());
            }
        }
        if !matches!(m.get("id"),Some(V::String(id)) if !id.is_empty()) {
            return Err("reference part requires id".into());
        }
        // PartSpec also serves legacy text-based fixtures. Recipes require actual
        // TOML booleans and integers and assign pull strength to nets.
        if let Some(params) = m.remove("params") {
            let V::Object(params) = params else {
                return Err("expected inline part params table".into());
            };
            for (key, value) in params {
                if m.insert(key.clone(), value).is_some() {
                    return Err(format!("duplicate part option {key}"));
                }
            }
        }
        if !m
            .get("kind")
            .and_then(V::as_str)
            .is_some_and(|k| registry.contains_key(k))
        {
            for (key, v) in &m {
                let valid = match key.as_str() {
                    "active_low" | "active_high" | "initial" | "ad0" | "serpentine"
                    | "mirror_x" | "mirror_y" | "ips" | "bgr_panel" => v.as_bool().is_some(),
                    "width" | "height" | "count" | "cols" | "col_offset" | "row_offset"
                    | "phy_addr" | "bounce_ns" => v.as_u64().is_some(),
                    "id" | "kind" | "color" | "color_order" | "link" => v.as_str().is_some(),
                    _ => false,
                };
                if !valid {
                    return Err(format!("invalid part option {key}"));
                }
            }
        }
        let p = PartSpec::from_json_with_registry(&V::Object(m), registry)?.part;
        if !ids.insert(p.name.clone()) {
            return Err(format!("duplicate part {}", p.name));
        }
        reference_board.parts.retain(|b| b.name != p.name);
        reference_board.parts.push(p)
    }
    let mut new_nets = Vec::new();
    for mut m in doc.remove(net).unwrap_or_default() {
        let pins = strings(&mut m, "pins")?;
        let pull = match m.remove("pull") {
            None => Pull::None,
            Some(v) => match v.as_str() {
                Some("none") => Pull::None,
                Some("up") => Pull::Up,
                Some("down") => Pull::Down,
                _ => return Err("invalid net pull".into()),
            },
        };
        finish(m)?;
        reference_board
            .nets
            .retain(|net| !net.pins.iter().any(|p| pins.contains(p)));
        new_nets.push(NetConfig { pins, pull })
    }
    reference_board.nets.extend(new_nets);
    Ok(())
}
/// Validate electrical endpoints independently of the STM32 peripheral fabric.
pub fn validate(board: &BoardConfig, pads: &BTreeSet<String>) -> R<()> {
    let mut ids = BTreeSet::new();
    let mut ends = BTreeSet::new();
    for p in &board.parts {
        if p.name == "mcu"
            || p.name.is_empty()
            || !p
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || p.name == "gpio"
            || pads.iter().any(|pad| owner(pad) == p.name)
            || !ids.insert(&p.name)
        {
            return Err(format!("duplicate or reserved part {}", p.name));
        }
        for (i, pin) in p.model.pins().iter().enumerate() {
            if matches!(&p.model,crate::parts::PartModel::External(c) if c.plugin.meta.ports[i].kind!=1)
            {
                continue;
            }
            ends.insert(format!("{}.{}", p.name, pin.name));
        }
    }
    let mut used = BTreeSet::new();
    for net in &board.nets {
        if net.pins.len() < 2 || net.pins.iter().filter(|pin| pads.contains(*pin)).count() > 1 {
            return Err("net needs two endpoints and at most one MCU pin".into());
        }
        for pin in &net.pins {
            if !pads.contains(pin) && !ends.contains(pin) {
                return Err(format!("unknown or unavailable pin {pin}"));
            }
            if !used.insert(pin) {
                return Err(format!("pin {pin} connected more than once"));
            }
        }
    }
    Ok(())
}
#[derive(Clone, Debug)]
pub struct BoardPack {
    pub id: String,
    pub name: String,
    pub chip: String,
    pub board: BoardConfig,
    pub recipe_sha256: String,
}
impl BoardPack {
    pub fn from_toml_str<'a>(
        src: &str,
        resolve: impl FnOnce(&str) -> Option<&'a ChipPack>,
    ) -> R<Self> {
        Self::from_toml_with_registry(src, resolve, &Default::default())
    }
    pub fn from_toml_with_registry<'a>(
        src: &str,
        resolve: impl FnOnce(&str) -> Option<&'a ChipPack>,
        registry: &crate::parts::plugin::Registry,
    ) -> R<Self> {
        if src.len() > MAX_DOCUMENT {
            return Err("board pack exceeds 256 KiB".into());
        }
        let src = src.replace("\r\n", "\n");
        let mut doc = syntax::parse(&src)?;
        let mut root = row(&mut doc, "");
        if string(&mut root, "schema")? != "tb-board/1" {
            return Err("expected schema tb-board/1".into());
        }
        finish(root)?;
        let mut m = row(&mut doc, "board");
        let id = string(&mut m, "id")?;
        if !valid_slug(&id) {
            return Err("invalid board.id".into());
        }
        let name = string(&mut m, "name")?;
        let chip = string(&mut m, "chip")?;
        finish(m)?;
        let mut board = BoardConfig::default();
        populate_with_registry(&mut doc, "part", "net", &mut board, registry)?;
        reject_tables(&doc)?;
        let config = match (resolve(&chip), chip.as_str()) {
            (Some(ChipPack::Esp32S3(p)), _) => {
                p.validate_board(&board)?;
                None
            }
            (Some(ChipPack::Stm32(p)), _) => Some(p.chip_config.clone()),
            (_, "esp32s3") => {
                validate(
                    &board,
                    &Esp32S3Pack::pads(&Esp32S3Pack::default_gpios(Default::default())),
                )?;
                None
            }
            (_, "stm32f429zi") => Some(Stm32::Stm32f429zi.peripherals()),
            (_, "stm32u585ci") => Some(Stm32::Stm32u585ci.peripherals()),
            _ => return Err(format!("unknown board chip {chip}")),
        };
        if let Some(cfg) = config {
            let pads = cfg
                .instances
                .iter()
                .filter(|i| matches!(i.model, M::Gpio(_)))
                .flat_map(|i| (0..16).map(move |n| format!("{}.{n}", i.name)))
                .collect();
            validate(&board, &pads)?;
            board.validate_wiring(cfg).map_err(|e| e.to_string())?;
        }
        Ok(Self {
            id,
            name,
            chip,
            board,
            recipe_sha256: sha256_hex(src.as_bytes()),
        })
    }
}
