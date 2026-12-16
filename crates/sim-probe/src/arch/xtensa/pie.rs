//! ESP32-S3 cop_ai arithmetic (TRM v1.8, chapter 1). The lifter performs
//! memory operations before committing any fused arithmetic or postincrement.
use super::*;
use std::sync::OnceLock;

pub(super) const WORDS: [&str; 18] = [
    "ACCX_0",
    "ACCX_1",
    "QACC_H_0",
    "QACC_H_1",
    "QACC_H_2",
    "QACC_H_3",
    "QACC_H_4",
    "QACC_L_0",
    "QACC_L_1",
    "QACC_L_2",
    "QACC_L_3",
    "QACC_L_4",
    "SAR_BYTE",
    "FFT_BIT_WIDTH",
    "UA_STATE_0",
    "UA_STATE_1",
    "UA_STATE_2",
    "UA_STATE_3",
];
const QR: [&str; 8] = ["q0", "q1", "q2", "q3", "q4", "q5", "q6", "q7"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PieRegs {
    pub accx_0: VarNode,
    pub accx_1: VarNode,
    pub qacc_h: [VarNode; 5],
    pub qacc_l: [VarNode; 5],
    pub q: [VarNode; 8],
}

/// Pre-decoded descriptor for Tier-3 direct-dispatch PIE execution (bypasses
/// `Op::Arg` spills, `pack_instruction`, and `run_interpreter`).
#[derive(Clone, Copy, Debug)]
pub(super) enum PieFastOp {
    MacAccx8 {
        x: VarNode,
        y: VarNode,
        sel: u8,
    },
    MacAccx16 {
        x: VarNode,
        y: VarNode,
        sel: u8,
    },
    MacQacc8 {
        x: VarNode,
        y: VarNode,
        sel: u8,
    },
    MacQacc16 {
        x: VarNode,
        y: VarNode,
        sel: u8,
    },
    Lane {
        dst: VarNode,
        x: VarNode,
        y: VarNode,
        op: u8,
        w: u8,
        shift_var: Option<VarNode>,
        shift_const: u32,
    },
    ShiftQacc {
        dst: VarNode,
        w: u8,
        shift_var: Option<VarNode>,
        shift_const: u32,
    },
}

static PIE_REGS: OnceLock<PieRegs> = OnceLock::new();

#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn has_avx2() -> bool {
    static AVX2: OnceLock<bool> = OnceLock::new();
    *AVX2.get_or_init(|| std::arch::is_x86_feature_detected!("avx2"))
}

pub(super) fn regs_from_cpu(cpu: &Cpu) -> PieRegs {
    PieRegs {
        accx_0: reg(cpu, "ACCX_0"),
        accx_1: reg(cpu, "ACCX_1"),
        qacc_h: [
            reg(cpu, "QACC_H_0"),
            reg(cpu, "QACC_H_1"),
            reg(cpu, "QACC_H_2"),
            reg(cpu, "QACC_H_3"),
            reg(cpu, "QACC_H_4"),
        ],
        qacc_l: [
            reg(cpu, "QACC_L_0"),
            reg(cpu, "QACC_L_1"),
            reg(cpu, "QACC_L_2"),
            reg(cpu, "QACC_L_3"),
            reg(cpu, "QACC_L_4"),
        ],
        q: [
            reg(cpu, "q0"),
            reg(cpu, "q1"),
            reg(cpu, "q2"),
            reg(cpu, "q3"),
            reg(cpu, "q4"),
            reg(cpu, "q5"),
            reg(cpu, "q6"),
            reg(cpu, "q7"),
        ],
    }
}

#[inline(always)]
fn pie_regs() -> &'static PieRegs {
    PIE_REGS
        .get()
        .expect("pie::install must run before PIE ops")
}

pub(super) fn install(vm: &mut Vm) -> Result<(), BuildError> {
    if vm.cpu.arch.sleigh.get_userop("s3CP3").is_none() {
        return Err(BuildError::InvalidConfig);
    }
    let resolved = regs_from_cpu(&vm.cpu);
    let cached = PIE_REGS.get_or_init(|| resolved);
    debug_assert_eq!(*cached, resolved);

    icicle_vm::builder_register_helpers(
        vm,
        &[
            ("s3CP3", guard),
            ("s3PIEStop", extended),
            ("s3Lane", lane_op),
            ("s3Mac", mac),
            ("s3Zip", zip),
            ("s3Window", window),
            ("s3ShiftAcc", shift_acc),
            ("s3ShiftQacc", shift_qacc),
            ("s3Broadcast", broadcast),
            ("s3Insert32", insert32),
            ("s3Extract32", extract32),
            ("s3Insert64", insert64),
        ],
    );
    for name in WORDS {
        put(&mut vm.cpu, name, 0);
    }
    for r in resolved.q {
        vm.cpu.write_var(r, 0u128);
    }
    Ok(())
}

