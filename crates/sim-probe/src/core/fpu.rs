//! Adapted from SimulationSystem@4981cbc2. FP strategy and pending flags belong to the Core.
//! Arm floating-point semantics (FPv5 / VFPv4 scalar, as used by Cortex-M33) on top of Berkeley
//! SoftFloat 3e (BSD-3-Clause, built by build.rs with the ARM-VFPv2 specialisation).
//!
//! Follows the Arm ARM pseudocode: `FPUnpack` (FZ input flush -> IDC), `FPProcessNaNs`/`3`
//! (signalling first, operand order, DN), `FPRound` (FZ output flush on the *unrounded* value ->
//! UFC only, tininess before rounding), `FPCompare`, `FPMaxNum`/`FPMinNum`, `FPRoundInt`,
//! `FPToFixed`/`FixedToFP`, `FPConvert`.
//!
//! Optimizer contract: helpers never write CPU registers. Exception flags are accumulated in a
//! per-CPU pending register and folded into FPSCR by the explicit p-code statement
//! `fpscr = SimFPStatus(fpscr);` that the SLEIGH patch layer appends after each FP operation, so
//! the block optimizer sees every FPSCR write. Helpers *read* FPSCR (rounding mode, FZ, DN) at run
//! time; that is safe because an FPSCR write is never removed while a later instruction exists.

use std::sync::OnceLock;

use icicle_vm::cpu::{Cpu, ExceptionCode, ValueSource};
use pcode::{Value, VarNode};

type Helpers = &'static [(&'static str, icicle_vm::cpu::exec::helpers::PcodeOpHelper)];
pub(super) const HELPERS: Helpers = helpers::<false>();
pub(super) const fn helpers<const DIAG: bool>() -> Helpers {
    &[
        ("SimFPAdd", sim_add::<DIAG>),
        ("SimFPSub", sim_sub::<DIAG>),
        ("SimFPMul", sim_mul::<DIAG>),
        ("SimFPDiv", sim_div::<DIAG>),
        ("SimFPSqrt", sim_sqrt::<DIAG>),
        ("SimFPMulAdd", sim_muladd::<DIAG>),
        ("SimFPCompare", sim_compare::<DIAG>),
        ("SimFPConvert", sim_convert::<DIAG>),
        ("SimFPStatus", sim_status),
        ("SimFPI2F", sim_i2f::<DIAG>),
        ("FPMaxNum", fp_max_num::<DIAG>),
        ("FPMinNum", fp_min_num::<DIAG>),
        ("FPRoundInt", fp_round_int::<DIAG>),
        ("FPConvertInexact", fp_convert_inexact),
        ("FloatToSignedRound", float_to_signed_round::<DIAG>),
        ("FloatToUnsignedRound", float_to_unsigned_round::<DIAG>),
        ("VectorFloatToSigned", vector_float_to_signed::<DIAG>),
        ("VectorFloatToUnsigned", vector_float_to_unsigned::<DIAG>),
        ("VectorSignedToFloat", vector_signed_to_float::<DIAG>),
        ("VectorUnsignedToFloat", vector_unsigned_to_float::<DIAG>),
        ("VectorFloatToSignedFixed", vector_float_to_sfixed::<DIAG>),
        ("VectorFloatToUnsignedFixed", vector_float_to_ufixed::<DIAG>),
        ("VectorSignedFixedToFloat", vector_sfixed_to_float::<DIAG>),
        ("VectorUnsignedFixedToFloat", vector_ufixed_to_float::<DIAG>),
        ("FPToFixed", fp_to_fixed::<DIAG>),
        ("FixedToFP", fixed_to_fp::<DIAG>),
    ]
}

// ---------------------------------------------------------------------------------------------
// SoftFloat FFI
// ---------------------------------------------------------------------------------------------
#[repr(C)]
#[derive(Copy, Clone)]
struct F16(u16);
#[repr(C)]
#[derive(Copy, Clone)]
struct F32(u32);
#[repr(C)]
#[derive(Copy, Clone)]
struct F64(u64);

unsafe extern "C" {
    fn sim_sf_begin(rounding: u8);
    fn sim_sf_flags() -> u8;
    fn f32_add(a: F32, b: F32) -> F32;
    fn f32_sub(a: F32, b: F32) -> F32;
    fn f32_mul(a: F32, b: F32) -> F32;
    fn f32_div(a: F32, b: F32) -> F32;
    fn f32_sqrt(a: F32) -> F32;
    fn f32_mulAdd(a: F32, b: F32, c: F32) -> F32;
    fn f32_roundToInt(a: F32, rm: u8, exact: bool) -> F32;
    fn f64_add(a: F64, b: F64) -> F64;
    fn f64_sub(a: F64, b: F64) -> F64;
    fn f64_mul(a: F64, b: F64) -> F64;
    fn f64_div(a: F64, b: F64) -> F64;
    fn f64_sqrt(a: F64) -> F64;
    fn f64_mulAdd(a: F64, b: F64, c: F64) -> F64;
    fn f64_roundToInt(a: F64, rm: u8, exact: bool) -> F64;
    fn f64_to_i64(a: F64, rm: u8, exact: bool) -> i64;
    fn f64_to_f32(a: F64) -> F32;
    fn f64_to_f16(a: F64) -> F16;
    fn f32_to_f64(a: F32) -> F64;
    fn f32_to_f16(a: F32) -> F16;
    fn f16_to_f32(a: F16) -> F32;
    fn f16_to_f64(a: F16) -> F64;

}

// SoftFloat rounding modes.
const SF_NEAR_EVEN: u8 = 0;
const SF_MIN_MAG: u8 = 1;
const SF_MIN: u8 = 2;
const SF_MAX: u8 = 3;
const SF_NEAR_MAX_MAG: u8 = 4;
const SF_ODD: u8 = 6;

/// SLEIGH `FPRounding_*` enumeration (also equal to the raw FPSCR.RMode encoding for 0..3):
/// 0 TIEEVEN, 1 POSINF, 2 NEGINF, 3 ZERO, 4 TIEAWAY, 5 ODD.
fn sf_rounding(arm: u64) -> u8 {
    match arm {
        0 => SF_NEAR_EVEN,
        1 => SF_MAX,
        2 => SF_MIN,
        3 => SF_MIN_MAG,
        4 => SF_NEAR_MAX_MAG,
        _ => SF_ODD,
    }
}

// FPSCR layout (Cortex-M).
const IOC: u32 = 1 << 0;
const DZC: u32 = 1 << 1;
const OFC: u32 = 1 << 2;
const UFC: u32 = 1 << 3;
const IXC: u32 = 1 << 4;
const IDC: u32 = 1 << 7;
const FZ: u32 = 1 << 24;
const DN: u32 = 1 << 25;
const AHP: u32 = 1 << 26;

fn map_sf_flags(f: u8) -> u32 {
    let mut r = 0;
    if f & 1 != 0 {
        r |= IXC
    }
    if f & 2 != 0 {
        r |= UFC
    }
    if f & 4 != 0 {
        r |= OFC
    }
    if f & 8 != 0 {
        r |= DZC
    }
    if f & 16 != 0 {
        r |= IOC
    }
    r
}

