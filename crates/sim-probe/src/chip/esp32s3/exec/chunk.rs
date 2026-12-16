//! Per-instance clock anchor for an uninterrupted run of a single awake core.
//! Bus and CPU clocks are separate because an MMU handler cannot borrow the CPU.
//! A literal RSR.CCOUNT settles the CPU clock without advancing the bus.
use crate::chip::esp32s3::gdma::TxWindow;
use crate::chip::esp32s3::{devices::Devices, executable, extmem, xtensa, Vm};
use icicle_vm::cpu::{mem::Mmu, ValueSource};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Default, Copy, Clone)]
pub(in crate::chip::esp32s3) struct State {
    pub core: usize,
    pub start: u64,
    pub max: u64,
    pub runnable: [bool; 2],
    preadvanced: bool,
    tx: Option<TxWindow>,
    bus: u64,
    pub bus_sequence: u64,
    clock: u64,
    pub last: u64,
    pub previous: u64,
    pub markers: u64,
}
// Only update the PC trail on each instruction. The much larger grant (clocks,
// DMA window, bus sequence) only needs the trail at settlement and exit.
#[derive(Default)]
struct Anchor {
    grant: Cell<State>,
    last: Cell<u64>,
    previous: Cell<u64>,
    markers: Cell<u64>,
}
impl Anchor {
    fn snapshot(&self) -> State {
        State {
            last: self.last.get(),
            previous: self.previous.get(),
            markers: self.markers.get(),
            ..self.grant.get()
        }
    }
}
#[derive(Clone, Default)]
pub(in crate::chip::esp32s3) struct Shared(Rc<Anchor>);
impl Shared {
    pub fn active(&self) -> bool {
        self.0.grant.get().max != 0
    }
    pub fn preadvanced(&self) -> bool {
        self.0.grant.get().preadvanced
    }
    pub fn start(&self, core: usize, start: u64, max: u64, runnable: [bool; 2]) {
        self.0.grant.set(State {
            core,
            start,
            max,
            runnable,
            ..State::default()
        });
    }
    pub fn protect_tx(&self, tx: Option<TxWindow>) {
        let mut s = self.0.grant.get();
        s.tx = tx;
        self.0.grant.set(s);
    }
    pub fn orders_tx(&self, a: u32, n: u32, kind: u32) -> bool {
        self.0
            .grant
            .get()
            .tx
            .is_some_and(|tx| tx.orders(a, n, kind))
    }
    pub fn install(
        &self,
        vm: &mut Vm,
        devices: Rc<RefCell<Devices>>,
        dirty: Rc<Cell<bool>>,
        store: icicle_vm::cpu::StoreRef,
    ) -> xtensa::jit::Native {
        let visit = self.clone();
        let clock = self.clone();
        let boundary = self.clone();
        let count = vm.cpu.arch.sleigh.get_varnode("CCOUNT").unwrap();
        xtensa::jit::Native::with_hooks(
            vm,
            Some((store, dirty)),
            |pc| executable(pc, true),
            // World-0 SRAM PMS has no permissions for flash-mapped instructions.
            // Classify the entire known fetch span, not just its start. The
            // live LX7 region attributes still apply to every fetch.
            |pc, len| {
                let rom = u64::from(crate::chip::esp32s3::media::ROM);
                (extmem::I..=extmem::I + 0x2000000 - len).contains(&pc)
                    || (rom..=rom + crate::chip::esp32s3::media::ROM_SIZE as u64 - len)
                        .contains(&pc)
            },
            move |cpu, pc| {
                let s = visit.0.grant.get();
                if s.max != 0 {
                    let n = cpu.icount() - s.start;
                    let previous = if n > visit.0.markers.get() + 1 {
                        cpu.trace[store].read(0, 4).unwrap()
                    } else {
                        visit.0.last.get()
                    };
                    visit.0.previous.set(previous);
                    visit.0.last.set(pc);
                    visit.0.markers.set(n);
                }
            },
            move |cpu| clock.settle_clock(cpu, count),
            move |cpu| {
                if !boundary.active() {
                    return;
                }
                boundary.settle_clock(cpu, count);
                boundary.access_on_bus(
                    &mut devices.borrow_mut(),
                    cpu.icount() - 1,
                    Some(&mut cpu.mem),
                );
                cpu.request_exit();
            },
        )
    }
    fn settle_clock(&self, cpu: &mut icicle_vm::cpu::Cpu, count: pcode::VarNode) {
        let mut s = self.0.grant.get();
        if s.max != 0 {
            let n = cpu.icount() - s.start;
            cpu.write_var(
                count,
                cpu.read_var::<u32>(count)
                    .wrapping_add(s.remaining_ticks(n) as u32),
            );
            s.clock = n;
            self.0.grant.set(s);
        }
    }
    pub fn access(&self, d: &mut Devices, now: u64) {
        self.access_on_bus(d, now, None);
    }
    pub fn access_on_bus(&self, d: &mut Devices, now: u64, mem: Option<&mut Mmu>) {
        let mut s = self.0.snapshot();
        if s.max != 0 {
            s.settle_bus(d, now + 1 - s.start, mem);
            self.0.grant.set(s);
        }
    }
    pub fn start_preadvanced(&self, core: usize, start: u64, k: u64) {
        self.0.grant.set(State {
            core,
            start,
            max: k,
            runnable: [true; 2],
            preadvanced: true,
            ..State::default()
        });
    }
    pub fn finish_run(&self, vm: &mut Vm, store: icicle_vm::cpu::StoreRef) -> State {
        let mut s = self.finish();
        let n = vm.cpu.icount() - s.start;
        if s.markers < n {
            let pair = vm.cpu.trace[store].read(0, 8).unwrap();
            s.last = pair as u32 as u64;
            s.previous = if n > 1 { pair >> 32 } else { 0 };
            s.markers = n;
        }
        s
    }
    pub fn finish(&self) -> State {
        let s = self.0.snapshot();
        self.0.grant.set(State::default());
        self.0.last.set(0);
        self.0.previous.set(0);
        self.0.markers.set(0);
        s
    }
}
impl State {
    pub fn settle_bus(&mut self, d: &mut Devices, n: u64, mem: Option<&mut Mmu>) {
        if self.preadvanced {
            return;
        }
        assert!(n <= self.max && n >= self.bus);
        if n > self.bus {
            self.bus_sequence = d.advance_grant(self.runnable.map(|v| !v), n - self.bus, mem);
            if self.markers >= 2 {
                d.assist.retired(self.core, self.previous as u32);
            }
            self.bus = n;
        }
    }
    pub fn remaining_ticks(&self, n: u64) -> u64 {
        n - self.clock
    }
}
