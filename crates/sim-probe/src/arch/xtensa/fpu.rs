//! LX7 DFPU single precision. Helpers return [new flags | result] to SLEIGH,
//! which performs both architectural writes after all inputs have been read.
use super::*;
mod assist;
mod seeds;

unsafe extern "C" {
    fn sim_xt_sf_arith(op: u8, rm: u8, s: u32, t: u32, r: u32) -> u64;
    fn sim_xt_sf_convert(op: u8, rm: u8, bits: u32, k: u8) -> u64;
}

const INF: u32 = 0x7f80_0000;
const QUIET: u32 = 0x0040_0000;
const V: u32 = 0x800;
const RM: [u8; 4] = [0, 1, 3, 2]; // RN, RZ, RP, RM -> SoftFloat
fn nan(x: u32) -> bool {
    x & 0x7fff_ffff > INF
}
fn snan(x: u32) -> bool {
    nan(x) && x & QUIET == 0
}
fn pack(bits: u32, fsr: u32) -> u64 {
    u64::from(bits) | (u64::from(fsr) << 32)
}
fn mapped(v: u64) -> u64 {
    // SF inexact, underflow, overflow, infinite and invalid -> FSR[11:7].
    pack(v as u32, ((v >> 32) as u32 & 31) << 7)
}

fn arithmetic(op: u8, fcr: u32, s: u32, t: u32, r: u32) -> u64 {
    let fused = matches!(op, 4 | 5);
    let inputs = [if fused { r } else { 0 }, t, s];
    if let Some(bits) = inputs.into_iter().find(|&x| nan(x)) {
        let abs = |v: u32| v & 0x7fff_ffff;
        let invalid = inputs.into_iter().any(snan)
            || fused && matches!((abs(s), abs(t)), (0, INF) | (INF, 0));
        return pack(bits | QUIET, if invalid { V } else { 0 });
    }
    mapped(unsafe { sim_xt_sf_arith(op, RM[(fcr & 3) as usize], s, t, r) })
}
fn conversion(op: u8, fcr: u32, bits: u32, k: u8) -> u64 {
    let rm = match op {
        12 | 13 => RM[(fcr & 3) as usize],
        8 => 0, // round.s (ties to even)
        9 | 14 => 1,
        10 => 2,
        11 => 3,
        _ => unreachable!(),
    };
    if !matches!(op, 12 | 13) && nan(bits) {
        return pack(if op == 14 { u32::MAX } else { i32::MAX as u32 }, V);
    }
    let result = mapped(unsafe { sim_xt_sf_convert(op, rm, bits, k) });
    let flags = (result >> 32) as u32;
    if flags & V != 0 {
        // Do not expose the library specialization's invalid integer value.
        let saturated = if bits >> 31 != 0 {
            0x8000_0000
        } else if op == 14 {
            u32::MAX
        } else {
            i32::MAX as u32
        };
        return pack(saturated, V);
    }
    if op == 14 && bits >> 31 != 0 && result as u32 != 0 {
        // Negative utrunc uses the signed result. A nonzero integer replaces
        // this operation's inexact flag with invalid; -0.5 still returns 0,I.
        return pack(result as u32, V);
    }
    result
}
fn comparison(op: u8, s: u32, t: u32) -> u64 {
    if nan(s) || nan(t) {
        return pack(
            u32::from(op & 1 != 0),
            if snan(s) || snan(t) || matches!(op, 4 | 6) {
                V
            } else {
                0
            },
        );
    }
    // Monotone signed-magnitude key; both signed zeros compare equal.
    let key = |x: u32| {
        if x >> 31 == 0 {
            x as i32
        } else {
            -((x & 0x7fff_ffff) as i32)
        }
    };
    let (a, b) = (key(s), key(t));
    pack(
        u32::from(match op {
            1 => false,
            2 | 3 => a == b,
            4 | 5 => a < b,
            6 | 7 => a <= b,
            _ => unreachable!(),
        }),
        0,
    )
}
pub(super) fn guard(cpu: &mut Cpu, _: VarNode, args: [Value; 2]) {
    if arg(cpu, args[0]) & 1 == 0 {
        exception_entry(cpu, arg(cpu, args[1]), 32);
    }
}
pub(super) fn assist(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let [op, fcr, r, ..] = cpu.args;
    cpu.write_var(
        dst,
        assist::evaluate(
            op as u8,
            arg(cpu, args[0]),
            arg(cpu, args[1]),
            r as u32,
            fcr as u32,
        ),
    );
}
pub(super) fn arith(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let [op, fcr, r, ..] = cpu.args;
    cpu.write_var(
        dst,
        arithmetic(
            op as u8,
            fcr as u32,
            arg(cpu, args[0]),
            arg(cpu, args[1]),
            r as u32,
        ),
    )
}
pub(super) fn convert(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let [op, fcr, ..] = cpu.args;
    cpu.write_var(
        dst,
        conversion(
            op as u8,
            fcr as u32,
            arg(cpu, args[0]),
            arg(cpu, args[1]) as u8,
        ),
    )
}
pub(super) fn compare(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    cpu.write_var(
        dst,
        comparison(cpu.args[0] as u8, arg(cpu, args[0]), arg(cpu, args[1])),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_shim_restores_all_three_arm_tls_fields() {
        #[repr(C)]
        #[derive(Copy, Clone)]
        struct Float(u32);
        unsafe extern "C" {
            fn sim_sf_begin(rounding: u8);
            fn sim_sf_flags() -> u8;
            fn f32_mul(a: Float, b: Float) -> Float;
            fn f32_add(a: Float, b: Float) -> Float;
            fn f32_mulAdd(a: Float, b: Float, c: Float) -> Float;
        }
        // Begin a real ARM SoftFloat sequence, suspend it with V pending,
        // then continue WITHOUT another sim_sf_begin that could hide a leak.
        unsafe {
            sim_sf_begin(3); // ARM RP (SoftFloat max)
            f32_mul(Float(0), Float(INF));
            assert_eq!(sim_sf_flags(), 16);
            assert_eq!(
                arithmetic(0, 1, 0x3f800000, 0x33800000, 0),
                pack(0x3f800000, 0x80)
            );
            assert_eq!(conversion(8, 0, 0x3fc00000, 0), pack(2, 0x80));
            assert_eq!(sim_sf_flags(), 16);
            assert_eq!(f32_add(Float(0x3f800000), Float(0x33800000)).0, 0x3f800001);
            sim_sf_begin(0);
            assert_eq!(
                arithmetic(4, 0, 0x80000001, 0x3e000000, 0x00800000),
                pack(0x00800000, 0x80)
            );
            assert_eq!(
                f32_mulAdd(Float(0x80000001), Float(0x3e000000), Float(0x00800000)).0,
                0x00800000
            );
            assert_eq!(sim_sf_flags(), 3); // ARM tininess-before: U + I
            sim_sf_begin(0);
        }
    }
}