/// Diagnosable FP error kinds.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FpErr {
    /// Finite non-zero / zero (IEEE divideByZero; Arm DZC).
    DivByZero = 0,
    /// Invalid operation that produced a NaN from non-NaN inputs: 0/0, inf-inf, 0*inf, sqrt(<0).
    Invalid = 1,
    /// Overflow to infinity from finite operands.
    Overflow = 2,
    /// Result tiny (below the smallest normal) and inexact.
    Underflow = 3,
    /// Float -> integer conversion out of range or NaN (result saturated / 0; Arm IOC).
    ConvertRange = 4,
    /// An operand is a NaN (propagation of an earlier bad value) - including signalling NaNs.
    NanOperand = 5,
    /// Denormal operand flushed to zero (FZ=1; Arm IDC).
    DenormalInput = 6,
    /// Result rounded (very common; normally ignored).
    Inexact = 7,
}
pub const FP_ERR_NAMES: [&str; 8] = [
    "div_by_zero",
    "invalid",
    "overflow",
    "underflow",
    "convert_range",
    "nan_operand",
    "denormal_input",
    "inexact",
];

pub use crate::diagnostics::DiagnosticAction as FpAction;
impl FpErr {
    pub fn name(self) -> &'static str {
        FP_ERR_NAMES[self as usize]
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FpEvent {
    pub kind: FpErr,
    pub op: &'static str,
    pub a: u64,
    pub b: Option<u64>,
    pub c: Option<u64>,
    pub result: u64,
    pub size: u8,
    pub pc: u64,
    pub icount: u64,
    /// Integer result of a float -> integer conversion (raw 32-bit pattern, sign-extended).
    pub int_result: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct FpDiag {
    pub(crate) actions: [FpAction; 8],
    pub counts: [u64; 8],
    pub first: Vec<FpEvent>,
    /// Event that requested a pause/stop (consumed by the environment).
    pub trap: Option<(FpEvent, FpAction)>,
    /// (pc, icount) of a paused instruction: when it is re-executed on resume, its events are
    /// neither counted again nor trapped (covers multi-helper instructions like VMLA).
    pub resume_at: Option<(u64, u64)>,
    pub max_records: usize,
    any: bool,
}
impl Default for FpDiag {
    fn default() -> Self {
        FpDiag {
            actions: [FpAction::Ignore; 8],
            counts: [0; 8],
            first: vec![],
            trap: None,
            resume_at: None,
            max_records: 32,
            any: false,
        }
    }
}

impl FpDiag {
    pub fn set_action(&mut self, name: &str, action: FpAction) -> Result<(), String> {
        if name == "all" {
            self.actions.fill(action);
        } else {
            let i = FP_ERR_NAMES
                .iter()
                .position(|&n| n == name)
                .ok_or_else(|| format!("unknown fp error kind {name}"))?;
            self.actions[i] = action;
        }
        self.any = self.actions.iter().any(|&a| a != FpAction::Ignore);
        Ok(())
    }
    pub(super) fn enabled(&self) -> bool {
        self.any
    }
    pub fn actions(&self) -> &[FpAction; 8] {
        &self.actions
    }
}
thread_local! {static ACTIVE: std::cell::Cell<*mut FpDiag> = const {std::cell::Cell::new(std::ptr::null_mut())};}
struct Restore(*mut FpDiag);
impl Drop for Restore {
    fn drop(&mut self) {
        ACTIVE.set(self.0);
    }
}
pub(super) fn scoped<T>(diag: &mut FpDiag, f: impl FnOnce() -> T) -> T {
    // Disabled helpers are separately monomorphized and never consult ACTIVE,
    // including when called from inside another Core's active scope.
    if !diag.enabled() {
        return f();
    }
    let ptr = diag as *mut FpDiag;
    let _restore = Restore(ACTIVE.replace(ptr));
    f()
}
fn report(
    cpu: &mut Cpu,
    op: &'static str,
    ins: &[u64],
    sz: u8,
    r: u64,
    events: u8,
    int_result: Option<i64>,
) -> bool {
    if events == 0 {
        return false;
    }
    // SAFETY: scoped holds the unique borrow through synchronous VM execution.
    // No user callbacks or nested VM entry occur while this reference exists.
    let Some(d) = (unsafe { ACTIVE.get().as_mut() }) else {
        return false;
    };
    let pc = cpu.read_pc();
    let icount = cpu.icount().saturating_sub(1);
    if d.resume_at == Some((pc, icount)) {
        return false;
    }
    d.resume_at = None;
    for kind in [
        FpErr::DivByZero,
        FpErr::Invalid,
        FpErr::Overflow,
        FpErr::Underflow,
        FpErr::ConvertRange,
        FpErr::NanOperand,
        FpErr::DenormalInput,
        FpErr::Inexact,
    ] {
        let k = kind as usize;
        let action = d.actions[k];
        if events & (1 << k) == 0 || action == FpAction::Ignore {
            continue;
        }
        d.counts[k] = d.counts[k].saturating_add(1);
        let ev = FpEvent {
            kind,
            op,
            a: ins[0],
            b: ins.get(1).copied(),
            c: ins.get(2).copied(),
            result: r,
            size: sz,
            pc,
            icount,
            int_result,
        };
        if d.first.len() < d.max_records {
            d.first.push(ev.clone());
        }
        if action == FpAction::Stop || (action == FpAction::Pause && d.trap.is_none()) {
            d.trap = Some((ev, action));
        }
    }
    if d.trap.is_some() {
        cpu.exception.code = ExceptionCode::Environment as u32;
        cpu.exception.value = 0xf90000;
        true
    } else {
        false
    }
}

fn events(flags: u32, nan: bool, invalid: bool, integer: bool) -> u8 {
    let mut e = 0;
    for (hit, kind) in [
        (nan, FpErr::NanOperand),
        (integer && flags & IOC != 0, FpErr::ConvertRange),
        (
            !integer && !nan && (invalid || flags & IOC != 0),
            FpErr::Invalid,
        ),
        (flags & DZC != 0, FpErr::DivByZero),
        (flags & OFC != 0, FpErr::Overflow),
        (flags & UFC != 0, FpErr::Underflow),
        (flags & IDC != 0, FpErr::DenormalInput),
        (flags & IXC != 0, FpErr::Inexact),
    ] {
        if hit {
            e |= 1 << (kind as u8);
        }
    }
    e
}

#[derive(Copy, Clone)]
struct FpRegs {
    fpscr: VarNode,
    fp_fast: VarNode,
    fp_pending: VarNode,
}

static FP_REGS: OnceLock<FpRegs> = OnceLock::new();

#[inline]
fn fp_regs(cpu: &Cpu) -> FpRegs {
    let r = *FP_REGS.get_or_init(|| FpRegs {
        fpscr: cpu.arch.sleigh.get_varnode("fpscr").unwrap(),
        fp_fast: cpu.arch.sleigh.get_varnode("_fp_fast").unwrap(),
        fp_pending: cpu.arch.sleigh.get_varnode("_fp_pending").unwrap(),
    });
    debug_assert_eq!(r.fpscr, cpu.arch.sleigh.get_varnode("fpscr").unwrap());
    debug_assert_eq!(r.fp_fast, cpu.arch.sleigh.get_varnode("_fp_fast").unwrap());
    debug_assert_eq!(
        r.fp_pending,
        cpu.arch.sleigh.get_varnode("_fp_pending").unwrap()
    );
    r
}

/// Mask for FPSCR bits that must be zero for host-SSE fast path (FZ=0 and RMode=RN(0)).
const FAST_MODE_MASK: u32 = FZ | (3 << 22);

/// Per-operation context derived from FPSCR.
struct Ctx {
    regs: FpRegs,
    fz: bool,
    dn: bool,
    ahp: bool,
    rm: u8,
    flags: u32,
}

impl Ctx {
    #[inline]
    fn from_fpscr(regs: FpRegs, f: u32) -> Self {
        Ctx {
            regs,
            fz: f & FZ != 0,
            dn: f & DN != 0,
            ahp: f & AHP != 0,
            rm: sf_rounding(((f >> 22) & 3) as u64),
            flags: 0,
        }
    }
    #[inline]
    fn new(cpu: &Cpu) -> Self {
        let regs = fp_regs(cpu);
        let f = cpu.read_var::<u32>(regs.fpscr);
        Self::from_fpscr(regs, f)
    }
    #[inline]
    fn finish(self, cpu: &mut Cpu) {
        if self.flags != 0 {
            let p = self.regs.fp_pending;
            cpu.write_var(p, cpu.read_var::<u32>(p) | self.flags);
        }
    }
    /// Write the result. If the destination is twice the operand size the SLEIGH patch asked for
    /// "packed" output: result in the low half, FPSCR flag bits in the high half (folded into
    /// FPSCR by explicit p-code, no second helper call). Otherwise flags go to SimFPStatus.
    #[inline]
    fn emit(self, cpu: &mut Cpu, dst: VarNode, r: u64, sz: u8) {
        self.emit_op::<false>(cpu, dst, r, sz, "", &[])
    }
    /// `emit` with diagnostics: `op` names the operation, `ins` are the raw (unflushed) operands.
    #[inline]
    fn emit_op<const DIAG: bool>(
        self,
        cpu: &mut Cpu,
        dst: VarNode,
        r: u64,
        sz: u8,
        op: &'static str,
        ins: &[u64],
    ) {
        if !ins.is_empty()
            && DIAG
            && report(
                cpu,
                op,
                ins,
                sz,
                r,
                events(
                    self.flags,
                    ins.iter().any(|&x| is_nan(classify(x, sz))),
                    is_nan(classify(r, sz)),
                    false,
                ),
                None,
            )
        {
            return;
        }
        if sz == 4 && dst.size == 8 {
            cpu.write_trunc(dst, (r & 0xffff_ffff) | ((self.flags as u64) << 32));
        } else {
            self.finish(cpu);
            cpu.write_trunc(dst, r);
        }
    }
}

#[inline]
fn emit_fast(cpu: &mut Cpu, regs: FpRegs, dst: VarNode, r: u64, fl: u32, sz: u8) {
    if sz == 4 && dst.size == 8 {
        cpu.write_trunc(dst, (r & 0xffff_ffff) | ((fl as u64) << 32));
    } else {
        if fl != 0 {
            let p = regs.fp_pending;
            cpu.write_var(p, cpu.read_var::<u32>(p) | fl);
        }
        cpu.write_trunc(dst, r);
    }
}

// ---------------------------------------------------------------------------------------------
// Fast path (f32 & f64, RN, FZ=0, finite inputs). Each function returns None when the case needs
// SoftFloat (non-finite or NaN results, overflow/underflow boundaries, inexact detection not
// provable cheaply). When `FPSCR.IXC` is already set (`ixc_set == true`), exact inexactness
// re-checks (TwoSum / f64 back-multiplication) are skipped whenever overflow/underflow are ruled
// out, matching QEMU's hardfloat sticky-IXC shortcut with zero precision loss.
// Exactness arguments:
//  * add/sub: TwoSum gives the exact rounding error of an RN sum (no overflow) -> IXC. A sum of
//    two floats whose exact value is below min-normal is exact (Sterbenz/subnormal granularity),
//    so add/sub never sets UFC.
//  * mul / fma product (f32): the product of two 24-bit significands fits in f64 exactly; when
//    `ixc_set` and |r| > min_normal (or exact zero from a zero operand), UFC/OFC are impossible.
//  * div / sqrt: q*b and r*r are exact in f64 for f32 inputs; when `ixc_set` and result is
//    strictly normal finite, UFC/OFC are impossible.
// ---------------------------------------------------------------------------------------------
const F32_MIN_NORMAL: f64 = 1.1754943508222875e-38; // 2^-126
const F32_MIN_NORMAL_BITS: u32 = 0x0080_0000;
const F32_INF_BITS: u32 = 0x7f80_0000;
const F32_MAG_MASK: u32 = 0x7fff_ffff;
const F64_MIN_NORMAL_BITS: u64 = 0x0010_0000_0000_0000;
const F64_INF_BITS: u64 = 0x7ff0_0000_0000_0000;
const F64_MAG_MASK: u64 = 0x7fff_ffff_ffff_ffff;

#[inline]
fn fin32(x: u64) -> bool {
    (x as u32 & F32_INF_BITS) != F32_INF_BITS
}
#[inline]
fn fin64(x: u64) -> bool {
    (x & F64_INF_BITS) != F64_INF_BITS
}
#[inline]
fn f(x: u64) -> f32 {
    f32::from_bits(x as u32)
}
#[inline]
fn fast_add(a: u64, b: u64, sub: bool, ixc_set: bool) -> Option<(u64, u32)> {
    if !fin32(a) || !fin32(b) {
        return None;
    }
    let (x, y) = (f(a), if sub { -f(b) } else { f(b) });
    let s = x + y;
    if !s.is_finite() {
        return None;
    }
    if ixc_set {
        return Some((s.to_bits() as u64, 0));
    }
    let bb = s - x;
    let err = (x - (s - bb)) + (y - bb);
    Some((s.to_bits() as u64, if err != 0.0 { IXC } else { 0 }))
}
#[inline]
fn fast_mul(a: u64, b: u64, ixc_set: bool) -> Option<(u64, u32)> {
    if !fin32(a) || !fin32(b) {
        return None;
    }
    if ixc_set {
        let r = f(a) * f(b);
        let rabs = r.to_bits() & F32_MAG_MASK;
        if (rabs > F32_MIN_NORMAL_BITS && rabs < F32_INF_BITS)
            || (rabs == 0 && ((a as u32 & F32_MAG_MASK) == 0 || (b as u32 & F32_MAG_MASK) == 0))
        {
            return Some((r.to_bits() as u64, 0));
        }
    }
    let p = f(a) as f64 * f(b) as f64;
    let r = p as f32;
    if !r.is_finite() {
        return None;
    }
    let inexact = r as f64 != p;
    let tiny = p != 0.0 && p.abs() < F32_MIN_NORMAL;
    let fl = if inexact {
        IXC | if tiny { UFC } else { 0 }
    } else {
        0
    };
    Some((r.to_bits() as u64, fl))
}
#[inline]
fn fast_div(a: u64, b: u64, ixc_set: bool) -> Option<(u64, u32)> {
    if !fin32(a) || !fin32(b) || b as u32 & F32_MAG_MASK == 0 {
        return None;
    }
    let (x, y) = (f(a), f(b));
    let q = x / y;
    let qabs = q.to_bits() & F32_MAG_MASK;
    if qabs >= F32_INF_BITS
        || (qabs <= F32_MIN_NORMAL_BITS && (qabs != 0 || (a as u32 & F32_MAG_MASK) != 0))
    {
        return None;
    }
    if ixc_set {
        return Some((q.to_bits() as u64, 0));
    }
    let inexact = q as f64 * y as f64 != x as f64;
    Some((q.to_bits() as u64, if inexact { IXC } else { 0 }))
}
#[inline]
fn fast_sqrt(a: u64, ixc_set: bool) -> Option<(u64, u32)> {
    let x = f(a);
    if !fin32(a) || (x < 0.0) {
        return None;
    }
    let r = x.sqrt();
    if ixc_set {
        return Some((r.to_bits() as u64, 0));
    }
    let inexact = r as f64 * r as f64 != x as f64;
    Some((r.to_bits() as u64, if inexact { IXC } else { 0 }))
}
/// addend + op1*op2, single rounding.
#[inline]
fn fast_fma(c: u64, a: u64, b: u64, ixc_set: bool) -> Option<(u64, u32)> {
    if !fin32(a) || !fin32(b) || !fin32(c) {
        return None;
    }
    let p = f(a) as f64 * f(b) as f64; // exact
    let z = f(c) as f64;
    let s = p + z;
    let bb = s - p;
    let err = (p - (s - bb)) + (z - bb);
    if err != 0.0 {
        return None; // exact sum not representable in f64: let SoftFloat round it
    }
    let r = s as f32;
    if !r.is_finite() {
        return None;
    }
    if ixc_set && (r.to_bits() & F32_MAG_MASK) > F32_MIN_NORMAL_BITS {
        return Some((r.to_bits() as u64, 0));
    }
    let inexact = r as f64 != s;
    let tiny = s != 0.0 && s.abs() < F32_MIN_NORMAL;
    let fl = if inexact {
        IXC | if tiny { UFC } else { 0 }
    } else {
        0
    };
    Some((r.to_bits() as u64, fl))
}
#[inline]
fn fast_add64(a: u64, b: u64, sub: bool, ixc_set: bool) -> Option<(u64, u32)> {
    if !fin64(a) || !fin64(b) {
        return None;
    }
    let (x, y) = (
        f64::from_bits(a),
        if sub {
            -f64::from_bits(b)
        } else {
            f64::from_bits(b)
        },
    );
    let s = x + y;
    if !s.is_finite() {
        return None;
    }
    if ixc_set {
        return Some((s.to_bits(), 0));
    }
    // Guard TwoSum against intermediate overflow near f64::MAX.
    if (s.to_bits() & F64_INF_BITS) >= 0x7fd0_0000_0000_0000 {
        return None;
    }
    let bb = s - x;
    let err = (x - (s - bb)) + (y - bb);
    Some((s.to_bits(), if err != 0.0 { IXC } else { 0 }))
}
#[inline]
fn fast_mul64(a: u64, b: u64, ixc_set: bool) -> Option<(u64, u32)> {
    if !ixc_set || !fin64(a) || !fin64(b) {
        return None;
    }
    let r = f64::from_bits(a) * f64::from_bits(b);
    let rabs = r.to_bits() & F64_MAG_MASK;
    if (rabs > F64_MIN_NORMAL_BITS && rabs < F64_INF_BITS)
        || (rabs == 0 && ((a & F64_MAG_MASK) == 0 || (b & F64_MAG_MASK) == 0))
    {
        Some((r.to_bits(), 0))
    } else {
        None
    }
}
#[inline]
fn fast_div64(a: u64, b: u64, ixc_set: bool) -> Option<(u64, u32)> {
    if !ixc_set || !fin64(a) || !fin64(b) || (b & F64_MAG_MASK) == 0 {
        return None;
    }
    let q = f64::from_bits(a) / f64::from_bits(b);
    let qabs = q.to_bits() & F64_MAG_MASK;
    if (qabs > F64_MIN_NORMAL_BITS && qabs < F64_INF_BITS) || (qabs == 0 && (a & F64_MAG_MASK) == 0)
    {
        Some((q.to_bits(), 0))
    } else {
        None
    }
}
#[inline]
fn fast_sqrt64(a: u64, ixc_set: bool) -> Option<(u64, u32)> {
    if !ixc_set || !fin64(a) {
        return None;
    }
    let x = f64::from_bits(a);
    if x < 0.0 {
        return None;
    }
    Some((x.sqrt().to_bits(), 0))
}

/// Run a SoftFloat operation with rounding mode `rm`, returning (result, FPSCR flag bits).
fn sf<R>(rm: u8, f: impl FnOnce() -> R) -> (R, u32) {
    unsafe {
        sim_sf_begin(rm);
        let r = f();
        (r, map_sf_flags(sim_sf_flags()))
    }
}

// ---------------------------------------------------------------------------------------------
// Format helpers (sz = 2, 4 or 8 bytes)
// ---------------------------------------------------------------------------------------------
#[derive(Copy, Clone, PartialEq, Debug)]
enum Ty {
    Zero,
    Denorm,
    Normal,
    Inf,
    QNaN,
    SNaN,
}

fn frac_bits(sz: u8) -> u32 {
    match sz {
        2 => 10,
        4 => 23,
        _ => 52,
    }
}
fn sign_bit(sz: u8) -> u64 {
    1u64 << (sz as u32 * 8 - 1)
}
fn exp_mask(sz: u8) -> u64 {
    (sign_bit(sz) - 1) & !((1u64 << frac_bits(sz)) - 1)
}
fn frac_mask(sz: u8) -> u64 {
    (1u64 << frac_bits(sz)) - 1
}
fn quiet_bit(sz: u8) -> u64 {
    1u64 << (frac_bits(sz) - 1)
}
fn default_nan(sz: u8) -> u64 {
    exp_mask(sz) | quiet_bit(sz)
}
fn classify(x: u64, sz: u8) -> Ty {
    let e = x & exp_mask(sz);
    let f = x & frac_mask(sz);
    if e == 0 {
        if f == 0 {
            Ty::Zero
        } else {
            Ty::Denorm
        }
    } else if e == exp_mask(sz) {
        if f == 0 {
            Ty::Inf
        } else if f & quiet_bit(sz) != 0 {
            Ty::QNaN
        } else {
            Ty::SNaN
        }
    } else {
        Ty::Normal
    }
}
fn is_nan(t: Ty) -> bool {
    matches!(t, Ty::QNaN | Ty::SNaN)
}

/// Exact conversion of a non-NaN value to f64 (for comparisons and fixed-point scaling).
fn to_f64(x: u64, sz: u8) -> f64 {
    match sz {
        2 => f64::from_bits(unsafe { f16_to_f64(F16(x as u16)) }.0),
        4 => f32::from_bits(x as u32) as f64,
        _ => f64::from_bits(x),
    }
}

impl Ctx {
    /// FPUnpack input flush: denormal -> signed zero and IDC when FZ (single/double only).
    fn flush_in(&mut self, x: u64, sz: u8) -> u64 {
        if self.fz && sz != 2 && classify(x, sz) == Ty::Denorm {
            self.flags |= IDC;
            x & sign_bit(sz)
        } else {
            x
        }
    }
    /// FPProcessNaN.
    fn process_nan(&mut self, x: u64, sz: u8) -> u64 {
        if classify(x, sz) == Ty::SNaN {
            self.flags |= IOC;
        }
        if self.dn {
            default_nan(sz)
        } else {
            x | quiet_bit(sz)
        }
    }
    fn nans(&mut self, ops: &[u64], sz: u8) -> Option<u64> {
        for &x in ops {
            if classify(x, sz) == Ty::SNaN {
                return Some(self.process_nan(x, sz));
            }
        }
        for &x in ops {
            if classify(x, sz) == Ty::QNaN {
                return Some(self.process_nan(x, sz));
            }
        }
        None
    }
    /// FPRound with FZ: if the exact result is below the minimum normal it becomes a signed zero
    /// and only UFC is raised. Truncation preserves "below min-normal" exactly, so a round-to-zero
    /// evaluation decides that before the real one.
    fn round(&mut self, sz: u8, op: impl Fn() -> u64) -> u64 {
        if self.fz && sz != 2 {
            let (t, fl) = sf(SF_MIN_MAG, &op);
            let exact_zero = t & !sign_bit(sz) == 0 && fl & IXC == 0;
            if t & exp_mask(sz) == 0 && !exact_zero {
                self.flags |= UFC;
                return t & sign_bit(sz);
            }
        }
        let (r, fl) = sf(self.rm, op);
        self.flags |= fl;
        r
    }
}

fn rd(cpu: &mut Cpu, v: Value) -> u64 {
    cpu.read_dynamic(v).zxt()
}
fn unimplemented(cpu: &mut Cpu, what: u64) {
    cpu.exception.code = ExceptionCode::InvalidFloatSize as u32;
    cpu.exception.value = what;
}

// ---------------------------------------------------------------------------------------------
// Arithmetic
// ---------------------------------------------------------------------------------------------
#[derive(Copy, Clone)]
enum Bin {
    Add,
    Sub,
    Mul,
    Div,
}

fn binop<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2], op: Bin) {
    let sz = args[0].size();
    if sz != 4 && sz != 8 {
        return unimplemented(cpu, sz as u64);
    }
    let regs = fp_regs(cpu);
    let fpscr = cpu.read_var::<u32>(regs.fpscr);
    let (ra, rb) = (rd(cpu, args[0]), rd(cpu, args[1]));
    if (fpscr & FAST_MODE_MASK) == 0 && cpu.read_var::<u8>(regs.fp_fast) != 0 && !DIAG {
        let ixc = fpscr & IXC != 0;
        let r = if sz == 4 {
            match op {
                Bin::Add => fast_add(ra, rb, false, ixc),
                Bin::Sub => fast_add(ra, rb, true, ixc),
                Bin::Mul => fast_mul(ra, rb, ixc),
                Bin::Div => fast_div(ra, rb, ixc),
            }
        } else {
            match op {
                Bin::Add => fast_add64(ra, rb, false, ixc),
                Bin::Sub => fast_add64(ra, rb, true, ixc),
                Bin::Mul => fast_mul64(ra, rb, ixc),
                Bin::Div => fast_div64(ra, rb, ixc),
            }
        };
        if let Some((r, fl)) = r {
            emit_fast(cpu, regs, dst, r, fl, sz);
            return;
        }
    }

    let mut c = Ctx::from_fpscr(regs, fpscr);
    let name = match op {
        Bin::Add => "add",
        Bin::Sub => "sub",
        Bin::Mul => "mul",
        Bin::Div => "div",
    };
    let a = c.flush_in(ra, sz);
    let b = c.flush_in(rb, sz);
    let r = match c.nans(&[a, b], sz) {
        Some(n) => n,
        None => c.round(sz, || unsafe {
            if sz == 4 {
                let (x, y) = (F32(a as u32), F32(b as u32));
                (match op {
                    Bin::Add => f32_add(x, y),
                    Bin::Sub => f32_sub(x, y),
                    Bin::Mul => f32_mul(x, y),
                    Bin::Div => f32_div(x, y),
                })
                .0 as u64
            } else {
                let (x, y) = (F64(a), F64(b));
                (match op {
                    Bin::Add => f64_add(x, y),
                    Bin::Sub => f64_sub(x, y),
                    Bin::Mul => f64_mul(x, y),
                    Bin::Div => f64_div(x, y),
                })
                .0
            }
        }),
    };
    c.emit_op::<DIAG>(cpu, dst, r, sz, name, &[ra, rb]);
}
fn sim_add<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    binop::<DIAG>(cpu, dst, args, Bin::Add)
}
fn sim_sub<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    binop::<DIAG>(cpu, dst, args, Bin::Sub)
}
fn sim_mul<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    binop::<DIAG>(cpu, dst, args, Bin::Mul)
}
fn sim_div<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    binop::<DIAG>(cpu, dst, args, Bin::Div)
}

