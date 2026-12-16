//! Tier-3 JIT hybrid accelerator for ESP32-S3 PIE/SIMD instructions.
//!
//! - Lightweight PIE operations (`s3Extract32`, `s3Broadcast`, `s3Insert32`,
//!   `s3Insert64`, `s3Window`, `s3ShiftAcc`) are lowered directly into compact
//!   pure inline P-code (zero runtime calls).
//! - Heavy 16-lane / 8-lane vector arithmetic (`s3Mac` ACCX/QACC, `s3Lane`,
//!   `s3ShiftQacc`) is decoded once at JIT lift time into a flat direct-mapped
//!   table (`PieFastTable`) and executed via either a single fused
//!   `fetch + cp3 + AVX2/SSE4.1 SIMD` hook (for 3-byte standalone PIE ops) or
//!   a direct `pie_only` hook (for 4-byte FLIX fused memory+PIE ops), bypassing
//!   `Op::Arg` memory spills and `run_interpreter` completely.
use super::{pie, Cpu, Value, VarNode};
use pcode::{Block, Instruction, Op, PcodeOpId};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

const TABLE_BITS: usize = 10;
const TABLE_SIZE: usize = 1 << TABLE_BITS;
const TABLE_MASK: usize = TABLE_SIZE - 1;

#[derive(Clone, Copy)]
struct TableEntry {
    pc: u64,
    op: Option<pie::PieFastOp>,
}

pub(super) struct PieFastTable {
    fast: Box<[TableEntry; TABLE_SIZE]>,
    overflow: HashMap<u64, pie::PieFastOp>,
}

impl Default for PieFastTable {
    fn default() -> Self {
        Self {
            fast: Box::new(
                [TableEntry {
                    pc: u64::MAX,
                    op: None,
                }; TABLE_SIZE],
            ),
            overflow: HashMap::new(),
        }
    }
}

impl PieFastTable {
    #[inline(always)]
    fn slot(pc: u64) -> usize {
        ((pc >> 1) as usize) & TABLE_MASK
    }

    pub(super) fn insert(&mut self, pc: u64, op: pie::PieFastOp) {
        let idx = Self::slot(pc);
        let cur = self.fast[idx];
        if let Some(prev) = cur.op {
            if cur.pc != pc {
                self.overflow.insert(cur.pc, prev);
            }
        }
        self.fast[idx] = TableEntry { pc, op: Some(op) };
        self.overflow.insert(pc, op);
    }

    #[inline(always)]
    pub(super) fn get(&self, pc: u64) -> Option<pie::PieFastOp> {
        let entry = self.fast[Self::slot(pc)];
        if entry.pc == pc {
            entry.op
        } else {
            self.overflow.get(&pc).copied()
        }
    }
}

pub(super) type SharedPieTable = Rc<RefCell<PieFastTable>>;

pub(super) enum Lowered {
    /// Lowered into compact inline P-code directly inside the JIT block.
    Inline,
    /// Decoded into a direct-dispatch hardware-SIMD descriptor (caller emits
    /// either fused `fetch_and_pie` or standalone `pie_only` hook).
    FastDispatch(pie::PieFastOp),
    /// Not handled here; keep original `PcodeOp`.
    None,
}

pub(super) struct PieLowerer {
    regs: pie::PieRegs,
    mac: PcodeOpId,
    lane: PcodeOpId,
    shift_acc: PcodeOpId,
    shift_qacc: PcodeOpId,
    broadcast: PcodeOpId,
    window: PcodeOpId,
    insert32: PcodeOpId,
    extract32: PcodeOpId,
    insert64: PcodeOpId,
}

impl PieLowerer {
    pub(super) fn new(cpu: &Cpu) -> Self {
        let op = |name| cpu.arch.sleigh.get_userop(name).expect("locked PIE userop");
        Self {
            regs: pie::regs_from_cpu(cpu),
            mac: op("s3Mac"),
            lane: op("s3Lane"),
            shift_acc: op("s3ShiftAcc"),
            shift_qacc: op("s3ShiftQacc"),
            broadcast: op("s3Broadcast"),
            window: op("s3Window"),
            insert32: op("s3Insert32"),
            extract32: op("s3Extract32"),
            insert64: op("s3Insert64"),
        }
    }

