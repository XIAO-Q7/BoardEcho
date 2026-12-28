//! Thread/MSP, basic-frame bridge. Instruction semantics remain in Icicle/SLEIGH.
use super::{mpu::MpuFault, ArchError, Nvic};
use crate::core::{decode_it_from_xpsr, encode_it_in_xpsr, is_valid_it_state, Core, CoreError};
use icicle_vm::cpu::mem::perm;
use icicle_vm::cpu::{Cpu, ValueSource};
use pcode::{Value, VarNode};
use std::{cell::RefCell, rc::Rc};

const PRIMASK: &str = "_cortexm_primask";
const IPSR: &str = "_cortexm_ipsr";
const CONTROL: &str = "_cortexm_control";
const MSP: &str = "_cortexm_msp";
const PSP: &str = "_cortexm_psp";
const BASEPRI: &str = "_cortexm_basepri";
const FAULTMASK: &str = "_cortexm_faultmask";
const FP_POLICY: &str = "_cortexm_fp_policy";
const CCR: &str = "_cortexm_ccr";
const MSPLIM: &str = "_cortexm_msplim";
const PSPLIM: &str = "_cortexm_psplim";
const NOCP: u64 = 0x4e4f4350;
const FRAME_REGS: [&str; 6] = ["r0", "r1", "r2", "r3", "r12", "lr"];
const FLAGS: [(&str, u32); 9] = [
    ("NG", 31),
    ("ZR", 30),
    ("CY", 29),
    ("OV", 28),
    ("Q", 27),
    ("GE1", 16),
    ("GE2", 17),
    ("GE3", 18),
    ("GE4", 19),
];

const THUMB: u32 = 1 << 24;
const STACK_ALIGN: u32 = 1 << 9;

impl From<CoreError> for ArchError {
    fn from(error: CoreError) -> Self {
        Self::Core(error)
    }
}

