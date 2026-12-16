//! Side-effect-free static ARMv8-M / Thumb-2 decoder, disassembler, and P-code lifter.
//!
//! Reuses the exact `icicle-vm` + Ghidra `ARM:LE:32:v8-m` SLEIGH specification executed by the
//! digital-twin CPU, guaranteeing zero ISA drift and zero external toolchain dependencies.
use std::collections::HashMap;
use std::path::Path;

use icicle_vm::{
    cpu::{
        lifter::{InstructionLifter, InstructionSource},
        Arch, Config,
    },
    Vm,
};

use super::CoreError;

/// Architectural ARM Cortex-M core register identifier resolved from SLEIGH `VarNode` IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RegId {
    R0,
    R1,
    R2,
    R3,
    R4,
    R5,
    R6,
    R7,
    R8,
    R9,
    R10,
    R11,
    R12,
    Sp,
    Lr,
    Pc,
    Flags,
}

impl RegId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::R0 => "r0",
            Self::R1 => "r1",
            Self::R2 => "r2",
            Self::R3 => "r3",
            Self::R4 => "r4",
            Self::R5 => "r5",
            Self::R6 => "r6",
            Self::R7 => "r7",
            Self::R8 => "r8",
            Self::R9 => "r9",
            Self::R10 => "r10",
            Self::R11 => "r11",
            Self::R12 => "r12",
            Self::Sp => "sp",
            Self::Lr => "lr",
            Self::Pc => "pc",
            Self::Flags => "flags",
        }
    }

    pub fn arg_index(self) -> Option<u8> {
        match self {
            Self::R0 => Some(0),
            Self::R1 => Some(1),
            Self::R2 => Some(2),
            Self::R3 => Some(3),
            _ => None,
        }
    }

    pub fn is_gpr(self) -> bool {
        !matches!(self, Self::Flags)
    }
}

/// One statically decoded & P-code-lifted Thumb-2 instruction.
#[derive(Clone, Debug)]
pub struct DecodedInsn {
    pub addr: u64,
    pub len: u8,
    pub raw: u32,
    pub disasm: String,
    pub pcode: Vec<pcode::Instruction>,
}

struct SliceSource<'a> {
    arch: &'a Arch,
    base: u64,
    bytes: &'a [u8],
}

impl<'a> InstructionSource for SliceSource<'a> {
    fn arch(&self) -> &Arch {
        self.arch
    }

    fn read_bytes(&mut self, vaddr: u64, buf: &mut [u8]) {
        buf.fill(0);
        if vaddr >= self.base {
            let off = (vaddr - self.base) as usize;
            if off < self.bytes.len() {
                let n = (self.bytes.len() - off).min(buf.len());
                buf[..n].copy_from_slice(&self.bytes[off..off + n]);
            }
        }
    }

    fn ensure_exec(&mut self, vaddr: u64, size: usize) -> bool {
        if vaddr < self.base {
            return false;
        }
        let off = (vaddr - self.base) as usize;
        off.checked_add(size).is_some_and(|e| e <= self.bytes.len())
    }
}

/// Static Thumb-2 disassembler and P-code lifter backed by `ARM:LE:32:v8-m` SLEIGH.
pub struct StaticDecoder {
    vm: Vm,
    lifter: InstructionLifter,
    thumb_ctx: u64,
    var_to_reg: HashMap<i16, RegId>,
}