    pub(super) fn try_lower(
        &self,
        b: &mut Block,
        op: PcodeOpId,
        stmt: Instruction,
        pending_args: &[Instruction],
    ) -> Lowered {
        if op == self.mac {
            self.decode_mac(stmt, pending_args)
                .map_or(Lowered::None, Lowered::FastDispatch)
        } else if op == self.lane {
            self.decode_lane(stmt, pending_args)
                .map_or(Lowered::None, Lowered::FastDispatch)
        } else if op == self.shift_qacc {
            self.decode_shift_qacc(stmt)
                .map_or(Lowered::None, Lowered::FastDispatch)
        } else if op == self.shift_acc {
            if self.lower_shift_acc(b, stmt) {
                Lowered::Inline
            } else {
                Lowered::None
            }
        } else if op == self.broadcast {
            if self.lower_broadcast(b, stmt) {
                Lowered::Inline
            } else {
                Lowered::None
            }
        } else if op == self.window {
            if self.lower_window(b, stmt, pending_args) {
                Lowered::Inline
            } else {
                Lowered::None
            }
        } else if op == self.extract32 {
            if self.lower_extract32(b, stmt) {
                Lowered::Inline
            } else {
                Lowered::None
            }
        } else if op == self.insert32 {
            if self.lower_insert(b, stmt, pending_args, 4) {
                Lowered::Inline
            } else {
                Lowered::None
            }
        } else if op == self.insert64 {
            if self.lower_insert(b, stmt, pending_args, 8) {
                Lowered::Inline
            } else {
                Lowered::None
            }
        } else {
            Lowered::None
        }
    }

    fn arg_val(pending_args: &[Instruction], idx: u16) -> Option<Value> {
        pending_args
            .iter()
            .rev()
            .find(|s| s.op == Op::Arg(idx))
            .map(|s| s.inputs.first())
    }

    fn const_u64(v: Value) -> Option<u64> {
        match v {
            Value::Const(c, _) => Some(c),
            Value::Var(_) => None,
        }
    }

    fn var16(v: Value) -> Option<VarNode> {
        match v {
            Value::Var(vn) if vn.offset == 0 && vn.size == 16 => Some(vn),
            _ => None,
        }
    }

    fn decode_shift_arg(v: Value) -> Option<(Option<VarNode>, u32)> {
        match v {
            Value::Const(c, _) => Some((None, c as u32)),
            Value::Var(vn) if vn.offset == 0 && vn.size == 4 => Some((Some(vn), 0)),
            _ => None,
        }
    }

    fn decode_mac(
        &self,
        stmt: Instruction,
        pending_args: &[Instruction],
    ) -> Option<pie::PieFastOp> {
        let w = Self::const_u64(Self::arg_val(pending_args, 0)?)?;
        let bank = Self::const_u64(Self::arg_val(pending_args, 1)?)?;
        let sel = Self::const_u64(Self::arg_val(pending_args, 2)?)? as u8;
        let x = Self::var16(stmt.inputs.first())?;
        let y = Self::var16(stmt.inputs.second())?;
        match (bank, w) {
            (0, 8) => Some(pie::PieFastOp::MacAccx8 { x, y, sel }),
            (0, 16) => Some(pie::PieFastOp::MacAccx16 { x, y, sel }),
            (1, 8) => Some(pie::PieFastOp::MacQacc8 { x, y, sel }),
            (1, 16) => Some(pie::PieFastOp::MacQacc16 { x, y, sel }),
            _ => None,
        }
    }

    fn decode_lane(
        &self,
        stmt: Instruction,
        pending_args: &[Instruction],
    ) -> Option<pie::PieFastOp> {
        let dst = stmt.output;
        if dst == VarNode::NONE || dst.offset != 0 || dst.size != 16 {
            return None;
        }
        let op = Self::const_u64(Self::arg_val(pending_args, 0)?)? as u8;
        let w = Self::const_u64(Self::arg_val(pending_args, 1)?)? as u8;
        if op > 11 || !matches!(w, 8 | 16 | 32) {
            return None;
        }
        let x = Self::var16(stmt.inputs.first())?;
        let y = Self::var16(stmt.inputs.second())?;
        let (shift_var, shift_const) = Self::decode_shift_arg(Self::arg_val(pending_args, 2)?)?;
        Some(pie::PieFastOp::Lane {
            dst,
            x,
            y,
            op,
            w,
            shift_var,
            shift_const,
        })
    }

    fn decode_shift_qacc(&self, stmt: Instruction) -> Option<pie::PieFastOp> {
        let dst = stmt.output;
        if dst == VarNode::NONE || dst.offset != 0 || dst.size != 16 {
            return None;
        }
        let w = Self::const_u64(stmt.inputs.second())? as u8;
        if !matches!(w, 8 | 16) {
            return None;
        }
        let (shift_var, shift_const) = Self::decode_shift_arg(stmt.inputs.first())?;
        Some(pie::PieFastOp::ShiftQacc {
            dst,
            w,
            shift_var,
            shift_const,
        })
    }

