//! Writable latches. Live registers, W1C causes and the FIFO port are decoded separately.
pub(super) fn latch(off: u32) -> Option<(u32, u32)> {
    Some(match off {
        0x00 => (0x03000ff7, 0x01000000),
        0x04 => (3, 0),
        0x08 => (!0, 0),
        0x0c => (15, 0),
        0x10 | 0x18 => (0x30003, 0),
        0x14 => (!0, 0xffffff40),
        0x1c => (65535, 512),
        0x20 => (!0, 512),
        0x24 => (0x3ffff, 0),
        0x28 => (!0, 0),
        0x2c => (0xbfffffff, 0x20000000),
        0x4c => (0x77ff0fff, 0),
        0x64 => (0xffffff, 0),
        0x68 => (!0, 0),
        0x74 => (0x30000, 0),
        0x78 => (3, 1),
        0x80 => (0x83, 0),
        0x88 => (0xfffffffc, 0),
        0x90 => (0x337, 0),
        0x100 => (0xffff0007, 0),
        0x10c => (0x80000003, 0),
        0x110 => (15, 0),
        0x800 => (0x9fffff, 0x820200),
        _ => return None,
    })
}
pub(super) fn index(off: u32) -> usize {
    if off == 0x800 {
        69
    } else {
        (off / 4) as usize
    }
}
