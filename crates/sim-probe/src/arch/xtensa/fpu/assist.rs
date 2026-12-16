//! Newton iteration operates on visible FPRs only. No pending division,
//! saved operands or host task/PC tracking across instruction boundaries.
//! ISA Summary 8.3 specifies the dataflow; seed fractions and the split
//! exponent layout are checked against the S3 measurements cited in
//! docs/design/esp32s3-validation.md. Raw DIVN encodings outside the
//! documented Newton sequences are not a silicon conformance claim.
use super::seeds::*;
use super::{arithmetic, mapped, nan, pack, snan, INF, QUIET, RM, V};
const SIGN: u32 = 1 << 31;
const FRAC: u32 = 0x007fffff;
const Z: u32 = 0x400;

unsafe extern "C" {
    fn sim_xt_sf_finish(r: u32, s: u32, t: u32, scale: i32, rm: u8) -> u64;
}

// Unbiased exponent and fractional part with the implicit bit removed.
fn parts(x: u32) -> (i32, u32) {
    let fraction = x & FRAC;
    let field = (x >> 23) & 255;
    if field == 0 && fraction != 0 {
        let shift = fraction.leading_zeros() - 8;
        (-126 - shift as i32, (fraction << shift) & FRAC)
    } else {
        (field as i32 - 127, fraction)
    }
}

fn estimate(op: u8, x: u32) -> u64 {
    let (e, m) = parts(x);
    let sign = x & SIGN;
    let mag = x & !SIGN;
    let root = op >= 4;
    let fraction = u32::from(if root {
        (if e & 1 != 0 { SQRT_ODD } else { SQRT_EVEN })[(m >> 17) as usize]
    } else {
        RECIP[(m >> 16) as usize]
    }) << 16;
    let biased = match op {
        2 => {
            if mag == 0 {
                126
            } else {
                126 - (e & 1)
            }
        }
        4 => 126,
        3 | 5 => {
            if mag == 0 {
                return pack(sign | INF, Z);
            }
            if nan(x) || (root && sign != 0) {
                let payload = if root { fraction } else { fraction >> 1 };
                return pack(
                    sign | INF | QUIET | payload,
                    if snan(x) || (sign != 0 && root && !nan(x)) {
                        V
                    } else {
                        0
                    },
                );
            }
            if mag == INF {
                return pack(sign, 0);
            }
            if root {
                126 - e.div_euclid(2)
            } else {
                126 - e
            }
        }
        _ => unreachable!(),
    };
    let bits = match biased {
        255.. => INF,
        ..=0 => (0x800000 | fraction)
            .checked_shr((1 - biased) as u32)
            .unwrap_or(0),
        _ => (biased as u32) << 23 | fraction,
    };
    pack(bits | sign, 0)
}

fn adjust(square: bool, s: u32, r: u32) -> u64 {
    let a = s & !SIGN;
    let b = r & !SIGN;
    let negative = if square { s >> 31 } else { (s ^ r) >> 31 };
    let invalid = if square {
        a != 0 && s & SIGN != 0 && !nan(s)
    } else {
        (a == 0 && b == 0) || (a == INF && b == INF)
    };
    let special = if invalid || nan(s) || (!square && nan(r)) {
        Some((
            4 + if square { 0 } else { negative },
            if invalid || snan(s) || (!square && snan(r)) {
                V
            } else {
                0
            },
        ))
    } else if a == 0 || (!square && b == INF) {
        Some((negative, 0))
    } else if a == INF || (!square && b == 0) {
        Some((
            2 + negative,
            if b == 0 && !square && a != INF { Z } else { 0 },
        ))
    } else {
        None
    };
    // High and low pieces are carried separately by addexpm and addexp.
    let (adjust, flags) = special.map_or_else(
        || {
            let en = parts(s).0 >> 1;
            (
                if square {
                    en
                } else {
                    2 * (en - (parts(r).0 >> 1))
                },
                0,
            )
        },
        |(class, flags)| (384 + class as i32, flags),
    );
    let chunk = |k: i32| (127 + 8 * k) as u32 & 255;
    pack(
        (chunk(adjust & 31) << 23) | (chunk(adjust >> 5) << 14),
        flags,
    )
}