fn sim_sqrt<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let sz = args[0].size();
    if sz != 4 && sz != 8 {
        return unimplemented(cpu, sz as u64);
    }
    let regs = fp_regs(cpu);
    let fpscr = cpu.read_var::<u32>(regs.fpscr);
    let ra = rd(cpu, args[0]);
    if (fpscr & FAST_MODE_MASK) == 0 && cpu.read_var::<u8>(regs.fp_fast) != 0 && !DIAG {
        let ixc = fpscr & IXC != 0;
        let r = if sz == 4 {
            fast_sqrt(ra, ixc)
        } else {
            fast_sqrt64(ra, ixc)
        };
        if let Some((r, fl)) = r {
            emit_fast(cpu, regs, dst, r, fl, sz);
            return;
        }
    }

    let mut c = Ctx::from_fpscr(regs, fpscr);
    let a = c.flush_in(ra, sz);
    let r = match c.nans(&[a], sz) {
        Some(n) => n,
        None => c.round(sz, || unsafe {
            if sz == 4 {
                f32_sqrt(F32(a as u32)).0 as u64
            } else {
                f64_sqrt(F64(a)).0
            }
        }),
    };
    c.emit_op::<DIAG>(cpu, dst, r, sz, "sqrt", &[ra]);
}

/// SimFPMulAdd(addend, op1, op2) = addend + op1*op2 with a single rounding (FPMulAdd).
fn sim_muladd<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let sz = args[0].size();
    if sz != 4 && sz != 8 {
        return unimplemented(cpu, sz as u64);
    }
    let regs = fp_regs(cpu);
    let fpscr = cpu.read_var::<u32>(regs.fpscr);
    let (rz, ra, rb) = (
        rd(cpu, args[0]),
        rd(cpu, args[1]),
        cpu.args[0] as u64 & (sign_bit(sz) | (sign_bit(sz) - 1)),
    );
    if sz == 4 && (fpscr & FAST_MODE_MASK) == 0 && cpu.read_var::<u8>(regs.fp_fast) != 0 && !DIAG {
        if let Some((r, fl)) = fast_fma(rz, ra, rb, fpscr & IXC != 0) {
            emit_fast(cpu, regs, dst, r, fl, sz);
            return;
        }
    }

    let mut c = Ctx::from_fpscr(regs, fpscr);
    let addend = c.flush_in(rz, sz);
    let op1 = c.flush_in(ra, sz);
    let op2 = c.flush_in(rb, sz);
    let (t1, t2) = (classify(op1, sz), classify(op2, sz));
    let inf_zero = (t1 == Ty::Inf && t2 == Ty::Zero) || (t1 == Ty::Zero && t2 == Ty::Inf);
    let mut r = c.nans(&[addend, op1, op2], sz);
    if classify(addend, sz) == Ty::QNaN && inf_zero {
        c.flags |= IOC;
        r = Some(default_nan(sz));
    }
    let r = match r {
        Some(n) => n,
        None => c.round(sz, || unsafe {
            if sz == 4 {
                f32_mulAdd(F32(op1 as u32), F32(op2 as u32), F32(addend as u32)).0 as u64
            } else {
                f64_mulAdd(F64(op1), F64(op2), F64(addend)).0
            }
        }),
    };
    c.emit_op::<DIAG>(cpu, dst, r, sz, "fma", &[ra, rb, rz]);
}