use crate::diagnostics::{SoftWarningKind as Kind, WarningSource};
pub struct CortexM {
    pub(crate) faults: super::FaultHistory,
    machine: std::rc::Weak<RefCell<crate::Machine>>,
    div_seen: VarNode,
    control: VarNode,
    ipsr: VarNode,
    nvic: Rc<RefCell<Nvic>>,
}
impl CortexM {
    pub(crate) fn attach(&mut self, m: &Rc<RefCell<crate::Machine>>) {
        self.machine = Rc::downgrade(m);
    }
    fn warning(&self, core: &Core, address: u32, kind: Kind) {
        if let Some(m) = self.machine.upgrade() {
            m.borrow_mut().record_external_warning(
                WarningSource::Memory {
                    pc: core.pc() as u32,
                    address,
                },
                kind,
            );
        }
    }
    pub(crate) fn take_div_zero(&self, core: &mut Core) -> bool {
        let hit = core.vm.cpu.read_var::<u32>(self.div_seen) != 0;
        core.vm.cpu.write_var(self.div_seen, 0u32);
        hit
    }
    pub(crate) fn stack_limit(&self, core: &Core) -> (bool, u32) {
        let psp = using_psp(&core.vm.cpu);
        (
            psp,
            read_named(&core.vm.cpu, if psp { PSPLIM } else { MSPLIM }),
        )
    }
    pub(crate) fn svc(&mut self, core: &Core) -> Result<(), ArchError> {
        self.nvic.borrow_mut().pend_svc(
            read_named(&core.vm.cpu, PRIMASK) != 0,
            read_named(&core.vm.cpu, BASEPRI) as u8,
            read_named(&core.vm.cpu, FAULTMASK) != 0,
        )
    }
    pub(crate) fn privileged(&self, core: &Core) -> bool {
        core.vm.cpu.read_var::<u32>(self.ipsr) != 0
            || core.vm.cpu.read_var::<u32>(self.control) & 1 == 0
    }
    pub(crate) fn handle_mpu_fault(
        &mut self,
        core: &mut Core,
        fault: MpuFault,
    ) -> Result<bool, ArchError> {
        // ARMv7-M / ARMv8-M §B3.2.2: PPB (0xE000_0000..0xE010_0000) bypasses the MPU;
        // unprivileged data accesses raise a precise BusFault (BFSR=0x82, BFAR=addr),
        // whereas instruction fetches from PPB still raise MemManage (IACCVIOL).
        if !fault.exec && (0xe000_0000..0xe010_0000).contains(&u64::from(fault.address)) {
            self.warning(
                core,
                fault.address,
                Kind::BusFault {
                    address: fault.address,
                    write: fault.write,
                },
            );
            self.nvic.borrow_mut().system.bfar = fault.address;
            return self.dispatch_fault(core, 5, (1 << 9) | (1 << 15), None);
        }
        let flags = if fault.exec { 1 } else { 0x82 };
        if !fault.exec {
            self.nvic.borrow_mut().system.mmfar = fault.address;
        }
        self.warning(
            core,
            fault.address,
            Kind::MemManageFault {
                address: fault.address,
                write: fault.write,
                exec: fault.exec,
                mmfsr: flags,
            },
        );
        self.dispatch_fault(core, 4, flags.into(), None)
    }
    pub(crate) fn mpu_violation(&self, core: &mut Core) -> Option<MpuFault> {
        use icicle_vm::cpu::ExceptionCode as E;
        let code = core.vm.cpu.exception.code;
        let addr = core.vm.cpu.exception.value;
        let exec = code == E::ExecViolation as u32;
        let write = code == E::WritePerm as u32 || code == E::WriteUnmapped as u32;
        let ppb = (0xe000_0000..0xe010_0000).contains(&addr);
        let perm_fault = [E::ReadPerm, E::WritePerm, E::ExecViolation]
            .iter()
            .any(|e| *e as u32 == code);
        let unmapped = [E::ReadUnmapped, E::WriteUnmapped]
            .iter()
            .any(|e| *e as u32 == code);
        let width = if exec {
            // A Thumb-2 instruction can straddle two protection regions.
            if addr & 31 == 30
                && core
                    .read_bytes::<2>(addr)
                    .is_ok_and(|bytes| u16::from_le_bytes(bytes) >> 11 >= 0x1d)
            {
                4
            } else {
                2
            }
        } else {
            u64::from(core.fault_access_width().max(1))
        };
        let denied = {
            let n = self.nvic.borrow();
            let hfnmi = matches!(n.current_exception(), 2 | 3);
            (perm_fault || ppb && unmapped)
                && (n.mpu().effectively_enabled(hfnmi) || ppb)
                && !(exec && addr >= 0xffff_ff00)
                && !n.mpu().allows(
                    addr,
                    width,
                    if exec {
                        perm::EXEC
                    } else if write {
                        perm::WRITE
                    } else {
                        perm::READ
                    },
                    self.privileged(core),
                    hfnmi,
                )
        };
        denied.then(|| MpuFault {
            pc: core.pc() as u32,
            address: addr as u32,
            write,
            exec,
        })
    }
    pub(crate) fn handle_fault(&mut self, core: &mut Core) -> Result<bool, ArchError> {
        use icicle_vm::cpu::ExceptionCode as E;
        if let Some(f) = self.mpu_violation(core) {
            return self.handle_mpu_fault(core, f);
        }
        let code = core.vm.cpu.exception.code;
        let (target, flag) = if code == E::InvalidInstruction as u32 {
            (
                6,
                if core.vm.cpu.exception.value == NOCP {
                    1 << 19
                } else {
                    1 << 16
                },
            )
        } else if code == E::DivisionException as u32 {
            (6, 1 << 25)
        } else if code == E::ReadUnaligned as u32 || code == E::WriteUnaligned as u32 {
            self.warning(
                core,
                core.vm.cpu.exception.value as u32,
                Kind::UnalignedAccess {
                    address: core.vm.cpu.exception.value as u32,
                    write: code == E::WriteUnaligned as u32,
                },
            );
            (6, 1 << 24)
        } else if [E::ReadUnmapped, E::WriteUnmapped, E::ReadPerm, E::WritePerm]
            .iter()
            .any(|x| *x as u32 == code)
        {
            if code == E::ReadUnmapped as u32 || code == E::WriteUnmapped as u32 {
                self.warning(
                    core,
                    core.vm.cpu.exception.value as u32,
                    Kind::BusFault {
                        address: core.vm.cpu.exception.value as u32,
                        write: code == E::WriteUnmapped as u32,
                    },
                );
            }
            self.nvic.borrow_mut().system.bfar = core.vm.cpu.exception.value as u32;
            (5, (1 << 9) | (1 << 15))
        } else {
            return Ok(false);
        };
        self.dispatch_fault(core, target, flag, None)
    }
    fn dispatch_fault(
        &mut self,
        core: &mut Core,
        target: usize,
        flag: u32,
        entering: Option<usize>,
    ) -> Result<bool, ArchError> {
        let mut n = self.nvic.borrow_mut();
        n.system.cfsr |= flag;
        let enabled = n.system.shcsr & (1 << (target + 12)) != 0;
        let current = n.current_exception();
        let masked =
            read_named(&core.vm.cpu, PRIMASK) != 0 || read_named(&core.vm.cpu, FAULTMASK) != 0;
        let base = read_named(&core.vm.cpu, BASEPRI);
        let cause = target;
        let target = if enabled
            && entering.is_none_or(|e| n.preempt_priority(target) < n.preempt_priority(e))
            && !masked
            && !n.basepri_blocks(target, base as u8)
            && (current == 0 || n.preempt_priority(target) < n.preempt_priority(current))
        {
            target
        } else {
            n.system.hfsr |= 1 << 30;
            3
        };
        // Capture before vector validation, exception entry and any handler writes.
        // A stacking failure while dispatching a fault belongs to the same site.
        self.faults.capture(
            core,
            &n,
            self.machine.upgrade(),
            cause,
            target,
            flag,
            entering,
        );
        if matches!(entering, Some(2 | 3))
            || current == 2
            || current == 3
            || read_named(&core.vm.cpu, FAULTMASK) != 0
        {
            return Err(ArchError::InvalidState("fault escalation lockup"));
        }
        let handler = core.read_u32(u64::from(n.vector_base()) + target as u64 * 4)?;
        let address = u64::from(handler & !1);
        if handler & 1 == 0
            || !(core.code_contains(address, 2)
                || n.mpu().effectively_enabled(matches!(target, 2 | 3))
                    && core.ram_contains(address, 2))
        {
            return Ok(false);
        }
        n.pend_exception(target);
        core.vm.cpu.exception.clear();
        Ok(true)
    }
    pub(crate) fn system_reset(&mut self, core: &mut Core, lines: usize) -> Result<(), ArchError> {
        self.faults = Default::default();
        let mut reset = Nvic::with_lines(lines)?;
        reset.set_cpuid(self.nvic.borrow().system.cpuid);
        reset.system.features = self.nvic.borrow().system.features;
        reset.system.mpu = self.nvic.borrow().mpu().reset_copy();
        *self.nvic.borrow_mut() = reset;
        write_named(&mut core.vm.cpu, PRIMASK, 0);
        write_named(&mut core.vm.cpu, IPSR, 0);
        for name in [CONTROL, PSP, BASEPRI, FAULTMASK, MSPLIM, PSPLIM] {
            write_named(&mut core.vm.cpu, name, 0);
        }
        let sp = core.stack_pointer();
        write_named(&mut core.vm.cpu, MSP, sp);
        Ok(())
    }
    pub fn new(core: &mut Core) -> Result<Self, ArchError> {
        Self::with_irq_lines(core, 32)
    }
    pub fn with_irq_lines(core: &mut Core, n: usize) -> Result<Self, ArchError> {
        let nvic = Nvic::with_lines(n)?;
        for name in FRAME_REGS.into_iter().chain(FLAGS.map(|(name, _)| name)) {
            if core.vm.cpu.arch.sleigh.get_varnode(name).is_none() {
                return Err(ArchError::InvalidState(
                    "required Cortex-M register missing",
                ));
            }
        }
        if core.vm.cpu.arch.sleigh.get_varnode(PRIMASK).is_some() {
            return Err(ArchError::InvalidState(
                "Core already has a Cortex-M bridge",
            ));
        }
        for name in [
            PRIMASK,
            IPSR,
            CONTROL,
            MSP,
            PSP,
            BASEPRI,
            FAULTMASK,
            FP_POLICY,
            MSPLIM,
            PSPLIM,
            CCR,
            "_diag_div_zero",
        ] {
            let var =
                core.vm
                    .cpu
                    .arch
                    .sleigh
                    .add_custom_reg(name, 4)
                    .ok_or(ArchError::InvalidState(
                        "cannot allocate architecture register",
                    ))?;
            core.vm.cpu.write_var(var, 0u32);
        }
        icicle_vm::builder_register_helpers(
            &mut core.vm,
            &[
                ("enableIRQinterrupts", enable_irq),
                ("disableIRQinterrupts", disable_irq),
                ("isIRQinterruptsEnabled", get_primask),
                ("isCurrentModePrivileged", privileged),
                ("isThreadModePrivileged", thread_privileged),
                ("isUsingMainStack", using_msp),
                ("isThreadMode", thread_mode),
                ("getCurrentExceptionNumber", get_ipsr),
                ("cortexFpAccess", fp_access),
                ("cortexDivideZero", |c, _, _| {
                    write_named(c, "_diag_div_zero", 1);
                    if read_named(c, CCR) & 16 != 0 {
                        c.exception.code = icicle_vm::cpu::ExceptionCode::DivisionException as u32;
                        c.exception.value = 0;
                    }
                }),
                ("getMainStackPointer", get_msp),
                ("setMainStackPointer", set_msp),
                ("getProcessStackPointer", get_psp),
                ("setProcessStackPointer", set_psp),
                ("getMainStackPointerLimit", |c, d, _| {
                    c.write_trunc(d, read_named(c, MSPLIM))
                }),
                ("getProcessStackPointerLimit", |c, d, _| {
                    c.write_trunc(d, read_named(c, PSPLIM))
                }),
                ("setMainStackPointerLimit", |c, _, a| {
                    if !is_privileged(c) {
                        return;
                    }
                    write_named(c, MSPLIM, c.read::<u32>(a[0]) & !7)
                }),
                ("setProcStackPointerLimit", |c, _, a| {
                    if !is_privileged(c) {
                        return;
                    }
                    write_named(c, PSPLIM, c.read::<u32>(a[0]) & !7)
                }),
                ("writeControlRegister", set_control),
                ("readControlRegister", get_control),
                ("setBasePriority", set_basepri),
                ("getBasePriority", get_basepri),
                ("enableFIQinterrupts", enable_fiq),
                ("disableFIQinterrupts", disable_fiq),
                ("isFIQinterruptsEnabled", get_faultmask),
            ],
        );
        let ccr = named(&core.vm.cpu, CCR);
        super::alignment::install(core, ccr)?;
        Ok(Self {
            faults: Default::default(),
            control: named(&core.vm.cpu, CONTROL),
            ipsr: named(&core.vm.cpu, IPSR),
            div_seen: named(&core.vm.cpu, "_diag_div_zero"),
            machine: Default::default(),
            nvic: Rc::new(RefCell::new(nvic)),
        })
    }

