//! Integer and hint userops adapted from SimulationSystem@4981cbc2 spike/probe/src/helpers.rs.
use icicle_vm::cpu::{Cpu, ExceptionCode, ValueSource};
use pcode::{Value, VarNode};

pub const HELPERS: &[(&str, icicle_vm::cpu::exec::helpers::PcodeOpHelper)] = &[
    // Overrides of icicle's built-ins: icicle's `SignedDoesSaturate` uses the *unsigned* range
    // check, and all four reject `bits == operand width` (needed for 32-bit QADD on a 64-bit temp
    // is fine, but SSAT #32 / 16-bit lanes at 16 bits are legal).
    ("SignedSaturate", signed_saturate),
    ("SignedDoesSaturate", signed_does_saturate),
    ("UnsignedSaturate", unsigned_saturate),
    ("UnsignedDoesSaturate", unsigned_does_saturate),
    ("Absolute", absolute),
    ("SatQ", sat_q),
    ("HintYield", nop),
    ("HintDebug", nop),
    ("HintPreloadData", nop),
    ("HintPreloadDataForWrite", nop),
    ("HintPreloadInstruction", nop),
    ("DataMemoryBarrier", nop),
    ("DataSynchronizationBarrier", nop),
    ("InstructionSynchronizationBarrier", nop),
    ("consumptionOfSpeculativeDataBarrier", nop),
    ("physicalSpeculativeStoreBypassBarrier", nop),
    ("ReverseBitOrder", reverse_bit_order),
];

fn nop(_cpu: &mut Cpu, _dst: VarNode, _args: [Value; 2]) {}

/// Saturate `v` to a signed `n`-bit range (1 <= n <= 64). Returns (value, saturated).
fn ssat(v: i128, n: u32) -> (i128, bool) {
    let max = (1i128 << (n - 1)) - 1;
    let min = -(1i128 << (n - 1));
    if v > max {
        (max, true)
    } else if v < min {
        (min, true)
    } else {
        (v, false)
    }
}
/// Saturate `v` to an unsigned `n`-bit range (0 <= n <= 64).
fn usat(v: i128, n: u32) -> (i128, bool) {
    let max = (1i128 << n) - 1;
    if v > max {
        (max, true)
    } else if v < 0 {
        (0, true)
    } else {
        (v, false)
    }
}
fn sat_args(cpu: &mut Cpu, args: &[Value; 2]) -> Option<(i128, u32)> {
    let v: i64 = cpu.read_dynamic(args[0]).sxt();
    // Some spec call sites omit the width operand (e.g. QDSUB's first saturation).
    let n: u32 = if args[1].size() == 0 {
        (args[0].size() as u32 * 8).min(32)
    } else {
        cpu.read_dynamic(args[1]).zxt()
    };
    if n == 0 || n > 64 {
        cpu.exception.code = ExceptionCode::InvalidOpSize as u32;
        cpu.exception.value = n as u64;
        return None;
    }
    Some((v as i128, n))
}
fn signed_saturate(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    if let Some((v, n)) = sat_args(cpu, &args) {
        cpu.write_trunc(dst, ssat(v, n).0 as u64);
    }
}
fn signed_does_saturate(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    if let Some((v, n)) = sat_args(cpu, &args) {
        cpu.write_trunc(dst, ssat(v, n).1 as u64);
    }
}
fn unsigned_saturate(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    if let Some((v, n)) = sat_args(cpu, &args) {
        cpu.write_trunc(dst, usat(v, n).0 as u64);
    }
}
fn unsigned_does_saturate(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    if let Some((v, n)) = sat_args(cpu, &args) {
        cpu.write_trunc(dst, usat(v, n).1 as u64);
    }
}

fn reverse_bit_order(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let v: u64 = cpu.read_dynamic(args[0]).zxt();
    let bits = args[0].size() as u32 * 8;
    cpu.write_trunc(dst, v.reverse_bits() >> (64 - bits));
}

/// `Absolute(x)`: two's complement absolute value at the operand size.
fn absolute(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let v: i64 = cpu.read_dynamic(args[0]).sxt();
    cpu.write_trunc(dst, v.unsigned_abs());
}

/// `SatQ(value, bits, unsigned)`-like: used by the spec as a saturation flag helper. In the ARM
/// spec SatQ returns 1 if the value saturates. Signature in Ghidra: SatQ(i, N, unsigned).
fn sat_q(cpu: &mut Cpu, dst: VarNode, args: [Value; 2]) {
    let v: i64 = cpu.read_dynamic(args[0]).sxt();
    let n: u32 = cpu.read_dynamic(args[1]).zxt();
    let unsigned = cpu.args[0] != 0;
    let sat = if n == 0 || n >= 64 {
        false
    } else if unsigned {
        v < 0 || v > ((1i64 << n) - 1)
    } else {
        v < -(1i64 << (n - 1)) || v > (1i64 << (n - 1)) - 1
    };
    cpu.write_trunc(dst, sat as u64);
}
