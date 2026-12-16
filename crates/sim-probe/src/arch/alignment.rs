//! Alignment checks before guest memory effects. Adapted from SimulationSystem@4981cbc2.
use icicle_vm::cpu::{mem::perm, Cpu, ExceptionCode, ValueSource};
struct UnalignedInjector {
    hook_always: [pcode::HookId; 2],
    hook_memu: [pcode::HookId; 2],
    /// custom register receiving the access address (read by the hook)
    addr: pcode::VarNode,
}
impl icicle_vm::injector::CodeInjector for UnalignedInjector {
    fn inject(
        &mut self,
        cpu: &mut Cpu,
        group: &icicle_vm::cpu::BlockGroup,
        code: &mut icicle_vm::cpu::BlockTable,
    ) {
        use pcode::{Op, Value};
        // Fresh temporaries must not collide with temporaries of the whole group: a temp
        // defined in one block can be read in a later block of the same instruction (STREX).
        let mut next_tmp: i16 = -1;
        for id in group.range() {
            for stmt in &code.blocks[id].pcode.instructions {
                for v in [
                    stmt.output.into(),
                    stmt.inputs.first(),
                    stmt.inputs.get()[1],
                ] {
                    if let Value::Var(v) = v {
                        if v.is_temp() {
                            next_tmp = next_tmp.min(v.id - 1);
                        }
                    }
                }
            }
        }
        for id in group.range() {
            let block = &mut code.blocks[id];
            // (insert position, address, mask, always-aligned class)
            let mut sites: Vec<(usize, Value, u32, bool, bool)> = vec![];
            {
                let ins = &block.pcode.instructions;
                // last write to `v` in ins[from..to]
                let def_of = |from: usize, to: usize, v: pcode::VarNode| {
                    (from..to).rev().find(|&k| ins[k].output.id == v.id)
                };
                let (mut seg, mut inst_addr, mut done) = (0usize, block.start, false);
                for (i, stmt) in ins.iter().enumerate() {
                    let size = match stmt.op {
                        Op::InstructionMarker => {
                            (seg, inst_addr, done) = (i + 1, stmt.inputs.first().as_u64(), false);
                            continue;
                        }
                        Op::Load(_) if !done => stmt.output.size,
                        Op::Store(_) if !done => stmt.inputs.get()[1].size(),
                        _ => continue,
                    };
                    done = true;
                    let mut b = [0u8; 4];
                    if cpu.mem.read_bytes(inst_addr, &mut b, perm::NONE).is_err() {
                        continue;
                    }
                    let always = always_aligned(
                        u16::from_le_bytes([b[0], b[1]]),
                        u16::from_le_bytes([b[2], b[3]]),
                    );
                    let mask = match (size, always) {
                        (2, _) => 1,
                        (4, _) | (8, true) => 3,
                        (8, false) => 7,
                        _ => continue,
                    };
                    let mut root = stmt.inputs.first();
                    let mut pos = seg;
                    let mut limit = i;
                    while let Value::Var(v) = root {
                        let Some(d) = def_of(seg, limit, v) else {
                            break;
                        };
                        match (ins[d].op, ins[d].inputs.first()) {
                            (Op::Copy, src @ Value::Var(_)) if src.size() == v.size => {
                                root = src;
                                limit = d;
                            }
                            _ => {
                                pos = d + 1;
                                break;
                            }
                        }
                    }
                    match root {
                        Value::Const(c, _) if c as u32 & mask == 0 => continue,
                        r if r.size() != 4 => continue,
                        _ => sites.push((pos, root, mask, always, matches!(stmt.op, Op::Store(_)))),
                    }
                }
            }
            if sites.is_empty() {
                continue;
            }
            block.pcode.next_tmp = next_tmp;
            let old = std::mem::take(&mut block.pcode.instructions);
            let mut s = sites.into_iter().peekable();
            for (k, stmt) in old
                .into_iter()
                .enumerate()
                .chain(std::iter::once((usize::MAX, Op::Invalid.into())))
            {
                while let Some(&(pos, root, mask, always, write)) = s.peek() {
                    if pos > k {
                        break;
                    }
                    s.next();
                    let t = block.pcode.alloc_tmp(4);
                    let c = block.pcode.alloc_tmp(1);
                    block
                        .pcode
                        .push((t, Op::IntAnd, root, Value::Const(mask as u64, 4)));
                    block
                        .pcode
                        .push((c, Op::IntNotEqual, t, Value::Const(0, 4)));
                    block.pcode.push(root.copy_to(self.addr));
                    let hook = if always {
                        self.hook_always[usize::from(write)]
                    } else {
                        self.hook_memu[usize::from(write)]
                    };
                    block.pcode.push((Op::HookIf(hook), pcode::Inputs::one(c)));
                }
                if k != usize::MAX {
                    block.pcode.push(stmt);
                }
            }
            next_tmp = block.pcode.next_tmp;
            code.modified.insert(id);
        }
    }
}
pub fn always_aligned(hw1: u16, hw2: u16) -> bool {
    if hw1 < 0xE800 {
        // 16-bit: LDM/STM T1 (1100 xxxx), PUSH/POP (1011 x10x)
        return (hw1 & 0xF000) == 0xC000 || (hw1 & 0xF600) == 0xB400;
    }
    if (hw1 & 0xFE00) == 0xE800 {
        // load/store multiple, dual, exclusive, table branch (1110 100x)
        if (hw1 & 0xFFE0) == 0xE8C0 {
            // STREXB/H, LDREXB/H, LDA/STL family, TBB/TBH (op = hw2[7:4]); TBB/TBH use MemU
            return (hw2 >> 4) & 0xF > 1;
        }
        return true;
    }
    (hw1 & 0xec00) == 0xec00 && (hw2 & 0x0e00) == 0x0a00
}
pub(super) fn install(
    core: &mut crate::core::Core,
    ccr: pcode::VarNode,
) -> Result<(), super::ArchError> {
    let vm = &mut core.vm;
    let addr = vm
        .cpu
        .arch
        .sleigh
        .add_custom_reg("_alignment_address", 4)
        .ok_or(super::ArchError::InvalidState(
            "cannot allocate alignment register",
        ))?;
    let hook = |always, code: ExceptionCode| {
        move |cpu: &mut Cpu, _pc: u64| {
            let a = cpu.read_var::<u32>(addr);
            if always || cpu.read_var::<u32>(ccr) & 8 != 0 || matches!(a >> 29, 2 | 5 | 6 | 7) {
                cpu.exception.code = code as u32;
                cpu.exception.value = u64::from(a);
            }
        }
    };
    let hook_always = [ExceptionCode::ReadUnaligned, ExceptionCode::WriteUnaligned]
        .map(|c| vm.cpu.add_hook(hook(true, c)));
    let hook_memu = [ExceptionCode::ReadUnaligned, ExceptionCode::WriteUnaligned]
        .map(|c| vm.cpu.add_hook(hook(false, c)));
    core.add_shared_injector(UnalignedInjector {
        addr,
        hook_always,
        hook_memu,
    });
    Ok(())
}