    fn split128(b: &mut Block, v: Value) -> (VarNode, VarNode) {
        let lo = b.alloc_tmp(8);
        let hi = b.alloc_tmp(8);
        b.push((lo, Op::Copy, v.slice(0, 8)));
        b.push((hi, Op::Copy, v.slice(8, 8)));
        (lo, hi)
    }

    fn combine128(b: &mut Block, dst: VarNode, lo: VarNode, hi: VarNode) {
        let lo128 = b.alloc_tmp(16);
        let hi128 = b.alloc_tmp(16);
        let hi_sh = b.alloc_tmp(16);
        b.push((lo128, Op::ZeroExtend, lo));
        b.push((hi128, Op::ZeroExtend, hi));
        b.push((hi_sh, Op::IntLeft, hi128, Value::Const(64, 1)));
        b.push((dst, Op::IntOr, lo128, hi_sh));
    }

    fn clamp_signed(b: &mut Block, val: VarNode, min_v: i64, max_v: i64) -> VarNode {
        let sz = val.size;
        let min_c = Value::Const(min_v as u64, sz);
        let max_c = Value::Const(max_v as u64, sz);
        let too_lo = b.alloc_tmp(1);
        let t1 = b.alloc_tmp(sz);
        b.push((too_lo, Op::IntSignedLess, val, min_c));
        b.select(t1, too_lo, min_c, val);
        let too_hi = b.alloc_tmp(1);
        let out = b.alloc_tmp(sz);
        b.push((too_hi, Op::IntSignedLess, max_c, t1));
        b.select(out, too_hi, max_c, t1);
        out
    }

    fn lower_shift_acc(&self, b: &mut Block, stmt: Instruction) -> bool {
        let dst = stmt.output;
        if dst == VarNode::NONE || dst.size != 4 {
            return false;
        }
        let sh_in = stmt.inputs.first();
        let sh = b.alloc_tmp(4);
        let sh_m = b.alloc_tmp(4);
        if sh_in.size() == 4 {
            b.push((sh, Op::Copy, sh_in));
        } else if sh_in.size() < 4 {
            b.push((sh, Op::ZeroExtend, sh_in));
        } else {
            b.push((sh, Op::Copy, sh_in.slice(0, 4)));
        }
        b.push((sh_m, Op::IntAnd, sh, Value::Const(63, 4)));

        let lo = b.alloc_tmp(8);
        let hi_b = b.alloc_tmp(1);
        let hi_s = b.alloc_tmp(8);
        let hi_sh = b.alloc_tmp(8);
        let cur = b.alloc_tmp(8);
        let shifted = b.alloc_tmp(8);
        let out_hi_sh = b.alloc_tmp(8);
        let out_hi_m = b.alloc_tmp(8);
        b.push((lo, Op::ZeroExtend, self.regs.accx_0));
        b.push((hi_b, Op::Copy, self.regs.accx_1.slice(0, 1)));
        b.push((hi_s, Op::SignExtend, hi_b));
        b.push((hi_sh, Op::IntLeft, hi_s, Value::Const(32, 1)));
        b.push((cur, Op::IntOr, lo, hi_sh));
        b.push((shifted, Op::IntSignedRight, cur, sh_m));
        b.push((self.regs.accx_0, Op::Copy, shifted.slice(0, 4)));
        b.push((out_hi_sh, Op::IntRight, shifted, Value::Const(32, 1)));
        b.push((out_hi_m, Op::IntAnd, out_hi_sh, Value::Const(0xff, 8)));
        b.push((self.regs.accx_1, Op::Copy, out_hi_m.slice(0, 4)));

        let clamped = Self::clamp_signed(b, shifted, i64::from(i32::MIN), i64::from(i32::MAX));
        b.push((dst, Op::Copy, clamped.slice(0, 4)));
        true
    }

    fn lower_broadcast(&self, b: &mut Block, stmt: Instruction) -> bool {
        let dst = stmt.output;
        let Some(w) = Self::const_u64(stmt.inputs.second()) else {
            return false;
        };
        if dst == VarNode::NONE || dst.size != 16 || !matches!(w, 8 | 16 | 32) {
            return false;
        }
        let x = stmt.inputs.first();
        let x64 = b.alloc_tmp(8);
        if x.size() == 8 {
            b.push((x64, Op::Copy, x));
        } else if x.size() < 8 {
            b.push((x64, Op::ZeroExtend, x));
        } else {
            b.push((x64, Op::Copy, x.slice(0, 8)));
        }
        let (mask, mul) = match w {
            8 => (0xffu64, 0x0101_0101_0101_0101u64),
            16 => (0xffffu64, 0x0001_0001_0001_0001u64),
            32 => (0xffff_ffffu64, 0x0000_0001_0000_0001u64),
            _ => unreachable!(),
        };
        let xm = b.alloc_tmp(8);
        let half = b.alloc_tmp(8);
        b.push((xm, Op::IntAnd, x64, Value::Const(mask, 8)));
        b.push((half, Op::IntMul, xm, Value::Const(mul, 8)));
        Self::combine128(b, dst, half, half);
        true
    }

