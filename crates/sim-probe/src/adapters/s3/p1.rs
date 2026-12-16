//! Shared worker/reactor board contract. Null disconnects an endpoint; the
//! carrier pull-ups stay fitted. There are no operations to write part state.
use super::*;
use crate::parts::Part;

pub(super) enum Wiring {
    P1(P1Wiring),
    P7(P7Wiring),
}
pub(super) fn wiring(p: &V) -> Result<Option<Wiring>, String> {
    let board = p
        .get("board")
        .map(|v| v.as_str().ok_or("expected board name"))
        .transpose()?
        .unwrap_or("s3-dev-xtal40");
    if board == "s3-dev-xtal40" && p.get("wiring").is_none() {
        return Ok(None);
    }
    if board != P1_BOARD && board != P7_BOARD {
        return Err(format!("unsupported S3 board or wiring: {board}"));
    }
    let mut p7 = P7Wiring::default();
    let w = &mut p7.carrier;
    if let Some(v) = p.get("wiring") {
        for (port, v) in v.as_object().ok_or("expected wiring object")? {
            let pin = match port.as_str() {
                "ws2812b.DIN" if board == P7_BOARD => &mut p7.din,
                "ws2812b.count" if board == P7_BOARD => {
                    p7.count = v
                        .as_u64()
                        .filter(|v| (1..=4096).contains(v))
                        .ok_or("expected WS2812B count 1..4096")?
                        as usize;
                    continue;
                }
                "st7789.CS" => &mut w.lcd[0],
                "st7789.SCL" => &mut w.lcd[1],
                "st7789.SDA" => &mut w.lcd[2],
                "st7789.DC" => &mut w.lcd[3],
                "st7789.RES" => &mut w.lcd[4],
                "st7789.BLK" => &mut w.lcd[5],
                "mpu9250.SDA" => &mut w.imu[0],
                "mpu9250.SCL" => &mut w.imu[1],
                "GPIO7-GPIO13" => {
                    w.spi_jumper = v.as_bool().ok_or("expected jumper state")?;
                    continue;
                }
                "mpu9250.AD0" => {
                    w.ad0 = v.as_bool().ok_or("expected AD0 strap level")?;
                    continue;
                }
                _ => return Err(format!("unknown P1 endpoint: {port}")),
            };
            *pin = if v == &V::Null {
                None
            } else {
                Some(
                    v.as_u64()
                        .and_then(|n| u8::try_from(n).ok())
                        .ok_or("expected GPIO number or null")?,
                )
            };
        }
    }
    Ok(Some(if board == P7_BOARD {
        Wiring::P7(p7)
    } else {
        Wiring::P1(p7.carrier)
    }))
}
fn fields(part: &Part) -> V {
    V::Object(
        part.view()
            .into_iter()
            .map(|(k, v)| (k, crate::harness::part_value_to_json(&v)))
            .collect(),
    )
}
pub(super) fn parts(m: &RamMachine, p: &V) -> Result<V, String> {
    if let Some(names) = m.circuit_parts() {
        return Ok(V::Object(
            names
                .into_iter()
                .map(|name| {
                    let v = fields(&m.board_part(&name).unwrap());
                    (name, v)
                })
                .collect(),
        ));
    }
    let Some(lcd) = m.board_part("st7789") else {
        return Ok(V::Null);
    };
    let imu = m.board_part("mpu9250").unwrap();
    let gram = lcd.gram().unwrap();
    let coords = p
        .get("pixels")
        .map(|v| v.as_array().ok_or("expected pixel coordinates"))
        .transpose()?
        .unwrap_or(&[]);
    if coords.len() > 256 {
        return Err("maximum 256 pixels per request".into());
    }
    let mut pixels = Vec::new();
    for xy in coords {
        let [x, y] = xy.as_array().ok_or("expected [x,y]")? else {
            return Err("expected [x,y]".into());
        };
        let x = x
            .as_u64()
            .filter(|x| *x < 240)
            .ok_or("GRAM x out of range")? as usize;
        let y = y
            .as_u64()
            .filter(|y| *y < 320)
            .ok_or("GRAM y out of range")? as usize;
        pixels.push(V::Array(gram[y * 240 + x].map(|b| num(b.into())).into()));
    }
    let mut result = obj([
        ("st7789", fields(&lcd)),
        ("gram_sha256", string(sha256_hex(gram.as_flattened()))),
        ("pixels", V::Array(pixels)),
        ("mpu9250", fields(&imu)),
    ]);
    if let (V::Object(map), Some(strip)) = (&mut result, m.board_part("ws2812b")) {
        map.insert("ws2812b".into(), fields(&strip));
    }
    Ok(result)
}
