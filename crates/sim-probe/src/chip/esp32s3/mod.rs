//! ESP32-S3 on-chip RAM development machine, separate from the Cortex-M boot contract.
//! A single MMU (pages, I/O and hooks together) follows the scheduled CPU. The inactive
//! core holds an empty MMU. Native execution is explicit and instance-scoped.
mod devices;
#[cfg(not(test))]
mod exec;
#[cfg(not(test))]
mod memory;
#[cfg(not(test))]
mod peripherals;

#[cfg(not(test))]
use exec::{assist, batch, checkpoint, chunk, coverage, debug, p1_board, poll, reset, scheduler};
#[cfg(not(test))]
use memory::{cache_sram, extmem, image, media, memprot, nor, psram, spi0};
#[cfg(not(test))]
use peripherals::{
    adc, aes, clocks, ds, edma, efuse, entropy, gdma, gdma_bus, gp_spi, hmac, i2c, i2s,
    interrupt_matrix, lcd_cam, ledc, mcpwm, pads, pcnt, regi2c, rmt, rsa, rtc_cntl, sdmmc, sha,
    system, systimer, timg, touch, twai, uart, uhci, ulp, usb_otg, usb_serial_jtag,
};

// Keep the original libtest paths (including inline peripheral tests) by
// declaring the same source modules directly under esp32s3 in test builds.
#[cfg(test)]
include!("exec/mod.rs");
#[cfg(test)]
include!("memory/mod.rs");
#[cfg(test)]
include!("peripherals/mod.rs");

use crate::arch::xtensa;
pub use batch::{BatchStats, ExecutionMode, Watch};
pub use checkpoint::{BootMode, Checkpoint, IncompatibleSnapshot, Signature};
pub use debug::{Access, Cause, CoreState, CoreView, DebugStop, Diagnostic, StepReport};
pub use efuse::EfuseKey;
use icicle_vm::{
    cpu::{
        mem::{perm, Mapping, Mmu},
        ValueSource,
    },
    Vm, VmExit,
};
pub(crate) use nor::valid_nor_size;
pub use nor::NorProfile;
pub use p1_board::{P1Wiring, P7Wiring, P1_BOARD, P7_BOARD};
pub use psram::PsramProfile;