impl StaticDecoder {
    pub fn new(processors: &Path, big_endian_data: bool) -> Result<Self, CoreError> {
        let config = Config {
            enable_jit: false,
            enable_shadow_stack: false,
            enable_recompilation: false,
            optimize_instructions: false,
            optimize_block: false,
            ..Config::from_target_triple("armv7m-none-eabi")
        };
        let mut vm = icicle_vm::build_with_language(&config, processors, Some("ARM:LE:32:v8-m"))
            .map_err(|e| CoreError::Build(e.to_string()))?;
        vm.cpu.arch.sleigh.big_endian = big_endian_data;
        let thumb_ctx = *vm
            .cpu
            .arch
            .isa_mode_context
            .get(1)
            .or_else(|| vm.cpu.arch.isa_mode_context.first())
            .unwrap_or(&0);
        let mut lifter = InstructionLifter::new();
        lifter.set_context(thumb_ctx);

        let mut var_to_reg = HashMap::new();
        let mappings: &[(&[&str], RegId)] = &[
            (&["r0"], RegId::R0),
            (&["r1"], RegId::R1),
            (&["r2"], RegId::R2),
            (&["r3"], RegId::R3),
            (&["r4"], RegId::R4),
            (&["r5"], RegId::R5),
            (&["r6"], RegId::R6),
            (&["r7"], RegId::R7),
            (&["r8"], RegId::R8),
            (&["r9", "sb"], RegId::R9),
            (&["r10", "sl"], RegId::R10),
            (&["r11", "fp"], RegId::R11),
            (&["r12", "ip"], RegId::R12),
            (&["sp", "r13"], RegId::Sp),
            (&["lr", "r14"], RegId::Lr),
            (&["pc", "r15"], RegId::Pc),
            (
                &["NG", "ZR", "CY", "OV", "cpsr", "apsr", "xpsr"],
                RegId::Flags,
            ),
        ];
        for &(names, reg) in mappings {
            for &name in names {
                if let Some(vn) = vm.cpu.arch.sleigh.get_varnode(name) {
                    var_to_reg.insert(vn.id, reg);
                }
            }
        }
        Ok(Self {
            vm,
            lifter,
            thumb_ctx,
            var_to_reg,
        })
    }

    /// Resolve a SLEIGH `VarNode` to an architectural Cortex-M register if applicable.
    pub fn varnode_reg(&self, var: pcode::VarNode) -> Option<RegId> {
        if var.is_invalid() || var.is_temp() {
            return None;
        }
        self.var_to_reg.get(&var.id).copied()
    }

    /// Human-readable Cortex-M register name if registered.
    pub fn varnode_name(&self, var: pcode::VarNode) -> Option<&'static str> {
        self.varnode_reg(var).map(RegId::as_str)
    }

    /// Decode, disassemble, and lift a single Thumb-2 instruction at `addr`.
    /// `bytes` must start at `addr` and contain at least 2 bytes (4 for 32-bit Thumb-2).
    pub fn decode_one(&mut self, addr: u64, bytes: &[u8]) -> Option<DecodedInsn> {
        if bytes.len() < 2 {
            return None;
        }
        self.lifter.set_context(self.thumb_ctx);
        let mut src = SliceSource {
            arch: &self.vm.cpu.arch,
            base: addr,
            bytes,
        };
        let next = self.lifter.lift(&mut src, addr).ok()?;
        let len = next.saturating_sub(addr);
        if len != 2 && len != 4 {
            return None;
        }
        let len_u8 = len as u8;
        if bytes.len() < len as usize {
            return None;
        }
        let raw = if len == 2 {
            u32::from(u16::from_le_bytes([bytes[0], bytes[1]]))
        } else {
            let hw1 = u16::from_le_bytes([bytes[0], bytes[1]]);
            let hw2 = u16::from_le_bytes([bytes[2], bytes[3]]);
            (u32::from(hw1) << 16) | u32::from(hw2)
        };
        let disasm = self.lifter.disasm.trim().to_owned();
        let pcode = self.lifter.lifted.instructions.clone();
        Some(DecodedInsn {
            addr,
            len: len_u8,
            raw,
            disasm,
            pcode,
        })
    }

    /// Decode a contiguous Thumb-2 function byte slice starting at `base_addr`.
    /// Stops at inline literal-pool data if a halfword fails to decode; skips over
    /// unreachable trailing alignment padding cleanly.
    pub fn decode_range(&mut self, base_addr: u64, bytes: &[u8]) -> Vec<DecodedInsn> {
        let mut out = Vec::new();
        let mut off = 0usize;
        while off + 2 <= bytes.len() {
            let addr = base_addr + off as u64;
            if let Some(insn) = self.decode_one(addr, &bytes[off..]) {
                off += usize::from(insn.len);
                out.push(insn);
            } else {
                off += 2;
            }
        }
        out
    }
}