pub(super) fn debug_words(cpu: &Cpu) -> impl Iterator<Item = (String, u32)> + '_ {
    WORDS
        .into_iter()
        .map(|name| (name.into(), get(cpu, name)))
        .chain(QR.into_iter().flat_map(|name| {
            let v = cpu.read_var::<u128>(reg(cpu, name));
            (0..4).map(move |i| (format!("{name}_{i}"), (v >> (32 * i)) as u32))
        }))
}

fn guard(cpu: &mut Cpu, _: VarNode, args: [Value; 2]) {
    if arg(cpu, args[0]) & 8 == 0 {
        exception_entry(cpu, arg(cpu, args[1]), 35);
    }
}

// The pinned decoder supplies the raw encoding for these CP3 instructions.
fn extended(cpu: &mut Cpu, _: VarNode, args: [Value; 2]) {
    let op = arg(cpu, args[0]);
    let q = pie_regs().q;
    let high = q[(((op >> 19) & 6) | ((op >> 15) & 1)) as usize];
    match op & 0xffcf730f {
        logic @ (0xcd3004 | 0xcd3104 | 0xcd7004) => {
            let x = (((op >> 5) & 6) | ((op >> 4) & 1)) as usize;
            let y = (((op >> 9) & 6) | ((op >> 5) & 1)) as usize;
            let a = cpu.read_var::<u128>(q[x]);
            let b = cpu.read_var::<u128>(q[y]);
            cpu.write_var(
                high,
                match logic {
                    0xcd3004 => a & b,
                    0xcd3104 => a ^ b,
                    _ => a | b,
                },
            );
        }
        _ if matches!(op & 0xffcf0f0f, 0xcc0604 | 0xcc0a04) => {
            let low = q[((op >> 12) & 7) as usize];
            let hi = cpu.read_var::<u128>(high);
            let lo = cpu.read_var::<u128>(low);
            let n = 8 * (1 + ((op >> 4) & 15));
            let (hi, lo) = if op & 0xf00 == 0x600 {
                (
                    hi.checked_shl(n).unwrap_or(0) | (lo >> (128 - n)),
                    lo.checked_shl(n).unwrap_or(0),
                )
            } else {
                (
                    hi.checked_shr(n).unwrap_or(0),
                    lo.checked_shr(n).unwrap_or(0) | (hi << (128 - n)),
                )
            };
            cpu.write_var(high, hi);
            cpu.write_var(low, lo);
        }
        _ => stop(cpu, op),
    }
}

#[inline(always)]
fn inputs(cpu: &Cpu, args: [Value; 2]) -> [u128; 2] {
    args.map(|v| cpu.read_dynamic(v).zxt())
}

#[inline(always)]
fn mask(w: u32) -> u128 {
    (1u128 << w) - 1
}

#[inline(always)]
fn signed(v: u128, w: u32) -> i64 {
    ((v as i64) << (64 - w)) >> (64 - w)
}

#[inline(always)]
fn sat(x: i64, w: u32) -> i64 {
    let top = 1i64 << (w - 1);
    x.clamp(-top, top - 1)
}

#[inline(always)]
fn sat40(x: i64) -> i64 {
    const MIN40: i64 = -(1i64 << 39);
    const MAX40: i64 = (1i64 << 39) - 1;
    x.clamp(MIN40, MAX40)
}

#[inline(always)]
fn sat20(x: i64) -> i64 {
    const MIN20: i64 = -(1i64 << 19);
    const MAX20: i64 = (1i64 << 19) - 1;
    x.clamp(MIN20, MAX20)
}

fn broadcast(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let [x, w] = inputs(cpu, args);
    let out = match w as u32 {
        8 => u128::from_le_bytes([x as u8; 16]),
        16 => (x & 0xffff).wrapping_mul(0x0001_0001_0001_0001_0001_0001_0001_0001),
        32 => (x & 0xffff_ffff).wrapping_mul(0x0000_0001_0000_0001_0000_0001_0000_0001),
        other => (0..128 / other).fold(0u128, |v, i| v | ((x & mask(other)) << (other * i))),
    };
    cpu.write_var(dst, out)
}

#[inline(always)]
fn insert(x: u128, y: u128, i: u32, w: u32) -> u128 {
    let shift = i * w;
    (x & !(mask(w) << shift)) | ((y & mask(w)) << shift)
}

fn insert32(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let [x, y] = inputs(cpu, args);
    cpu.write_var(dst, insert(x, y, cpu.args[0] as u32, 32))
}

fn extract32(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let [x, i] = inputs(cpu, args);
    cpu.write_var(dst, (x >> (32 * i)) as u32)
}

fn insert64(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let [x, y] = inputs(cpu, args);
    cpu.write_var(dst, insert(x, y, cpu.args[0] as u32, 64))
}

fn window(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let [lo, hi] = inputs(cpu, args);
    let n = (cpu.args[0] & 15) * 8;
    cpu.write_var(
        dst,
        if n == 0 {
            lo
        } else {
            (lo >> n) | (hi << (128 - n))
        },
    )
}