    pub fn nvic(&self) -> Rc<RefCell<Nvic>> {
        self.nvic.clone()
    }

    pub fn wfi_wakeup(&self) -> bool {
        self.nvic.borrow().wfi_wakeup()
    }

    pub(crate) fn sync_fp_policy(&self, core: &mut Core) {
        let n = self.nvic.borrow();
        let policy = ((n.system.cpacr >> 20) & 15) | ((n.system.fpccr >> 31) << 4);
        write_named(&mut core.vm.cpu, FP_POLICY, policy);
        write_named(&mut core.vm.cpu, CCR, n.system.ccr);
    }

    pub fn try_enter(&mut self, core: &mut Core) -> Result<bool, ArchError> {
        Ok(self.try_enter_info(core)?.is_some())
    }

    pub(crate) fn try_enter_info(
        &mut self,
        core: &mut Core,
    ) -> Result<Option<(u32, u64)>, ArchError> {
        let Some(exception) = self.nvic.borrow().pending_exception(
            read_named(&core.vm.cpu, PRIMASK) != 0,
            read_named(&core.vm.cpu, BASEPRI) as u8,
            read_named(&core.vm.cpu, FAULTMASK) != 0,
        ) else {
            return Ok(None);
        };
        if (3..=6).contains(&exception) {
            self.faults
                .on_entry(core, &self.nvic.borrow(), self.machine.upgrade(), exception);
        }
        if core.vm.cpu.isa_mode() != 1 {
            return Err(ArchError::InvalidState(
                "only Thread/MSP Thumb exception entry supported",
            ));
        }
        let vector = u64::from(self.nvic.borrow().vector_base()) + exception as u64 * 4;
        let handler = core.read_u32(vector)?;
        let address = u64::from(handler & !1);
        if handler & 1 == 0
            || !(core.code_contains(address, 2)
                || self
                    .nvic
                    .borrow()
                    .mpu()
                    .effectively_enabled(matches!(exception, 2 | 3))
                    && core.ram_contains(address, 2))
        {
            return Err(ArchError::InvalidState(
                "IRQ vector is not Flash Thumb code",
            ));
        }
        let sp = core.stack_pointer();
        if sp & 3 != 0 {
            return Err(ArchError::InvalidState("MSP is not word aligned"));
        }
        let control = read_named(&core.vm.cpu, CONTROL);
        let extended = control & 4 != 0;
        let frame_sp = sp
            .checked_sub(if extended { 104 } else { 32 })
            .ok_or(ArchError::InvalidState("exception stack underflow"))?
            & !7;
        let frame_len = u64::from(sp - frame_sp);
        let frame_writable = self.nvic.borrow().mpu().allows(
            frame_sp.into(),
            frame_len,
            perm::WRITE,
            true,
            matches!(exception, 2 | 3) || matches!(self.nvic.borrow().current_exception(), 2 | 3),
        );
        if !frame_writable {
            if exception != 4 {
                if !self.dispatch_fault(core, 4, 1 << 4, Some(exception))? {
                    return Err(ArchError::InvalidState("missing stacking fault handler"));
                }
                return self.try_enter_info(core);
            }
            // The pending MemManage has not become active yet. MSTKERR is
            // part of this entry, not a second fault in the handler. Keep
            // the original MMFAR, reserve SP and leave the invalid frame alone.
            let mut n = self.nvic.borrow_mut();
            n.system.cfsr |= 1 << 4;
            self.faults.stacking_error(&n);
        }
        if !core.ram_contains(u64::from(frame_sp), frame_len) {
            return Err(ArchError::InvalidState("exception frame outside RAM"));
        }
        let mut frame = [0; 8];
        for (word, name) in frame[..6].iter_mut().zip(FRAME_REGS) {
            *word = read_named(&core.vm.cpu, name);
        }
        frame[6] = core.pc() as u32;
        let previous = read_named(&core.vm.cpu, IPSR);
        let psp = using_psp(&core.vm.cpu);
        // v8-M compatibility model: report STKOF but complete a mapped frame,
        // as in the reference. An actual unmapped stack remains an error.
        if frame_sp < read_named(&core.vm.cpu, if psp { PSPLIM } else { MSPLIM }) {
            self.warning(
                core,
                frame_sp,
                Kind::StackOverflow {
                    sp: frame_sp,
                    limit: read_named(&core.vm.cpu, if psp { PSPLIM } else { MSPLIM }),
                },
            );
            self.nvic.borrow_mut().system.cfsr |= 1 << 20;
        }
        frame[7] = pack_flags(&core.vm.cpu)
            | encode_it_in_xpsr(core.it_state())
            | THUMB
            | previous
            | if sp & 4 != 0 { STACK_ALIGN } else { 0 };
        if frame_writable {
            for (i, word) in frame.into_iter().enumerate() {
                core.write_u32(u64::from(frame_sp) + i as u64 * 4, word)?;
            }
        }
        if extended && frame_writable {
            for i in 0..16 {
                let word = read_named(&core.vm.cpu, &format!("s{i}"));
                core.write_u32(u64::from(frame_sp) + 32 + i * 4, word)?;
            }
            core.write_u32(u64::from(frame_sp) + 96, read_named(&core.vm.cpu, "fpscr"))?;
        }
        self.nvic.borrow_mut().activate_exception(exception)?;
        if exception == 3 {
            self.warning(
                core,
                handler & !1,
                Kind::HardFault {
                    cfsr: self.nvic.borrow().system.cfsr,
                },
            );
        }
        write_named(&mut core.vm.cpu, if psp { PSP } else { MSP }, frame_sp);
        let msp = read_named(&core.vm.cpu, MSP);
        core.vm.cpu.write_var(core.vm.cpu.arch.reg_sp, msp);
        write_named(&mut core.vm.cpu, IPSR, exception as u32);
        write_named(&mut core.vm.cpu, CONTROL, control & !4);
        write_named(
            &mut core.vm.cpu,
            "lr",
            if previous != 0 {
                0xfffffff1
            } else if psp {
                0xfffffffd
            } else {
                0xfffffff9
            } & if extended { !16 } else { u32::MAX },
        );
        core.clear_it_state();
        core.vm.cpu.set_isa_mode(1);
        core.vm.cpu.write_pc(u64::from(handler & !1));
        core.vm.cpu.exception.clear();
        Ok(Some((exception as u32, u64::from(handler & !1))))
    }

