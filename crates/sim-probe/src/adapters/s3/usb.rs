//! Shared native/WASI USB request validator; transport envelopes are removed by the caller.
use super::{cursor, num, number, obj, word, RamMachine, UsbControl, V};

pub(super) fn request(m: &mut RamMachine, method: &str, p: &V) -> Result<V, String> {
    let keys = |allowed: &[&str]| {
        p.as_object()
            .filter(|o| {
                o.keys()
                    .all(|k| k == "generation" || allowed.contains(&k.as_str()))
            })
            .map(|_| ())
            .ok_or_else(|| "invalid USB operation fields".to_string())
    };
    let flag = |k: &str| {
        p.get(k)
            .and_then(V::as_bool)
            .ok_or_else(|| format!("expected boolean: {k}"))
    };
    let byte = |k: &str| u8::try_from(number(p, k)?).map_err(|_| format!("{k} exceeds 8 bits"));
    match method {
        "input.usb_serial_attach" => {
            keys(&["attached", "open"])?;
            let attached = flag("attached")?;
            let open = if p.get("open").is_some() {
                flag("open")?
            } else {
                attached
            };
            m.usb_serial_attach(attached, open)?;
        }
        "input.usb_serial_rx" => {
            keys(&["bytes"])?;
            let bytes = p
                .get("bytes")
                .and_then(V::as_array)
                .filter(|a| a.len() <= 4096)
                .ok_or("expected array of at most 4096 bytes")?;
            let data = bytes
                .iter()
                .map(|b| {
                    b.as_u64()
                        .and_then(|n| u8::try_from(n).ok())
                        .ok_or("invalid USB payload byte")
                })
                .collect::<Result<Vec<_>, _>>()?;
            m.usb_serial_rx(&data)?;
        }
        "input.usb_serial_ctrl" => {
            let ctrl = match p.get("kind").and_then(V::as_str) {
                Some("bus_reset") => {
                    keys(&["kind"])?;
                    UsbControl::BusReset
                }
                Some("lines") => {
                    keys(&["kind", "rts", "dtr"])?;
                    UsbControl::Lines {
                        rts: flag("rts")?,
                        dtr: flag("dtr")?,
                    }
                }
                Some("set_line_coding") => {
                    keys(&["kind", "baud", "stop", "parity", "data_bits"])?;
                    UsbControl::SetLineCoding {
                        baud: word(p, "baud")?,
                        stop: byte("stop")?,
                        parity: byte("parity")?,
                        data_bits: byte("data_bits")?,
                    }
                }
                Some("send_break") => {
                    keys(&["kind", "duration_ms"])?;
                    UsbControl::SendBreak {
                        duration_ms: number(p, "duration_ms")?
                            .try_into()
                            .map_err(|_| "invalid break duration")?,
                    }
                }
                _ => return Err("invalid USB control kind".into()),
            };
            m.usb_serial_ctrl(ctrl)?;
        }
        "observe.usb_serial" => {
            keys(&[])?;
            let s = m.usb_serial_state();
            return Ok(obj([
                ("cursor", cursor(m.cursor())),
                ("attached", V::Bool(s.attached)),
                ("open", V::Bool(s.open)),
                ("effective_link", V::Bool(s.effective_link)),
                ("apb_link_gaps", num(s.apb_link_gaps.into())),
                ("tx_pending", V::Bool(s.tx_pending)),
                ("rts", V::Bool(s.rts)),
                ("dtr", V::Bool(s.dtr)),
                ("download", V::Bool(s.download)),
                ("frame", num(s.frame.into())),
                ("pending_packets", num(s.pending_packets as u64)),
                ("first", num(s.first)),
                ("end", num(s.end)),
                (
                    "get_line_coding",
                    obj([
                        ("baud", num(9600)),
                        ("stop", num(0)),
                        ("parity", num(0)),
                        ("data_bits", num(8)),
                    ]),
                ),
            ]));
        }
        "observe.usb_serial_tx" => {
            keys(&["from", "limit"])?;
            let limit = if p.get("limit").is_some() {
                word(p, "limit")?
            } else {
                64
            };
            let page = m.usb_serial_tx(number(p, "from")?, limit as usize)?;
            return Ok(obj([
                ("first", num(page.first)),
                ("next", num(page.next)),
                ("end", num(page.end)),
                (
                    "packets",
                    V::Array(
                        page.packets
                            .into_iter()
                            .map(|p| {
                                obj([
                                    ("index", num(p.index)),
                                    ("quanta", num(p.quanta)),
                                    ("frame", num(p.frame.into())),
                                    (
                                        "bytes",
                                        V::Array(
                                            p.bytes.into_iter().map(|b| num(b.into())).collect(),
                                        ),
                                    ),
                                ])
                            })
                            .collect(),
                    ),
                ),
            ]));
        }
        _ => return Err(format!("unsupported S3 operation {method}")),
    }
    Ok(cursor(m.cursor()))
}
