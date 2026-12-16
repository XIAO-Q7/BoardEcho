//! Window occupancy is checked before a decoded instruction touches a live AR.
//! Insert one check per instruction, not midway through its lowered p-code.
use super::*;
use icicle_vm::{
    cpu::{
        lifter::{BlockExit, Target},
        BlockGroup, Environment, VmExit,
    },
    BlockTable, CodeInjector,
};
use std::any::Any;

#[derive(Default)]
pub(super) struct VectorEnv {
    pub(super) bus_guard: std::rc::Rc<std::cell::Cell<bool>>,
    pub(super) synchronous_trap: bool,
    pub(super) fault_pc: u64,
    pub(super) before_vector: Option<pcode::HookId>,
}
impl Environment for VectorEnv {
    fn load(&mut self, _: &mut Cpu, _: &[u8]) -> Result<(), String> {
        Err("RAM images are loaded by the chip loader".into())
    }
    fn handle_exception(&mut self, cpu: &mut Cpu) -> Option<VmExit> {
        if cpu.exception.code == ExceptionCode::Environment as u32 {
            self.synchronous_trap = true;
            self.fault_pc = cpu.read_pc();
            if let Some(hook) = self.before_vector {
                cpu.call_hook(hook, self.fault_pc);
            }
            let vector = cpu.exception.value;
            cpu.exception.clear();
            cpu.write_pc(vector);
            cpu.request_exit();
        }
        None
    }
    fn snapshot(&mut self) -> Box<dyn Any> {
        Box::new(self.synchronous_trap)
    }
    fn restore(&mut self, state: &Box<dyn Any>) {
        self.synchronous_trap = *state
            .downcast_ref::<bool>()
            .expect("Xtensa environment snapshot");
    }
}

pub(super) fn trap(cpu: &mut Cpu, pc: u32, new_base: u32, offset: u32) {
    let old = get(cpu, "WindowBase");
    let ps = (get(cpu, "PS") & !0xf00) | (old << 8) | EXCM;
    rotate(cpu, new_base);
    put(cpu, "PS", ps);
    put(cpu, "EPC1", pc);
    cpu.exception.code = ExceptionCode::Environment as u32;
    cpu.exception.value = (get(cpu, "VECBASE").wrapping_add(offset)) as u64;
}
pub(super) fn overflow(cpu: &mut Cpu, pc: u32, bank: u32) -> bool {
    if get(cpu, "PS") & (WOE | EXCM) != WOE {
        return false;
    }
    let base = get(cpu, "WindowBase");
    let ws = get(cpu, "WindowStart");
    let live = |b: u32| ws & (1 << (b & 15)) != 0;
    let Some(n) = (1..=bank).find(|i| live(base + i)) else {
        return false;
    };
    let blocked = base + n;
    // Size to spill is the distance from the occupied window to its successor.
    let width = (1..=2).find(|i| live(blocked + i)).unwrap_or(3);
    trap(cpu, pc, blocked, (width - 1) * 128);
    true
}
pub(super) fn guard_hooks(vm: &mut Vm) -> [pcode::HookId; 3] {
    let [ps, wb, ws] = ["PS", "WindowBase", "WindowStart"].map(|n| reg(&vm.cpu, n));
    [1, 2, 3].map(|bank| {
        vm.cpu.add_hook(move |cpu: &mut Cpu, pc: u64| {
            if cpu.read_var::<u32>(ps) & (WOE | EXCM) == WOE
                && (cpu.read_var::<u32>(ws) as u16).rotate_right(cpu.read_var::<u32>(wb) & 15)
                    & ((2 << bank) - 2)
                    != 0
            {
                overflow(cpu, pc as u32, bank);
            }
        })
    })
}
pub(super) fn check(cpu: &mut Cpu, _: VarNode, args: [Value; 2]) {
    overflow(cpu, arg(cpu, args[0]), arg(cpu, args[1]));
}
pub(super) fn rfwo(cpu: &mut Cpu, _: VarNode, _: [Value; 2]) {
    restore(cpu, false)
}
pub(super) fn rfwu(cpu: &mut Cpu, _: VarNode, _: [Value; 2]) {
    restore(cpu, true)
}
fn restore(cpu: &mut Cpu, filled: bool) {
    let bit = 1 << get(cpu, "WindowBase");
    let ws = get(cpu, "WindowStart");
    put(
        cpu,
        "WindowStart",
        if filled { ws | bit } else { ws & !bit },
    );
    rotate(cpu, (get(cpu, "PS") >> 8) & 15);
}

pub(super) struct Guard {
    pub(super) regs: [VarNode; 16],
    pub(super) op: pcode::PcodeOpId,
    pub(super) cp3: pcode::PcodeOpId,
}
impl Guard {
    fn bank(&self, v: Value) -> u32 {
        let Value::Var(v) = v else { return 0 };
        self.regs
            .iter()
            .rposition(|r| {
                r.id == v.id && r.offset < v.offset + v.size && v.offset < r.offset + r.size
            })
            .map_or(0, |i| i as u32 / 4)
    }
    fn target_bank(&self, t: Target) -> u32 {
        if let Target::External(v) = t {
            self.bank(v)
        } else {
            0
        }
    }
}
impl CodeInjector for Guard {
    fn inject(&mut self, _: &mut Cpu, group: &BlockGroup, code: &mut BlockTable) {
        let mut insns = Vec::<(usize, usize, u64, u32)>::new();
        for id in group.range() {
            let block = &code.blocks[id];
            for (off, s) in block.pcode.instructions.iter().enumerate() {
                if s.op == pcode::Op::InstructionMarker {
                    insns.push((id, off, s.inputs.first().as_u64(), 0));
                    continue;
                }
                if let Some((_, _, _, bank)) = insns.last_mut() {
                    for v in [s.output.into(), s.inputs.first(), s.inputs.second()] {
                        *bank = (*bank).max(self.bank(v));
                    }
                }
            }
            if let Some((_, _, _, bank)) = insns.last_mut() {
                let x = match block.exit {
                    BlockExit::Call { target, .. } | BlockExit::Return { target } => {
                        self.bank(target)
                    }
                    BlockExit::Jump { target } => self.target_bank(target),
                    BlockExit::Branch {
                        cond,
                        target,
                        fallthrough,
                    } => self
                        .bank(cond)
                        .max(self.target_bank(target))
                        .max(self.target_bank(fallthrough)),
                };
                *bank = (*bank).max(x);
            }
        }
        for (id, off, pc, bank) in insns.into_iter().rev().filter(|x| x.3 != 0) {
            // CP3-disabled takes precedence over operand window and data checks.
            let code_after = &code.blocks[id].pcode.instructions[off + 1..];
            let after_gate = code_after
                .iter()
                .take_while(|s| s.op != pcode::Op::InstructionMarker)
                .position(|s| matches!(s.op,pcode::Op::PcodeOp(op) if op == self.cp3))
                .map_or(0, |i| i + 1);
            code.blocks[id].pcode.instructions.insert(
                off + 1 + after_gate,
                (VarNode::NONE, pcode::Op::PcodeOp(self.op), pc as u32, bank).into(),
            );
            code.modified.insert(id);
        }
    }
}
