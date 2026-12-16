//! Expand RV32C into RV32I, preserving the original instruction length for links.
use super::signed;
fn i(op: u32, rd: u32, f: u32, rs: u32, imm: u32) -> u32 {
    imm << 20 | rs << 15 | f << 12 | rd << 7 | op
}
fn r(rd: u32, f: u32, rs: u32, rt: u32, top: u32) -> u32 {
    top << 25 | rt << 20 | rs << 15 | f << 12 | rd << 7 | 0x33
}
fn sw(rs: u32, rt: u32, off: u32) -> u32 {
    (off >> 5) << 25 | rt << 20 | rs << 15 | 2 << 12 | (off & 31) << 7 | 0x23
}

pub(super) fn expand(h: u32) -> Option<u32> {
    let bits = |lo: u32, n: u32| (h >> lo) & ((1 << n) - 1);
    let hi = bits(12, 1);
    let rd = bits(7, 5);
    let rt = bits(2, 5);
    let a = 8 + bits(7, 3);
    let b = 8 + bits(2, 3);
    let ci = signed(hi << 5 | rt, 6);
    let f = h >> 13;
    Some(match (h & 3, f) {
        (0, 0) => {
            // ADDI4SPN
            let off = bits(7, 4) << 6 | bits(11, 2) << 4 | bits(5, 1) << 3 | bits(6, 1) << 2;
            if off == 0 {
                return None;
            }
            i(0x13, b, 0, 2, off)
        }
        (0, 2 | 6) => {
            let off = bits(5, 1) << 6 | bits(10, 3) << 3 | bits(6, 1) << 2;
            if f == 2 {
                i(0x03, b, 2, a, off)
            } else {
                sw(a, b, off)
            }
        }
        (1, 0) => i(0x13, rd, 0, rd, ci), // ADDI (including NOP and hints)
        (1, 1 | 5) => {
            let j = signed(
                hi << 11
                    | bits(8, 1) << 10
                    | bits(9, 2) << 8
                    | bits(6, 1) << 7
                    | bits(7, 1) << 6
                    | bits(2, 1) << 5
                    | bits(11, 1) << 4
                    | bits(3, 3) << 1,
                12,
            );
            (j >> 20 & 1) << 31
                | (j & 0x7fe) << 20
                | (j >> 11 & 1) << 20
                | j & 0xff000
                | u32::from(f == 1) << 7
                | 0x6f
        }
        (1, 2) => i(0x13, rd, 0, 0, ci),
        (1, 3) if rd == 2 && ci != 0 => {
            let off = signed(
                hi << 9 | bits(3, 2) << 7 | bits(5, 1) << 6 | bits(2, 1) << 5 | bits(6, 1) << 4,
                10,
            );
            i(0x13, 2, 0, 2, off)
        }
        (1, 3) if ci != 0 => ci << 12 | rd << 7 | 0x37,
        (1, 4) => match bits(10, 2) {
            k @ (0 | 1) if hi == 0 => i(0x13, a, 5, a, k << 10 | rt),
            2 => i(0x13, a, 7, a, ci),
            3 if hi == 0 => {
                let k = bits(5, 2) as usize;
                r(a, [0, 4, 6, 7][k], a, b, if k == 0 { 32 } else { 0 })
            }
            _ => return None,
        },
        (1, 6 | 7) => {
            let off = signed(
                hi << 8 | bits(5, 2) << 6 | bits(2, 1) << 5 | bits(10, 2) << 3 | bits(3, 2) << 1,
                9,
            );
            (off >> 12 & 1) << 31
                | (off & 0x7e0) << 20
                | a << 15
                | (f & 1) << 12
                | (off & 30) << 7
                | (off >> 11 & 1) << 7
                | 0x63
        }
        (2, 0) if hi == 0 => i(0x13, rd, 1, rd, rt),
        (2, 2) if rd != 0 => i(0x03, rd, 2, 2, bits(2, 2) << 6 | hi << 5 | bits(4, 3) << 2),
        (2, 4) => match (hi, rd, rt) {
            (1, 0, 0) => 0x00100073, // EBREAK
            (_, 0, 0) => return None,
            (_, _, 0) => i(0x67, hi, 0, rd, 0), // JR/JALR
            (0, _, _) => r(rd, 0, 0, rt, 0),
            _ => r(rd, 0, rd, rt, 0),
        },
        (2, 6) => sw(2, rt, bits(7, 2) << 6 | bits(9, 4) << 2),
        _ => return None,
    })
}
