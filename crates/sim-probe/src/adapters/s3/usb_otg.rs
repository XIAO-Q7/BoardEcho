use super::{cursor, word, RamMachine, UsbOtgDeviceAction as A, V};
pub(super) fn request(m: &mut RamMachine, op: &str, p: &V) -> Result<V, String> {
    let keys = |extra: &[&str]| {
        if p.as_object().is_some_and(|o| {
            o.keys()
                .all(|k| k == "generation" || extra.contains(&k.as_str()))
        }) {
            Ok(())
        } else {
            Err("unknown USB OTG field")
        }
    };
    if op == "observe.usb_otg" {
        keys(&[])?;
        let mut state = m.usb_otg_state();
        if let V::Object(o) = &mut state {
            o.insert("cursor".into(), cursor(m.cursor()));
        }
        return Ok(state);
    }
    let a = match p.get("action").and_then(V::as_str) {
        Some("attach") => {
            keys(&["action", "profile"])?;
            if p.get("profile").and_then(V::as_str) != Some("fs-loop-v1") {
                return Err("invalid USB OTG profile".into());
            }
            A::Attach
        }
        Some("detach") => {
            keys(&["action"])?;
            A::Detach
        }
        Some("stall") => {
            keys(&["action", "endpoint"])?;
            A::Stall(
                word(p, "endpoint")?
                    .try_into()
                    .map_err(|_| "invalid endpoint")?,
            )
        }
        Some("interrupt_in") => {
            keys(&["action", "bytes"])?;
            let b = p
                .get("bytes")
                .and_then(V::as_array)
                .filter(|b| (1..=16).contains(&b.len()))
                .ok_or("invalid USB OTG interrupt report")?;
            A::InterruptIn(
                b.iter()
                    .map(|v| {
                        v.as_u64()
                            .and_then(|b| b.try_into().ok())
                            .ok_or("invalid report byte")
                    })
                    .collect::<Result<_, _>>()?,
            )
        }
        _ => return Err("invalid USB OTG device action".into()),
    };
    m.usb_otg_device(a)?;
    Ok(cursor(m.cursor()))
}