pub use scheduler::{Cursor, Event, EventKind, First, Phase, Progress};
pub use sdmmc::{CardAction, Profile as SdProfile};
use std::{cell::Cell, path::Path, rc::Rc};
pub use usb_otg::{Handshake as UsbOtgHandshake, HostToken as UsbOtgHostToken, UsbOtgDeviceAction};
pub use usb_serial_jtag::{UsbControl, UsbPacket, UsbPage, UsbState};
const I0: u32 = 0x40370000;
const I1: u32 = 0x40378000;
const D1: u32 = 0x3fc88000;
const D2: u32 = 0x3fcf0000;
const END_D: u32 = 0x3fd00000;
const END_I: u32 = I1 + (D2 - D1);
const RTC_FAST: u32 = 0x600f_e000;
const RTC_SLOW: u32 = 0x5000_0000;
const RTC_SIZE: u32 = 8192;
const DIGITAL_SIZE: u32 = END_D - D1 + I1 - I0;
fn rtc_ram(a: u32, n: u32) -> bool {
    within(a, n, RTC_FAST, RTC_FAST + RTC_SIZE) || within(a, n, RTC_SLOW, RTC_SLOW + RTC_SIZE)
}
fn physical_offset(a: u32) -> Option<u32> {
    canonical(a, 1).or_else(|| {
        [RTC_FAST, RTC_SLOW]
            .into_iter()
            .enumerate()
            .find_map(|(i, b)| {
                within(a, 1, b, b + RTC_SIZE).then(|| DIGITAL_SIZE + i as u32 * RTC_SIZE + (a - b))
            })
    })
}
fn within(a: u32, n: u32, start: u32, end: u32) -> bool {
    a >= start && n != 0 && a.checked_add(n).is_some_and(|v| v <= end)
}
fn iram(a: u32, n: u32) -> bool {
    within(a, n, I0, END_I)
}
fn executable(pc: u64, rom: bool) -> bool {
    iram(pc as u32, 1)
        || rtc_ram(pc as u32, 1)
        || rom
            && ((extmem::I..extmem::I + 0x2000000).contains(&pc)
                || within(
                    pc as u32,
                    1,
                    media::ROM,
                    media::ROM + media::ROM_SIZE as u32,
                ))
}
fn canonical(a: u32, n: u32) -> Option<u32> {
    if iram(a, n) {
        Some(a - I0)
    } else if within(a, n, D1, END_D) {
        Some(a - D1 + I1 - I0)
    } else {
        None
    }
}
fn map_sram(
    m: &mut Mmu,
    dirty: Rc<Cell<bool>>,
    coverage: &coverage::Coverage,
    chunk: &chunk::Shared,
    devices: std::rc::Weak<std::cell::RefCell<devices::Devices>>,
) -> Result<PageGenerations, String> {
    let rw = perm::INIT | perm::READ | perm::WRITE;
    let page = m.page_size();
    for (base, size, p) in [(I0, I1 - I0, rw | perm::EXEC), (D2, END_D - D2, rw)] {
        if !m.map_memory_len(base.into(), size.into(), Mapping { perm: p, value: 0 }) {
            return Err("RAM map overlap".into());
        }
    }
    let count = u64::from(D2 - D1) / page;
    for (n, id) in m
        .alloc_physical(count as usize)
        .map_err(|e| format!("{e:?}"))?
        .into_iter()
        .enumerate()
    {
        let off = n as u64 * page;
        let i = u64::from(I1) + off;
        let d = u64::from(D1) + off;
        if !m.map_physical(i, id) || !m.map_physical(d, id) {
            return Err("SRAM1 alias overlap".into());
        }
        m.update_perm(i, page, rw | perm::EXEC)
            .map_err(|e| format!("{e:?}"))?;
    }
    // Dedicated pages, after the existing SRAM1 physical indices. Their fixed
    // identity lets snapshot preflight distinguish an alias from retained RAM.
    for base in [RTC_FAST, RTC_SLOW] {
        for (i, id) in m
            .alloc_physical(RTC_SIZE as usize / page as usize)
            .map_err(|e| format!("{e:?}"))?
            .into_iter()
            .enumerate()
        {
            let addr = u64::from(base) + i as u64 * page;
            if !m.map_physical(addr, id) {
                return Err("RTC SRAM overlap".into());
            }
            m.update_perm(addr, page, rw | perm::EXEC)
                .map_err(|e| format!("{e:?}"))?;
        }
    }
    m.detect_self_modifying_code = false;
    // Both VMs share physical bytes and page generations. A Fast CPU store
    // needs a translation flush only when it intersects a decoder read.
    let generations = Rc::new(std::cell::RefCell::new(vec![
        0;
        ((DIGITAL_SIZE + 2 * RTC_SIZE) as u64 / page)
            as usize
    ]));
    for (lo, hi) in [
        (I0, END_I),
        (D1, END_D),
        (RTC_FAST, RTC_FAST + RTC_SIZE),
        (RTC_SLOW, RTC_SLOW + RTC_SIZE),
    ] {
        let coverage = coverage.clone();
        let flag = dirty.clone();
        let chunk = chunk.clone();
        let devices = devices.clone();
        let pages = generations.clone();
        m.add_write_hook(
            lo.into(),
            hi.into(),
            Box::new(move |m: &mut Mmu, addr: u64, bytes: &[u8]| {
                // Icicle also notifies on denied stores; only committed writes count.
                if (addr..addr + bytes.len() as u64).any(|a| m.get_perm(a) & perm::WRITE == 0) {
                    return;
                }
                let a = addr as u32;
                // Snapshot writes can replace the physical page's host backing.
                // Icicle evicts the written VA; also evict this board's other
                // SRAM1 alias so the next CPU or GDMA read sees the new page.
                if (I1..END_I).contains(&a) {
                    m.invalidate_page(u64::from(D1 + (a - I1)) & !(page - 1));
                } else if (D1..D2).contains(&a) {
                    m.invalidate_page(u64::from(I1 + (a - D1)) & !(page - 1));
                }
                let offset = physical_offset(a).unwrap();
                let start = u64::from(offset) / page;
                let end = (u64::from(offset) + bytes.len() as u64 - 1) / page;
                for generation in &mut pages.borrow_mut()[start as usize..=end as usize] {
                    *generation += 1;
                }
                let executed_at = |addr| {
                    m.get_physical_index(addr)
                        .is_some_and(|i| m.get_physical(i).executed)
                };
                let executed =
                    executed_at(addr) || start != end && executed_at(addr + bytes.len() as u64 - 1);
                if coverage.invalidate_write(
                    addr,
                    bytes.len(),
                    executed,
                    coverage.slot.get() || chunk.active(),
                ) {
                    if chunk.active() {
                        chunk.access_on_bus(
                            &mut devices.upgrade().expect("active S3 chunk").borrow_mut(),
                            m.now,
                            Some(m),
                        );
                        m.exit_request = true;
                    }
                    flag.set(true);
                }
            }),
        )
        .ok_or("RAM write notification unavailable")?;
    }
    Ok(generations)
}
type PageGenerations = Rc<std::cell::RefCell<Vec<u64>>>;
/// Host-only counters; neither field is guest or checkpoint state.
#[derive(Clone, Default)]
pub struct TranslationMetrics {
    pub first: Rc<Cell<std::time::Duration>>,
    pub groups: Rc<Cell<u64>>,
}
pub struct RamMachine {
    signature: checkpoint::Signature,
    pages: PageGenerations,
    debug: debug::DebugState,
    marker_stores: [icicle_vm::cpu::StoreRef; 2],
    power_on_cpu: [Box<icicle_vm::cpu::CpuSnapshot>; 2],
    retired: [Option<u64>; 2],
    committed: [u64; 2],
    batch: [batch::Proof; 2],
    chunk: chunk::Shared,
    native: [xtensa::jit::Native; 2],
    flushes: u64,
    time_first_lift: Option<Rc<Cell<std::time::Duration>>>,
    core_clocks: [xtensa::clock::Clock; 2],
    cores: [Vm; 2],
    devices: Rc<std::cell::RefCell<devices::Devices>>,
    coverage: coverage::Coverage,
    bus_owner: usize,
    lines: [reset::CoreLine; 2],
    scheduler: scheduler::Scheduler,
    bus_guard: bool,
    // Host instrumentation for pre-access settlement is not checkpoint state.
    bus_instrumented: bool,
    entry: u32,
    mask_rom: bool,
    dirty: Rc<Cell<bool>>,
}
impl RamMachine {
    /// Assemble optional digital nets before running either RAM or ROM firmware.
    pub fn with_pad_nets(mut self, config: &[crate::board::NetConfig]) -> Result<Self, String> {
        if self.virtual_quanta() != 0
            || self.signature.sdmmc_sockets != 0
            || self.devices.borrow().board.is_some()
        {
            return Err("S3 board already assembled or running".into());
        }
        let nets = pads::Nets::compile(config)?;
        self.signature.wiring = nets.identity();
        {
            let mut d = self.devices.borrow_mut();
            d.pads.nets = nets;
            d.cache_uart_inputs();
        }
        Ok(self)
    }
    pub fn load(processors: &Path, elf: &[u8]) -> Result<Self, String> {
        let image = image::Image::parse(elf)?;
        let mut machine = Self::new_at(processors, image.entry, false)?;
        machine.signature.ram_image = Some(crate::adapters::json::sha256_hex(elf));
        machine.load_segments(image)?;
        Ok(machine)
    }
    /// CPU0 at ROM UART download hand-off, not a power-on reset or ROM emulation.
    /// Keep the direct RAM fixture separate for existing recordings and tests.
    pub fn load_download(processors: &Path, elf: &[u8]) -> Result<Self, String> {
        let mut m = Self::load(processors, elf)?;
        m.signature.boot_mode = BootMode::RamDownload;
        m.devices.borrow_mut().download_handoff();
        // Normal execution (EXCM clear) is essential for Xtensa LOOP back-edges.
        m.write_regs(0, &[("PS", 0x60320)])?;
        Ok(m)
    }
    /// RAM fixture on CPU0; CPU1 can only enter through the external ROM.
    pub fn load_with_rom(processors: &Path, elf: &[u8], rom: &[u8]) -> Result<Self, String> {
        let mut machine = Self::load(processors, elf)?;
        media::install_rom(&mut machine.cores[0].cpu.mem, rom)?;
        machine.signature.rom = Some(crate::adapters::json::sha256_hex(rom));
        machine.mask_rom = true;
        Ok(machine)
    }
    fn load_segments(&mut self, image: image::Image) -> Result<(), String> {
        let m = &mut self.cores[0].cpu.mem;
        for seg in image.segments {
            let base = u64::from(seg.addr);
            m.write_bytes(base, seg.bytes, perm::NONE)
                .map_err(|e| format!("ELF load: {e:?}"))?;
            let bss = seg.size as usize - seg.bytes.len();
            if bss != 0 {
                m.fill_mem(base + seg.bytes.len() as u64, bss as u64, 0)
                    .map_err(|e| format!("BSS: {e:?}"))?;
            }
        }
        Ok(())
    }
    /// External mask-ROM bring-up entry. Never preloads application code or results.
    pub fn from_rom(processors: &Path, rom: &[u8], flash: Vec<u8>) -> Result<Self, String> {
        Self::from_rom_profile(processors, rom, flash, nor::NorProfile::Ro)
    }
    pub(crate) fn from_rom_profile(
        processors: &Path,
        rom: &[u8],
        flash: Vec<u8>,
        profile: nor::NorProfile,
    ) -> Result<Self, String> {
        Self::from_rom_media(processors, rom, flash, profile, PsramProfile::None)
    }
    pub(crate) fn from_rom_media(
        processors: &Path,
        rom: &[u8],
        flash: Vec<u8>,
        profile: NorProfile,
        ram: PsramProfile,
    ) -> Result<Self, String> {
        let mut machine = Self::new_at(processors, media::RESET, true)?;
        media::install_rom(&mut machine.cores[0].cpu.mem, rom)?;
        machine.signature.rom = Some(crate::adapters::json::sha256_hex(rom));
        machine.install_profile(flash, profile)?;
        machine.signature.psram_profile = ram.name();
        machine.signature.psram_capacity = ram.capacity();
        if ram != PsramProfile::None {
            let mut d = machine.devices.borrow_mut();
            d.flash.as_mut().unwrap().psram = Some(Box::new(psram::Psram::new(ram)));
            d.cache.psram_capacity = ram.capacity();
        }
        Ok(machine)
    }
    #[cfg(test)]
    fn install_flash(&mut self, flash: Vec<u8>) -> Result<(), String> {
        self.install_profile(flash, nor::NorProfile::Ro)
    }
    fn install_profile(&mut self, flash: Vec<u8>, profile: nor::NorProfile) -> Result<(), String> {
        if !valid_nor_size(flash.len()) {
            return Err("expected padded 2, 4, 8, or 16 MiB NOR".into());
        }
        self.signature.nor_profile = Some(profile.name());
        self.signature.nor_policy = Some("480MHz-timing-v1/atomic-power-loss-v1");
        self.signature.nor_length = Some(flash.len());
        self.signature.nor_geometry = Some(match flash.len() {
            0x40_0000 => "W25Q32:page256/sector4096",
            0x80_0000 => "W25Q64:page256/sector4096",
            0x100_0000 => "W25Q128:page256/sector4096",
            _ => "W25Q16:page256/sector4096",
        });
        self.signature.flash = Some(crate::adapters::json::sha256_hex(&flash));
        let mut d = self.devices.borrow_mut();
        d.cache
            .attach(&mut self.cores[self.bus_owner].cpu.mem, &flash)?;
        d.flash = Some(media::FlashPort::attach(nor::Nor::new(
            flash.into(),
            profile,
        )));
        d.refresh_transport();
        Ok(())
    }
    fn new_at(processors: &Path, entry: u32, mask_rom: bool) -> Result<Self, String> {
        let signature = checkpoint::Signature::new(processors, mask_rom)?;
        let make = || xtensa::build(processors).map_err(|e| e.to_string());
        let mut cores = [make()?, make()?];
        let dirty = Rc::new(Cell::new(false));
        for (i, vm) in cores.iter_mut().enumerate() {
            let reg = vm
                .cpu
                .arch
                .sleigh
                .get_varnode("PRID")
                .ok_or("missing PRID")?;
            // ESP-IDF extracts bit 13: PRO is 0, APP is 1. The ROM uses the
            // entire value when selecting the secondary-core mailbox wait.
            vm.cpu.write_var(reg, [0xcdcdu32, 0xabab][i]);
        }
        let m = &mut cores[0].cpu.mem;
        let chunk = chunk::Shared::default();
        let devices = devices::install(m, chunk.clone())?;
        let coverage = coverage::Coverage::default();
        let pages = map_sram(m, dirty.clone(), &coverage, &chunk, Rc::downgrade(&devices))?;
        for (core, vm) in cores.iter_mut().enumerate() {
            vm.add_injector(coverage.clone());
            let dev = devices.clone();
            let chunk = chunk.clone();
            xtensa::regions::attach_bus(vm, move |cpu, addr, n, op| {
                let mut d = dev.borrow_mut();
                // This hook runs before the memory operation with the owning
                // MMU in hand (including 128-bit and atomic stores). Advance
                // the original arbiter to this marker before a conflicting
                // write, PSRAM eviction, or peripheral register access.
                if chunk.orders_tx(addr, n, op) {
                    chunk.access_on_bus(&mut d, cpu.icount() - 1, Some(&mut cpu.mem));
                }
                let Some((bank, fault_addr)) = d.pms.denied(core, addr, n, op) else {
                    return true;
                };
                if chunk.active() {
                    chunk.access_on_bus(&mut d, cpu.icount() - 1, Some(&mut cpu.mem));
                }
                d.pms.latch_denial(core, bank, fault_addr, n, op);
                false
            })?;
        }
        if mask_rom {
            devices.borrow_mut().system.tree = clocks::Tree::cold();
        }
        cores[0].cpu.write_pc(entry.into());
        cores[1].cpu.write_pc(media::RESET.into());
        let marker_stores = cores
            .each_mut()
            .map(|vm| vm.cpu.trace.register_store(vec![0u64; 2]));
        let batch = cores.each_mut().map(batch::Proof::new);
        let native = {
            let [pro, app] = &mut cores;
            [
                chunk.install(pro, devices.clone(), dirty.clone(), marker_stores[0]),
                chunk.install(app, devices.clone(), dirty.clone(), marker_stores[1]),
            ]
        };
        for i in 0..2 {
            batch[i].install_relaxed(&mut cores[i], i, devices.clone(), coverage.clone());
        }
        Ok(Self {
            signature,
            pages,
            debug: Default::default(),
            power_on_cpu: std::array::from_fn(|i| cores[i].cpu.snapshot()),
            retired: [None; 2],
            committed: [0; 2],
            marker_stores,
            native,
            chunk,
            flushes: 0,
            time_first_lift: None,
            batch,
            core_clocks: std::array::from_fn(|i| xtensa::clock::Clock::new(&cores[i].cpu)),
            cores,
            devices,
            coverage,
            bus_owner: 0,
            lines: [reset::CoreLine::Runnable, reset::CoreLine::ResetHeld],
            scheduler: Default::default(),
            bus_guard: false,
            bus_instrumented: false,
            entry,
            mask_rom,
            dirty,
        })
    }
    fn reset_cpu(&mut self, i: usize) {
        let vm = &mut self.cores[i];
        // The PMS observer belongs to the interpreter, not to the CPU being reset.
        let hook = vm
            .cpu
            .arch
            .sleigh
            .get_varnode("s3BusHook")
            .map(|r| (r, vm.cpu.read_var::<u32>(r)));
        vm.cpu.restore(&self.power_on_cpu[i]);
        if let Some((r, v)) = hook {
            vm.cpu.write_var(r, v);
        }
        xtensa::jit::invalidate(vm);
        self.flushes += 1;
        self.batch[i].clear();
        vm.cpu.write_pc(media::RESET.into());
        self.retired[i] = None;
    }
    fn apply_reset(&mut self, reset: reset::Reset) -> Result<(), String> {
        self.record(Event::Reset {
            mask: reset.cpus(),
            cause: reset.cause(),
        });
        self.devices.borrow_mut().reset(reset);

        if reset.cpus() == 1 {
            // CPU0 resets shared PMS, even when CPU1 keeps running.
            self.batch[1].clear();
        }
        if !matches!(reset, reset::Reset::Cpu { .. }) {
            self.devices
                .borrow_mut()
                .sync_flash(&mut self.cores[self.bus_owner].cpu.mem, self.bus_owner)?;
        }
        if matches!(reset, reset::Reset::Chip | reset::Reset::DeepWake) {
            let por = reset == reset::Reset::Chip;
            let m = &mut self.cores[self.bus_owner].cpu.mem;
            for (base, end) in [
                (I0, END_I),
                (D2, END_D),
                (RTC_FAST, RTC_FAST + RTC_SIZE),
                (RTC_SLOW, RTC_SLOW + RTC_SIZE),
            ] {
                if !por && rtc_ram(base, 1) {
                    continue;
                }
                m.fill_mem(base.into(), (end - base).into(), 0)
                    .map_err(|e| format!("reset SRAM {base:#x}: {e:?}"))?;
            }
            let bytes = DIGITAL_SIZE + if por { 2 * RTC_SIZE } else { 0 };
            for gen in &mut self.pages.borrow_mut()[..bytes as usize / m.page_size() as usize] {
                *gen += 1;
            }
        }
        for i in 0..2 {
            if reset.cpus() & (1 << i) != 0 {
                self.reset_cpu(i);
            }
        }
        self.lines = self.control_lines();
        Ok(())
    }
    fn deliver_reset(&mut self) -> Result<(), String> {
        if self.devices.borrow().rtc.pending.is_empty() {
            return Ok(());
        }
        let requests = std::mem::take(&mut self.devices.borrow_mut().rtc.pending);
        // Same instant: the widest asserted domain wins. Ties use fixed device
        // order (RTC then TG0 then TG1); independent CPU pulses both take effect.
        for system in [true, false] {
            if let Some(&r) = requests.iter().find(|r| {
                matches!(
                    (system, r),
                    (true, reset::Reset::System(_)) | (false, reset::Reset::Core(_))
                )
            }) {
                return self.apply_reset(r);
            }
        }
        if requests.contains(&reset::Reset::DeepWake) {
            return self.apply_reset(reset::Reset::DeepWake);
        }
        let mut seen = 0;
        for r in requests {
            let mask = r.cpus() & !seen;
            if mask != 0 {
                self.apply_reset(reset::Reset::Cpu {
                    mask,
                    cause: r.cause(),
                })?;
                seen |= mask;
            }
        }
        Ok(())
    }
    /// Pulse the same RTC OPTIONS0 strobe as software. Preserve RTC and on-chip memory.
    pub fn software_system_reset(&mut self) -> Result<(), String> {
        let opts = self.devices.borrow().rtc.read(0).unwrap();
        self.cores[self.bus_owner]
            .cpu
            .mem
            .write_u32(0x60008000, opts | 1 << 31, perm::WRITE)
            .map_err(|e| format!("SW_SYS_RST: {e:?}"))?;
        self.deliver_reset()
    }
    pub fn power_cycle(&mut self) -> Result<(), String> {
        self.apply_reset(reset::Reset::Chip)
    }
    pub fn reset_causes(&self) -> [u32; 2] {
        let v = self.devices.borrow().rtc.read(0x38).unwrap();
        [v & 63, v >> 6 & 63]
    }
    /// Optional host instrumentation. Attach only to a newly built machine.
    /// Time the first actual translation after boundary/IRQ and mapping synchronization.
    pub fn measure_first_translation(&mut self) -> Result<TranslationMetrics, String> {
        if self.cursor().cycle != 0 || self.bus_owner != 0 {
            return Err("translation measurement needs a fresh machine".into());
        }
        struct Count(Rc<Cell<u64>>);
        impl icicle_vm::CodeInjector for Count {
            fn inject(
                &mut self,
                _: &mut icicle_vm::cpu::Cpu,
                _: &icicle_vm::cpu::BlockGroup,
                _: &mut icicle_vm::BlockTable,
            ) {
                self.0.set(self.0.get() + 1);
            }
        }
        let metrics = TranslationMetrics::default();
        for vm in &mut self.cores {
            vm.add_injector(Count(metrics.groups.clone()));
        }
        self.time_first_lift = Some(metrics.first.clone());
        Ok(metrics)
    }
    pub fn translation_flushes(&self) -> u64 {
        self.flushes
    }
    pub fn entry(&self) -> u32 {
        self.entry
    }
    pub fn pcs(&self) -> [u64; 2] {
        [self.cores[0].cpu.read_pc(), self.cores[1].cpu.read_pc()]
    }
    /// Instruction committed by this core in the current or most recently completed cycle.
    pub fn last_retired_pc(&self, core: usize) -> Option<u64> {
        self.retired.get(core).copied().flatten()
    }
    /// Live inputs from the interrupt matrix, in CPU order.
    pub fn irq_levels(&self) -> [u32; 2] {
        std::array::from_fn(|i| self.devices.borrow().levels(i))
    }
    /// Monotonic retirement counts; stalls, fault attempts and resets do not add a commit.
    pub fn retirement_counts(&self) -> [u64; 2] {
        self.committed
    }
    /// Resettable Icicle counters (include faulting instruction markers).
    pub fn icounts(&self) -> [u64; 2] {
        [self.cores[0].cpu.icount(), self.cores[1].cpu.icount()]
    }
    pub fn release_debug_core1(&mut self, pc: u32) -> Result<(), String> {
        if self.lines[1] != reset::CoreLine::ResetHeld || self.mask_rom || !iram(pc, 1) {
            return Err("invalid debug release".into());
        }
        self.cores[1].cpu.write_pc(pc.into());
        self.devices.borrow_mut().system.debug_release();
        self.lines[1] = reset::CoreLine::Runnable;
        Ok(())
    }

