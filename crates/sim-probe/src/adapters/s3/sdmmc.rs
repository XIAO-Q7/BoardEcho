use super::{cursor, word, CardAction, RamMachine, SdProfile, V};
pub(super) fn wiring(p: &V) -> Result<bool, String> {
    match p.get("sdmmc_wiring") {
        None => Ok(false),
        Some(v) if v.as_str() == Some("p17-slot1-v1") => Ok(true),
        _ => Err("unknown SD socket wiring".into()),
    }
}
pub(super) fn request(m: &mut RamMachine, op: &str, p: &V) -> Result<V, String> {
    let s = word(p, "slot")? as usize;
    if s >= 2 {
        return Err("invalid SD slot".into());
    }
    let keys = |extra: &[&str]| {
        if p.as_object().is_some_and(|o| {
            o.keys()
                .all(|k| matches!(k.as_str(), "generation" | "slot") || extra.contains(&k.as_str()))
        }) {
            Ok(())
        } else {
            Err("unknown SD field")
        }
    };
    let flag = |k: &str| p.get(k).and_then(V::as_bool).ok_or("expected SD boolean");
    if op == "observe.sdmmc" {
        keys(&["sector"])?;
        let mut result =
            m.sdmmc_state(s, p.get("sector").map(|_| word(p, "sector")).transpose()?)?;
        if let V::Object(o) = &mut result {
            o.insert("cursor".into(), cursor(m.cursor()));
        }
        return Ok(result);
    }
    let a = match p.get("action").and_then(V::as_str) {
        Some("attach") => {
            keys(&["action", "profile", "capacity_mib", "write_protected"])?;
            CardAction::Attach {
                profile: match p.get("profile").and_then(V::as_str) {
                    Some("sdhc") => SdProfile::Sdhc,
                    Some("sdsc") => SdProfile::Sdsc,
                    _ => return Err("invalid SD profile".into()),
                },
                capacity_mib: word(p, "capacity_mib")?,
                write_protected: flag("write_protected")?,
            }
        }
        Some("detach") => {
            keys(&["action"])?;
            CardAction::Detach
        }
        Some("write_protect") => {
            keys(&["action", "enabled"])?;
            CardAction::SetWriteProtect(flag("enabled")?)
        }
        _ => return Err("invalid SD action".into()),
    };
    m.sdmmc_card(s, a)?;
    Ok(cursor(m.cursor()))
}