fn finish(r: u32, s: u32, t: u32, rm: u32) -> u64 {
    // Each adjusted exponent carries a signed three-bit exponent around
    // unity plus an adjustment chunk. The accumulator supplies its high
    // part; the correction multiplier supplies its low five bits.
    let split = |x: u32| {
        let e = ((x >> 23).wrapping_sub(127) as i8) as i32;
        let hi = (e + 4) >> 3;
        (
            hi,
            (x & (SIGN | FRAC)) | (((127 + e - 8 * hi) as u32) << 23),
        )
    };
    let (hi, acc) = split(r);
    let (lo, multiplier) = split(t);
    let scale = hi * 32 + (lo & 31);
    if nan(s) {
        return pack(s | QUIET, 0);
    }
    if (384..390).contains(&scale) {
        let sign = (scale as u32 & 1) << 31;
        return pack(
            match scale {
                384 | 385 => sign,
                386 | 387 => sign | INF,
                _ => INF | QUIET,
            },
            0,
        );
    }
    mapped(unsafe { sim_xt_sf_finish(acc, s, multiplier, scale, RM[(rm & 3) as usize]) })
        & pack(u32::MAX, 0x380) // DIVN may only set O, U, I
}

pub(super) fn evaluate(op: u8, s: u32, t: u32, r: u32, rm: u32) -> u64 {
    match op {
        0 => arithmetic(4, 0, s, t, r) & 0xffff_ffff,
        1 => finish(r, s, t, rm),
        2..=5 => estimate(op, s),
        6 => {
            let (e, m) = parts(s);
            let norm = if nan(s) {
                s & !SIGN
            } else if s & !SIGN == 0 || s & !SIGN == INF {
                0x3f800000
            } else {
                ((127 + (e as u32 & 1)) << 23) | m
            };
            pack((!s & SIGN) | norm, 0)
        }
        7 | 8 => adjust(op == 7, s, r),
        _ => unreachable!(),
    }
}

#[test]
#[ignore = "set S3_SEED_CAPTURE to the pinned external RLE measurement"]
fn measured_seed_boundaries() {
    // The capture contains result bits only; it is not an FSR oracle.
    let bytes = std::fs::read(std::env::var_os("S3_SEED_CAPTURE").unwrap()).unwrap();
    assert_eq!(
        crate::adapters::json::sha256_hex(&bytes),
        "568cd87533876b56f7c3386e360d3db8cc8bf93f48a950b9969f8eac60cdb9dd"
    );
    let mut plane = None;
    let (mut planes, mut checks) = (0, 0);
    for line in std::str::from_utf8(&bytes).unwrap().lines() {
        let f: Vec<_> = line.split_whitespace().collect();
        if f.get(1) == Some(&"TABLE") {
            let op = match f[2] {
                "op=div0.s" => 2,
                "op=recip0.s" => 3,
                "op=sqrt0.s" => 4,
                "op=rsqrt0.s" => 5,
                _ => unreachable!(),
            };
            let field = |i: usize| f[i].split_once('=').unwrap().1.parse::<u32>().unwrap();
            plane = Some((op, field(3) << 23 | field(4) << 31));
            planes += 1;
        } else if f.get(1) == Some(&"T") {
            let (op, base) = plane.unwrap();
            for run in &f[4..] {
                let v: Vec<_> = run
                    .split(':')
                    .map(|x| u32::from_str_radix(x, 16).unwrap())
                    .collect();
                for m in [v[0], v[0] + v[1] - 1] {
                    assert_eq!(
                        estimate(op, base | m) as u32,
                        v[2],
                        "op={op} input={:08x}",
                        base | m
                    );
                    checks += 1;
                }
            }
        }
    }
    assert_eq!(planes, 60);
    assert_eq!(checks, 24_494);
    println!("{planes} RLE planes, {checks} seed boundary values");
}
