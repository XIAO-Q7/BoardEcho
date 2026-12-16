//! Decode addressed records without allocating the holes in a sparse image.
use super::CoreError::{self, InvalidImage};

pub(super) fn segments(data: &[u8]) -> Result<Vec<(u64, Vec<u8>)>, CoreError> {
    let text = std::str::from_utf8(data).map_err(|_| InvalidImage("HEX is not ASCII"))?;
    let mut base = 0u64;
    let mut end = false;
    let mut records = Vec::new();
    for line in text.lines().filter(|s| !s.is_empty()) {
        if end {
            return Err(InvalidImage("HEX record after EOF"));
        }
        let raw = line
            .strip_prefix(':')
            .ok_or(InvalidImage("missing HEX record prefix"))?;
        if !raw.len().is_multiple_of(2) || raw.len() > 520 {
            return Err(InvalidImage("invalid HEX record length"));
        }
        if !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(InvalidImage("invalid HEX digit"));
        }
        let bytes = (0..raw.len())
            .step_by(2)
            .map(|i| {
                u8::from_str_radix(&raw[i..i + 2], 16)
                    .map_err(|_| InvalidImage("invalid HEX digit"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if bytes.len() < 5 || bytes.len() != bytes[0] as usize + 5 {
            return Err(InvalidImage("HEX byte count mismatch"));
        }
        if bytes.iter().copied().fold(0u8, u8::wrapping_add) != 0 {
            return Err(InvalidImage("HEX checksum mismatch"));
        }
        let addr = u16::from_be_bytes([bytes[1], bytes[2]]);
        let payload = &bytes[4..bytes.len() - 1];
        match (bytes[3], addr, payload) {
            (0, _, []) => (),
            (0, _, p) => {
                let start = base + u64::from(addr);
                if start + p.len() as u64 > 1u64 << 32 {
                    return Err(InvalidImage("HEX address overflow"));
                }
                records.push((start, p.to_vec()));
            }
            (1, 0, []) => end = true,
            (kind @ (2 | 4), 0, [a, b]) => {
                base = u64::from(u16::from_be_bytes([*a, *b])) << if kind == 2 { 4 } else { 16 }
            }
            // Cortex-M boots from its vector table, not the optional execution-start record.
            (5, 0, [_, _, _, _]) => (),
            _ => return Err(InvalidImage("unsupported or malformed HEX record")),
        }
    }
    if !end {
        return Err(InvalidImage("missing HEX EOF"));
    }
    records.sort_unstable_by_key(|r| r.0);
    let mut out: Vec<(u64, Vec<u8>)> = Vec::new();
    for (addr, bytes) in records {
        if let Some((prev, data)) = out.last_mut() {
            let next = *prev + data.len() as u64;
            if addr < next {
                return Err(InvalidImage("overlapping HEX records"));
            }
            if addr == next {
                data.extend(bytes);
                continue;
            }
        }
        out.push((addr, bytes));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn addressed_records_and_checksum() {
        let data = b":020000040800F2\r\n:02001000ABCD76\n:0400000508000011DE\n:00000001FF\n";
        assert_eq!(
            segments(data).unwrap(),
            vec![(0x08000010, vec![0xab, 0xcd])]
        );
        let mut bad = data.to_vec();
        bad[13] = b'0';
        assert!(segments(&bad).unwrap_err().to_string().contains("checksum"));
        assert_eq!(
            segments(b":020000021200EA\n:0100010042BC\n:00000001FF").unwrap()[0].0,
            0x12001
        );
    }
}