fn zip(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let [q0, q1] = inputs(cpu, args);
    let [w, unzip, half, ..] = cpu.args;
    let half = half as usize;
    let out = match w as u32 {
        8 => {
            let a = q0.to_le_bytes();
            let b = q1.to_le_bytes();
            let mut o = [0u8; 16];
            if unzip != 0 {
                for i in 0..8 {
                    o[i] = a[i * 2 + half];
                    o[i + 8] = b[i * 2 + half];
                }
            } else {
                let base = half * 8;
                for i in 0..8 {
                    o[i * 2] = a[base + i];
                    o[i * 2 + 1] = b[base + i];
                }
            }
            u128::from_le_bytes(o)
        }
        16 => {
            let a = to_i16x8(q0);
            let b = to_i16x8(q1);
            let mut o = [0i16; 8];
            if unzip != 0 {
                for i in 0..4 {
                    o[i] = a[i * 2 + half];
                    o[i + 4] = b[i * 2 + half];
                }
            } else {
                let base = half * 4;
                for i in 0..4 {
                    o[i * 2] = a[base + i];
                    o[i * 2 + 1] = b[base + i];
                }
            }
            from_i16x8(o)
        }
        32 => {
            let a = to_i32x4(q0);
            let b = to_i32x4(q1);
            let mut o = [0i32; 4];
            if unzip != 0 {
                for i in 0..2 {
                    o[i] = a[i * 2 + half];
                    o[i + 2] = b[i * 2 + half];
                }
            } else {
                let base = half * 2;
                for i in 0..2 {
                    o[i * 2] = a[base + i];
                    o[i * 2 + 1] = b[base + i];
                }
            }
            from_i32x4(o)
        }
        _ => unreachable!(),
    };
    cpu.write_var(dst, out)
}

#[inline(always)]
fn to_i8x16(v: u128) -> [i8; 16] {
    v.to_le_bytes().map(|b| b as i8)
}

#[inline(always)]
fn from_i8x16(v: [i8; 16]) -> u128 {
    u128::from_le_bytes(v.map(|b| b as u8))
}

#[inline(always)]
fn to_i16x8(v: u128) -> [i16; 8] {
    let b = v.to_le_bytes();
    [
        i16::from_le_bytes([b[0], b[1]]),
        i16::from_le_bytes([b[2], b[3]]),
        i16::from_le_bytes([b[4], b[5]]),
        i16::from_le_bytes([b[6], b[7]]),
        i16::from_le_bytes([b[8], b[9]]),
        i16::from_le_bytes([b[10], b[11]]),
        i16::from_le_bytes([b[12], b[13]]),
        i16::from_le_bytes([b[14], b[15]]),
    ]
}

#[inline(always)]
fn from_i16x8(v: [i16; 8]) -> u128 {
    let mut b = [0u8; 16];
    for i in 0..8 {
        let [lo, hi] = v[i].to_le_bytes();
        b[i * 2] = lo;
        b[i * 2 + 1] = hi;
    }
    u128::from_le_bytes(b)
}

#[inline(always)]
fn to_i32x4(v: u128) -> [i32; 4] {
    let b = v.to_le_bytes();
    [
        i32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        i32::from_le_bytes([b[4], b[5], b[6], b[7]]),
        i32::from_le_bytes([b[8], b[9], b[10], b[11]]),
        i32::from_le_bytes([b[12], b[13], b[14], b[15]]),
    ]
}

#[inline(always)]
fn from_i32x4(v: [i32; 4]) -> u128 {
    let mut b = [0u8; 16];
    for i in 0..4 {
        let w = v[i].to_le_bytes();
        b[i * 4..i * 4 + 4].copy_from_slice(&w);
    }
    u128::from_le_bytes(b)
}

// =============================================================================
// True x86-64 AVX2 / SSE4.1 hardware SIMD kernels (runtime-detected)
// =============================================================================
#[cfg(target_arch = "x86_64")]
mod simd_x86 {
    use std::arch::x86_64::*;

    #[inline(always)]
    unsafe fn load128(v: u128) -> __m128i {
        let bytes = v.to_le_bytes();
        _mm_loadu_si128(bytes.as_ptr() as *const __m128i)
    }