/// `cmp = SimFPCompare(op1, op2, signal_on_qnan)`: FPCompare; returns NZCV in bits [31:28].
/// The SLEIGH patch then does `fpscr = SimFPStatus(fpscr); fpscr = (fpscr & 0x0fffffff) | cmp;`
/// so every FPSCR write is explicit p-code.
fn sim_compare<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let sz = args[0].size();
    let regs = fp_regs(cpu);
    let fpscr = cpu.read_var::<u32>(regs.fpscr);
    let (ra, rb) = (rd(cpu, args[0]), rd(cpu, args[1]));
    if (fpscr & FZ) == 0 {
        if sz == 4 && fin32(ra) && fin32(rb) {
            let (x, y) = (f(ra), f(rb));
            let nzcv: u32 = if x == y {
                0b0110
            } else if x < y {
                0b1000
            } else {
                0b0010
            };
            cpu.write_trunc(dst, (nzcv << 28) as u64);
            return;
        }
        if sz == 8 && fin64(ra) && fin64(rb) {
            let (x, y) = (f64::from_bits(ra), f64::from_bits(rb));
            let nzcv: u32 = if x == y {
                0b0110
            } else if x < y {
                0b1000
            } else {
                0b0010
            };
            cpu.write_trunc(dst, (nzcv << 28) as u64);
            return;
        }
    }
    let mut c = Ctx::from_fpscr(regs, fpscr);
    let quiet_exc = cpu.args[0] != 0;
    let a = c.flush_in(ra, sz);
    let b = c.flush_in(rb, sz);
    let (ta, tb) = (classify(a, sz), classify(b, sz));
    let nzcv: u32 = if is_nan(ta) || is_nan(tb) {
        if ta == Ty::SNaN || tb == Ty::SNaN || quiet_exc {
            c.flags |= IOC;
        }
        0b0011
    } else {
        let (x, y) = (to_f64(a, sz), to_f64(b, sz));
        if x == y {
            0b0110
        } else if x < y {
            0b1000
        } else {
            0b0010
        }
    };
    // Flags are returned in the low bits together with NZCV (one helper call, explicit FPSCR
    // dataflow: `fpscr = (fpscr & 0x0fffffff) | result`).
    if DIAG
        && report(
            cpu,
            if quiet_exc { "cmpe" } else { "cmp" },
            &[ra, rb],
            sz,
            u64::from(nzcv << 28),
            events(c.flags, is_nan(ta) || is_nan(tb), false, false),
            None,
        )
    {
        return;
    }
    cpu.write_trunc(dst, ((nzcv << 28) | c.flags) as u64);
}