    pub fn try_return(&mut self, core: &mut Core) -> Result<bool, ArchError> {
        Ok(self.try_return_info(core)?.is_some())
    }

    pub(crate) fn try_return_info(&mut self, core: &mut Core) -> Result<Option<u32>, ArchError> {
        // BX/POP normalize away bit 0 in the engine's PC. Decode the architectural token,
        // not instructions or unmapped bytes at the target address.
        let pc = core.pc();
        if pc < 0xffff_ff00 {
            return Ok(None);
        }
        let token = pc | 1;
        let extended = token & 16 == 0;
        let valid_v7m = matches!(token | 16, 0xfffffff1 | 0xfffffff9 | 0xfffffffd);
        // ARMv8-M non-secure (NTZ) EXC_RETURN tokens clear S (bit 6) and ES (bit 0,
        // normalized above by `pc | 1`) while keeping DCRS=1 (bit 5): 0xFFFFFFBC/AC/B8/A8/B0/A0.
        let valid_v8m_ntz =
            (token & 0x60 == 0x20) && matches!(token | 0x50, 0xfffffff1 | 0xfffffff9 | 0xfffffffd);
        if !valid_v7m && !valid_v8m_ntz {
            return Err(ArchError::InvalidState(
                "only Thread/MSP basic EXC_RETURN supported",
            ));
        }
        let ipsr = read_named(&core.vm.cpu, IPSR);
        if ipsr == 0 || self.nvic.borrow().current_exception() != ipsr as usize {
            return Err(ArchError::InvalidState(
                "EXC_RETURN without active external IRQ",
            ));
        }
        let psp = token & 4 != 0;
        let thread = token & 8 != 0;
        let sp = u64::from(if psp {
            read_named(&core.vm.cpu, PSP)
        } else {
            core.stack_pointer()
        });
        if !self.nvic.borrow().mpu().allows(
            sp,
            if extended { 104 } else { 32 },
            perm::READ,
            true,
            matches!(ipsr, 2 | 3),
        ) {
            if !self.dispatch_fault(core, 4, 1 << 3, None)? {
                return Err(ArchError::InvalidState("missing unstacking fault handler"));
            }
            return Ok(None);
        }
        if sp & 7 != 0 || !core.ram_contains(sp, 32) {
            return Err(ArchError::InvalidState("invalid exception frame address"));
        }
        let mut frame = [0u32; 8];
        for (i, word) in frame.iter_mut().enumerate() {
            *word = core.read_u32(sp + i as u64 * 4)?;
        }
        let xpsr = frame[7];
        let it = decode_it_from_xpsr(xpsr);
        let expected = if thread {
            0
        } else {
            *self
                .nvic
                .borrow()
                .system
                .active
                .iter()
                .rev()
                .nth(1)
                .ok_or(ArchError::InvalidState("no preempted handler"))? as u32
        };
        if xpsr & THUMB == 0
            || xpsr & 0x1ff != expected
            || !is_valid_it_state(it)
            || (thread && self.nvic.borrow().system.active.len() != 1)
        {
            return Err(ArchError::InvalidState(
                "invalid stacked xPSR or exception nesting",
            ));
        }
        // ARMv7-M / ARMv8-M PopStack() masks bit 0 of the stacked ReturnAddress
        // (FreeRTOS ARM_CM33_NTZ stacks Thumb function pointers with bit 0 = 1).
        let ret_pc = frame[6] & !1;
        if !(core.code_contains(u64::from(ret_pc), 2)
            || self
                .nvic
                .borrow()
                .mpu()
                .effectively_enabled(matches!(expected, 2 | 3))
                && core.ram_contains(ret_pc.into(), 2)
            || !thread && ret_pc >= 0xffff_ff00)
        {
            return Err(ArchError::InvalidState("invalid stacked return PC"));
        }
        let frame_len =
            if extended { 104 } else { 32 } + if xpsr & STACK_ALIGN != 0 { 4 } else { 0 };
        if xpsr & STACK_ALIGN != 0
            && !self.nvic.borrow().mpu().allows(
                sp + frame_len - 4,
                4,
                perm::READ,
                true,
                matches!(ipsr, 2 | 3),
            )
        {
            if !self.dispatch_fault(core, 4, 1 << 3, None)? {
                return Err(ArchError::InvalidState("missing unstacking fault handler"));
            }
            return Ok(None);
        }
        let restored_sp = sp + frame_len;
        if !core.ram_contains(sp, frame_len) || restored_sp > u64::from(u32::MAX) {
            return Err(ArchError::InvalidState("restored MSP outside RAM"));
        }
        // All validation precedes register/NVIC mutation.
        if extended {
            let mut fp = [0; 17];
            for (i, w) in fp.iter_mut().enumerate() {
                *w = core.read_u32(sp + 32 + 4 * i as u64)?;
            }
            for (i, w) in fp[..16].iter().enumerate() {
                write_named(&mut core.vm.cpu, &format!("s{i}"), *w);
            }
            write_named(&mut core.vm.cpu, "fpscr", fp[16]);
        }
        for (name, word) in FRAME_REGS.into_iter().zip(frame) {
            write_named(&mut core.vm.cpu, name, word);
        }
        for (name, bit) in FLAGS {
            write_named(&mut core.vm.cpu, name, (xpsr >> bit) & 1);
        }
        let msp = core.stack_pointer();
        write_named(&mut core.vm.cpu, MSP, msp);
        write_named(
            &mut core.vm.cpu,
            if psp { PSP } else { MSP },
            restored_sp as u32,
        );
        let control = (read_named(&core.vm.cpu, CONTROL) & !4) | if extended { 4 } else { 0 };
        write_named(&mut core.vm.cpu, CONTROL, control);
        if thread {
            write_named(
                &mut core.vm.cpu,
                CONTROL,
                (control & !2) | if psp { 2 } else { 0 },
            );
        }
        write_named(&mut core.vm.cpu, IPSR, expected);
        if ipsr != 2 {
            write_named(&mut core.vm.cpu, FAULTMASK, 0);
        }
        core.vm
            .cpu
            .write_var(core.vm.cpu.arch.reg_sp, restored_sp as u32);
        core.vm.cpu.set_isa_mode(1);
        core.set_it_state(it);
        core.vm.cpu.write_pc(u64::from(ret_pc));
        core.vm.cpu.exception.clear();
        self.nvic.borrow_mut().complete_exception(ipsr as usize)?;
        Ok(Some(expected))
    }
}

