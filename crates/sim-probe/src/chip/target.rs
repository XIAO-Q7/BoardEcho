//! Named MCU assemblies. Peripheral coverage grows separately from the old test banks.
use super::{connections::ClockBinding, system, ChipConfig, CortexM4Minimal, ModelConfig};
use crate::core::MemoryLayout;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        core::tests::processors,
        runtime::{CancellationToken, RunBudget, Runtime, StopReason},
    };

    #[test]
    fn h563_boot_memory_and_identity() {
        let t = crate::harness::TargetPreset::parse("stm32h563zi").unwrap();
        let mut image = crate::core::tests::image(&[0xbe00]);
        image[..4].copy_from_slice(&0x200a0000u32.to_le_bytes());
        let mut r = t
            .build_runtime_at(&processors(), &image, None, false, Default::default())
            .unwrap();
        assert!(r.irq_state(130).is_ok());
        assert!(r.irq_state(131).is_err());
        for a in [
            0x20000000, 0x2003fffc, 0x20040000, 0x2004fffc, 0x20050000, 0x2009fffc, 0x40036400,
            0x400373fc,
        ] {
            r.write_u32(a, a as u32).unwrap();
            assert_eq!(r.read_u32(a).unwrap(), a as u32);
        }
        for a in [0x200a0000, 0x08200000, 0x40037400] {
            assert!(r.read_u32(a).is_err());
        }
        for a in [0x080ffffc, 0x08100000, 0x081ffffc, 0x08fff000, 0x08fff7fc] {
            assert_eq!(r.read_u32(a).unwrap(), u32::MAX);
            assert!(r.write_u32(a, 0).is_err());
        }
        assert_eq!(r.read_u32(0x08fff80c).unwrap(), 0x00040800);
        assert!(r.write_u32(0x08fff800, 0).is_err());
    }
    #[test]
    fn reference_boards_have_independent_buttons_and_the_f4_phy() {
        use crate::{fabric::digital::Level, parts::PartInput};
        for (t, key, pin, pressed) in [
            (Target::Stm32f429zi, "b1", "gpioc.13", Level::High),
            (Target::Stm32u585ci, "key", "gpioa.0", Level::Low),
        ] {
            let mut m = crate::Machine::with_board(t.peripherals(), t.reference_board()).unwrap();
            m.advance_to(0, 4096).unwrap();
            let id = m.part_id(key).unwrap();
            m.schedule_part_input(1, id, PartInput::Press(true))
                .unwrap();
            m.advance_to(1, 4096).unwrap();
            assert_eq!(m.pin_level(pin).unwrap(), pressed);
            assert_eq!(m.part_id("phy").is_ok(), t == Target::Stm32f429zi);
        }
    }
    #[test]
    fn f429_trim_and_pll_status_follow_board_timing_and_reset() {
        use crate::component::Width;
        let mut m = crate::Machine::new(Target::Stm32f429zi.peripherals()).unwrap();
        let r = 0x40023800;
        let w = Width::Word;
        m.advance_to(0, 4096).unwrap();
        assert_eq!(m.peek(r, w).unwrap(), 0x8a83);
        m.write(r + 4, (7 << 24) | (1 << 22) | (336 << 6) | 8, w)
            .unwrap();
        m.advance_to(0, 4096).unwrap();
        m.write(r, 0x01050083, w).unwrap();
        for (at, hse, pll) in [
            (1023, false, false),
            (1024, true, false),
            (3727, true, false),
            (3728, true, true),
        ] {
            m.advance_to(at, 4096).unwrap();
            let v = m.peek(r, w).unwrap();
            assert_eq!(v & 0xff00, 0x8a00);
            assert_eq!(v & (1 << 17) != 0, hse);
            assert_eq!(v & (1 << 25) != 0, pll);
            assert_eq!(m.peek(0x40007004, w).unwrap() & (1 << 14) != 0, pll);
        }
        m.system_reset();
        m.advance_to(3728, 4096).unwrap();
        assert_eq!(m.peek(r, w).unwrap(), 0x48a83);
    }
    #[test]
    fn explicit_factory_input_belongs_to_one_instance_and_survives_reset() {
        let image = crate::core::tests::image(&[0xbe00]);
        let mut factory = [0x39u8; 2048];
        factory[2047] = 0xa7;
        let mut local = Runtime::for_target_with_factory(
            &processors(),
            &image,
            Target::Stm32u585ci,
            Default::default(),
            Some(&factory),
        )
        .unwrap();
        factory.fill(0);
        local.system_reset().unwrap();
        assert_eq!(local.read_bytes::<1>(0x0bfa07ff).unwrap(), [0xa7]);
        let mut other = Runtime::for_target(
            &processors(),
            &image,
            Target::Stm32u585ci,
            Default::default(),
        )
        .unwrap();
        assert_eq!(other.read_bytes::<1>(0x0bfa07ff).unwrap(), [0xff]);
    }
    #[test]
    fn factory_window_reports_capacity_is_read_only_and_has_a_real_end() {
        for (target, base, offset) in [
            (Target::Stm32f429zi, 0x1fff7800, 0x222),
            (Target::Stm32u585ci, 0x0bfa0000, 0x7a0),
        ] {
            let image = crate::core::tests::image(&[0xbe00]);
            let mut r =
                Runtime::for_target(&processors(), &image, target, Default::default()).unwrap();
            assert_eq!(
                u16::from_le_bytes(r.read_bytes::<2>(base + offset).unwrap()),
                2048
            );
            assert!(r.write_u32(base, 0).is_err());
            assert!(r.read_bytes::<2>(base + 2047).is_err());
        }
    }
    #[test]
    fn u585_has_the_reference_watchdog_and_separate_exti_edge_flags() {
        use crate::component::Width;
        let c = Target::Stm32u585ci.peripherals();
        assert!(c
            .instances
            .iter()
            .any(|i| i.name == "iwdg" && i.base == 0x40003000));
        assert!(c
            .routes
            .iter()
            .any(|r| r.from == "iwdg.irq" && r.to == "irq.27"));
        let mut m = crate::Machine::new(c).unwrap();
        m.advance_to(0, 4096).unwrap();
        let e = 0x46022000;
        m.write(e + 0x60, 0x01000000, Width::Word).unwrap();
        m.advance_to(0, 4096).unwrap();
        assert_eq!(m.peek(e + 0x60, Width::Word).unwrap(), 0x01000000);
        assert_eq!(m.peek(e + 0xc, Width::Word).unwrap(), 0);
        assert_eq!(m.peek(e + 0x10, Width::Word).unwrap(), 0);
        // PB3 selected; its two edge flags are independent, and NVIC sees
        // the OR of unmasked flags, not just the most recent transition.
        use crate::fabric::digital::Drive;
        for (addr, value) in [(0x46020c8c, 2), (0x42020400, 0), (e, 8), (e + 4, 8)] {
            m.write(addr, value, Width::Word).unwrap();
            m.advance_to(0, 4096).unwrap();
        }
        for (at, level) in [(1, Drive::Low), (2, Drive::High), (3, Drive::Low)] {
            m.schedule_pin(at, "gpiob.3", level).unwrap();
            m.advance_to(at, 4096).unwrap();
        }
        assert_eq!(m.peek(e + 12, Width::Word).unwrap() & 8, 8);
        assert_eq!(m.peek(e + 16, Width::Word).unwrap() & 8, 8);
        assert_eq!(m.irq_level(14), Some(false));
        for (offset, asserted) in [(0x80, true), (12, true), (16, false)] {
            m.write(e + offset, 8, Width::Word).unwrap();
            m.advance_to(3, 4096).unwrap();
            assert_eq!(m.irq_level(14), Some(asserted));
        }
        // This U585 package has no SMPS. The selectable bit must not report
        // a successful switch to an unavailable regulator.
        m.write(0x46020808, 2, Width::Word).unwrap();
        m.advance_to(3, 4096).unwrap();
        assert_eq!(m.peek(0x4602083c, Width::Word).unwrap() & 2, 0);
    }
    #[test]
    fn named_targets_assemble_flash_usb_eth_and_u5_system_blocks() {
        for (target, required) in [
            (
                Target::Stm32f429zi,
                &["flash", "otg_fs", "eth", "exti", "syscfg"][..],
            ),
            (
                Target::Stm32u585ci,
                &[
                    "icache", "syscfg", "dcache1", "ramcfg", "vrefbuf", "crc", "rng", "aes",
                    "hash", "otg_fs",
                ][..],
            ),
        ] {
            let c = target.peripherals();
            for name in required {
                assert!(
                    c.instances.iter().any(|i| &i.name == name),
                    "{target:?}: missing {name}"
                );
            }
            c.assemble().unwrap();
        }
    }
    #[test]
    fn legacy_register_windows_keep_nonzero_reset_values_and_endpoints() {
        use crate::component::Width;
        for (target, address, expected) in [
            (Target::Stm32f429zi, 0x40012024, 0xfff),
            (Target::Stm32f429zi, 0x40026024, 0x21),
            (Target::Stm32u585ci, 0x40022028, 0xc0000000),
        ] {
            let mut m = crate::Machine::new(target.peripherals()).unwrap();
            m.advance_to(0, 4096).unwrap();
            assert_eq!(m.peek(address, Width::Word).unwrap(), expected);
        }
    }
    #[test]
    fn boot_alias_returns_the_loaded_vectors_only_on_f429() {
        let image = crate::core::tests::image(&[0xbe00]);
        for target in [Target::Stm32f429zi, Target::Stm32u585ci] {
            let mut r =
                Runtime::for_target(&processors(), &image, target, Default::default()).unwrap();
            if target == Target::Stm32f429zi {
                assert_eq!(r.read_bytes::<8>(0).unwrap(), image[..8]);
                assert_eq!(r.read_u32(0x1ffffc).unwrap(), u32::MAX);
                assert!(r.read_u32(0x200000).is_err());
            } else {
                assert!(r.read_u32(0).is_err());
            }
        }
    }
    #[test]
    fn named_targets_expose_chip_debug_and_system_registers() {
        for (target, base, id) in [
            (Target::Stm32f429zi, 0xe0042000u64, 0x20016419u32),
            (Target::Stm32u585ci, 0xe0044000, 0x30076482),
        ] {
            let mut m = crate::Machine::new(target.peripherals()).unwrap();
            m.advance_to(0, 4096).unwrap();
            assert_eq!(m.peek(base, crate::component::Width::Word).unwrap(), id);
        }
    }
    #[test]
    fn f4_bit_band_is_a_view_of_the_real_clock_register() {
        // STR 1 to the alias of GPIOBEN; read the actual RCC word and store it in SRAM.
        let mut img = 0x20030000u32.to_le_bytes().to_vec();
        img.extend(0x08000009u32.to_le_bytes());
        for op in [
            0x4803u16, 0x2101, 0x6001, 0x4803, 0x6801, 0x4803, 0x6001, 0xbe00,
        ] {
            img.extend(op.to_le_bytes());
        }
        for word in [0x42470604u32, 0x40023830, 0x20000000] {
            img.extend(word.to_le_bytes());
        }
        let mut rt =
            Runtime::for_target(&processors(), &img, Target::Stm32f429zi, Default::default())
                .unwrap();
        let report = rt.run(
            RunBudget {
                instructions: 30,
                positions: 30,
                events: 4096,
            },
            &CancellationToken::default(),
        );
        assert_eq!(report.reason, StopReason::Breakpoint);
        assert_eq!(rt.read_u32(0x20000000).unwrap(), 0x00100002);
    }
    #[test]
    fn serial_instances_have_their_actual_clock_irq_and_pin_routes() {
        for (target, name, base, irq, gate, bit) in [
            (Target::Stm32f429zi, "usart3", 0x40004800, 39, 0x40, 18),
            (Target::Stm32u585ci, "usart3", 0x40004800, 63, 0x9c, 18),
        ] {
            let c = target.peripherals();
            assert!(c.instances.iter().any(|i| i.name == name && i.base == base));
            assert!(c
                .routes
                .iter()
                .any(|r| r.from == "usart3.irq" && r.to == format!("irq.{irq}")));
            assert!(c
                .connections
                .clocks
                .iter()
                .any(|b| b.target == name && b.enable == gate && b.bit == bit));
            if target == Target::Stm32f429zi {
                assert!(c
                    .digital
                    .af
                    .iter()
                    .any(|a| a.peripheral == name && a.af == 7));
            } else {
                // USART v2 has a byte interface, not the USART v1 pin receiver.
                assert!(c.digital.af.iter().all(|a| a.peripheral != name));
                for (request, port) in [(28, 1), (29, 0)] {
                    assert!(c.connections.dma.iter().any(|d| d.source == name
                        && d.controller == "gpdma1"
                        && d.request == request
                        && d.port == port));
                }
            }
            c.assemble().unwrap();
        }
    }
    #[test]
    fn secondary_stack_is_real_ram_and_survives_system_reset() {
        for (target, base, size) in [
            (Target::Stm32f429zi, 0x10000000u32, 65536),
            (Target::Stm32u585ci, 0x28000000, 16384),
        ] {
            let mut img = (base + size).to_le_bytes().to_vec();
            img.extend(0x08000009u32.to_le_bytes());
            // MOVS r0,#42; PUSH {r0}; BKPT. The store is made by the guest CPU.
            for op in [0x202au16, 0xb401, 0xbe00] {
                img.extend(op.to_le_bytes());
            }
            let mut r =
                Runtime::for_target(&processors(), &img, target, Default::default()).unwrap();
            let end = u64::from(base + size);
            assert!(r.read_u32(end).is_err());
            assert!(r.read_u32(end - 2).is_err());
            assert_eq!(
                r.run(
                    RunBudget {
                        instructions: 10,
                        positions: 10,
                        events: 4096
                    },
                    &CancellationToken::default()
                )
                .reason,
                StopReason::Breakpoint
            );
            assert_eq!(r.read_u32(end - 4).unwrap(), 42);
            r.system_reset().unwrap();
            assert_eq!(r.read_u32(end - 4).unwrap(), 42);
        }
    }
    #[test]
    fn named_targets_boot_and_keep_their_identity_after_reset() {
        for (target, sp, id, lines, hz) in [
            (
                Target::Stm32f429zi,
                0x20030000u32,
                0x410fc241,
                91,
                16_000_000,
            ),
            (Target::Stm32u585ci, 0x200c0000, 0x410fd214, 126, 4_000_000),
            (Target::Stm32h563zi, 0x200a0000, 0x410fd214, 131, 32_000_000),
        ] {
            // LDR r0,=CPUID; LDR r1,[r0]; LDR r0,=RAM; STR r1,[r0]; BKPT.
            let mut image = sp.to_le_bytes().to_vec();
            image.extend(0x08000009u32.to_le_bytes());
            for hw in [
                0x4802u16, 0x6801, 0x4802, 0x6001, 0xbe00, 0xbf00, 0xed00, 0xe000, 0, 0x2000,
            ] {
                image.extend(hw.to_le_bytes());
            }
            let mut r =
                Runtime::for_target(&processors(), &image, target, Default::default()).unwrap();
            assert!(r.irq_state(lines - 1).is_ok());
            assert!(r.irq_state(lines).is_err());
            for cycle in 0..2 {
                if cycle != 0 {
                    r.system_reset().unwrap();
                    r.write_u32(0x20000000, 0).unwrap();
                }
                let report = r.run(
                    RunBudget {
                        instructions: 100,
                        positions: 100,
                        events: 4096,
                    },
                    &CancellationToken::default(),
                );
                assert_eq!(report.reason, StopReason::Breakpoint);
                assert_eq!(report.clock_hz, hz);
                assert_eq!(r.read_u32(0x20000000).unwrap(), id);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Target {
    Stm32f429zi,
    Stm32u585ci,
    Stm32h563zi,
    Esp32s3,
}
impl Target {
    pub(crate) fn stm32(self) -> Option<Stm32> {
        match self {
            Self::Stm32f429zi => Some(Stm32::Stm32f429zi),
            Self::Stm32u585ci => Some(Stm32::Stm32u585ci),
            Self::Stm32h563zi => Some(Stm32::Stm32h563zi),
            Self::Esp32s3 => None,
        }
    }
    /// Components using the legacy peripheral fabric. LX7 has no components
    /// on that fabric; its devices belong to the S3 bus.
    pub fn peripherals(self) -> ChipConfig {
        self.stm32().map(Stm32::peripherals).unwrap_or_default()
    }
    /// Main data bank and instruction Flash aperture. The S3 ELF loader
    /// separately validates all Harvard aliases and the read-only NOR.
    pub fn main_memory(self) -> MemoryLayout {
        self.stm32()
            .map(Stm32::main_memory)
            .unwrap_or(MemoryLayout {
                flash_base: 0x42000000,
                flash_size: 2 << 20,
                ram_base: 0x3fc88000,
                ram_size: 0x78000,
            })
    }
    pub fn reference_board(self) -> crate::board::BoardConfig {
        self.stm32().map(Stm32::reference_board).unwrap_or_default()
    }
    pub fn gdb_rsp(self) -> bool {
        match self {
            Self::Esp32s3 | Self::Stm32f429zi | Self::Stm32u585ci | Self::Stm32h563zi => true,
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stm32 {
    Stm32f429zi,
    Stm32u585ci,
    Stm32h563zi,
}
impl Stm32 {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stm32f429zi => "stm32f429zi",
            Self::Stm32u585ci => "stm32u585ci",
            Self::Stm32h563zi => "stm32h563zi",
        }
    }
    pub fn preset(self) -> crate::harness::TargetPreset {
        match self {
            Self::Stm32f429zi => crate::harness::TargetPreset::Stm32f429zi,
            Self::Stm32u585ci => crate::harness::TargetPreset::Stm32u585ci,
            Self::Stm32h563zi => crate::harness::TargetPreset::Stm32h563zi,
        }
    }
    pub fn flash_size_kb(self) -> u16 {
        (self.main_memory().flash_size / 1024) as u16
    }
    pub fn hse_hz(self) -> u32 {
        match self {
            Self::Stm32f429zi => 8_000_000,
            Self::Stm32u585ci => 25_000_000,
            Self::Stm32h563zi => 8_000_000,
        }
    }
    pub fn boot_alias(self) -> Option<u32> {
        (self == Self::Stm32f429zi).then_some(0)
    }
    pub fn dbgmcu_idcode(self) -> u32 {
        match self {
            Self::Stm32f429zi => 0x20016419,
            Self::Stm32u585ci => 0x30076482,
            Self::Stm32h563zi => 0x10076484,
        }
    }
    pub fn uid(self) -> [u32; 3] {
        let b = match self {
            Self::Stm32f429zi => b"BoardEchoF4!",
            Self::Stm32u585ci => b"BoardEchoU5!",
            Self::Stm32h563zi => b"BoardEchoH5!",
        };
        std::array::from_fn(|i| u32::from_le_bytes(b[4 * i..4 * i + 4].try_into().unwrap()))
    }

    pub(crate) fn map_factory_data(
        self,
        core: &mut crate::core::Core,
        override_image: Option<&[u8; 2048]>,
        pack: Option<&super::Stm32Pack>,
    ) -> Result<(), crate::core::CoreError> {
        let mut virtual_data = [0xffu8; 2048];
        let (base, uid, size) = match self {
            Self::Stm32f429zi => {
                // The manufacturer's ROM bootloader is not distributed or executed.
                core.map_readonly(0x1fff0000, 0x7800, 0, &[])?;
                for (a, lo, hi) in [
                    (0x1fffc000, 0x5510aaef5510aaefu64, 0xc0003fffc0003fffu64),
                    (0x1ffec000, 0x0000ffff0000ffff, 0x0000ffff0000ffff),
                ] {
                    let mut bytes = [0; 16];
                    bytes[..8].copy_from_slice(&lo.to_le_bytes());
                    bytes[8..].copy_from_slice(&hi.to_le_bytes());
                    core.map_readonly(a, 16, 0, &bytes)?;
                }
                (0x1fff7800, 0x210, 0x222)
            }
            Self::Stm32u585ci => {
                for (off, v) in [(0x710, 4084u16), (0x742, 5419), (0x7a5, 6560)] {
                    virtual_data[off..off + 2].copy_from_slice(&v.to_le_bytes());
                }
                (0x0bfa0000, 0x700, 0x7a0)
            }
            Self::Stm32h563zi => {
                core.map_readonly(0x08fff000, 2048, 0xff, &[])?;
                virtual_data[14..16].copy_from_slice(&4u16.to_le_bytes());
                (0x08fff800, 0, 12)
            }
        };
        for (i, w) in pack
            .map_or_else(|| self.uid(), |p| p.uid)
            .iter()
            .enumerate()
        {
            virtual_data[uid + 4 * i..uid + 4 * i + 4].copy_from_slice(&w.to_le_bytes());
        }
        virtual_data[size..size + 2].copy_from_slice(
            &pack
                .map_or_else(|| self.flash_size_kb(), |p| p.flash_size_kb)
                .to_le_bytes(),
        );
        core.map_readonly(base, 2048, 0xff, override_image.unwrap_or(&virtual_data))
    }
    pub fn extra_ram(self) -> crate::core::RamBank {
        let (base, size, dma) = match self {
            Self::Stm32f429zi => (0x10000000, 65536, false),
            Self::Stm32u585ci => (0x28000000, 16384, true),
            Self::Stm32h563zi => (0x40036400, 4096, false),
        };
        crate::core::RamBank { base, size, dma }
    }
    pub fn main_memory(self) -> MemoryLayout {
        MemoryLayout {
            ram_size: match self {
                Self::Stm32f429zi => 192 * 1024,
                Self::Stm32u585ci => 768 * 1024,
                Self::Stm32h563zi => 640 * 1024,
            },
            ..CortexM4Minimal::memory()
        }
    }
    pub(crate) fn partitions(self) -> (&'static [u64], &'static [u64]) {
        match self {
            Self::Stm32h563zi => (&[1 << 20, 1 << 20], &[0x40000, 0x10000, 0x50000]),
            _ => (&[], &[]),
        }
    }
    pub fn cpuid(self) -> u32 {
        match self {
            Self::Stm32f429zi => 0x410fc241,
            Self::Stm32u585ci => 0x410fd214,
            Self::Stm32h563zi => 0x410fd214,
        }
    }
    pub(crate) fn core_features(self) -> Option<crate::arch::CoreFeatures> {
        // Non-secure reads from Rev X, confirmed by both AP1 and Cortex-M33.
        (self == Self::Stm32h563zi).then_some(crate::arch::CoreFeatures {
            systick_calib: 0x001003e8,
            pfr: [0x30, 0x200],
            mvfr: [0x10110021, 0x11000011, 0x40],
        })
    }
    pub fn peripherals(self) -> ChipConfig {
        let mut config = match self {
            Self::Stm32f429zi => {
                let mut c = system::f429();
                c.irq_lines = 91;
                for i in &mut c.instances {
                    match &mut i.model {
                        ModelConfig::Gpio(p) => c.connections.clocks.push(ClockBinding {
                            rcc: "rcc".into(),
                            target: i.name.clone(),
                            enable: 0x30,
                            bit: p.port,
                            bus: 0,
                            kernel: None,
                        }),
                        ModelConfig::Rcc(p) => {
                            p.f4_hsical = 0x8a;
                            p.lsi_hz = 34300.;
                            p.physical_startup = true;
                            p.hse_startup = 64;
                            p.pll_lock = 169;
                            p.lsi_startup = 112;
                        }
                        ModelConfig::Iwdg { lsi_hz, .. } => *lsi_hz = 34300.,
                        _ => {}
                    }
                }
                c
            }
            Self::Stm32u585ci => {
                let mut c = system::u585();
                c.irq_lines = 126;
                c
            }
            Self::Stm32h563zi => super::h563::peripherals(),
        };
        // CMSIS SRAM banks. Unknown pack addresses share the fallback port.
        let sizes: &[u64] = match self {
            Self::Stm32f429zi => &[0x1c000, 0x4000, 0x10000],
            Self::Stm32u585ci => &[0x30000, 0x10000, 0x80000],
            Self::Stm32h563zi => self.partitions().1,
        };
        let memory = self.main_memory();
        config.connections.dma_flash =
            Some(memory.flash_base..memory.flash_base + memory.flash_size);
        let mut base = memory.ram_base;
        for &size in sizes {
            config.connections.dma_ram.push(base..base + size);
            base += size;
        }
        let bank = self.extra_ram();
        if bank.dma {
            config
                .connections
                .dma_ram
                .push(bank.base..bank.base + bank.size);
        }
        for i in &mut config.instances {
            if let ModelConfig::Rcc(p) = &mut i.model {
                p.hse_hz = self.hse_hz().into()
            }
        }
        super::serial::connect(&mut config, self);
        if self == Self::Stm32f429zi {
            super::dma_f4::connect(&mut config);
        }
        super::storage::connect(&mut config, self);
        super::functions::connect(&mut config, self);
        let (base, kind) = match self {
            Self::Stm32f429zi => (0xe0042000, crate::ip::sysblock::SysKind::DbgmcuF4),
            Self::Stm32u585ci => (0xe0044000, crate::ip::sysblock::SysKind::DbgmcuU5),
            Self::Stm32h563zi => (0x44024000, crate::ip::sysblock::SysKind::DbgmcuH5),
        };
        let mut debug = crate::ip::sysblock::SysParams::new(kind);
        debug.idcode = self.dbgmcu_idcode();
        config.instances.push(super::Instance {
            name: "dbgmcu".into(),
            base,
            model: ModelConfig::System(debug),
        });
        config
    }
}