    pub fn read<const N: usize>(&self, addr: u32) -> Result<[u8; N], String> {
        if canonical(addr, u32::try_from(N).map_err(|_| "invalid read length")?).is_none() {
            return Err("RAM observation requires an internal SRAM address".into());
        }
        self.observe(addr)
    }
    /// Non-consuming observation of mapped memory; never dispatch debug reads to MMIO.
    pub fn observe<const N: usize>(&self, addr: u32) -> Result<[u8; N], String> {
        self.observe_for(0, addr)
    }
    /// Debug observation bypasses CPU region/PMS checks. Flash windows honor
    /// the named initiator's bus gates and current page table, without syncing
    /// mappings, completing maintenance or dispatching an MMIO read.
    pub fn observe_for<const N: usize>(&self, core: usize, addr: u32) -> Result<[u8; N], String> {
        let mut bytes = [0; N];
        self.observe_range(core, addr, &mut bytes)?;
        Ok(bytes)
    }
    /// Same non-mutating CPU view as observe_for, for a caller-sized buffer.
    pub fn observe_range(&self, core: usize, addr: u32, out: &mut [u8]) -> Result<(), String> {
        if core >= 2 {
            return Err("invalid CPU".into());
        }
        let len = u32::try_from(out.len()).map_err(|_| "invalid observation length")?;
        for (bus, base) in [extmem::D as u32, extmem::I as u32].into_iter().enumerate() {
            if within(addr, len, base, base + 0x2000000) {
                self.devices
                    .borrow()
                    .peek_flash(core, bus, (addr - base) as usize, out)
                    .ok_or_else(|| format!("unmapped core{core} flash view at {addr:#x}"))?;
                return Ok(());
            }
        }
        if !(canonical(addr, len).is_some()
            || rtc_ram(addr, len)
            || self.mask_rom
                && (within(addr, len, media::ROM, media::ROM + media::ROM_SIZE as u32)
                    || within(addr, len, 0x3ff00000, 0x3ff20000)))
        {
            return Err("observation outside memory".into());
        }
        self.copy_memory(addr, out, perm::READ)
    }
    /// Physical contents only. Do not advance a pending program/erase or flush dirty cache lines.
    pub fn observe_nor(&self, offset: usize, out: &mut [u8]) -> Result<(), String> {
        let d = self.devices.borrow();
        let nor = &d.flash.as_ref().ok_or("No SPI NOR attached")?.nor;
        if offset.saturating_add(out.len()) > nor.base.len() {
            return Err("Range outside physical SPI NOR".into());
        }
        let mut start = offset;
        let mut tail = out;
        while !tail.is_empty() {
            let page = &nor.page(start / nor::SECTOR)[start % nor::SECTOR..];
            let count = page.len().min(tail.len());
            tail[..count].copy_from_slice(&page[..count]);
            tail = &mut tail[count..];
            start += count;
        }
        Ok(())
    }
    /// Physical PSRAM, not the CPU's mapped (possibly dirty) cache view.
    pub fn observe_psram(&self, offset: usize, out: &mut [u8]) -> Result<(), String> {
        let d = self.devices.borrow();
        let psram = d
            .flash
            .as_ref()
            .and_then(|f| f.psram.as_ref())
            .ok_or("No PSRAM attached")?;
        if offset.saturating_add(out.len()) > psram.profile.capacity() {
            return Err("Range outside physical PSRAM".into());
        }
        for (i, byte) in out.iter_mut().enumerate() {
            *byte = psram.byte(offset + i);
        }
        Ok(())
    }
    // Read backing storage directly. Calling Mmu::read_bytes here would install
    // a TLB entry and even allocate a physical page on a pristine zero bank.
    fn copy_memory(&self, addr: u32, mut out: &mut [u8], required: u8) -> Result<(), String> {
        use icicle_vm::cpu::mem::MemoryMapping;
        let mem = &self.cores[self.bus_owner].cpu.mem;
        let mut a = u64::from(addr);
        while !out.is_empty() {
            let (_, end, mapping) = mem
                .get_mapping()
                .get_with_range(a)
                .ok_or_else(|| format!("unmapped memory {a:#x}"))?;
            let off = (a % mem.page_size()) as usize;
            let n = out
                .len()
                .min((end - a + 1) as usize)
                .min(mem.page_size() as usize - off);
            match mapping {
                MemoryMapping::Physical(p) => {
                    let page = mem.get_physical(p.index).data();
                    if required != 0
                        && page.perm[off..off + n]
                            .iter()
                            .any(|v| v & required != required)
                    {
                        return Err(format!("unreadable memory {a:#x}"));
                    }
                    out[..n].copy_from_slice(&page.data[off..off + n]);
                }
                MemoryMapping::Unallocated(p) if p.perm & required == required => {
                    out[..n].fill(p.value)
                }
                _ => return Err(format!("not readable backing memory {a:#x}")),
            }
            a += n as u64;
            out = &mut out[n..];
        }
        Ok(())
    }
    pub fn usb_serial_attach(&mut self, attached: bool, open: bool) -> Result<(), String> {
        let mut d = self.devices.borrow_mut();
        if attached && d.system.tree.time > usb_serial_jtag::SAFE {
            return Err("USB frame time exceeds exact public integer range".into());
        }
        d.usb.attach(attached, open)?;
        d.usb_summary();
        Ok(())
    }
    pub fn usb_serial_rx(&mut self, bytes: &[u8]) -> Result<(), String> {
        let mut d = self.devices.borrow_mut();
        if d.system.rst[1] & 0x400 != 0 {
            return Err("USB controller held in reset".into());
        }
        d.usb.enqueue(bytes)
    }
    pub fn usb_serial_ctrl(&mut self, ctrl: UsbControl) -> Result<(), String> {
        let mut d = self.devices.borrow_mut();
        let flash = d.flash.is_some();
        if d.usb.control(ctrl, flash)? {
            d.rtc.pending.push(reset::Reset::Core(0x15));
        }
        d.usb_summary();
        Ok(())
    }
    pub fn usb_serial_state(&self) -> UsbState {
        self.devices.borrow().usb.state()
    }
    pub fn usb_serial_tx(&self, from: u64, limit: usize) -> Result<UsbPage, String> {
        self.devices.borrow().usb.page(from, limit)
    }
    /// External driver, sampled on the next virtual round. No FIFO injection.
    pub fn set_adc_pad_mv(&mut self, gpio: usize, mv: Option<u32>) -> Result<(), String> {
        self.devices.borrow_mut().set_adc_pad_mv(gpio, mv)
    }
    pub fn set_die_temperature_mc(&mut self, mc: i32) -> Result<(), String> {
        self.devices.borrow_mut().set_die_temperature_mc(mc)
    }
    pub fn drive_pad(
        &mut self,
        pin: usize,
        drive: crate::fabric::digital::Drive,
    ) -> Result<(), String> {
        let old = self
            .pad_level(pin)
            .ok_or_else(|| format!("no S3 pad {pin}"))?;
        self.devices.borrow_mut().drive_pad(pin, drive);
        self.debug.unsampled.entry(pin).or_insert(old);
        Ok(())
    }
    /// Last pair of electrical inputs (SCL, SDA) that blocked this master.
    pub fn i2c_fault_lines(&self, instance: usize) -> Option<[crate::fabric::digital::Level; 2]> {
        self.devices.borrow().i2c.get(instance)?.fault_lines
    }
    pub fn pad_level(&self, pin: usize) -> Option<crate::fabric::digital::Level> {
        self.devices.borrow().pad_level(pin)
    }
    fn select_bus(&mut self, i: usize) {
        if self.bus_owner != i {
            let [a, b] = &mut self.cores;
            std::mem::swap(&mut a.cpu.mem, &mut b.cpu.mem);
            self.bus_owner = i
        }
    }
    pub fn compiled_groups(&self) -> [u64; 2] {
        self.cores.each_ref().map(|vm| vm.compiled_blocks)
    }
    pub fn native_markers(&self) -> [u64; 2] {
        self.native.each_ref().map(|n| n.markers.get())
    }
    pub(super) fn configure_native(&mut self, enabled: bool) {
        for (vm, native) in self.cores.iter_mut().zip(&self.native) {
            // Real IDF kernels can enter a short loop dozens of times in a
            // single invocation. Compile sustained heat rather than paying
            // the compiler for code whose entire lifetime is a few ms.
            native.configure(vm, enabled, 500);
        }
        self.invalidate_code();
    }
    pub fn code_write_counts(&self) -> [u64; 2] {
        self.coverage.counts()
    }
    fn invalidate_code(&mut self) {
        self.coverage.clear();
        self.flushes += 2;
        for proof in &mut self.batch {
            proof.clear();
        }
        for v in &mut self.cores {
            xtensa::jit::invalidate(v);
        }
    }
    fn execute_slot(&mut self, i: usize) -> Result<(), String> {
        if self.lines[i] != reset::CoreLine::Runnable {
            self.scheduler.retry_at = 0;
            return Ok(());
        }
        let t = self.profile_start();
        self.select_bus(i);
        if self
            .devices
            .borrow_mut()
            .sync_flash(&mut self.cores[i].cpu.mem, i)?
        {
            self.invalidate_code();
        }
        self.profile_end(2, t);
        // A stopped fetch has already sampled IRQ. Resume this exact slot once.
        if self.debug.prepared.take().is_none() {
            let epc = self.cores[i].cpu.read_pc() as u32;
            let levels = {
                let mut d = self.devices.borrow_mut();
                let edges = std::mem::take(&mut d.matrix.ipc_edges[i]);
                d.levels(i) | edges
            };
            match self.core_clocks[i].sample_irq(&mut self.cores[i].cpu, levels) {
                None => {
                    self.scheduler.retry_at = 0;
                    return Ok(());
                }
                Some(0) => (),
                Some(level) => self.record(Event::Interrupt {
                    core: i,
                    level,
                    epc,
                }),
            }
        }
        let pc = self.cores[i].cpu.read_pc() as u32;
        if self.debug.breakpoints.contains(&(i, pc)) && self.debug.bypass.take() != Some((i, pc)) {
            self.debug.prepared = Some(i);
            self.debug.hit = Some((i, pc));
            return Ok(());
        }
        self.debug.bypass = None;
        if self.execution_mode() == ExecutionMode::Relaxed
            && self.time_first_lift.is_none()
            && self.lines[i ^ 1] == reset::CoreLine::Runnable
            && !self.dirty.get()
            && self.debug.breakpoints.is_empty()
            && self.debug.unsampled.is_empty()
            && self.cores[i].code.breakpoints.is_empty()
            && self.ordered_poll_slot(i)
        {
            return self.finish_instruction(i, pc.into(), VmExit::InstructionLimit);
        }
        let t = self.profile_start();
        let vm = &mut self.cores[i];
        let pc = vm.cpu.read_pc();
        if !executable(pc, self.mask_rom) {
            self.diagnose(
                i,
                pc as u32,
                Some(Access::Fetch),
                Some(pc as u32),
                None,
                Cause::UnimplementedInstruction,
            );
            return Err(format!("core{i} fetch {pc:#x} outside executable memory"));
        }
        if let Some(duration) = self.time_first_lift.take() {
            let start = std::time::Instant::now();
            vm.lift(pc)
                .map_err(|e| format!("first translation {pc:#x}: {e:?}"))?;
            duration.set(start.elapsed());
        }
        // Keep block breakpoint counts intact: this bypass lasts one interpreted
        // slot and must not invalidate or recompile a watched loop on every hit.
        let watched = !vm.code.breakpoints.is_empty() && vm.code.breakpoints.remove(&pc);
        // No native body can pass the locked runtime's fuel test at step(1).
        let jit = std::mem::take(&mut vm.enable_jit);
        self.coverage.slot.set(true);
        let exit = vm.step(1);
        self.coverage.slot.set(false);
        vm.enable_jit = jit;
        if watched {
            vm.code.breakpoints.insert(pc);
        }

        self.profile_end(1, t);
        self.finish_instruction(i, pc, exit)
    }
    fn finish_instruction(&mut self, i: usize, pc: u64, exit: VmExit) -> Result<(), String> {
        let mut d = self.devices.borrow_mut();
        if d.openeth.is_some() {
            d.eth_transmit(&mut self.cores[self.bus_owner].cpu.mem)?;
        }
        let rejected = d.rejected.take();
        drop(d);
        if let Some((access, addr, width)) = rejected {
            let reason = self.devices.borrow_mut().reject_reason.take();
            self.diagnose(
                i,
                pc as u32,
                Some(access),
                Some(addr),
                Some(width),
                reason.map_or(Cause::UnimplementedMmio, Cause::Peripheral),
            );
            return Err(format!("unimplemented MMIO: {:?}", self.debug.diagnostic));
        }
        if self.dirty.replace(false) {
            self.invalidate_code();
        }
        if let VmExit::UnhandledException((code, addr)) = exit {
            use icicle_vm::cpu::ExceptionCode::{
                ExecViolation, ReadPerm, ReadUnmapped, WritePerm, WriteUnmapped,
            };
            // LX7 SYSCALL raises synchronous exception 1 at the instruction
            // itself. There is no data access; EXCVADDR stays untouched.
            if code == icicle_vm::cpu::ExceptionCode::Syscall {
                let vaddr = self.register(i, "EXCVADDR").unwrap();
                xtensa::bus_fault(&mut self.cores[i].cpu, pc as u32, vaddr, 1);
                self.diagnose(i, pc as u32, None, None, None, Cause::GuestVector(1));
                self.record(Event::Fault {
                    core: i,
                    pc: pc as u32,
                });
                return Ok(());
            }
            let cause = match code {
                ExecViolation => Some(20),
                ReadUnmapped | ReadPerm => Some(28),
                WriteUnmapped | WritePerm => Some(29),
                _ => None,
            };
            if let Some(cause) = cause {
                let access = match cause {
                    20 => Access::Fetch,
                    29 => Access::Write,
                    _ => Access::Read,
                };
                let width = debug::instruction_width(&self.cores[i], pc, access);
                if self.devices.borrow_mut().access_fault(i, addr, cause == 29) {
                    self.diagnose(
                        i,
                        pc as u32,
                        Some(access),
                        Some(addr as u32),
                        width,
                        Cause::GuestVector(cause),
                    );
                    self.record(Event::Fault {
                        core: i,
                        pc: pc as u32,
                    });
                    xtensa::bus_fault(&mut self.cores[i].cpu, pc as u32, addr as u32, cause);
                    return Ok(());
                }
                self.diagnose(
                    i,
                    pc as u32,
                    Some(access),
                    Some(addr as u32),
                    width,
                    Cause::UnmappedMemory,
                );
                return Err(format!("unmapped memory: {:?}", self.debug.diagnostic));
            }
        }
        if let VmExit::UnhandledException((icicle_vm::cpu::ExceptionCode::UnimplementedOp, raw)) =
            exit
        {
            let vm = &self.cores[i];
            let name = vm
                .get_disasm(pc)
                .and_then(|d| d.split_whitespace().next())
                .unwrap_or("");
            if name.starts_with("ee.") || matches!(name, "rur.gpio_out" | "wur.gpio_out") {
                let width = debug::instruction_width(vm, pc, Access::Fetch).unwrap_or(3);
                let bytes = (raw as u32).to_le_bytes()[..width].to_vec();
                let message = format!("core{i} at {pc:#x}: {bytes:02x?} {name} unimplemented");
                let cause = Cause::UnimplementedPie {
                    mnemonic: name.into(),
                    bytes,
                };
                self.diagnose(
                    i,
                    pc as u32,
                    Some(Access::Fetch),
                    Some(pc as u32),
                    Some(width),
                    cause,
                );
                return Err(message);
            }
        }
        if exit != VmExit::InstructionLimit {
            self.diagnose(
                i,
                pc as u32,
                Some(Access::Fetch),
                Some(pc as u32),
                None,
                Cause::UnimplementedInstruction,
            );
            return Err(format!("core{i} at {pc:#x}: {exit:?}"));
        }
        if let Some(fault_pc) = xtensa::take_trap_pc(&mut self.cores[i]) {
            debug_assert_eq!(fault_pc, pc);
            let cause = self.register(i, "EXCCAUSE").unwrap();
            let vector = self.cores[i].cpu.read_pc() as u32;
            let offset = vector.wrapping_sub(self.register(i, "VECBASE").unwrap());
            let kind = if offset < 0x180 {
                Cause::WindowVector(vector)
            } else {
                Cause::GuestVector(cause)
            };
            let access = match kind {
                Cause::GuestVector(20) => Some(Access::Fetch),
                Cause::GuestVector(28) => Some(Access::Read),
                Cause::GuestVector(3 | 9 | 29) => Some(Access::Write),
                _ => None,
            };
            self.diagnose(
                i,
                pc as u32,
                access,
                access.and_then(|_| self.register(i, "EXCVADDR")),
                access.map(|_| xtensa::fault_width(&self.cores[i].cpu)),
                kind,
            );
            self.record(Event::Fault {
                core: i,
                pc: pc as u32,
            });
            return Ok(());
        }
        self.record(Event::Retired {
            core: i,
            pc: pc as u32,
        });
        self.committed[i] += 1;
        self.retired[i] = Some(pc);
        self.devices.borrow_mut().assist.retired(i, pc as u32);
        Ok(())
    }
    pub(crate) fn nor_state(&self) -> Option<nor::Observation> {
        self.devices
            .borrow()
            .flash
            .as_ref()
            .map(|f| f.nor.observe())
    }
    pub fn flash_state(&self) -> String {
        self.devices.borrow().flash_state()
    }
    pub fn virtual_quanta(&self) -> u64 {
        self.devices.borrow().system.tree.time
    }
    fn control_lines(&self) -> [reset::CoreLine; 2] {
        let d = self.devices.borrow();
        d.system.lines(&d.rtc)
    }
    fn sample_lines(&mut self) {
        let lines = self.control_lines();
        if self.lines[1] != reset::CoreLine::ResetHeld && lines[1] == reset::CoreLine::ResetHeld {
            self.record(Event::AppResetAsserted);
            self.reset_cpu(1);
        }
        if self.lines != lines {
            self.retry_proofs();
        }
        self.lines = lines;
    }
}

#[cfg(test)]
#[path = "tests/p8_idle_controls.rs"]
mod p8_idle_controls;
#[cfg(test)]
#[path = "tests/psram_tests.rs"]
mod psram_tests;
#[cfg(test)]
#[path = "tests/wave7_tests.rs"]
mod wave7_tests;