fn named(cpu: &Cpu, name: &str) -> VarNode {
    cpu.arch
        .sleigh
        .get_varnode(name)
        .expect("validated in CortexM::new")
}
fn read_named(cpu: &Cpu, name: &str) -> u32 {
    cpu.read_dynamic(named(cpu, name).into()).zxt()
}
fn write_named(cpu: &mut Cpu, name: &str, value: u32) {
    cpu.write_trunc(named(cpu, name), value);
}
fn pack_flags(cpu: &Cpu) -> u32 {
    FLAGS.into_iter().fold(0, |xpsr, (name, bit)| {
        xpsr | ((read_named(cpu, name) & 1) << bit)
    })
}
// These helpers are static functions and obtain state from the current CPU, never TLS.
fn fp_access(cpu: &mut Cpu, _: VarNode, _: [Value; 2]) {
    let policy = read_named(cpu, FP_POLICY);
    let priv_ok = read_named(cpu, IPSR) != 0 || read_named(cpu, CONTROL) & 1 == 0;
    if !(policy & 15 == 15 || policy & 15 == 5 && priv_ok) {
        cpu.exception.code = icicle_vm::cpu::ExceptionCode::InvalidInstruction as u32;
        cpu.exception.value = NOCP;
    } else if policy & 16 != 0 {
        write_named(cpu, CONTROL, read_named(cpu, CONTROL) | 4);
    }
}
fn enable_irq(cpu: &mut Cpu, _: VarNode, args: [Value; 2]) {
    if !is_privileged(cpu) {
        return;
    }
    // SLEIGH uses the same userop for CPSIE (no argument) and MSR PRIMASK (mask bit).
    let value: u32 = if args[0].is_invalid() {
        0
    } else {
        cpu.read_dynamic(args[0]).zxt()
    };
    let mask = value & 1;
    write_named(cpu, PRIMASK, mask);
    if mask == 0 {
        cpu.request_exit();
    }
}
fn disable_irq(cpu: &mut Cpu, _: VarNode, _: [Value; 2]) {
    if !is_privileged(cpu) {
        return;
    }
    write_named(cpu, PRIMASK, 1);
}
fn get_primask(cpu: &mut Cpu, dst: VarNode, _: [Value; 2]) {
    cpu.write_trunc(dst, read_named(cpu, PRIMASK));
}
fn get_ipsr(cpu: &mut Cpu, dst: VarNode, _: [Value; 2]) {
    cpu.write_trunc(dst, read_named(cpu, IPSR));
}
fn is_privileged(cpu: &Cpu) -> bool {
    read_named(cpu, IPSR) != 0 || read_named(cpu, CONTROL) & 1 == 0
}
fn privileged(cpu: &mut Cpu, dst: VarNode, _: [Value; 2]) {
    cpu.write_trunc(dst, u32::from(is_privileged(cpu)));
}
fn thread_privileged(cpu: &mut Cpu, dst: VarNode, _: [Value; 2]) {
    cpu.write_trunc(dst, u32::from(read_named(cpu, CONTROL) & 1 == 0));
}
fn thread_mode(cpu: &mut Cpu, dst: VarNode, _: [Value; 2]) {
    cpu.write_trunc(dst, u32::from(read_named(cpu, IPSR) == 0));
}
fn get_msp(cpu: &mut Cpu, dst: VarNode, _: [Value; 2]) {
    cpu.write_trunc(
        dst,
        if using_psp(cpu) {
            read_named(cpu, MSP)
        } else {
            cpu.read_var::<u32>(cpu.arch.reg_sp)
        },
    );
}
fn set_msp(cpu: &mut Cpu, _: VarNode, args: [Value; 2]) {
    if !is_privileged(cpu) {
        return;
    }
    let v = cpu.read::<u32>(args[0]) & !3;
    write_named(cpu, MSP, v);
    if !using_psp(cpu) {
        cpu.write_var(cpu.arch.reg_sp, v);
    }
}
fn using_psp(cpu: &Cpu) -> bool {
    read_named(cpu, IPSR) == 0 && read_named(cpu, CONTROL) & 2 != 0
}
fn using_msp(cpu: &mut Cpu, dst: VarNode, _: [Value; 2]) {
    cpu.write_trunc(dst, u32::from(!using_psp(cpu)));
}
fn get_psp(cpu: &mut Cpu, dst: VarNode, _: [Value; 2]) {
    cpu.write_trunc(
        dst,
        if using_psp(cpu) {
            cpu.read_var::<u32>(cpu.arch.reg_sp)
        } else {
            read_named(cpu, PSP)
        },
    );
}
fn set_psp(cpu: &mut Cpu, _: VarNode, args: [Value; 2]) {
    if !is_privileged(cpu) {
        return;
    }
    let v = cpu.read::<u32>(args[0]) & !3;
    write_named(cpu, PSP, v);
    if using_psp(cpu) {
        cpu.write_var(cpu.arch.reg_sp, v);
    }
}
fn set_control(cpu: &mut Cpu, _: VarNode, args: [Value; 2]) {
    if !is_privileged(cpu) {
        return;
    }
    let v: u32 = cpu.read_dynamic(args[0]).zxt();
    let sp = cpu.read_var::<u32>(cpu.arch.reg_sp);
    write_named(cpu, if using_psp(cpu) { PSP } else { MSP }, sp);
    let old = read_named(cpu, CONTROL);
    if (old ^ v) & 1 != 0 {
        cpu.request_exit();
    }
    let mask = if read_named(cpu, IPSR) == 0 { 7 } else { 5 };
    write_named(cpu, CONTROL, (old & !mask) | (v & mask));
    let bank = if using_psp(cpu) { PSP } else { MSP };
    cpu.write_var(cpu.arch.reg_sp, read_named(cpu, bank));
}
fn get_control(cpu: &mut Cpu, dst: VarNode, _: [Value; 2]) {
    cpu.write_trunc(dst, read_named(cpu, CONTROL));
}
fn set_basepri(cpu: &mut Cpu, _: VarNode, args: [Value; 2]) {
    if !is_privileged(cpu) {
        return;
    }
    let v: u32 = cpu.read_dynamic(args[0]).zxt();
    write_named(cpu, BASEPRI, v & 0xf0);
    cpu.request_exit();
}
fn get_basepri(cpu: &mut Cpu, dst: VarNode, _: [Value; 2]) {
    cpu.write_trunc(dst, read_named(cpu, BASEPRI));
}
fn enable_fiq(cpu: &mut Cpu, _: VarNode, args: [Value; 2]) {
    if !is_privileged(cpu) {
        return;
    }
    let v = if args[0].is_invalid() {
        0
    } else {
        let v: u32 = cpu.read_dynamic(args[0]).zxt();
        v & 1
    };
    write_named(cpu, FAULTMASK, v);
    if v == 0 {
        cpu.request_exit();
    }
}
fn disable_fiq(cpu: &mut Cpu, _: VarNode, _: [Value; 2]) {
    if !is_privileged(cpu) {
        return;
    }
    write_named(cpu, FAULTMASK, 1);
}
fn get_faultmask(cpu: &mut Cpu, dst: VarNode, _: [Value; 2]) {
    cpu.write_trunc(dst, read_named(cpu, FAULTMASK));
}