/// `fpscr = SimFPStatus(fpscr)`: fold the cumulative exception flags of this instruction.
fn sim_status(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let v = rd(cpu, args[0]) as u32;
    let p = fp_regs(cpu).fp_pending;
    let pending = cpu.read_var::<u32>(p);
    if pending != 0 {
        cpu.write_var(p, 0u32);
    }
    cpu.write_trunc(dst, (v | pending) as u64);
}

// ---------------------------------------------------------------------------------------------
// Min/max, round to integral
// ---------------------------------------------------------------------------------------------
fn minmax(c: &mut Ctx, a: u64, b: u64, sz: u8, max: bool, num: bool) -> u64 {
    let mut a = c.flush_in(a, sz);
    let mut b = c.flush_in(b, sz);
    if num {
        // FPMaxNum/FPMinNum: a single quiet NaN is replaced by the infinity that loses.
        let inf = exp_mask(sz) | if max { sign_bit(sz) } else { 0 };
        let (ta, tb) = (classify(a, sz), classify(b, sz));
        if ta == Ty::QNaN && tb != Ty::QNaN {
            a = inf;
        } else if ta != Ty::QNaN && tb == Ty::QNaN {
            b = inf;
        }
    }
    if let Some(n) = c.nans(&[a, b], sz) {
        return n;
    }
    let (x, y) = (to_f64(a, sz), to_f64(b, sz));
    if x == 0.0 && y == 0.0 {
        // +0 > -0
        let s = if max { a & b } else { a | b };
        return s & sign_bit(sz);
    }
    let pick_a = if max { x > y } else { x < y };
    // FPRound of an already-representable operand: no flags (inputs were flushed already).
    if pick_a {
        a
    } else {
        b
    }
}
fn fp_minmax<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2], max: bool) {
    let sz = dst.size;
    if sz != 4 && sz != 8 {
        return unimplemented(cpu, sz as u64);
    }
    let mut c = Ctx::new(cpu);
    let (a, b) = (rd(cpu, args[0]), rd(cpu, args[1]));
    let r = minmax(&mut c, a, b, sz, max, true);
    if DIAG
        && report(
            cpu,
            "minmax",
            &[a, b],
            sz,
            r,
            events(
                c.flags,
                is_nan(classify(a, sz)) || is_nan(classify(b, sz)),
                false,
                false,
            ),
            None,
        )
    {
        return;
    }
    c.finish(cpu);
    cpu.write_trunc(dst, r);
}
fn fp_max_num<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    fp_minmax::<DIAG>(cpu, dst, args, true)
}
fn fp_min_num<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    fp_minmax::<DIAG>(cpu, dst, args, false)
}