    fn lower_window(&self, b: &mut Block, stmt: Instruction, pending_args: &[Instruction]) -> bool {
        let dst = stmt.output;
        let Some(sh_raw) = Self::arg_val(pending_args, 0) else {
            return false;
        };
        let lo = stmt.inputs.first();
        let hi = stmt.inputs.second();
        if dst == VarNode::NONE || dst.size != 16 || lo.size() != 16 || hi.size() != 16 {
            return false;
        }
        let s4 = b.alloc_tmp(4);
        if sh_raw.size() == 4 {
            b.push((s4, Op::Copy, sh_raw));
        } else if sh_raw.size() < 4 {
            b.push((s4, Op::ZeroExtend, sh_raw));
        } else {
            b.push((s4, Op::Copy, sh_raw.slice(0, 4)));
        }
        let n_bytes = b.alloc_tmp(4);
        let n_bits = b.alloc_tmp(4);
        let inv_bits = b.alloc_tmp(4);
        let is_zero = b.alloc_tmp(1);
        let lo_sh = b.alloc_tmp(16);
        let hi_sh = b.alloc_tmp(16);
        let merged = b.alloc_tmp(16);
        b.push((n_bytes, Op::IntAnd, s4, Value::Const(15, 4)));
        b.push((n_bits, Op::IntLeft, n_bytes, Value::Const(3, 1)));
        b.push((inv_bits, Op::IntSub, Value::Const(128, 4), n_bits));
        b.push((is_zero, Op::IntEqual, n_bits, Value::Const(0, 4)));
        b.push((lo_sh, Op::IntRight, lo, n_bits));
        b.push((hi_sh, Op::IntLeft, hi, inv_bits));
        b.push((merged, Op::IntOr, lo_sh, hi_sh));
        b.select(dst, is_zero, lo, merged);
        true
    }

    fn lower_extract32(&self, b: &mut Block, stmt: Instruction) -> bool {
        let dst = stmt.output;
        let Some(idx) = Self::const_u64(stmt.inputs.second()) else {
            return false;
        };
        let x = stmt.inputs.first();
        if dst == VarNode::NONE || dst.size != 4 || x.size() != 16 || idx >= 4 {
            return false;
        }
        b.push((dst, Op::Copy, x.slice((idx as u8) * 4, 4)));
        true
    }

    fn lower_insert(
        &self,
        b: &mut Block,
        stmt: Instruction,
        pending_args: &[Instruction],
        elem_bytes: u8,
    ) -> bool {
        let dst = stmt.output;
        let Some(idx) = Self::arg_val(pending_args, 0).and_then(Self::const_u64) else {
            return false;
        };
        let x = stmt.inputs.first();
        let y = stmt.inputs.second();
        if dst == VarNode::NONE
            || dst.size != 16
            || x.size() != 16
            || idx >= u64::from(16 / elem_bytes)
        {
            return false;
        }
        let (x_lo, x_hi) = Self::split128(b, x);
        let y64 = b.alloc_tmp(8);
        if y.size() == 8 {
            b.push((y64, Op::Copy, y));
        } else if y.size() < 8 {
            b.push((y64, Op::ZeroExtend, y));
        } else {
            b.push((y64, Op::Copy, y.slice(0, 8)));
        }
        let (new_lo, new_hi) = if elem_bytes == 8 {
            if idx == 0 {
                (y64, x_hi)
            } else {
                (x_lo, y64)
            }
        } else {
            let target_hi = idx >= 2;
            let shift_bits = (idx & 1) * 32;
            let clear_mask = !(0xffff_ffffu64 << shift_bits);
            let base = if target_hi { x_hi } else { x_lo };
            let cleared = b.alloc_tmp(8);
            let ym = b.alloc_tmp(8);
            let ysh = b.alloc_tmp(8);
            let updated = b.alloc_tmp(8);
            b.push((cleared, Op::IntAnd, base, Value::Const(clear_mask, 8)));
            b.push((ym, Op::IntAnd, y64, Value::Const(0xffff_ffff, 8)));
            if shift_bits == 0 {
                b.push((updated, Op::IntOr, cleared, ym));
            } else {
                b.push((ysh, Op::IntLeft, ym, Value::Const(shift_bits, 1)));
                b.push((updated, Op::IntOr, cleared, ysh));
            }
            if target_hi {
                (x_lo, updated)
            } else {
                (updated, x_hi)
            }
        };
        Self::combine128(b, dst, new_lo, new_hi);
        true
    }
}
