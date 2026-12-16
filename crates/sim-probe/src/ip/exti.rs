//! STM32-style external interrupts and SYSCFG GPIO-to-EXTI selection.
//! Only GPIO lines 0..15 are implemented; event/WFE routing is explicitly unsupported.
use crate::component::*;
use crate::fabric::digital::Level;
use std::collections::BTreeMap;

pub const IMR: u32 = 0x00;
pub const EMR: u32 = 0x04;
pub const RTSR: u32 = 0x08;
pub const FTSR: u32 = 0x0c;
pub const SWIER: u32 = 0x10;
pub const PR: u32 = 0x14;
pub const EXTICR1: u32 = 0x08;
pub const EXTICR2: u32 = 0x0c;
pub const EXTICR3: u32 = 0x10;
pub const EXTICR4: u32 = 0x14;

/// Validate an aligned subword access and return its unshifted payload mask.
fn lane_mask(offset: u32, access: Access) -> Result<u32, AccessError> {
    let (alignment, mask) = match access.width {
        Width::Byte => (1, 0xff),
        Width::Half => (2, 0xffff),
        Width::Word => (4, u32::MAX),
    };
    if !offset.is_multiple_of(alignment) {
        return Err(AccessError::Unaligned);
    }
    Ok(mask)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExtiParams {
    /// F4 EXTI v1 uses false (archived F429 board probes D5/D6), not U5 semantics.
    pub latch_masked_edges: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exti {
    params: ExtiParams,
    selectors: Option<[u32; 4]>,
    falling: u32,
    imr: u32,
    emr: u32,
    rtsr: u32,
    ftsr: u32,
    swier: u32,
    pending: u32,
}

impl Exti {
    pub(crate) fn v2() -> Self {
        Self {
            selectors: Some([0; 4]),
            ..Self::new(ExtiParams {
                latch_masked_edges: true,
            })
        }
    }
    pub(crate) fn port_count(&self) -> u8 {
        if self.selectors.is_some() {
            16
        } else {
            7
        }
    }
    pub(crate) fn selected_port(&self, line: u8) -> Option<u8> {
        self.selectors
            .map(|s| (s[usize::from(line / 4)] >> (8 * (line % 4))) as u8)
    }
    pub(crate) fn monitors_line(&self, line: u8) -> bool {
        self.imr & (self.rtsr | self.ftsr) & (1 << line) != 0
    }
    pub(crate) fn observes_line(&self, line: u8) -> bool {
        (self.imr | self.emr | self.rtsr | self.ftsr) & (1 << line) != 0
    }
    pub fn new(params: ExtiParams) -> Self {
        Self {
            params,
            selectors: None,
            falling: 0,
            imr: 0,
            emr: 0,
            rtsr: 0,
            ftsr: 0,
            swier: 0,
            pending: 0,
        }
    }
    pub fn edge(&mut self, line: u8, old: Level, new: Level) {
        // Stored upper trigger bits do not add non-GPIO edge inputs.
        if line >= 16 {
            return;
        }
        let bit = 1 << line;
        let enabled = match (old.as_bool(), new.as_bool()) {
            (Some(false), Some(true)) => self.rtsr,
            (Some(true), Some(false)) => self.ftsr,
            _ => 0,
        };
        if self.params.latch_masked_edges || self.imr & bit != 0 {
            if self.selectors.is_some() && new == Level::Low {
                self.falling |= enabled & bit;
            } else {
                self.pending |= enabled & bit;
            }
        }
    }
    pub fn irq_level(&self, group: u8) -> bool {
        if self.selectors.is_some() {
            return group < 16 && (self.pending | self.falling) & self.imr & (1 << group) != 0;
        }
        let mask = match group {
            0..=4 => 1 << group,
            5 => 0x03e0,
            6 => 0xfc00,
            _ => 0,
        };
        self.pending & self.imr & mask != 0
    }
}

impl MmioDevice for Exti {
    fn access_limitation(
        &self,
        offset: u32,
        value: Option<u32>,
        access: Access,
    ) -> Option<AccessLimitation> {
        let mask = lane_mask(offset, access).ok()?;
        let shift = 8 * (offset & 3);
        let value = value.map(|v| (v & mask) << shift);
        if value == Some(0) {
            return None;
        }
        let (stored, unmodeled) = match offset & !3 {
            o if self.selectors.is_some() => {
                return match o {
                    0 | 4 | 12 | 16 | 0x60..=0x6c | 0x80 => None,
                    0x84 => Some(AccessLimitation::RegisterStoredOnly),
                    _ => Some(AccessLimitation::RegisterNotModeled),
                }
            }
            IMR => (self.imr, 0xffff_0000),
            EMR => (self.emr, u32::MAX),
            RTSR => (self.rtsr, 0xffff_0000),
            FTSR => (self.ftsr, 0xffff_0000),
            SWIER => (self.swier, 0x7f_0000),
            PR => (self.pending, 0x7f_0000),
            _ => return Some(AccessLimitation::RegisterNotModeled),
        };
        let bits = value.unwrap_or(stored & (mask << shift)) & unmodeled;
        (bits != 0).then_some(AccessLimitation::BitsNotModeled { bits })
    }
    fn digital_effect_phase(&self) -> DigitalEffectPhase {
        DigitalEffectPhase::CpuRetirement
    }
    fn read(&mut self, offset: u32, access: Access) -> Result<u32, AccessError> {
        self.peek(offset, access)
    }
    fn peek(&self, offset: u32, access: Access) -> Result<u32, AccessError> {
        let mask = lane_mask(offset, access)?;
        let value = match offset & !3 {
            o if self.selectors.is_some() => match o {
                0 => self.rtsr,
                4 => self.ftsr,
                12 => self.pending,
                16 => self.falling,
                0x60..=0x6c => self.selectors.unwrap()[((o - 0x60) / 4) as usize],
                0x80 => self.imr,
                0x84 => self.emr,
                _ => 0,
            },
            IMR => self.imr,
            EMR => self.emr,
            RTSR => self.rtsr,
            FTSR => self.ftsr,
            SWIER => self.swier,
            PR => self.pending,
            _ => 0,
        };
        Ok((value >> (8 * (offset & 3))) & mask)
    }
    fn write(&mut self, offset: u32, value: u32, access: Access) -> Result<Effects, AccessError> {
        let mask = lane_mask(offset, access)?;
        let value = (value & mask) << (8 * (offset & 3));
        let offset = offset & !3;
        // One shifted write, no read/RMW of PR or SWIER.
        if let Some(selectors) = &mut self.selectors {
            match offset {
                0 => self.rtsr = value,
                4 => self.ftsr = value,
                12 => self.pending &= !value,
                16 => self.falling &= !value,
                0x60..=0x6c => selectors[((offset - 0x60) / 4) as usize] = value,
                0x80 => self.imr = value,
                0x84 => self.emr = value,
                _ => {}
            }
            return Ok(Effects::default());
        }
        match offset {
            IMR => self.imr = value,
            EMR => self.emr = value,
            RTSR => self.rtsr = value,
            FTSR => self.ftsr = value,
            SWIER => {
                // Only a software 0->1 requests an interrupt, and IMR gates it at write time.
                // Keep the request readable until PR W1C, even if the write was masked (D6).
                self.pending |= value & !self.swier & self.imr & 0xffff;
                self.swier |= value & 0x7f_ffff;
            }
            PR => {
                self.pending &= !value;
                self.swier &= !value;
            }
            _ => {}
        }
        Ok(Effects::default())
    }
}
impl Resettable for Exti {
    fn reset(&mut self, _position: u64) {
        *self = if self.selectors.is_some() {
            Self::v2()
        } else {
            Self::new(self.params)
        };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SyscfgParams {
    pub valid_ports: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Syscfg {
    params: SyscfgParams,
    exticr: [u32; 4],
    stored: BTreeMap<u32, u32>,
}
impl Syscfg {
    pub fn new(params: SyscfgParams) -> Self {
        Self {
            params,
            exticr: [0; 4],
            stored: BTreeMap::new(),
        }
    }
    /// The caller supplies a validated GPIO line in 0..16.
    pub fn selected_port(&self, line: u8) -> u8 {
        ((self.exticr[usize::from(line / 4)] >> ((line % 4) * 4)) & 0xf) as u8
    }
}
impl MmioDevice for Syscfg {
    fn access_limitation(
        &self,
        offset: u32,
        value: Option<u32>,
        access: Access,
    ) -> Option<AccessLimitation> {
        let mask = lane_mask(offset, access).ok()?;
        let shift = 8 * (offset & 3);
        let value = value.map(|v| (v & mask) << shift);
        if value == Some(0) {
            return None;
        }
        match offset & !3 {
            EXTICR1 | EXTICR2 | EXTICR3 | EXTICR4 => {
                let value = value.unwrap_or(self.exticr[((offset - EXTICR1) / 4) as usize]);
                let fields = (0..4).fold(0, |fields, field| {
                    let port = (value >> (field * 4)) & 0xf;
                    if (mask << shift) & (0xf << (field * 4)) != 0
                        && self.params.valid_ports & (1 << port) == 0
                    {
                        fields | (1 << field)
                    } else {
                        fields
                    }
                });
                (fields != 0).then_some(AccessLimitation::UnavailablePort { fields })
            }
            4 if value
                .unwrap_or_else(|| self.stored.get(&4).copied().unwrap_or(0) & (mask << shift))
                & !(1 << 23)
                == 0 =>
            {
                None
            }
            _ => Some(AccessLimitation::RegisterStoredOnly),
        }
    }
    fn digital_effect_phase(&self) -> DigitalEffectPhase {
        DigitalEffectPhase::CpuRetirement
    }
    fn read(&mut self, offset: u32, access: Access) -> Result<u32, AccessError> {
        self.peek(offset, access)
    }
    fn peek(&self, offset: u32, access: Access) -> Result<u32, AccessError> {
        let mask = lane_mask(offset, access)?;
        let value = match offset & !3 {
            EXTICR1 | EXTICR2 | EXTICR3 | EXTICR4 => self.exticr[((offset - EXTICR1) / 4) as usize],
            _ => *self.stored.get(&(offset & !3)).unwrap_or(&0),
        };
        Ok((value >> (8 * (offset & 3))) & mask)
    }
    fn write(&mut self, offset: u32, value: u32, access: Access) -> Result<Effects, AccessError> {
        let mask = lane_mask(offset, access)?;
        let value = (value & mask) << (8 * (offset & 3));
        let offset = offset & !3;
        match offset {
            EXTICR1 | EXTICR2 | EXTICR3 | EXTICR4 => {
                // Legacy stores every port nibble. An absent port has no matching
                // pin in the Fabric, hence no input; this does not add topology.
                self.exticr[((offset - EXTICR1) / 4) as usize] = value & 0xffff;
            }
            _ => {
                // No remap, compensation, Ethernet, or other hardware behaviour.
                if value == 0 {
                    self.stored.remove(&offset);
                } else {
                    self.stored.insert(offset, value);
                }
            }
        }
        Ok(Effects::default())
    }
}
impl Resettable for Syscfg {
    fn reset(&mut self, _position: u64) {
        *self = Self::new(self.params);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn word() -> Access {
        Access {
            position: 31,
            width: Width::Word,
        }
    }
    fn fresh() -> Exti {
        Exti::new(ExtiParams {
            latch_masked_edges: false,
        })
    }
    fn put(device: &mut impl MmioDevice, offset: u32, value: u32) {
        assert_eq!(device.write(offset, value, word()), Ok(Effects::default()));
    }

    #[test]
    fn syscfg_exticr_selects_every_line_and_reset_restores_port_a() {
        let mut syscfg = Syscfg::new(SyscfgParams {
            valid_ports: 0xffff,
        });
        let reset = syscfg.clone();
        for line in 0..16 {
            assert_eq!(syscfg.selected_port(line), 0);
        }
        for (offset, value) in [
            (EXTICR1, 0x3210),
            (EXTICR2, 0x7654),
            (EXTICR3, 0xba98),
            (EXTICR4, 0xfedc),
        ] {
            put(&mut syscfg, offset, value);
            let snapshot = syscfg.clone();
            for _ in 0..2 {
                assert_eq!(syscfg.peek(offset, word()), Ok(value));
                assert_eq!(syscfg.read(offset, word()), Ok(value));
            }
            assert_eq!(syscfg, snapshot);
        }
        for line in 0..16 {
            assert_eq!(syscfg.selected_port(line), line);
        }
        syscfg.reset(999);
        assert_eq!(syscfg, reset);
        for offset in [EXTICR1, EXTICR2, EXTICR3, EXTICR4] {
            assert_eq!(syscfg.read(offset, word()), Ok(0));
        }
        for line in 0..16 {
            assert_eq!(syscfg.selected_port(line), 0);
        }
    }

    #[test]
    fn syscfg_stores_unavailable_ports_without_inventing_topology() {
        let mut syscfg = Syscfg::new(SyscfgParams { valid_ports: 3 });
        for offset in [EXTICR1, EXTICR2, EXTICR3, EXTICR4] {
            for field in 0..4 {
                for port in 0..16 {
                    let value = 0xffff_0000 | (port << (field * 4));
                    put(&mut syscfg, offset, value);
                    assert_eq!(syscfg.peek(offset, word()), Ok(value & 0xffff));
                    assert_eq!(
                        syscfg.selected_port((offset - EXTICR1 + field) as u8),
                        port as u8
                    );
                    assert_eq!(
                        syscfg.access_limitation(offset, Some(value), word()),
                        (port >= 2)
                            .then_some(AccessLimitation::UnavailablePort { fields: 1 << field })
                    );
                    let snapshot = syscfg.clone();
                    syscfg.access_limitation(offset, None, word());
                    assert_eq!(syscfg, snapshot);
                }
            }
        }
        let mut no_ports = Syscfg::new(SyscfgParams { valid_ports: 0 });
        put(&mut no_ports, EXTICR1, 0);
        assert_eq!(no_ports.access_limitation(EXTICR1, Some(0), word()), None);
        assert_eq!(
            no_ports.access_limitation(EXTICR1, None, word()),
            Some(AccessLimitation::UnavailablePort { fields: 15 })
        );
    }

    #[test]
    fn syscfg_legal_lanes_select_ports_and_mask_reserved_upper_bits() {
        for offset in [EXTICR1, EXTICR2, EXTICR3, EXTICR4] {
            for (width, lane, value, expected) in [
                (Width::Byte, 0, 0xffff_0010, 0x10),
                (Width::Byte, 1, 0xffff_0010, 0x1000),
                (Width::Byte, 2, 0xffff, 0),
                (Width::Byte, 3, 0xffff, 0),
                (Width::Half, 0, 0xffff_1010, 0x1010),
                (Width::Half, 2, 0xffff, 0),
                (Width::Word, 0, 0xffff_1010, 0x1010),
            ] {
                let mut syscfg = Syscfg::new(SyscfgParams { valid_ports: 3 });
                put(&mut syscfg, offset, 0x1111);
                let access = Access { width, ..word() };
                assert_eq!(
                    syscfg.write(offset + lane, value, access),
                    Ok(Effects::default())
                );
                assert_eq!(syscfg.peek(offset, word()), Ok(expected));
                for field in 0..4 {
                    assert_eq!(
                        syscfg.selected_port(((offset - EXTICR1) + field) as u8),
                        ((expected >> (field * 4)) & 0xf) as u8
                    );
                }
                let snapshot = syscfg.clone();
                assert_eq!(
                    syscfg.read(offset + lane, access),
                    Ok(expected >> (8 * lane))
                );
                assert_eq!(
                    syscfg.peek(offset + lane, access),
                    syscfg.read(offset + lane, access)
                );
                assert_eq!(syscfg, snapshot);
                // An absent port is retained as a disconnected selection, not a fault.
                let byte = Access {
                    width: Width::Byte,
                    ..word()
                };
                assert_eq!(syscfg.write(offset + 1, 0x12, byte), Ok(Effects::default()));
                assert_eq!(syscfg.peek(offset, word()), Ok(0x1200));
                assert_eq!(
                    syscfg.access_limitation(offset + 1, Some(0x12), byte),
                    Some(AccessLimitation::UnavailablePort { fields: 4 })
                );
                let snapshot = syscfg.clone();
                assert_eq!(
                    syscfg.write(
                        offset + 1,
                        0,
                        Access {
                            width: Width::Half,
                            ..word()
                        }
                    ),
                    Err(AccessError::Unaligned)
                );
                assert_eq!(syscfg, snapshot);
                assert_eq!(
                    syscfg.digital_effect_phase(),
                    DigitalEffectPhase::CpuRetirement
                );
            }
        }
        let mut syscfg = Syscfg::new(SyscfgParams { valid_ports: 3 });
        for offset in [0, 4, 0x20] {
            for (width, lane) in [
                (Width::Byte, 0),
                (Width::Byte, 1),
                (Width::Byte, 2),
                (Width::Byte, 3),
                (Width::Half, 0),
                (Width::Half, 2),
            ] {
                let access = Access { width, ..word() };
                assert_eq!(
                    syscfg.write(offset + lane, 0, access),
                    Ok(Effects::default())
                );
                assert_eq!(
                    syscfg.write(offset + lane, 1, access),
                    Ok(Effects::default())
                );
                let snapshot = syscfg.clone();
                assert_eq!(syscfg.read(offset + lane, access), Ok(1));
                assert_eq!(syscfg.peek(offset + lane, access), Ok(1));
                assert_eq!(syscfg.peek(offset, word()), Ok(1 << (8 * lane)));
                assert_eq!(syscfg, snapshot);
            }
        }
    }

    #[test]
    fn syscfg_non_exti_registers_store_without_changing_selection() {
        let mut syscfg = Syscfg::new(SyscfgParams { valid_ports: 3 });
        put(&mut syscfg, EXTICR1, 0x1111);
        for offset in [0x00, 0x04, 0x18, 0x20, 0x3fc] {
            assert_eq!(syscfg.peek(offset, word()), Ok(0));
            for value in [1, 1 << 31, u32::MAX, 0] {
                put(&mut syscfg, offset, value);
                assert_eq!(syscfg.read(offset, word()), Ok(value));
                assert_eq!(syscfg.peek(offset, word()), Ok(value));
                assert_eq!(syscfg.peek(EXTICR1, word()), Ok(0x1111));
                assert_eq!(
                    syscfg.access_limitation(offset, Some(value), word()),
                    (value != 0).then_some(AccessLimitation::RegisterStoredOnly)
                );
            }
        }
        syscfg.reset(999);
        assert_eq!(syscfg, Syscfg::new(SyscfgParams { valid_ports: 3 }));
    }

    #[test]
    fn syscfg_rejects_misalignment_but_stores_unknown_registers() {
        let mut syscfg = Syscfg::new(SyscfgParams { valid_ports: 3 });
        put(&mut syscfg, EXTICR4, 0x1010);
        let snapshot = syscfg.clone();
        for offset in [0x00, 0x04, EXTICR1, EXTICR2, EXTICR3, EXTICR4, 0x20] {
            for lane in 1..4 {
                assert_eq!(
                    syscfg.read(offset + lane, word()),
                    Err(AccessError::Unaligned)
                );
                assert_eq!(
                    syscfg.peek(offset + lane, word()),
                    Err(AccessError::Unaligned)
                );
                assert_eq!(
                    syscfg.write(offset + lane, u32::MAX, word()),
                    Err(AccessError::Unaligned)
                );
                assert_eq!(syscfg, snapshot);
            }
        }
        for offset in [0x18, 0x1c, 0x24, 0x3fc, 0xffff_fffc] {
            assert_eq!(syscfg.read(offset, word()), Ok(0));
            for value in [u32::MAX, 0] {
                put(&mut syscfg, offset, value);
                let stored = syscfg.clone();
                assert_eq!(syscfg.peek(offset, word()), Ok(value));
                assert_eq!(syscfg.read(offset, word()), Ok(value));
                assert_eq!(syscfg, stored);
                assert_eq!(syscfg.peek(EXTICR4, word()), snapshot.peek(EXTICR4, word()));
            }
        }
    }

    #[test]
    fn exti_rejects_misalignment_but_ignores_unknown_registers() {
        let mut exti = fresh();
        put(&mut exti, IMR, 0xffff);
        put(&mut exti, SWIER, 0x8001);
        let snapshot = exti.clone();
        for offset in [IMR, EMR, RTSR, FTSR, SWIER, PR] {
            for lane in 1..4 {
                assert_eq!(
                    exti.read(offset + lane, word()),
                    Err(AccessError::Unaligned)
                );
                assert_eq!(
                    exti.peek(offset + lane, word()),
                    Err(AccessError::Unaligned)
                );
                assert_eq!(
                    exti.write(offset + lane, u32::MAX, word()),
                    Err(AccessError::Unaligned)
                );
                assert_eq!(exti, snapshot);
            }
        }
        for offset in [0x18, 0x1c, 0x20, 0x3fc, 0xffff_fffc] {
            assert_eq!(exti.read(offset, word()), Ok(0));
            assert_eq!(exti.peek(offset, word()), Ok(0));
            for value in [0, u32::MAX] {
                put(&mut exti, offset, value);
                assert_eq!(
                    exti.access_limitation(offset, Some(value), word()),
                    (value != 0).then_some(AccessLimitation::RegisterNotModeled)
                );
                assert_eq!(exti, snapshot);
            }
        }
    }

    #[test]
    fn exti_legal_lanes_preserve_readback_and_single_access_w1c_semantics() {
        for offset in [IMR, RTSR, FTSR] {
            for (width, lane, value, expected) in [
                (Width::Byte, 0, 0xffff_0081, 0x81),
                (Width::Byte, 1, 0xffff_0081, 0x8100),
                (Width::Half, 0, 0xffff_a55a, 0xa55a),
                (Width::Half, 2, 0, 0),
                (Width::Byte, 2, 0, 0),
                (Width::Byte, 3, 0, 0),
                (Width::Word, 0, 0xa55a, 0xa55a),
            ] {
                let mut exti = fresh();
                put(&mut exti, offset, 0xffff);
                let access = Access { width, ..word() };
                assert_eq!(
                    exti.write(offset + lane, value, access),
                    Ok(Effects::default())
                );
                assert_eq!(exti.peek(offset, word()), Ok(expected));
                assert_eq!(exti.read(offset + lane, access), Ok(expected >> (8 * lane)));
                let snapshot = exti.clone();
                assert_eq!(
                    exti.peek(offset + lane, access),
                    exti.read(offset + lane, access)
                );
                assert_eq!(exti, snapshot);
            }
        }
        let mut exti = fresh();
        put(&mut exti, IMR, 0xffff);
        let byte = Access {
            width: Width::Byte,
            ..word()
        };
        assert_eq!(exti.write(SWIER, 1, byte), Ok(Effects::default()));
        assert_eq!(exti.write(SWIER + 1, 1, byte), Ok(Effects::default()));
        assert_eq!(exti.peek(PR, word()), Ok(0x101));
        assert!(exti.irq_level(0) && exti.irq_level(5));
        let snapshot = exti.clone();
        for offset in [PR, SWIER] {
            assert_eq!(exti.read(offset + 1, byte), Ok(1));
            assert_eq!(exti.peek(offset + 1, byte), Ok(1));
        }
        assert_eq!(exti, snapshot);
        assert_eq!(exti.write(PR, 1, byte), Ok(Effects::default()));
        assert_eq!(
            exti.peek(PR, word()),
            Ok(0x100),
            "W1C must not read/merge the other lane"
        );
        assert_eq!(exti.peek(SWIER, word()), Ok(0x100));
        assert!(!exti.irq_level(0) && exti.irq_level(5));
        assert_eq!(exti.write(PR + 1, 1, byte), Ok(Effects::default()));
        assert_eq!(exti.peek(PR, word()), Ok(0));
        assert_eq!(exti.peek(SWIER, word()), Ok(0));
        // A masked software request is readable but must not replay when unmasked.
        put(&mut exti, IMR, 0);
        assert_eq!(exti.write(SWIER + 1, 1, byte), Ok(Effects::default()));
        put(&mut exti, IMR, 0xffff);
        assert_eq!(exti.write(SWIER + 1, 1, byte), Ok(Effects::default()));
        assert_eq!(exti.peek(PR, word()), Ok(0));
        for offset in [IMR, RTSR, FTSR, SWIER, PR, EMR] {
            assert_eq!(exti.write(offset + 2, 1, byte), Ok(Effects::default()));
            assert_eq!(exti.peek(offset + 2, byte), Ok(u32::from(offset != PR)));
            assert_eq!(exti.peek(PR, word()), Ok(0));
            let snapshot = exti.clone();
            assert_eq!(
                exti.write(
                    offset + 1,
                    0,
                    Access {
                        width: Width::Half,
                        ..word()
                    }
                ),
                Err(AccessError::Unaligned)
            );
            assert_eq!(exti, snapshot);
        }
        assert_eq!(
            exti.digital_effect_phase(),
            DigitalEffectPhase::CpuRetirement
        );
    }

    #[test]
    fn exti_non_gpio_bits_keep_legacy_readback_without_pending_or_irq() {
        for offset in [IMR, RTSR, FTSR, SWIER, PR] {
            for bit in 16..32 {
                let mut exti = fresh();
                put(&mut exti, IMR, u32::MAX);
                let value = 1 << bit;
                put(&mut exti, offset, value);
                let expected = match offset {
                    PR => 0,
                    SWIER => value & 0x7f_ffff,
                    _ => value,
                };
                exti.edge(bit, Level::Low, Level::High);
                assert_eq!(exti.read(offset, word()), Ok(expected));
                assert_eq!(exti.peek(PR, word()), Ok(0));
                assert!((0..7).all(|group| !exti.irq_level(group)));
                let unmodeled = value
                    & if offset == SWIER || offset == PR {
                        0x7f_0000
                    } else {
                        0xffff_0000
                    };
                assert_eq!(
                    exti.access_limitation(offset, Some(value), word()),
                    (unmodeled != 0)
                        .then_some(AccessLimitation::BitsNotModeled { bits: unmodeled })
                );
                let snapshot = exti.clone();
                put(&mut exti, offset, value);
                assert_eq!(exti, snapshot);
            }
        }
        let mut exti = fresh();
        for offset in [IMR, RTSR, FTSR, SWIER] {
            put(&mut exti, offset, u32::MAX);
        }
        assert_eq!(exti.peek(SWIER, word()), Ok(0x7f_ffff));
        assert_eq!(exti.peek(PR, word()), Ok(0xffff));
        put(&mut exti, PR, 0x7f_0000);
        assert_eq!(exti.peek(SWIER, word()), Ok(0xffff));
        assert_eq!(exti.peek(PR, word()), Ok(0xffff));
        put(&mut exti, PR, u32::MAX);
        assert_eq!(exti.peek(PR, word()), Ok(0));
        assert_eq!(exti.peek(SWIER, word()), Ok(0));
    }

    #[test]
    fn exti_emr_stores_event_enable_but_never_creates_interrupts() {
        let mut exti = fresh();
        put(&mut exti, RTSR, u32::MAX);
        put(&mut exti, FTSR, u32::MAX);
        for value in [1, 0xffff, 1 << 16, 1 << 31, u32::MAX, 0] {
            put(&mut exti, EMR, value);
            assert_eq!(exti.read(EMR, word()), Ok(value));
            assert_eq!(exti.peek(EMR, word()), Ok(value));
            assert_eq!(
                exti.access_limitation(EMR, Some(value), word()),
                (value != 0).then_some(AccessLimitation::BitsNotModeled { bits: value })
            );
            for line in 0..16 {
                exti.edge(line, Level::Low, Level::High);
            }
            assert_eq!(exti.peek(PR, word()), Ok(0));
            assert!((0..7).all(|group| !exti.irq_level(group)));
            let snapshot = exti.clone();
            exti.access_limitation(EMR, None, word());
            assert_eq!(exti, snapshot);
        }
        exti.reset(100);
        assert_eq!(exti, fresh());
    }

    #[test]
    fn software_requests_persist_until_w1c_without_masked_replay() {
        for latch_masked_edges in [false, true] {
            for line in 0..16 {
                let mut exti = Exti::new(ExtiParams { latch_masked_edges });
                let bit = 1 << line;
                put(&mut exti, SWIER, bit);
                assert_eq!(exti.read(SWIER, word()), Ok(bit));
                assert_eq!(exti.peek(PR, word()), Ok(0));
                put(&mut exti, IMR, bit);
                put(&mut exti, SWIER, bit);
                assert_eq!(exti.peek(PR, word()), Ok(0));
                put(&mut exti, SWIER, 0);
                assert_eq!(exti.peek(SWIER, word()), Ok(bit));
                put(&mut exti, PR, bit);
                assert_eq!(exti.peek(SWIER, word()), Ok(0));
                put(&mut exti, SWIER, bit);
                assert_eq!(exti.peek(PR, word()), Ok(bit));
                let snapshot = exti.clone();
                for offset in [IMR, EMR, RTSR, FTSR, SWIER, PR] {
                    assert_eq!(exti.read(offset, word()), exti.peek(offset, word()));
                }
                assert_eq!(exti, snapshot);
                put(&mut exti, PR, 0);
                assert_eq!(exti, snapshot);
                put(&mut exti, PR, bit);
                assert_eq!(exti.peek(PR, word()), Ok(0));
                assert_eq!(exti.peek(SWIER, word()), Ok(0));
                exti.reset(999);
                assert_eq!(exti, Exti::new(ExtiParams { latch_masked_edges }));
            }
        }
    }

    #[test]
    fn w1c_preserves_other_pending_sources_on_shared_irq() {
        let mut exti = fresh();
        put(&mut exti, IMR, 0xffff);
        put(&mut exti, RTSR, 0xffff);
        for line in [5, 9, 10, 15] {
            exti.edge(line, Level::Low, Level::High);
        }
        put(&mut exti, SWIER, (1 << 5) | (1 << 10));
        let pending = (1 << 5) | (1 << 9) | (1 << 10) | (1 << 15);
        assert_eq!(exti.peek(PR, word()), Ok(pending));
        assert!(exti.irq_level(5));
        assert!(exti.irq_level(6));
        put(&mut exti, PR, (1 << 5) | (1 << 10));
        assert_eq!(exti.peek(SWIER, word()), Ok(0));
        assert_eq!(exti.peek(PR, word()), Ok((1 << 9) | (1 << 15)));
        assert!(exti.irq_level(5));
        assert!(exti.irq_level(6));
        put(&mut exti, PR, 1 << 9);
        assert!(!exti.irq_level(5));
        assert!(exti.irq_level(6));
        put(&mut exti, PR, 1 << 15);
        assert!(!exti.irq_level(6));
    }

    #[test]
    fn f4_masked_edges_are_discarded_unlike_explicit_latch_policy() {
        for latch_masked_edges in [false, true] {
            for line in 0..16 {
                for (trigger, old, new) in [
                    (RTSR, Level::Low, Level::High),
                    (FTSR, Level::High, Level::Low),
                ] {
                    let mut exti = Exti::new(ExtiParams { latch_masked_edges });
                    let bit = 1 << line;
                    put(&mut exti, trigger, bit);
                    exti.edge(line, old, new);
                    let expected = if latch_masked_edges { bit } else { 0 };
                    assert_eq!(exti.peek(PR, word()), Ok(expected));
                    for group in 0..7 {
                        assert!(!exti.irq_level(group));
                    }
                    put(&mut exti, IMR, bit);
                    assert_eq!(exti.peek(PR, word()), Ok(expected));
                    if !latch_masked_edges {
                        exti.edge(line, old, new);
                        assert_eq!(exti.peek(PR, word()), Ok(bit));
                    }
                }
            }
        }
    }

    #[test]
    fn uncertain_transitions_and_disabled_polarities_do_not_create_edges() {
        let levels = [Level::Low, Level::High, Level::Floating, Level::Conflict];
        for rtsr in [0, 1] {
            for ftsr in [0, 1] {
                for old in levels {
                    for new in levels {
                        let mut exti = fresh();
                        put(&mut exti, IMR, 1);
                        put(&mut exti, RTSR, rtsr);
                        put(&mut exti, FTSR, ftsr);
                        exti.edge(0, old, new);
                        let expected = u32::from(
                            (old == Level::Low && new == Level::High && rtsr != 0)
                                || (old == Level::High && new == Level::Low && ftsr != 0),
                        );
                        assert_eq!(exti.peek(PR, word()), Ok(expected));
                    }
                }
            }
        }
    }

    #[test]
    fn enabled_edges_latch_pending_and_route_each_line_to_its_irq_group() {
        for line in 0..16 {
            for (trigger, old, new) in [
                (RTSR, Level::Low, Level::High),
                (FTSR, Level::High, Level::Low),
            ] {
                let mut exti = fresh();
                let bit = 1 << line;
                put(&mut exti, IMR, bit);
                put(&mut exti, trigger, bit);
                exti.edge(line, old, new);
                assert_eq!(exti.read(PR, word()), Ok(bit));
                let expected = if line < 5 {
                    line
                } else if line < 10 {
                    5
                } else {
                    6
                };
                for group in 0..7 {
                    assert_eq!(exti.irq_level(group), group == expected);
                }
                put(&mut exti, IMR, 0);
                assert!(!exti.irq_level(expected));
                assert_eq!(exti.peek(PR, word()), Ok(bit));
                put(&mut exti, IMR, bit);
                assert!(exti.irq_level(expected));
                exti.reset(100);
                assert_eq!(exti, fresh());
            }
        }
    }
}