/// FPRoundInt(op, N, rounding, exact): rounding = FPRounding enum (or raw FPSCR.RMode).
fn fp_round_int<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let sz = dst.size;
    if sz != 4 && sz != 8 {
        return unimplemented(cpu, sz as u64);
    }
    let rm = sf_rounding(cpu.args[0] as u64);
    let exact = cpu.args[1] != 0;
    let mut c = Ctx::new(cpu);
    let raw = rd(cpu, args[0]);
    let a = c.flush_in(raw, sz);
    let r = match classify(a, sz) {
        Ty::QNaN | Ty::SNaN => c.process_nan(a, sz),
        Ty::Zero | Ty::Inf => a,
        _ => {
            let (r, fl) = sf(rm, || unsafe {
                if sz == 4 {
                    f32_roundToInt(F32(a as u32), rm, exact).0 as u64
                } else {
                    f64_roundToInt(F64(a), rm, exact).0
                }
            });
            c.flags |= fl;
            r
        }
    };
    if DIAG
        && report(
            cpu,
            "round",
            &[raw],
            sz,
            r,
            events(c.flags, is_nan(classify(a, sz)), false, false),
            None,
        )
    {
        return;
    }
    c.finish(cpu);
    cpu.write_trunc(dst, r);
}
fn fp_convert_inexact(cpu: &mut Cpu, dst: VarNode, _: [Value; 2]) {
    // Only used by Advanced SIMD VRINTX (not present on M-profile); flags are handled by
    // FPRoundInt(exact=1) + SimFPStatus.
    cpu.write_trunc(dst, 0u64);
}

