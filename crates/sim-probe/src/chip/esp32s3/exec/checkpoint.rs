//! Native in-memory checkpoints. The VM snapshots hold COW pages, not host
//! hooks; the single live bus and device port stay attached to the destination.
use crate::adapters::json::sha256_hex;
use crate::chip::esp32s3::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootMode {
    RamElf,
    FlashBoot,
    RamDownload,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub version: u32,
    pub chip: &'static str,
    pub revision: u32,
    pub cores: usize,
    pub isa: &'static str,
    pub boot_mode: BootMode,
    pub rom: Option<String>,
    pub nor_length: Option<usize>,
    pub nor_profile: Option<&'static str>,
    pub nor_policy: Option<&'static str>,
    pub psram_profile: &'static str,
    pub psram_capacity: usize,
    pub psram_policy: &'static str,
    pub nor_geometry: Option<&'static str>,
    pub flash: Option<String>,
    pub ram_image: Option<String>,
    pub board: &'static str,
    pub wiring: String,
    pub parts: String,
    pub sdmmc_sockets: u8,
    pub openeth_mac: Option<[u8; 6]>,
    pub model: u32,
    pub helper_abi: u32,
    pub language: String,
    pub timebase_hz: u64,
    pub arbitration_version: u32,
    pub default_first: usize,
    pub cuts: Rc<[(u64, First)]>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncompatibleSnapshot {
    pub field: &'static str,
    pub expected: String,
    pub actual: String,
}
impl std::fmt::Display for IncompatibleSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "incompatible S3 snapshot {}: expected {}, actual {}",
            self.field, self.expected, self.actual
        )
    }
}
impl std::error::Error for IncompatibleSnapshot {}
impl From<IncompatibleSnapshot> for String {
    fn from(e: IncompatibleSnapshot) -> Self {
        e.to_string()
    }
}
fn equal<T: std::fmt::Debug + PartialEq>(
    field: &'static str,
    expected: T,
    actual: T,
) -> Result<(), IncompatibleSnapshot> {
    if expected == actual {
        Ok(())
    } else {
        Err(IncompatibleSnapshot {
            field,
            expected: format!("{expected:?}"),
            actual: format!("{actual:?}"),
        })
    }
}
impl RamMachine {
    pub(crate) fn bind_module(&mut self, pack: &crate::chip::Esp32S3Pack) {
        self.signature.parts.push_str(";tb-chip/1:");
        self.signature.parts.push_str(&pack.recipe_sha256);
    }
}
impl Signature {
    pub(in crate::chip::esp32s3) fn new(processors: &Path, cold: bool) -> Result<Self, String> {
        let dir = processors.join("xtensa/data/languages");
        let language = (|| -> std::io::Result<String> {
            let mut names = std::fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
            names.sort_by_key(|e| e.file_name());
            let mut bytes = Vec::new();
            for entry in names {
                if !entry.file_type()?.is_file() {
                    return Err(std::io::Error::other("unexpected Xtensa resource"));
                }
                bytes.extend(b"Processors/xtensa/data/languages/");
                bytes.extend(entry.file_name().as_encoded_bytes());
                bytes.push(0);
                bytes.extend(sha256_hex(&std::fs::read(entry.path())?).bytes());
                bytes.push(b'\n');
            }
            Ok(sha256_hex(&bytes))
        })()
        .map_err(|e| format!("Xtensa specification: {e}"))?;
        let expected = include_str!("../../../../../../tools/xtensa.sha256").trim();
        if expected != language {
            return Err(format!(
                "Xtensa specification: expected {expected}, actual {language}"
            ));
        }
        Ok(Self {
            version: 23,
            chip: "esp32s3",
            revision: 0,
            cores: 2,
            isa: "xtensa-lx7-le",
            boot_mode: if cold {
                BootMode::FlashBoot
            } else {
                BootMode::RamElf
            },
            rom: None,
            nor_length: None,
            nor_profile: None,
            nor_policy: None,
            nor_geometry: None,
            psram_profile: "none",
            psram_capacity: 0,
            psram_policy: "por-zero/4k-cow/shared-direct-writeback-v1",
            flash: None,
            ram_image: None,
            board: "s3-dev-xtal40",
            wiring: pads::Nets::default().identity(),
            sdmmc_sockets: 0,
            openeth_mac: None,
            model: 25,
            parts: String::new(),
            helper_abi: 3,
            language,
            timebase_hz: 480000000,
            arbitration_version: 1,
            default_first: 0,
            cuts: Rc::from([]),
        })
    }
    fn compare(&self, other: &Self) -> Result<(), IncompatibleSnapshot> {
        macro_rules! fields {($($f:ident),*)=>{$(equal(stringify!($f),&self.$f,&other.$f)?;)*};}
        fields!(
            version,
            chip,
            revision,
            cores,
            isa,
            boot_mode,
            rom,
            nor_length,
            nor_geometry,
            nor_profile,
            nor_policy,
            psram_profile,
            psram_capacity,
            psram_policy,
            flash,
            ram_image,
            board,
            wiring,
            parts,
            sdmmc_sockets,
            openeth_mac,
            model,
            helper_abi,
            language,
            timebase_hz,
            arbitration_version,
            default_first,
            cuts
        );
        Ok(())
    }
}
pub struct Checkpoint {
    signature: Signature,
    vms: [icicle_vm::Snapshot; 2],
    devices: devices::Devices,
    arbitration: scheduler::Arbitration,
    owner: usize,
    lines: [reset::CoreLine; 2],
    retired: [Option<u64>; 2],
    committed: [u64; 2],
    guard: bool,
    dirty: bool,
    pages: Vec<u64>,
    debug: debug::DebugState,
}
impl RamMachine {
    pub fn checkpoint(&mut self) -> Checkpoint {
        let mut devices = self.devices.borrow().clone();
        if let Some(f) = &mut devices.flash {
            f.nor.base = Rc::from([]);
        }
        Checkpoint {
            signature: self.identity(),
            pages: self.page_generations(),
            debug: self.debug.clone(),
            vms: self.cores.each_mut().map(|vm| vm.snapshot()),
            devices,
            arbitration: self.scheduler.state.clone(),
            owner: self.bus_owner,
            lines: self.lines,
            retired: self.retired,
            committed: self.committed,
            guard: self.bus_guard,
            dirty: self.dirty.get(),
        }
    }
    pub fn identity(&self) -> Signature {
        Signature {
            default_first: self.scheduler.state.default_first,
            cuts: self.scheduler.state.policy.clone(),
            ..self.signature.clone()
        }
    }
    pub fn validate_restore(&self, cp: &Checkpoint) -> Result<(), IncompatibleSnapshot> {
        self.identity().compare(&cp.signature)?;
        equal("owner", true, cp.owner < 2)?;
        let devices = self.devices.borrow();
        equal(
            "ECC control",
            true,
            cp.devices.system.spi_mem_ecc_ctrl & !system::ECC_MASK == 0,
        )?;
        let valid = match (&devices.flash, &cp.devices.flash) {
            (None, None) => true,
            (Some(local), Some(saved)) => {
                valid_nor_size(local.nor.base.len())
                    && cp.signature.nor_length == Some(local.nor.base.len())
                    && local.nor.profile == saved.nor.profile
                    && saved.ace.valid(false)
                    && cp.devices.cache.ace.valid(false)
                    && saved.sram_ace.valid(true)
                    && saved.nor.base.is_empty()
                    && local
                        .nor
                        .valid_payload(&saved.nor.state, cp.devices.system.tree.time)
            }
            _ => false,
        };
        equal("NOR payload", true, valid)?;
        if let (Some(local), Some(saved)) = (&devices.flash, &cp.devices.flash) {
            equal(
                "PSRAM payload",
                true,
                local.psram.as_ref().map(|p| p.profile) == saved.psram.as_ref().map(|p| p.profile)
                    && cp.signature.psram_capacity == cp.devices.cache.psram_capacity
                    && saved
                        .psram
                        .as_ref()
                        .is_none_or(|p| p.valid(cp.devices.cache.geometry())),
            )?;
            equal(
                "external aliases",
                true,
                cp.devices
                    .cache
                    .valid_aliases(&cp.vms[cp.owner].mem.mapping),
            )?;
            equal(
                "NOR backing",
                true,
                cp.devices.cache.valid_backing(
                    &devices.cache,
                    &cp.vms[cp.owner].mem.physical,
                    &local.nor.base,
                    &saved.nor.state,
                ),
            )?;
        }
        equal(
            "board payload",
            true,
            match (&cp.devices.board, &devices.board) {
                (None, None) => true,
                (Some(a), Some(b)) => a.compatible(b, cp.devices.system.tree.time),
                _ => false,
            },
        )?;
        equal(
            "LEDC",
            true,
            cp.devices.ledc.valid(
                cp.devices.system.tree.time,
                cp.devices.system.rst[0] & (1 << 11) != 0,
            ),
        )?;
        equal("interrupt matrix", true, cp.devices.matrix.valid())?;
        equal(
            "GDMA",
            true,
            cp.devices.gdma.valid(cp.devices.system.tree.time),
        )?;
        equal(
            "SDMMC",
            true,
            cp.devices.valid_sdmmc(cp.signature.sdmmc_sockets),
        )?;
        equal(
            "open_eth payload",
            true,
            cp.devices.valid_openeth(cp.signature.openeth_mac),
        )?;
        equal("USB OTG", true, cp.devices.valid_usb_otg())?;
        equal("LCD_CAM", true, cp.devices.valid_lcd_cam())?;
        equal("UHCI0", true, cp.devices.valid_uhci())?;
        equal("eFuse provisioning", true, devices.keys == cp.devices.keys)?;
        equal("HMAC/DS", true, cp.devices.valid_hmac_ds())?;
        equal("crypto accelerators", true, cp.devices.valid_crypto())?;
        equal("USB Serial/JTAG", true, cp.devices.valid_usb_serial())?;
        equal("ADC", true, cp.devices.valid_adc())?;
        equal("touch", true, cp.devices.valid_touch())?;
        equal("RTC sleep and ULP", true, cp.devices.valid_sleep_ulp())?;
        if cp.devices.rtc.sleeping() {
            equal(
                "deep sleep CPU lines",
                cp.devices.system.lines(&cp.devices.rtc),
                cp.lines,
            )?;
        }
        equal("I2S", true, cp.devices.valid_audio())?;
        equal("MCPWM", true, cp.devices.valid_mcpwm())?;
        equal("TWAI", true, cp.devices.valid_twai())?;
        equal("PCNT", true, cp.devices.valid_pcnt())?;
        equal("timed bus ports", true, cp.devices.valid_clock_ports())?;
        equal("I2S SRAM PMS", true, cp.devices.pms.valid_audio())?;
        equal("EDMA", true, cp.devices.pms.edma.valid())?;
        equal(
            "RMT",
            true,
            cp.devices.rmt.valid(cp.devices.system.tree.apb_period()),
        )?;
        equal("SPI DMA ports", true, cp.devices.valid_dma_ports())?;
        equal(
            "page_generations",
            self.pages.borrow().len(),
            cp.pages.len(),
        )?;
        equal("arbitration", true, cp.arbitration.valid(&cp.signature))?;
        equal(
            "input/debug cursor",
            true,
            cp.debug
                .valid(cp.arbitration.cycle, cp.arbitration.next_core()),
        )?;
        use icicle_vm::cpu::mem::MemoryMapping;
        for (i, snap) in cp.vms.iter().enumerate() {
            equal("VM environment", true, snap.env.is::<bool>())?;
            // Registers have a fixed-size backing store; validate every named
            // destination slice against the saved layout before touching either VM.
            for reg in &self.cores[i].cpu.arch.sleigh.named_registers {
                if let Some(var) = reg.get_var() {
                    equal("VM register layout", true, snap.cpu.regs.get(var).is_some())?;
                }
            }
            equal("MMIO ports", usize::from(i == cp.owner), snap.mem.io.len())?;
            if i != cp.owner {
                equal(
                    "inactive RTC RAM",
                    true,
                    [RTC_FAST, RTC_SLOW].iter().all(|&b| {
                        snap.mem
                            .mapping
                            .overlapping_iter(u64::from(b)..u64::from(b + RTC_SIZE))
                            .all(|(_, _, e)| e.is_none())
                    }),
                )?;
            }
            if i == cp.owner {
                let io = |map: &icicle_vm::cpu::mem::VirtualMemoryMap| {
                    map.iter()
                        .filter_map(|(lo, hi, m)| match m {
                            MemoryMapping::Io(id)
                                if !(extmem::D..extmem::D + 0x2000000).contains(&lo) =>
                            {
                                Some((lo, hi, *id))
                            }
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                };
                equal(
                    "MMIO layout",
                    io(self.cores[self.bus_owner].cpu.mem.get_mapping()),
                    io(&snap.mem.mapping),
                )?;
                let step = snap.mem.physical.page_size();
                let rwx = perm::MAP | perm::READ | perm::WRITE | perm::EXEC | perm::INIT;
                for base in [RTC_FAST, RTC_SLOW] {
                    for off in (0..RTC_SIZE).step_by(step as usize) {
                        let addr = u64::from(base + off);
                        let expected = self.cores[self.bus_owner].cpu.mem.get_physical_index(addr);
                        let Some(MemoryMapping::Physical(p)) = snap.mem.mapping.get(addr) else {
                            return equal("RTC RAM mapping", true, false);
                        };
                        equal("RTC RAM physical index", expected, Some(p.index))?;
                        equal(
                            "RTC RAM extent",
                            true,
                            p.addr == addr
                                && snap.mem.mapping.iter().any(|(lo, hi, entry)| {
                                    lo == addr
                                        && hi == addr + step - 1
                                        && entry == &MemoryMapping::Physical(*p)
                                }),
                        )?;
                        equal(
                            "RTC RAM index bounds",
                            true,
                            snap.mem.physical.allocated_pages()
                                >= 2 + (D2 - D1 + 2 * RTC_SIZE) as usize / step as usize,
                        )?;
                        let page = snap.mem.physical.get(p.index);
                        equal(
                            "RTC RAM permission",
                            true,
                            page.data().perm.iter().all(|v| v & rwx == rwx),
                        )?;
                        equal("RTC RAM unique mapping", 1, snap.mem.mapping.iter().filter(|(_,_,e)| matches!(e,MemoryMapping::Physical(other) if other.index == p.index)).count())?;
                    }
                }
                for off in (0..D2 - D1).step_by(snap.mem.physical.page_size() as usize) {
                    let phys = |base: u32| match snap.mem.mapping.get(u64::from(base + off)) {
                        Some(MemoryMapping::Physical(p)) => Some(p.index),
                        _ => None,
                    };
                    let a = phys(I1);
                    equal("SRAM physical alias", true, a.is_some() && a == phys(D1))?;
                    equal(
                        "SRAM physical index",
                        self.cores[self.bus_owner]
                            .cpu
                            .mem
                            .get_physical_index(u64::from(I1 + off)),
                        a,
                    )?;
                }
            }
        }
        Ok(())
    }
    pub fn restore(&mut self, cp: &Checkpoint) -> Result<(), IncompatibleSnapshot> {
        self.validate_restore(cp)?;
        self.commit_restore(cp);
        Ok(())
    }
    fn commit_restore(&mut self, cp: &Checkpoint) {
        // Both VM hook IDs and registers were allocated when constructing the
        // destination. No fallible allocation of interpreter resources on commit.
        self.chunk.finish();
        self.coverage.clear();
        self.retry_proofs();
        self.set_bus_guard(cp.guard);
        self.debug = cp.debug.clone();
        self.pages.borrow_mut().clone_from(&cp.pages);
        if self.bus_owner != cp.owner {
            let [a, b] = &mut self.cores;
            std::mem::swap(&mut a.cpu.mem, &mut b.cpu.mem);
        }
        self.bus_owner = cp.owner;
        let mut devices = cp.devices.clone();
        devices.keys.clone_from(&self.devices.borrow().keys);
        if let Some(f) = &mut devices.flash {
            f.nor.base = self
                .devices
                .borrow()
                .flash
                .as_ref()
                .unwrap()
                .nor
                .base
                .clone();
        }
        self.devices.replace(devices);
        for (vm, saved) in self.cores.iter_mut().zip(&cp.vms) {
            // Only the destination knows the ID of its local PMS callback.
            let hook = vm
                .cpu
                .arch
                .sleigh
                .get_varnode("s3BusHook")
                .map(|r| (r, vm.cpu.read_var::<u32>(r)));
            vm.restore(saved);
            xtensa::jit::invalidate(vm);
            if let Some((r, id)) = hook {
                vm.cpu.write_var(r, id);
            }
        }
        for proof in &mut self.batch {
            proof.clear();
        }
        self.flushes += 2;
        self.dirty.set(cp.dirty);
        self.lines = cp.lines;
        self.retired = cp.retired;
        self.committed = cp.committed;
        self.scheduler.state = cp.arbitration.clone();
        self.rebase_pads();
    }
    /// All physical on-chip RAM represented by this board, including banks
    /// currently assigned to cache. Read once per physical byte; no MMIO.
    pub fn ram_bytes(&self) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        for (base, end) in [(I0, END_I), (D2, END_D), (0x600fe000, 0x60100000)] {
            let off = bytes.len();
            bytes.resize(off + (end - base) as usize, 0);
            self.copy_memory(base, &mut bytes[off..], perm::NONE)?;
        }
        Ok(bytes)
    }
    /// Named LX7 state, including the hidden physical windows and FPU. Host
    /// hook IDs and lifter temporaries are not architectural registers.
    pub fn register_bytes(&self) -> [Vec<u8>; 2] {
        self.cores.each_ref().map(|vm| {
            let c = &vm.cpu;
            let sl = &c.arch.sleigh;
            let mut out = Vec::new();
            for reg in &sl.named_registers {
                let name = sl.get_str(reg.name);
                if name == "BR" {
                    out.extend(xtensa::logical_br(c).to_le_bytes());
                    continue;
                }
                if name.starts_with("s3Bus") {
                    continue;
                }
                if let Some(var) = reg.get_var() {
                    out.extend_from_slice(c.regs.get(var).unwrap());
                }
            }
            out
        })
    }
    /// Non-consuming SYSTIMER register view, including alarm deadlines and RAW.
    pub fn systimer_register(&self, offset: usize) -> Option<u32> {
        if !offset.is_multiple_of(4) {
            return None;
        }
        self.devices.borrow().timer.read(offset)
    }
    pub fn register(&self, core: usize, name: &str) -> Option<u32> {
        xtensa::debug::value(&self.cores.get(core)?.cpu, name)
    }
    pub fn sleeping(&self) -> [bool; 2] {
        std::array::from_fn(|i| self.core_clocks[i].asleep(&self.cores[i].cpu))
    }
    pub fn app_reset_held(&self) -> bool {
        self.lines[1] == reset::CoreLine::ResetHeld
    }
    pub fn app_mailbox(&self) -> u32 {
        self.devices.borrow().system.read(system::BASE + 4).unwrap()
    }
    pub fn doorbells(&self) -> u8 {
        self.devices.borrow().system.from_cpu
    }
    pub fn mapping_generation(&self) -> u64 {
        self.devices.borrow().mapping_generation
    }
}

#[cfg(test)]
mod tests {
    use super::super::wave7_tests::{machine, observe, same};
    use super::*;
    use crate::fabric::digital::Drive;
    #[test]
    fn p1_rejects_other_board_endpoints_and_part_revision_atomically() {
        let empty = || machine(&[0x29, 8, 6, 255, 255]); // S32I.N a2,a8,0; J .
        let assembled = |w| empty().with_p1_board(w).unwrap();
        let init = || {
            let mut m = assembled(P1Wiring::default());
            m.write_regs(0, &[("a8", D1 + 0x2000), ("a2", 0x51de)])
                .unwrap();
            m.queue_pad(4, 8, Drive::Low).unwrap(); // pending board input at rejection
            m.watch_pads(&[8, 9, 10]).unwrap();
            m.run_budget(2, u64::MAX).unwrap();
            m
        };
        let mut target = init();
        let mut control = init();
        let events = observe(&mut target);
        let reference = observe(&mut control);
        let mut moved = P1Wiring::default();
        moved.imu[0] = Some(14);
        let mut version = assembled(P1Wiring::default()).checkpoint();
        version.signature.parts = version.signature.parts.replace("mpu9250:v1", "mpu9250:v2");
        for (field, cp) in [
            ("board", empty().checkpoint()),
            (
                "board",
                empty()
                    .with_p7_board(Default::default())
                    .unwrap()
                    .checkpoint(),
            ),
            ("wiring", assembled(moved).checkpoint()),
            ("parts", version),
        ] {
            assert_eq!(target.validate_restore(&cp).unwrap_err().field, field);
            same(&mut target, &mut control);
            assert_eq!(target.restore(&cp).unwrap_err().field, field);
            same(&mut target, &mut control);
            target.run_budget(3, u64::MAX).unwrap();
            control.run_budget(3, u64::MAX).unwrap();
            same(&mut target, &mut control);
            assert_eq!(target.identity(), control.identity());
            assert_eq!(*events.borrow(), *reference.borrow());
        }
    }
    #[test]
    fn rejects_each_identity_field_and_invalid_payload_without_touching_live_target() {
        let origin = || {
            let mut m = machine(&[0x29, 8, 6, 255, 255]); // S32I.N a2,a8,0; J .
            m.set_order(First::Pro, &[(1, First::Pro), (4, First::App)])
                .unwrap();
            m
        };
        let running = || {
            let mut m = origin();
            m.release_debug_core1(m.entry() + 2).unwrap();
            m.write_regs(1, &[("BR", 0x5555), ("f9", 0x7f800123)])
                .unwrap();
            m.write_regs(0, &[("a8", D1 + 0x2000), ("a2", 0x12345678)])
                .unwrap();
            assert!(m.devices.borrow_mut().write(0x6000000c, 1));
            assert!(m.devices.borrow_mut().write(0x60000024, 1)); // RX threshold: one byte
            assert!(m.devices.borrow_mut().write(0x600c2000 + 27 * 4, 2));
            m.devices.borrow_mut().receive_byte(0x31);
            assert_ne!(m.devices.borrow().levels(0) & 4, 0);
            m.queue_pad(1, 4, Drive::High).unwrap();
            m.queue_pad(3, 4, Drive::Low).unwrap();
            m.run_budget(1, 2).unwrap();
            m.step(0).unwrap();
            assert_eq!(m.input_cursor(), (1, 2));
            assert!(m.page_generations().iter().any(|&v| v > 0));
            m
        };
        let mut a = running();
        let mut b = running();
        let good = a.checkpoint();
        let mut source = origin();
        let mut bad = source.checkpoint();
        assert_ne!(source.cursor(), a.cursor());
        assert_ne!(source.register_bytes(), a.register_bytes());
        assert!(source.ram_bytes().unwrap() != a.ram_bytes().unwrap());
        assert!(*source.devices.borrow() != *a.devices.borrow());
        assert_ne!(source.page_generations(), a.page_generations());
        assert_ne!(source.debug, a.debug);
        let ea = observe(&mut a);
        let eb = observe(&mut b);
        let mut reject = |cp: &Checkpoint, name| {
            assert_eq!(a.validate_restore(cp).unwrap_err().field, name);
            let err = a.restore(cp).unwrap_err();
            assert_eq!(err.field, name);
            assert_ne!(err.expected, err.actual);
            same(&mut a, &mut b);
            a.run_budget(4, 10).unwrap();
            b.run_budget(4, 10).unwrap();
            same(&mut a, &mut b);
            assert_eq!(*ea.borrow(), *eb.borrow());
            ea.borrow_mut().clear();
            eb.borrow_mut().clear();
            a.restore(&good).unwrap();
            b.restore(&good).unwrap();
        };
        macro_rules! field {
            ($f:ident,$v:expr) => {{
                bad.signature.$f = $v;
                reject(&bad, stringify!($f));
                bad.signature = good.signature.clone();
            }};
        }
        field!(version, 21);
        field!(model, 23);
        bad.signature.model = 21;
        field!(version, 19);
        field!(model, 21);
        field!(version, 19);
        field!(version, 18);
        field!(model, 20);
        field!(version, 17);
        field!(model, 19);
        bad.signature.model = 13;
        field!(version, 11);
        field!(model, 13);
        field!(version, 11);
        field!(version, 16);
        field!(model, 18);
        field!(version, 14);
        field!(version, 15);
        field!(model, 17);
        field!(model, 16);
        field!(version, 13);
        field!(model, 15);
        field!(version, 12);
        field!(model, 14);
        bad.signature.model = 12;
        field!(version, 10);
        field!(model, 12);
        field!(version, 10);
        bad.signature.model = 9;
        field!(version, 8);
        field!(model, 9);
        field!(model, 10);
        field!(version, 9);
        field!(model, 11);
        bad.signature.model = 8;
        field!(version, 7); // Previous wire version and the preceding device model.
        field!(version, 6);
        field!(version, 7);
        field!(chip, "other");
        field!(revision, 1);
        field!(cores, 1);
        field!(isa, "be");
        field!(boot_mode, BootMode::FlashBoot);
        field!(rom, Some("rom".into()));
        field!(nor_length, Some(0));
        field!(nor_geometry, Some("sector"));
        field!(flash, Some("nor".into()));
        field!(ram_image, None);
        field!(board, "other");
        field!(wiring, "other".into());
        field!(model, 5);
        field!(model, 8);
        field!(helper_abi, 2);
        field!(language, "other".into());
        field!(timebase_hz, 1);
        field!(arbitration_version, 2);
        field!(default_first, 1);
        field!(cuts, Rc::from([]));
        for n in 0..11 {
            bad.devices.rtc.corrupt_sleep(n);
            reject(&bad, if n == 0 { "touch" } else { "RTC sleep and ULP" });
            bad.devices = good.devices.clone();
        }
        for n in 0..12 {
            bad.devices.corrupt_ulp(n);
            reject(&bad, "RTC sleep and ULP");
            bad.devices = good.devices.clone();
        }
        // Mutate one mapping or permission in the source only. The untouched
        // destination and its independent twin must still have identical suffixes.
        for n in 0..5 {
            let mut s = origin();
            let owner = s.bus_owner;
            let mmu = &mut s.cores[owner].cpu.mem;
            let addr = u64::from(RTC_SLOW);
            let page = mmu.page_size();
            let id = mmu.get_physical_index(addr).unwrap();
            let field = match n {
                0 => {
                    assert!(mmu.unmap_memory_len(addr, page));
                    "RTC RAM mapping"
                }
                1 => {
                    mmu.update_perm(addr + 11, 1, perm::READ).unwrap();
                    "RTC RAM permission"
                }
                2 => {
                    assert!(mmu.map_physical(addr + 0x10000, id));
                    "RTC RAM unique mapping"
                }
                3 => {
                    assert!(mmu.unmap_memory_len(addr, page));
                    let wrong = mmu.get_physical_index(addr + page).unwrap();
                    assert!(mmu.map_physical(addr, wrong));
                    "RTC RAM physical index"
                }
                _ => {
                    assert!(mmu.unmap_memory_len(addr + page - 1, 1));
                    "RTC RAM extent"
                }
            };
            reject(&s.checkpoint(), field);
        }
        for k in 0..12 {
            bad.devices.corrupt_uhci(k);
            reject(&bad, "UHCI0");
            bad.devices = good.devices.clone();
        }
        for k in 0..14 {
            bad.devices.corrupt_crypto(k);
            reject(&bad, "crypto accelerators");
            bad.devices = good.devices.clone();
        }
        for k in 0..22 {
            bad.devices.corrupt_usb(k);
            reject(&bad, "USB Serial/JTAG");
            bad.devices = good.devices.clone();
        }
        for k in 0..20 {
            bad.devices.corrupt_adc(k);
            reject(&bad, "ADC");
            bad.devices = good.devices.clone();
        }
        for k in 0..15 {
            bad.devices.corrupt_audio(k);
            reject(&bad, "I2S");
            bad.devices = good.devices.clone();
        }
        for other in [true, false] {
            bad.devices.gdma.corrupt_audio_route(other);
            reject(&bad, "GDMA");
            bad.devices = good.devices.clone();
        }
        for tx in [false, true] {
            bad.devices.gdma.corrupt_audio_fifo(tx);
            reject(&bad, "GDMA");
            bad.devices = good.devices.clone();
        }
        bad.devices.pms.edma.corrupt_attr();
        reject(&bad, "EDMA");
        bad.devices.pms.edma = good.devices.pms.edma.clone();
        bad.devices.ledc.corrupt();
        reject(&bad, "LEDC");
        bad.devices.ledc = good.devices.ledc.clone();
        bad.devices.matrix.corrupt_port_routes();
        reject(&bad, "interrupt matrix");
        bad.devices.matrix = good.devices.matrix.clone();
        for i in 0..2 {
            for n in 0..14 {
                if n < 10 {
                    bad.devices.pwm[i].corrupt(n);
                } else {
                    bad.devices.pwm[i].corrupt_timer_position(n - 10);
                }
                reject(&bad, "MCPWM");
                bad.devices.pwm = good.devices.pwm.clone();
            }
        }
        for n in 0..5 {
            bad.devices.corrupt_pwm_summary(n);
            reject(&bad, "MCPWM");
            bad.devices = source.devices.borrow().clone();
        }
        // Canonical capture history refers to the saved physical matrix, not
        // the current machine or the generator sharing its input signal ID.
        let mut routed = source.checkpoint();
        assert!(routed
            .devices
            .write(0x600c0018, routed.devices.system.clk[0] | 1 << 20));
        assert!(routed.devices.write(0x6002c0f0, 7));
        assert!(routed.devices.write(0x60004154 + 175 * 4, 0xb8)); // known high
        assert!(routed.devices.valid_mcpwm());
        assert!(routed.devices.pads.write(0x60004154 + 175 * 4, 0xbc)); // now low, history still high
        reject(&routed, "MCPWM");
        for n in 0..9 {
            bad.devices.twai.corrupt(n);
            reject(&bad, "TWAI");
            bad.devices.twai = good.devices.twai.clone();
        }
        bad.devices.uart_pending ^= 1;
        reject(&bad, "timed bus ports");
        bad.devices.uart_pending ^= 1;
        bad.devices.pcnt.corrupt();
        reject(&bad, "PCNT");
        bad.devices.pcnt = good.devices.pcnt.clone();
        bad.devices.rmt.corrupt_timer();
        reject(&bad, "RMT");
        bad.devices.rmt = good.devices.rmt.clone();
        bad.devices.gdma.corrupt_stage();
        reject(&bad, "GDMA");
        bad.devices.gdma = good.devices.gdma.clone();
        bad.pages.pop();
        reject(&bad, "page_generations");
        bad.pages = good.pages.clone();
        bad.owner = 2;
        reject(&bad, "owner");
        bad.owner = good.owner;
        bad.debug.delivered = 4;
        reject(&bad, "input/debug cursor");
    }
}

#[cfg(test)]
mod nor_validation {
    use super::super::wave7_tests::{machine, same};
    use super::*;
    #[test]
    fn rejects_profile_baseline_and_noncanonical_pages_before_touching_either_vm() {
        let new = |profile, fill| {
            let mut m = machine(&[6, 255, 255]);
            m.install_profile(vec![fill; 2 << 20], profile).unwrap();
            m
        };
        use nor::NorProfile::{Ro, Rw};
        let mut target = new(Rw, 255);
        target.round().unwrap();
        let mut control = new(Rw, 255);
        control.round().unwrap();
        let check = |m: &mut RamMachine, control: &mut RamMachine, cp: &Checkpoint, why| {
            assert_eq!(m.restore(cp).unwrap_err().field, why);
            same(m, control);
        };
        let mut ro = new(Ro, 255);
        let mut rw = new(Rw, 255);
        check(&mut target, &mut control, &ro.checkpoint(), "nor_profile");
        check(&mut ro, &mut new(Ro, 255), &rw.checkpoint(), "nor_profile");
        check(&mut target, &mut control, &new(Rw, 0).checkpoint(), "flash");
        let mut bytes = rw.checkpoint();
        let state = &mut bytes.devices.flash.as_mut().unwrap().nor.state;
        state.generation = 1;
        state.pages.insert(3, Rc::new([0; 4096]));
        check(&mut target, &mut control, &bytes, "NOR backing");
        for (off, v) in [(0, 1 << 30), (4, 1 << 24), (0, 1 << 25)] {
            assert!(rw.devices.borrow_mut().write(media::SPI1 + off, v));
        }
        let mut expired = rw.checkpoint();
        expired.devices.system.tree.time = expired
            .devices
            .flash
            .as_ref()
            .unwrap()
            .nor
            .deadline()
            .unwrap();
        check(&mut target, &mut control, &expired, "NOR payload");
        for (page, byte) in [(512, 0), (usize::MAX, 0), (3, 255)] {
            let mut cp = rw.checkpoint();
            let n = &mut cp.devices.flash.as_mut().unwrap().nor;
            assert!(n.base.is_empty());
            n.state.generation = 1;
            n.state.pages.insert(page, Rc::new([byte; 4096]));
            check(&mut target, &mut control, &cp, "NOR payload");
        }
    }
}

#[cfg(test)]
mod psram_validation {
    use super::super::{psram_tests::machine, wave7_tests::same};
    use super::*;
    #[test]
    fn psram_rejections_preserve_destination_and_next_round() {
        use PsramProfile::{None, Opi8m, Qspi2m};
        for (src, dst) in [
            (None, Qspi2m),
            (Qspi2m, None),
            (None, Opi8m),
            (Opi8m, None),
            (Opi8m, Qspi2m),
            (Qspi2m, Opi8m),
            (Opi8m, Opi8m),
            (Qspi2m, Qspi2m),
        ] {
            let mut source = machine(src);
            let mut target = machine(dst);
            let mut twin = machine(dst);
            for fault in 0..if src == dst { 5 } else { 1 } {
                let mut cp = source.checkpoint();
                if src == dst {
                    let p = cp.devices.flash.as_mut().unwrap().psram.as_mut().unwrap();
                    match fault {
                        0 => {
                            p.pages.insert(src.capacity() / 4096, Rc::new([1; 4096]));
                        }
                        1 => {
                            p.pages.insert(0, Rc::new([0; 4096]));
                        }
                        2..=3 => {
                            p.lines.insert(
                                0,
                                psram::Line {
                                    tag: if fault == 2 { src.capacity() } else { 16 },
                                    dirty: true,
                                    data: vec![0; 16].into(),
                                },
                            );
                        }
                        _ => {
                            p.qpi = true;
                            p.reset_enabled = true;
                        }
                    }
                }
                assert_eq!(
                    target.restore(&cp).unwrap_err().field,
                    if src == dst {
                        "PSRAM payload"
                    } else {
                        "psram_profile"
                    }
                );
                same(&mut target, &mut twin);
                target.round().unwrap();
                twin.round().unwrap();
                same(&mut target, &mut twin);
            }
        }
    }
}
