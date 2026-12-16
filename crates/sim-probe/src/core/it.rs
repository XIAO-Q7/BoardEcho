//! Architectural ITSTATE and the uncached Thumb continuation after exception return.
use super::{fpu, Core, CoreError, Step};

use icicle_vm::{
    cpu::{
        lifter::{self, BlockExit, Target},
        mem::perm,
        BlockGroup, Cpu, Exception, ExceptionCode, ValueSource,
    },
    BlockTable, CodeInjector, VmExit,
};
use std::{cell::RefCell, rc::Rc};

pub(crate) fn advance_it_state(it: u8) -> u8 {
    if it & 7 == 0 {
        0
    } else {
        (it & 0xe0) | ((it << 1) & 0x1f)
    }
}

pub(crate) fn is_valid_it_state(mut it: u8) -> bool {
    while it != 0 {
        if it & 15 == 0 || it >> 4 == 15 {
            return false;
        }
        it = advance_it_state(it);
    }
    true
}

pub(crate) fn encode_it_in_xpsr(it: u8) -> u32 {
    ((u32::from(it) & 0xfc) << 8) | ((u32::from(it) & 3) << 25)
}

pub(crate) fn decode_it_from_xpsr(xpsr: u32) -> u8 {
    (((xpsr >> 8) & 0xfc) | ((xpsr >> 25) & 3)) as u8
}

pub(super) struct ItInjector(pub pcode::VarNode);

impl CodeInjector for ItInjector {
    fn inject(&mut self, cpu: &mut Cpu, group: &BlockGroup, code: &mut BlockTable) {
        // The lifter emits subblocks in instruction order. A body without a marker
        // continues the last instruction, even when block.start names an earlier PC.
        let mut post = cpu.read_var::<u8>(self.0);
        let mut pre = post;
        let copy = |it: u8| pcode::Value::Const(u64::from(it), 1).copy_to(self.0);
        let mut restore = std::collections::BTreeMap::new();
        for id in group.range() {
            let block = &mut code.blocks[id];
            let mut inserts = Vec::new();
            if let Some(it) = restore.remove(&id) {
                inserts.push((0, it));
            }
            for (offset, stmt) in block.pcode.instructions.iter().enumerate() {
                if stmt.op != pcode::Op::InstructionMarker {
                    continue;
                }
                let addr = stmt.inputs.first().as_u64();
                if pre != post {
                    // Both taken and skipped paths join before the next fuel check.
                    inserts.push((offset, post));
                }
                pre = post;
                post = if pre != 0 {
                    advance_it_state(pre)
                } else {
                    let hw = cpu
                        .mem
                        .read::<2>(addr, perm::NONE)
                        .map(u16::from_le_bytes)
                        .unwrap_or(0);
                    if hw & 0xff00 == 0xbf00 && hw & 15 != 0 {
                        hw as u8
                    } else {
                        0
                    }
                };
            }
            if pre != post {
                let external = match block.exit {
                    BlockExit::Jump { target } => !matches!(target, Target::Internal(_)),
                    BlockExit::Branch {
                        target,
                        fallthrough,
                        ..
                    } => match (target, fallthrough) {
                        (Target::Internal(_), Target::Internal(_)) => false,
                        (Target::Internal(body), _) | (_, Target::Internal(body)) => {
                            // The skip edge retires here; the body edge can still fault.
                            restore.insert(body, pre);
                            true
                        }
                        _ => true,
                    },
                    BlockExit::Call { .. } | BlockExit::Return { .. } => true,
                };
                if external {
                    inserts.push((block.pcode.instructions.len(), post));
                }
            }
            if !inserts.is_empty() {
                for (offset, it) in inserts.into_iter().rev() {
                    block.pcode.instructions.insert(offset, copy(it));
                }
                code.modified.insert(id);
            }
        }
    }
}

// Store the actual SLEIGH Fields in the closure: their defining crate isn't
// re-exported by icicle-vm and sim-probe doesn't need a new direct dependency.
pub(super) struct ItContext(Box<dyn Fn(u64, u8) -> u64>);
impl ItContext {
    pub fn new(cpu: &Cpu) -> Result<Self, CoreError> {
        let field = |name| {
            cpu.arch
                .sleigh
                .get_context_field(name)
                .map(|f| f.field)
                .ok_or_else(|| CoreError::Build(format!("missing Thumb context field {name}")))
        };
        let (mode, base, shift) = (field("itmode")?, field("cond_base")?, field("cond_shft")?);
        Ok(Self(Box::new(move |mut ctx, it| {
            mode.set(&mut ctx, 0);
            base.set(&mut ctx, i64::from(it >> 5));
            shift.set(&mut ctx, i64::from(it & 0x1f));
            ctx
        })))
    }
}