// ---------------------------------------------------------------------------------------------
// Conversions
// ---------------------------------------------------------------------------------------------

/// FPToFixed: float `x` (size `sz`) -> integer of `out_bits` with `fbits` fraction bits.
fn to_fixed(c: &mut Ctx, x: u64, sz: u8, out_bits: u32, fbits: u32, unsigned: bool, rm: u8) -> u64 {
    let x = c.flush_in(x, sz);
    let t = classify(x, sz);
    if is_nan(t) {
        c.flags |= IOC;
        return 0;
    }
    let neg = x & sign_bit(sz) != 0;
    let (min, max): (i128, i128) = if unsigned {
        (0, (1i128 << out_bits) - 1)
    } else {
        (-(1i128 << (out_bits - 1)), (1i128 << (out_bits - 1)) - 1)
    };
    let sat = |c: &mut Ctx, neg: bool| {
        c.flags |= IOC;
        (if neg { min } else { max }) as u64
    };
    if t == Ty::Inf {
        return sat(c, neg) & mask(out_bits);
    }
    // value * 2^fbits is exact in f64 for every f32 input and for f64 inputs in range.
    let v = to_f64(x, sz) * 2f64.powi(fbits as i32);
    let (i, fl) = sf(rm, || unsafe { f64_to_i64(F64(v.to_bits()), rm, true) });
    if fl & IOC != 0 {
        return sat(c, neg) & mask(out_bits);
    }
    let i = i as i128;
    if i < min || i > max {
        return sat(c, i < 0) & mask(out_bits);
    }
    c.flags |= fl & IXC;
    (i as u64) & mask(out_bits)
}
fn mask(bits: u32) -> u64 {
    if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    }
}

/// FixedToFP: integer (low `in_bits` of `raw`) with `fbits` fraction bits -> float of `dst_sz`.
fn from_fixed(
    c: &mut Ctx,
    raw: u64,
    in_bits: u32,
    fbits: u32,
    unsigned: bool,
    dst_sz: u8,
    rm: u8,
) -> u64 {
    let raw = raw & mask(in_bits);
    let iv: i128 = if unsigned {
        raw as i128
    } else {
        ((raw << (64 - in_bits)) as i64 >> (64 - in_bits)) as i128
    };
    // |iv| < 2^32 so the scaled value is exact in f64; one rounding to the destination.
    let v = (iv as f64) / 2f64.powi(fbits as i32);
    let vb = F64(v.to_bits());
    let (r, fl) = match dst_sz {
        8 => (vb.0, 0),
        4 => sf(rm, || unsafe { f64_to_f32(vb).0 as u64 }),
        _ => sf(rm, || unsafe { f64_to_f16(vb).0 as u64 }),
    };
    c.flags |= fl;
    r
}

fn ext_signed(v: u64, bits: u32, unsigned: bool) -> u64 {
    if unsigned || bits >= 64 {
        v
    } else {
        ((v << (64 - bits)) as i64 >> (64 - bits)) as u64
    }
}

/// Float -> 32-bit integer, rounding given as FPRounding enum / raw RMode.
fn float_to_int<const DIAG: bool>(
    cpu: &mut Cpu,
    dst: VarNode,
    args: [Value; 2],
    rm_arm: u64,
    unsigned: bool,
) {
    let sz = args[0].size();
    let mut c = Ctx::new(cpu);
    let x = rd(cpu, args[0]);
    let out_bits = (dst.size as u32 * 8).min(32);
    let r = to_fixed(&mut c, x, sz, out_bits, 0, unsigned, sf_rounding(rm_arm));
    if DIAG
        && report(
            cpu,
            "to_int",
            &[x],
            sz,
            r,
            events(c.flags, is_nan(classify(x, sz)), false, true),
            Some(r as u32 as i32 as i64),
        )
    {
        return;
    }
    c.finish(cpu);
    cpu.write_trunc(dst, r);
}

fn vector_float_to_signed<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let rm = rd(cpu, args[1]);
    float_to_int::<DIAG>(cpu, dst, args, rm, false)
}
fn vector_float_to_unsigned<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let rm = rd(cpu, args[1]);
    float_to_int::<DIAG>(cpu, dst, args, rm, true)
}
fn float_to_signed_round<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let rm = rd(cpu, args[1]);
    float_to_int::<DIAG>(cpu, dst, args, rm, false)
}
fn float_to_unsigned_round<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let rm = rd(cpu, args[1]);
    float_to_int::<DIAG>(cpu, dst, args, rm, true)
}

/// VCVT.F32.S32/U32: integer -> float, FPSCR rounding (second operand = raw RMode).
fn int_to_float<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2], unsigned: bool) {
    let mut c = Ctx::new(cpu);
    let rm = sf_rounding(rd(cpu, args[1]));
    let in_bits = args[0].size() as u32 * 8;
    let raw = rd(cpu, args[0]);
    let r = from_fixed(&mut c, raw, in_bits, 0, unsigned, dst.size, rm);
    if DIAG
        && report(
            cpu,
            "from_int",
            &[raw],
            dst.size,
            r,
            events(c.flags, false, false, false),
            None,
        )
    {
        return;
    }
    c.finish(cpu);
    cpu.write_trunc(dst, r);
}
/// `fpr:8 = SimFPI2F(Sm, rmode, unsigned)`: VCVT.F32.{S,U}32 with packed flags (see Ctx::emit).
fn sim_i2f<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let unsigned = cpu.args[0] != 0;
    let regs = fp_regs(cpu);
    let rm_arm = rd(cpu, args[1]);
    let raw = rd(cpu, args[0]) & 0xffff_ffff;
    if rm_arm == 0 && cpu.read_var::<u8>(regs.fp_fast) != 0 && !DIAG {
        let v: f64 = if unsigned {
            raw as f64
        } else {
            raw as u32 as i32 as f64
        };
        let r = v as f32; // single RN rounding of an exact value
        let ixc = cpu.read_var::<u32>(regs.fpscr) & IXC != 0;
        let fl = if !ixc && r as f64 != v { IXC } else { 0 };
        emit_fast(cpu, regs, dst, r.to_bits() as u64, fl, 4);
        return;
    }

    let mut c = Ctx::new(cpu);
    let r = from_fixed(&mut c, raw, 32, 0, unsigned, 4, sf_rounding(rm_arm));
    if DIAG
        && report(
            cpu,
            "from_int",
            &[raw],
            4,
            r,
            events(c.flags, false, false, false),
            None,
        )
    {
        return;
    }
    c.emit(cpu, dst, r, 4);
}

