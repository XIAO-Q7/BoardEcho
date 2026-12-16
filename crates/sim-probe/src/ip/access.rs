//! Shared checked register-lane operations for the acquisition IPs.
use crate::component::*;
pub fn bytes(w: Width) -> u32 {
    match w {
        Width::Byte => 1,
        Width::Half => 2,
        Width::Word => 4,
    }
}
pub fn mask(w: Width) -> u32 {
    match w {
        Width::Byte => 255,
        Width::Half => 65535,
        Width::Word => u32::MAX,
    }
}
pub fn check(o: u32, a: Access, size: u32) -> Result<(), AccessError> {
    if !o.is_multiple_of(bytes(a.width)) {
        return Err(AccessError::Unaligned);
    }
    if o.checked_add(bytes(a.width)).is_none_or(|e| e > size) {
        return Err(AccessError::UnknownRegister(o));
    }
    Ok(())
}
pub fn extract(v: u32, o: u32, w: Width) -> u32 {
    (v >> ((o & 3) * 8)) & mask(w)
}
pub fn payload(v: u32, o: u32, w: Width) -> u32 {
    (v & mask(w)) << ((o & 3) * 8)
}

/// STM32 crypto DATATYPE transformation on one FIFO word.
pub(super) fn datatype(word: u32, kind: u32) -> u32 {
    match kind & 3 {
        0 => word,
        1 => word.rotate_left(16),
        2 => word.swap_bytes(),
        _ => word.reverse_bits(),
    }
}