    #[inline(always)]
    unsafe fn store128(v: __m128i) -> u128 {
        let mut bytes = [0u8; 16];
        _mm_storeu_si128(bytes.as_mut_ptr() as *mut __m128i, v);
        u128::from_le_bytes(bytes)
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn dot_s8(x: u128, y: u128, sel: u8) -> i64 {
        let vx128 = load128(x);
        let vy128 = if sel == 255 {
            load128(y)
        } else {
            let byte = (y >> (8 * u32::from(sel))) as i8;
            _mm_set1_epi8(byte)
        };
        let vx = _mm256_cvtepi8_epi16(vx128);
        let vy = _mm256_cvtepi8_epi16(vy128);
        let prod32 = _mm256_madd_epi16(vx, vy); // 8 x i32
        let lo = _mm256_castsi256_si128(prod32);
        let hi = _mm256_extracti128_si256::<1>(prod32);
        let s4 = _mm_add_epi32(lo, hi);
        let s2 = _mm_hadd_epi32(s4, s4);
        let s1 = _mm_hadd_epi32(s2, s2);
        i64::from(_mm_cvtsi128_si32(s1))
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn dot_s16(x: u128, y: u128, sel: u8) -> i64 {
        let vx128 = load128(x);
        let vy128 = if sel == 255 {
            load128(y)
        } else {
            let h = (y >> (16 * u32::from(sel))) as i16;
            _mm_set1_epi16(h)
        };
        let vx = _mm256_cvtepi16_epi32(vx128);
        let vy = _mm256_cvtepi16_epi32(vy128);
        let prod32 = _mm256_mullo_epi32(vx, vy); // exact: (-32768)^2 = 2^30 fits in i32
        let lo = _mm256_cvtepi32_epi64(_mm256_castsi256_si128(prod32));
        let hi = _mm256_cvtepi32_epi64(_mm256_extracti128_si256::<1>(prod32));
        let sum4 = _mm256_add_epi64(lo, hi);
        let s_lo = _mm256_castsi256_si128(sum4);
        let s_hi = _mm256_extracti128_si256::<1>(sum4);
        let s2 = _mm_add_epi64(s_lo, s_hi);
        let a = _mm_cvtsi128_si64(s2);
        let b = _mm_extract_epi64::<1>(s2);
        a + b
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn prods_s8_16(x: u128, y: u128, sel: u8) -> [i16; 16] {
        let vx128 = load128(x);
        let vy128 = if sel == 255 {
            load128(y)
        } else {
            _mm_set1_epi8((y >> (8 * u32::from(sel))) as i8)
        };
        let vx = _mm256_cvtepi8_epi16(vx128);
        let vy = _mm256_cvtepi8_epi16(vy128);
        let p = _mm256_mullo_epi16(vx, vy);
        let mut out = [0i16; 16];
        _mm256_storeu_si256(out.as_mut_ptr() as *mut __m256i, p);
        out
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn lane_i8(x: u128, y: u128, op: u8, shift: u32) -> Option<u128> {
        let a = load128(x);
        let b = load128(y);
        let r = match op {
            0 => _mm_adds_epi8(a, b),
            1 => _mm_subs_epi8(a, b),
            2 if shift < 16 => {
                let va = _mm256_cvtepi8_epi16(a);
                let vb = _mm256_cvtepi8_epi16(b);
                let p = _mm256_mullo_epi16(va, vb);
                let s = _mm256_sra_epi16(p, _mm_cvtsi32_si128(shift as i32));
                let mask = _mm256_set1_epi16(0x00ff);
                let lo = _mm256_castsi256_si128(_mm256_and_si256(s, mask));
                let hi = _mm256_extracti128_si256::<1>(_mm256_and_si256(s, mask));
                _mm_packus_epi16(lo, hi)
            }
            3 => _mm_min_epi8(a, b),
            4 => _mm_max_epi8(a, b),
            5 => _mm_cmpeq_epi8(a, b),
            6 => _mm_cmpgt_epi8(b, a),
            7 => _mm_cmpgt_epi8(a, b),
            _ => return None,
        };
        Some(store128(r))
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn lane_i16(x: u128, y: u128, op: u8, shift: u32) -> Option<u128> {
        let a = load128(x);
        let b = load128(y);
        let r = match op {
            0 => _mm_adds_epi16(a, b),
            1 => _mm_subs_epi16(a, b),
            2 if shift < 32 => {
                let va = _mm256_cvtepi16_epi32(a);
                let vb = _mm256_cvtepi16_epi32(b);
                let p = _mm256_mullo_epi32(va, vb);
                let s = _mm256_sra_epi32(p, _mm_cvtsi32_si128(shift as i32));
                let shuf = _mm256_setr_epi8(
                    0, 1, 4, 5, 8, 9, 12, 13, -1, -1, -1, -1, -1, -1, -1, -1, 0, 1, 4, 5, 8, 9, 12,
                    13, -1, -1, -1, -1, -1, -1, -1, -1,
                );
                let packed = _mm256_shuffle_epi8(s, shuf);
                let lo = _mm256_castsi256_si128(packed);
                let hi = _mm256_extracti128_si256::<1>(packed);
                _mm_unpacklo_epi64(lo, hi)
            }
            3 => _mm_min_epi16(a, b),
            4 => _mm_max_epi16(a, b),
            5 => _mm_cmpeq_epi16(a, b),
            6 => _mm_cmpgt_epi16(b, a),
            7 => _mm_cmpgt_epi16(a, b),
            _ => return None,
        };
        Some(store128(r))
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn lane_i32(x: u128, y: u128, op: u8) -> Option<u128> {
        let a = load128(x);
        let b = load128(y);
        let r = match op {
            3 => _mm_min_epi32(a, b),
            4 => _mm_max_epi32(a, b),
            5 => _mm_cmpeq_epi32(a, b),
            6 => _mm_cmpgt_epi32(b, a),
            7 => _mm_cmpgt_epi32(a, b),
            _ => return None,
        };
        Some(store128(r))
    }
}

#[inline(always)]
fn lane_op_i8(x: u128, y: u128, op: u8, shift: u32) -> u128 {
    #[cfg(target_arch = "x86_64")]
    if has_avx2() {
        // SAFETY: runtime-guarded by `is_x86_feature_detected!("avx2")`.
        if let Some(v) = unsafe { simd_x86::lane_i8(x, y, op, shift) } {
            return v;
        }
    }
    let a = to_i8x16(x);
    let b = to_i8x16(y);
    let mut o = [0i8; 16];
    match op {
        0 => {
            for i in 0..16 {
                o[i] = a[i].saturating_add(b[i]);
            }
        }
        1 => {
            for i in 0..16 {
                o[i] = a[i].saturating_sub(b[i]);
            }
        }
        2 => {
            for i in 0..16 {
                o[i] = ((i64::from(a[i]) * i64::from(b[i])) >> shift) as i8;
            }
        }
        3 => {
            for i in 0..16 {
                o[i] = a[i].min(b[i]);
            }
        }
        4 => {
            for i in 0..16 {
                o[i] = a[i].max(b[i]);
            }
        }
        5 => {
            for i in 0..16 {
                o[i] = if a[i] == b[i] { -1 } else { 0 };
            }
        }
        6 => {
            for i in 0..16 {
                o[i] = if a[i] < b[i] { -1 } else { 0 };
            }
        }
        7 => {
            for i in 0..16 {
                o[i] = if a[i] > b[i] { -1 } else { 0 };
            }
        }
        8 => {
            for i in 0..16 {
                o[i] = (i64::from(a[i]).wrapping_shl(shift)) as i8;
            }
        }
        9 => {
            for i in 0..16 {
                o[i] = (i64::from(a[i]) >> shift) as i8;
            }
        }
        10 | 11 => {
            let s = shift & 31;
            for i in 0..16 {
                o[i] = if a[i] <= 0 {
                    ((i32::from(a[i]) * i32::from(b[i])) >> s) as i8
                } else {
                    a[i]
                };
            }
        }
        _ => unreachable!(),
    }
    from_i8x16(o)
}

#[inline(always)]
fn lane_op_i16(x: u128, y: u128, op: u8, shift: u32) -> u128 {
    #[cfg(target_arch = "x86_64")]
    if has_avx2() {
        // SAFETY: runtime-guarded by `is_x86_feature_detected!("avx2")`.
        if let Some(v) = unsafe { simd_x86::lane_i16(x, y, op, shift) } {
            return v;
        }
    }
    let a = to_i16x8(x);
    let b = to_i16x8(y);
    let mut o = [0i16; 8];
    match op {
        0 => {
            for i in 0..8 {
                o[i] = a[i].saturating_add(b[i]);
            }
        }
        1 => {
            for i in 0..8 {
                o[i] = a[i].saturating_sub(b[i]);
            }
        }
        2 => {
            for i in 0..8 {
                o[i] = ((i64::from(a[i]) * i64::from(b[i])) >> shift) as i16;
            }
        }
        3 => {
            for i in 0..8 {
                o[i] = a[i].min(b[i]);
            }
        }
        4 => {
            for i in 0..8 {
                o[i] = a[i].max(b[i]);
            }
        }
        5 => {
            for i in 0..8 {
                o[i] = if a[i] == b[i] { -1 } else { 0 };
            }
        }
        6 => {
            for i in 0..8 {
                o[i] = if a[i] < b[i] { -1 } else { 0 };
            }
        }
        7 => {
            for i in 0..8 {
                o[i] = if a[i] > b[i] { -1 } else { 0 };
            }
        }
        8 => {
            for i in 0..8 {
                o[i] = (i64::from(a[i]).wrapping_shl(shift)) as i16;
            }
        }
        9 => {
            for i in 0..8 {
                o[i] = (i64::from(a[i]) >> shift) as i16;
            }
        }
        10 | 11 => {
            for i in 0..8 {
                o[i] = if a[i] <= 0 {
                    ((i64::from(a[i]) * i64::from(b[i])) >> shift) as i16
                } else {
                    a[i]
                };
            }
        }
        _ => unreachable!(),
    }
    from_i16x8(o)
}

#[inline(always)]
fn lane_op_i32(x: u128, y: u128, op: u8, shift: u32) -> u128 {
    #[cfg(target_arch = "x86_64")]
    if has_avx2() {
        // SAFETY: runtime-guarded by `is_x86_feature_detected!("avx2")`.
        if let Some(v) = unsafe { simd_x86::lane_i32(x, y, op) } {
            return v;
        }
    }
    let a = to_i32x4(x);
    let b = to_i32x4(y);
    let mut o = [0i32; 4];
    match op {
        0 => {
            for i in 0..4 {
                o[i] = a[i].saturating_add(b[i]);
            }
        }
        1 => {
            for i in 0..4 {
                o[i] = a[i].saturating_sub(b[i]);
            }
        }
        2 => {
            for i in 0..4 {
                o[i] = ((i64::from(a[i]) * i64::from(b[i])) >> shift) as i32;
            }
        }
        3 => {
            for i in 0..4 {
                o[i] = a[i].min(b[i]);
            }
        }
        4 => {
            for i in 0..4 {
                o[i] = a[i].max(b[i]);
            }
        }
        5 => {
            for i in 0..4 {
                o[i] = if a[i] == b[i] { -1 } else { 0 };
            }
        }
        6 => {
            for i in 0..4 {
                o[i] = if a[i] < b[i] { -1 } else { 0 };
            }
        }
        7 => {
            for i in 0..4 {
                o[i] = if a[i] > b[i] { -1 } else { 0 };
            }
        }
        8 => {
            for i in 0..4 {
                o[i] = (i64::from(a[i]).wrapping_shl(shift)) as i32;
            }
        }
        9 => {
            for i in 0..4 {
                o[i] = (i64::from(a[i]) >> shift) as i32;
            }
        }
        10 | 11 => {
            for i in 0..4 {
                o[i] = if a[i] <= 0 {
                    ((i64::from(a[i]) * i64::from(b[i])) >> shift) as i32
                } else {
                    a[i]
                };
            }
        }
        _ => unreachable!(),
    }
    from_i32x4(o)
}

#[inline(always)]
fn exec_lane(x: u128, y: u128, op: u8, w: u8, shift: u32) -> u128 {
    let shift = shift & 63;
    match w {
        8 => lane_op_i8(x, y, op, shift),
        16 => lane_op_i16(x, y, op, shift),
        32 => lane_op_i32(x, y, op, shift),
        _ => unreachable!(),
    }
}

fn lane_op(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let [x, y] = inputs(cpu, args);
    let [op, w, shift, ..] = cpu.args;
    cpu.write_var(dst, exec_lane(x, y, op as u8, w as u8, shift as u32))
}

#[inline(always)]
fn acc(cpu: &Cpu) -> i64 {
    let r = pie_regs();
    let lo: u32 = cpu.read_var(r.accx_0);
    let hi: u32 = cpu.read_var(r.accx_1);
    signed((u128::from(hi) << 32) | u128::from(lo), 40)
}

#[inline(always)]
fn set_acc(cpu: &mut Cpu, v: i64) {
    let r = pie_regs();
    cpu.write_var(r.accx_0, v as u32);
    cpu.write_var(r.accx_1, (v >> 32) as u32 & 255);
}

#[inline(always)]
fn read_bank_bytes(cpu: &Cpu, vars: &[VarNode; 5]) -> [u8; 20] {
    let mut b = [0u8; 20];
    for i in 0..5 {
        let w: u32 = cpu.read_var(vars[i]);
        b[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    b
}

#[inline(always)]
fn write_bank_bytes(cpu: &mut Cpu, vars: &[VarNode; 5], b: &[u8; 20]) {
    for i in 0..5 {
        let w = u32::from_le_bytes([b[i * 4], b[i * 4 + 1], b[i * 4 + 2], b[i * 4 + 3]]);
        cpu.write_var(vars[i], w);
    }
}

#[inline(always)]
fn dot_s8_accx(x: u128, y: u128, sel: u8) -> i64 {
    #[cfg(target_arch = "x86_64")]
    if has_avx2() {
        // SAFETY: runtime-guarded by `is_x86_feature_detected!("avx2")`.
        return unsafe { simd_x86::dot_s8(x, y, sel) };
    }
    let xa = to_i8x16(x);
    let ya = to_i8x16(y);
    let mut sum = 0i32;
    if sel == 255 {
        for i in 0..16 {
            sum += i32::from(xa[i]) * i32::from(ya[i]);
        }
    } else {
        let ys = i32::from(ya[sel as usize]);
        for &xv in &xa {
            sum += i32::from(xv) * ys;
        }
    }
    i64::from(sum)
}

#[inline(always)]
fn dot_s16_accx(x: u128, y: u128, sel: u8) -> i64 {
    #[cfg(target_arch = "x86_64")]
    if has_avx2() {
        // SAFETY: runtime-guarded by `is_x86_feature_detected!("avx2")`.
        return unsafe { simd_x86::dot_s16(x, y, sel) };
    }
    let xa = to_i16x8(x);
    let ya = to_i16x8(y);
    let mut sum = 0i64;
    if sel == 255 {
        for i in 0..8 {
            sum += i64::from(xa[i]) * i64::from(ya[i]);
        }
    } else {
        let ys = i64::from(ya[sel as usize]);
        for &xv in &xa {
            sum += i64::from(xv) * ys;
        }
    }
    sum
}

#[inline(always)]
fn mac_qacc_8(cpu: &mut Cpu, x: u128, y: u128, sel: u8) {
    let r = pie_regs();
    let prods: [i16; 16] = {
        #[cfg(target_arch = "x86_64")]
        if has_avx2() {
            // SAFETY: runtime-guarded by `is_x86_feature_detected!("avx2")`.
            unsafe { simd_x86::prods_s8_16(x, y, sel) }
        } else {
            let xa = to_i8x16(x);
            let ya = to_i8x16(y);
            let mut p = [0i16; 16];
            if sel == 255 {
                for i in 0..16 {
                    p[i] = i16::from(xa[i]) * i16::from(ya[i]);
                }
            } else {
                let ys = i16::from(ya[sel as usize]);
                for i in 0..16 {
                    p[i] = i16::from(xa[i]) * ys;
                }
            }
            p
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            let xa = to_i8x16(x);
            let ya = to_i8x16(y);
            let mut p = [0i16; 16];
            if sel == 255 {
                for i in 0..16 {
                    p[i] = i16::from(xa[i]) * i16::from(ya[i]);
                }
            } else {
                let ys = i16::from(ya[sel as usize]);
                for i in 0..16 {
                    p[i] = i16::from(xa[i]) * ys;
                }
            }
            p
        }
    };
    for (bank, vars) in [&r.qacc_l, &r.qacc_h].into_iter().enumerate() {
        let mut b = read_bank_bytes(cpu, vars);
        for pair in 0..4 {
            let off = pair * 5;
            let raw = u64::from(b[off])
                | (u64::from(b[off + 1]) << 8)
                | (u64::from(b[off + 2]) << 16)
                | (u64::from(b[off + 3]) << 24)
                | (u64::from(b[off + 4]) << 32);
            let idx = bank * 8 + pair * 2;
            let lane0 = ((raw as i64) << 44) >> 44;
            let lane1 = (((raw >> 20) as i64) << 44) >> 44;
            let n0 = (sat20(lane0 + i64::from(prods[idx])) as u64) & 0xFFFFF;
            let n1 = (sat20(lane1 + i64::from(prods[idx + 1])) as u64) & 0xFFFFF;
            let packed = n0 | (n1 << 20);
            b[off] = packed as u8;
            b[off + 1] = (packed >> 8) as u8;
            b[off + 2] = (packed >> 16) as u8;
            b[off + 3] = (packed >> 24) as u8;
            b[off + 4] = (packed >> 32) as u8;
        }
        write_bank_bytes(cpu, vars, &b);
    }
}

#[inline(always)]
fn mac_qacc_16(cpu: &mut Cpu, x: u128, y: u128, sel: u8) {
    let r = pie_regs();
    let xa = to_i16x8(x);
    let ya = to_i16x8(y);
    let mut prods = [0i64; 8];
    if sel == 255 {
        for i in 0..8 {
            prods[i] = i64::from(xa[i]) * i64::from(ya[i]);
        }
    } else {
        let ys = i64::from(ya[sel as usize]);
        for i in 0..8 {
            prods[i] = i64::from(xa[i]) * ys;
        }
    }
    for (bank, vars) in [&r.qacc_l, &r.qacc_h].into_iter().enumerate() {
        let mut b = read_bank_bytes(cpu, vars);
        for lane in 0..4 {
            let off = lane * 5;
            let raw = u64::from(b[off])
                | (u64::from(b[off + 1]) << 8)
                | (u64::from(b[off + 2]) << 16)
                | (u64::from(b[off + 3]) << 24)
                | (u64::from(b[off + 4]) << 32);
            let old = ((raw as i64) << 24) >> 24;
            let n = sat40(old + prods[bank * 4 + lane]) as u64;
            b[off] = n as u8;
            b[off + 1] = (n >> 8) as u8;
            b[off + 2] = (n >> 16) as u8;
            b[off + 3] = (n >> 24) as u8;
            b[off + 4] = (n >> 32) as u8;
        }
        write_bank_bytes(cpu, vars, &b);
    }
}

fn mac(cpu: &mut Cpu, _: VarNode, args: [Value; 2]) {
    let [x, y] = inputs(cpu, args);
    let [w, bank, sel, ..] = cpu.args;
    let sel = sel as u8;
    if bank == 0 {
        let delta = match w as u32 {
            8 => dot_s8_accx(x, y, sel),
            16 => dot_s16_accx(x, y, sel),
            _ => unreachable!(),
        };
        set_acc(cpu, sat40(acc(cpu) + delta));
    } else if w == 8 {
        mac_qacc_8(cpu, x, y, sel);
    } else {
        mac_qacc_16(cpu, x, y, sel);
    }
}

fn shift_acc(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let v = acc(cpu) >> (arg(cpu, args[0]) & 63);
    set_acc(cpu, v);
    cpu.write_var(dst, sat(v, 32) as u32)
}

#[inline(always)]
fn exec_shift_qacc(cpu: &mut Cpu, dst: VarNode, w: u8, raw_shift: u32) {
    let r = pie_regs();
    let shift = raw_shift & if w == 8 { 31 } else { 63 };
    if w == 8 {
        let mut out = [0i8; 16];
        for (bank, vars) in [&r.qacc_l, &r.qacc_h].into_iter().enumerate() {
            let mut b = read_bank_bytes(cpu, vars);
            for pair in 0..4 {
                let off = pair * 5;
                let raw = u64::from(b[off])
                    | (u64::from(b[off + 1]) << 8)
                    | (u64::from(b[off + 2]) << 16)
                    | (u64::from(b[off + 3]) << 24)
                    | (u64::from(b[off + 4]) << 32);
                let v0 = (((raw as i64) << 44) >> 44) >> shift;
                let v1 = ((((raw >> 20) as i64) << 44) >> 44) >> shift;
                let idx = bank * 8 + pair * 2;
                out[idx] = v0.clamp(-128, 127) as i8;
                out[idx + 1] = v1.clamp(-128, 127) as i8;
                let packed = ((v0 as u64) & 0xFFFFF) | (((v1 as u64) & 0xFFFFF) << 20);
                b[off] = packed as u8;
                b[off + 1] = (packed >> 8) as u8;
                b[off + 2] = (packed >> 16) as u8;
                b[off + 3] = (packed >> 24) as u8;
                b[off + 4] = (packed >> 32) as u8;
            }
            write_bank_bytes(cpu, vars, &b);
        }
        cpu.write_var(dst, from_i8x16(out));
    } else {
        let mut out = [0i16; 8];
        for (bank, vars) in [&r.qacc_l, &r.qacc_h].into_iter().enumerate() {
            let mut b = read_bank_bytes(cpu, vars);
            for lane in 0..4 {
                let off = lane * 5;
                let raw = u64::from(b[off])
                    | (u64::from(b[off + 1]) << 8)
                    | (u64::from(b[off + 2]) << 16)
                    | (u64::from(b[off + 3]) << 24)
                    | (u64::from(b[off + 4]) << 32);
                let v = (((raw as i64) << 24) >> 24) >> shift;
                out[bank * 4 + lane] = v.clamp(-32768, 32767) as i16;
                let n = v as u64;
                b[off] = n as u8;
                b[off + 1] = (n >> 8) as u8;
                b[off + 2] = (n >> 16) as u8;
                b[off + 3] = (n >> 24) as u8;
                b[off + 4] = (n >> 32) as u8;
            }
            write_bank_bytes(cpu, vars, &b);
        }
        cpu.write_var(dst, from_i16x8(out));
    }
}

fn shift_qacc(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let w = arg(cpu, args[1]) as u8;
    let raw_shift = arg(cpu, args[0]);
    exec_shift_qacc(cpu, dst, w, raw_shift);
}

#[inline(always)]
pub(super) fn exec_fast(cpu: &mut Cpu, op: PieFastOp) {
    match op {
        PieFastOp::MacAccx8 { x, y, sel } => {
            let xv: u128 = cpu.read_var(x);
            let yv: u128 = cpu.read_var(y);
            let delta = dot_s8_accx(xv, yv, sel);
            set_acc(cpu, sat40(acc(cpu) + delta));
        }
        PieFastOp::MacAccx16 { x, y, sel } => {
            let xv: u128 = cpu.read_var(x);
            let yv: u128 = cpu.read_var(y);
            let delta = dot_s16_accx(xv, yv, sel);
            set_acc(cpu, sat40(acc(cpu) + delta));
        }
        PieFastOp::MacQacc8 { x, y, sel } => {
            let xv: u128 = cpu.read_var(x);
            let yv: u128 = cpu.read_var(y);
            mac_qacc_8(cpu, xv, yv, sel);
        }
        PieFastOp::MacQacc16 { x, y, sel } => {
            let xv: u128 = cpu.read_var(x);
            let yv: u128 = cpu.read_var(y);
            mac_qacc_16(cpu, xv, yv, sel);
        }
        PieFastOp::Lane {
            dst,
            x,
            y,
            op,
            w,
            shift_var,
            shift_const,
        } => {
            let xv: u128 = cpu.read_var(x);
            let yv: u128 = cpu.read_var(y);
            let sh = match shift_var {
                Some(v) => cpu.read_var::<u32>(v),
                None => shift_const,
            };
            cpu.write_var(dst, exec_lane(xv, yv, op, w, sh));
        }
        PieFastOp::ShiftQacc {
            dst,
            w,
            shift_var,
            shift_const,
        } => {
            let sh = match shift_var {
                Some(v) => cpu.read_var::<u32>(v),
                None => shift_const,
            };
            exec_shift_qacc(cpu, dst, w, sh);
        }
    }
}