fn vector_signed_to_float<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    int_to_float::<DIAG>(cpu, dst, args, false)
}
fn vector_unsigned_to_float<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    int_to_float::<DIAG>(cpu, dst, args, true)
}

/// VectorFloatTo{Signed,Unsigned}Fixed(Xd, size) with arg0 = fbits: round toward zero, result
/// extended to the register width.
fn float_to_fixed_v<const DIAG: bool>(
    cpu: &mut Cpu,
    dst: VarNode,
    args: [Value; 2],
    unsigned: bool,
) {
    let sz = args[0].size();
    let bits = rd(cpu, args[1]) as u32;
    let fbits = cpu.args[0] as u32;
    let mut c = Ctx::new(cpu);
    let x = rd(cpu, args[0]);
    let r = to_fixed(&mut c, x, sz, bits, fbits, unsigned, SF_MIN_MAG);
    if DIAG
        && report(
            cpu,
            "to_fixed",
            &[x],
            sz,
            r,
            events(c.flags, is_nan(classify(x, sz)), false, true),
            Some(r as u32 as i32 as i64),
        )
    {
        return;
    }
    c.finish(cpu);
    cpu.write_trunc(dst, ext_signed(r, bits, unsigned));
}
fn vector_float_to_sfixed<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    float_to_fixed_v::<DIAG>(cpu, dst, args, false)
}
fn vector_float_to_ufixed<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    float_to_fixed_v::<DIAG>(cpu, dst, args, true)
}
/// Vector{Signed,Unsigned}FixedToFloat(Xd, size) with arg0 = fbits. Arm ARM VCVT (between
/// floating-point and fixed-point): `round_nearest = !to_fixed`, i.e. fixed -> float always rounds
/// to nearest-even and ignores FPSCR.RMode (verified against QEMU: 0x7f800001/16 with RMode=+inf
/// gives 0x4cff0000).
fn fixed_to_float_v<const DIAG: bool>(
    cpu: &mut Cpu,
    dst: VarNode,
    args: [Value; 2],
    unsigned: bool,
) {
    let bits = rd(cpu, args[1]) as u32;
    let fbits = cpu.args[0] as u32;
    let mut c = Ctx::new(cpu);
    let raw = rd(cpu, args[0]);
    let r = from_fixed(&mut c, raw, bits, fbits, unsigned, dst.size, SF_NEAR_EVEN);
    if DIAG
        && report(
            cpu,
            "from_fixed",
            &[raw],
            dst.size,
            r,
            events(c.flags, false, false, false),
            None,
        )
    {
        return;
    }
    c.finish(cpu);
    cpu.write_trunc(dst, r);
}
fn vector_sfixed_to_float<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    fixed_to_float_v::<DIAG>(cpu, dst, args, false)
}
fn vector_ufixed_to_float<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    fixed_to_float_v::<DIAG>(cpu, dst, args, true)
}

/// FPToFixed(fp, M, N, fbits, unsigned, rounding) (ARMv8.sinc form).
fn fp_to_fixed<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let m_bits = rd(cpu, args[1]) as u32;
    let n_bits = cpu.args[0] as u32;
    let fbits = cpu.args[1] as u32;
    let unsigned = cpu.args[2] != 0;
    let rm = sf_rounding(cpu.args[3] as u64);
    let mut c = Ctx::new(cpu);
    let x = rd(cpu, args[0]) & mask(m_bits);
    let r = to_fixed(&mut c, x, (m_bits / 8) as u8, n_bits, fbits, unsigned, rm);
    if DIAG
        && report(
            cpu,
            "to_fixed",
            &[x],
            (m_bits / 8) as u8,
            r,
            events(
                c.flags,
                is_nan(classify(x, (m_bits / 8) as u8)),
                false,
                true,
            ),
            Some(r as u32 as i32 as i64),
        )
    {
        return;
    }
    c.finish(cpu);
    cpu.write_trunc(dst, ext_signed(r, n_bits, unsigned));
}
/// FixedToFP(fx, M, N, fbits, unsigned, rounding) (ARMv8.sinc form; rounding is TIEEVEN there).
fn fixed_to_fp<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let m_bits = rd(cpu, args[1]) as u32;
    let n_bits = cpu.args[0] as u32;
    let fbits = cpu.args[1] as u32;
    let unsigned = cpu.args[2] != 0;
    let rm = sf_rounding(cpu.args[3] as u64);
    let mut c = Ctx::new(cpu);
    let raw = rd(cpu, args[0]);
    let r = from_fixed(&mut c, raw, m_bits, fbits, unsigned, (n_bits / 8) as u8, rm);
    if DIAG
        && report(
            cpu,
            "from_fixed",
            &[raw],
            (n_bits / 8) as u8,
            r,
            events(c.flags, false, false, false),
            None,
        )
    {
        return;
    }
    c.finish(cpu);
    cpu.write_trunc(dst, r);
}

/// SimFPConvert(x): FPConvert between half/single/double; sizes from operand and destination.
fn sim_convert<const DIAG: bool>(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let si = args[0].size();
    let so = dst.size;
    let mut c = Ctx::new(cpu);
    if (si == 2 || so == 2) && c.ahp {
        // Alternative half-precision is not modelled: fail loudly rather than guess.
        return unimplemented(cpu, 0xA4F);
    }
    let raw = rd(cpu, args[0]);
    let x = c.flush_in(raw, si);
    let t = classify(x, si);
    let r = if is_nan(t) {
        if t == Ty::SNaN {
            c.flags |= IOC;
        }
        if c.dn {
            default_nan(so)
        } else {
            // FPConvertNaN: keep sign and the most significant fraction bits, force quiet.
            let (fi, fo) = (frac_bits(si), frac_bits(so));
            let f = x & frac_mask(si);
            let f = if fo >= fi {
                f << (fo - fi)
            } else {
                f >> (fi - fo)
            };
            let s = if x & sign_bit(si) != 0 {
                sign_bit(so)
            } else {
                0
            };
            s | exp_mask(so) | quiet_bit(so) | f
        }
    } else {
        let op = || unsafe {
            match (si, so) {
                (4, 8) => f32_to_f64(F32(x as u32)).0,
                (8, 4) => f64_to_f32(F64(x)).0 as u64,
                (4, 2) => f32_to_f16(F32(x as u32)).0 as u64,
                (2, 4) => f16_to_f32(F16(x as u16)).0 as u64,
                (8, 2) => f64_to_f16(F64(x)).0 as u64,
                (2, 8) => f16_to_f64(F16(x as u16)).0,
                _ => x,
            }
        };
        if so == 2 {
            // FZ16 is RES0 on ARMv8.0-M: no output flush for half precision.
            let (r, fl) = sf(c.rm, op);
            c.flags |= fl;
            r
        } else {
            c.round(so, op)
        }
    };
    if DIAG
        && report(
            cpu,
            "convert",
            &[raw],
            si,
            r,
            events(c.flags, is_nan(t), false, false),
            None,
        )
    {
        return;
    }
    c.finish(cpu);
    cpu.write_trunc(dst, r);
}
