//! ESP-IDF binary partition table. Malformed metadata must not hide physical sectors.
use super::{Partition, PartitionTable};
use crate::ip::hash_compress::Algorithm;

// ESP-IDF stores an optional RFC 1321 checksum of all preceding 32-byte entries.
fn checksum(records: &[u8]) -> [u8; 16] {
    let mut bytes = records.to_vec();
    bytes.push(0x80);
    bytes.resize((bytes.len() + 8).next_multiple_of(64) - 8, 0);
    bytes.extend_from_slice(&(records.len() as u64 * 8).to_le_bytes());
    let mut state = Algorithm::Md5.initial();
    for block in bytes.as_chunks::<64>().0 {
        let words = std::array::from_fn(|i| {
            u32::from_be_bytes(block[4 * i..4 * i + 4].try_into().unwrap())
        });
        Algorithm::Md5.compress(&mut state, &words);
    }
    let mut result = [0; 16];
    for (word, chunk) in state.iter().zip(result.as_chunks_mut::<4>().0) {
        chunk.copy_from_slice(&word.to_le_bytes());
    }
    result
}

impl PartitionTable {
    pub(crate) fn parse(data: &[u8], offset: u32, capacity: u32) -> Self {
        let mut entries = Vec::new();
        let mut status = "invalid";
        let mut checked = false;
        // The table occupies up to 0xc00 bytes of one erase sector.
        for (i, row) in data.as_chunks::<32>().0.iter().take(96).enumerate() {
            if *row == [255; 32] {
                status = if entries.is_empty() {
                    "missing"
                } else if checked {
                    "verified"
                } else {
                    "unchecked"
                };
                break;
            }
            if checked {
                break;
            }
            if row[..2] == [0xeb, 0xeb] && row[2..16] == [255; 14] && !entries.is_empty() {
                if checksum(&data[..32 * i]) != row[16..] {
                    status = "bad_checksum";
                    break;
                }
                checked = true;
                // A full 95-entry table can end with the checksum in the last slot.
                if i == 95 {
                    status = "verified";
                }
                continue;
            }
            if row[..2] != [0xaa, 0x50] {
                if i == 0 {
                    status = "missing";
                }
                break;
            }
            let word = |i: usize| u32::from_le_bytes(row[i..i + 4].try_into().unwrap());
            let (start, size) = (word(4), word(8));
            let Some(end) = start.checked_add(size) else {
                break;
            };
            let name = row[12..28].split(|&b| b == 0).next().unwrap();
            let Ok(label) = std::str::from_utf8(name) else {
                break;
            };
            if label.is_empty()
                || label.chars().any(char::is_control)
                || size == 0
                || end > capacity
                || !start.is_multiple_of(4096)
                || (row[2] == 0 && !start.is_multiple_of(65536))
                || (start < offset + 4096 && end > offset)
                || entries
                    .iter()
                    .any(|p: &Partition| p.offset < end && p.offset + p.size > start)
            {
                break;
            }
            entries.push(Partition {
                label: label.into(),
                kind: row[2],
                subtype: row[3],
                offset: start,
                size,
                flags: word(28),
            });
        }
        if !matches!(status, "verified" | "unchecked") {
            entries.clear();
        }
        Self {
            offset,
            status,
            entries,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_checksum_overlap_and_overflow_never_expose_partial_tables() {
        assert_eq!(
            checksum(b"abc"),
            [
                0x90, 0x01, 0x50, 0x98, 0x3c, 0xd2, 0x4f, 0xb0, 0xd6, 0x96, 0x3f, 0x7d, 0x28, 0xe1,
                0x7f, 0x72
            ]
        );
        let mut data = [255; 4096];
        let parse = |d: &[u8]| PartitionTable::parse(d, 0x8000, 0x200000);
        assert_eq!(parse(&data).status, "missing");
        data[..32].fill(0);
        data[..4].copy_from_slice(&[0xaa, 0x50, 1, 2]);
        data[5] = 0x90;
        data[9] = 0x30;
        data[12..15].copy_from_slice(b"nvs");
        assert_eq!(parse(&data).status, "unchecked");
        data[32..34].fill(0xeb);
        let digest = checksum(&data[..32]);
        data[48..64].copy_from_slice(&digest);
        assert_eq!(parse(&data).status, "verified");
        data[48] ^= 1;
        assert_eq!(parse(&data).status, "bad_checksum");
        assert!(parse(&data).entries.is_empty());
        data.copy_within(..32, 32);
        assert!(parse(&data).entries.is_empty());
        data[36..40].copy_from_slice(&0xfffff000u32.to_le_bytes());
        assert!(parse(&data).entries.is_empty());
    }
}