pub(super) fn bypass_lifter(cpu: &mut Cpu) -> Result<lifter::BlockLifter, CoreError> {
    let mut lifter = lifter::BlockLifter::new(
        lifter::Settings {
            max_instructions_per_block: 1,
            optimize: false,
            optimize_block: false,
        },
        lifter::InstructionLifter::new(),
    );
    let tmp_pc = cpu
        .arch
        .sleigh
        .get_varnode("tmp_pc")
        .ok_or_else(|| CoreError::Build("missing ARM PC temporary".into()))?;
    for &var in &cpu.arch.temporaries {
        lifter.mark_as_temporary(var);
    }
    lifter.mark_as_temporary(tmp_pc.id);
    lifter::get_injectors(cpu, &mut lifter.op_injectors);
    lifter
        .patchers
        .push(lifter::read_pc_patcher(cpu.arch.reg_pc, tmp_pc, false));
    Ok(lifter)
}

#[derive(Clone, Default)]
pub(super) struct SharedInjectors(Rc<RefCell<Vec<Box<dyn CodeInjector>>>>);
impl CodeInjector for SharedInjectors {
    fn inject(&mut self, cpu: &mut Cpu, group: &BlockGroup, code: &mut BlockTable) {
        for injector in self.0.borrow_mut().iter_mut() {
            injector.inject(cpu, group, code);
        }
    }
}

pub(super) fn access_width(stmt: &pcode::Instruction) -> u8 {
    match stmt.op {
        pcode::Op::Load(_) => stmt.output.size,
        pcode::Op::Store(_) => stmt.inputs.get()[1].size(),
        _ => 0,
    }
}

impl Core {
    pub(crate) fn add_shared_injector(&mut self, injector: impl CodeInjector + 'static) {
        self.bypass_injectors
            .0
            .borrow_mut()
            .push(Box::new(injector));
    }

    pub(crate) fn it_decode_context(&self, it: u8) -> u64 {
        (self.it_ctx_fields.0)(self.vm.cpu.arch.isa_mode_context[1], it)
    }

    pub(super) fn step_it_bypass(&mut self) -> Result<Step, CoreError> {
        let start_pc = self.pc();
        let it = self.it_state();
        self.bypass_fault_width = 0;
        if self.vm.code.breakpoints.contains(&start_pc) {
            return Ok(Step::Breakpoint);
        }
        let before = self.executed_instructions();
        self.bypass_lifter.instruction_lifter = lifter::InstructionLifter::new();
        self.bypass_lifter.set_context(self.it_decode_context(it));
        let mut code = BlockTable::default();
        let cpu = &mut *self.vm.cpu;
        let group = self
            .bypass_lifter
            .lift_block(&mut lifter::Context::new(cpu, &mut code, start_pc))
            .map_err(|e| {
                cpu.exception = Exception::new(e.into(), start_pc);
                CoreError::Execution {
                    pc: start_pc,
                    exit: format!("{:?}", VmExit::UnhandledException((e.into(), start_pc))),
                }
            })?;
        self.bypass_injectors.inject(cpu, &group, &mut code);
        if !code
            .blocks
            .iter()
            .flat_map(|b| &b.pcode.instructions)
            .all(|inst| cpu.validate(inst))
        {
            return Err(CoreError::Execution {
                pc: start_pc,
                exit: "invalid injected p-code".into(),
            });
        }
        let retired = fpu::scoped(&mut self.fp_diag, || {
            cpu.exception.clear();
            cpu.update_fuel(1);
            let mut id = group.blocks.0;
            let retired = loop {
                let block = &code.blocks[id];
                // Safety: every instruction in this private table was validated above.
                if let Some(off) = unsafe { cpu.interpret_block_unchecked(&block.pcode, 0) } {
                    self.bypass_fault_width = access_width(&block.pcode.instructions[off]);
                    break false;
                }
                match cpu.block_exit(block.exit) {
                    Target::Internal(next) => id = next,
                    Target::External(addr) => {
                        let pc = cpu.read_dynamic(addr).zxt();
                        cpu.write_pc(pc);
                        break true;
                    }
                    Target::Invalid(e, pc) => {
                        cpu.write_pc(pc);
                        cpu.exception = Exception::new(e.into(), pc);
                        break false;
                    }
                }
            };
            cpu.update_fuel(0);
            cpu.exit_requested = false;
            cpu.block_id = u64::MAX;
            cpu.block_offset = 0;
            cpu.jit_inst_offset = 0;
            retired
        });
        let exit = match ExceptionCode::from_u32(cpu.exception.code) {
            ExceptionCode::None if retired => {
                self.set_it_state(advance_it_state(it));
                return Ok(Step::Executed);
            }
            ExceptionCode::SoftwareBreakpoint => VmExit::Breakpoint,
            ExceptionCode::Sleep => VmExit::Halt,
            code @ (ExceptionCode::Syscall | ExceptionCode::Environment) => {
                VmExit::UnhandledException((code, cpu.exception.value))
            }
            code => {
                return Err(CoreError::Execution {
                    pc: cpu.read_pc(),
                    exit: format!(
                        "{:?}",
                        VmExit::UnhandledException((code, cpu.exception.value))
                    ),
                })
            }
        };
        self.finish_steps(before, exit)
    }
}
