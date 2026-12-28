//! Expansion-board NOR. Transport has already shifted the opcode, address and
//! data. No controller register semantics here, no ROM copied into firmware.
use super::{PinDef, PinDirection};
use std::{borrow::Cow, rc::Rc};
const fn pin(name: &'static str, direction: PinDirection) -> PinDef {
    PinDef {
        name: Cow::Borrowed(name),
        direction,
    }
}
pub const PINS: &[PinDef] = &[
    pin("CLK", PinDirection::Input),
    pin("NCS", PinDirection::Input),
    pin("IO0", PinDirection::Bidirectional),
    pin("IO1", PinDirection::Bidirectional),
    pin("IO2", PinDirection::Bidirectional),
    pin("IO3", PinDirection::Bidirectional),
];
#[derive(Clone, Debug, PartialEq)]
struct Write {
    at: u64,
    addr: usize,
    bytes: Vec<u8>,
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Nor {
    data: Rc<Vec<u8>>,
    wel: bool,
    write: Option<Write>,
}
impl Default for Nor {
    fn default() -> Self {
        Self {
            data: Rc::new(vec![255; 1 << 20]),
            wel: false,
            write: None,
        }
    }
}
impl Nor {
    pub fn due(&self) -> Option<u64> {
        self.write.as_ref().map(|p| p.at)
    }
    pub fn clock(&mut self, t: u64, old: u64, new: u64) {
        if let Some(p) = &mut self.write {
            let dt = (u128::from(p.at.saturating_sub(t)) * u128::from(new))
                .div_ceil(u128::from(old.max(1)));
            p.at = t.saturating_add(dt.min(u64::MAX as u128) as u64);
        }
    }
    pub fn commit(&mut self, t: u64) {
        if self.due().is_some_and(|at| at <= t) {
            let p = self.write.take().unwrap();
            let data = Rc::make_mut(&mut self.data);
            if p.bytes.is_empty() {
                let a = p.addr & !4095;
                data[a..a + 4096].fill(255);
            } else {
                for (i, v) in p.bytes.into_iter().enumerate() {
                    data[(p.addr & !255) | ((p.addr + i) & 255)] &= v;
                }
            }
        }
    }
    pub fn status(&self) -> u8 {
        u8::from(self.write.is_some()) | (u8::from(self.wel) << 1)
    }
    pub fn image(&self) -> Option<Rc<Vec<u8>>> {
        self.write.is_none().then(|| self.data.clone())
    }
}
impl crate::ip::octospi::SerialMemory for Nor {
    fn byte(&self, op: u8, addr: u32, i: u32) -> u8 {
        match op {
            5 => self.status(),
            _ if self.write.is_some() => 255,
            0x9f => [0xef, 0x40, 0x14].get(i as usize).copied().unwrap_or(255),
            0x03 | 0x0b | 0x6b => self.data[addr.wrapping_add(i) as usize & (self.data.len() - 1)],
            _ => 255,
        }
    }
    fn command(&mut self, op: u8, addr: u32, bytes: Vec<u8>, now: u64, hz: u64) {
        if self.write.is_some() {
            return;
        }
        match op {
            6 => self.wel = true,
            4 => self.wel = false,
            2 | 0x20 if self.wel && (op == 2) == !bytes.is_empty() => {
                let us = if op == 2 { 80 } else { 2000 };
                let dt = hz.saturating_mul(us).div_ceil(1_000_000).max(1);
                if let Some(at) = now.checked_add(dt) {
                    self.write = Some(Write {
                        at,
                        addr: addr as usize & (self.data.len() - 1),
                        bytes,
                    });
                    self.wel = false;
                }
            }
            _ => {}
        }
    }
}
#[cfg(test)]
use crate::ip::octospi::SerialMemory;
#[test]
fn nor_requires_wel_and_elapsed_time() {
    let mut n = Nor::default();
    n.command(2, 255, vec![42], 0, 1_000_000);
    assert_eq!(n.byte(3, 255, 0), 255);
    n.command(6, 0, vec![], 0, 1_000_000);
    n.command(2, 255, vec![42, 3], 0, 1_000_000);
    n.commit(79);
    assert_eq!(n.status(), 1);
    assert!(n.image().is_none());
    n.commit(80);
    assert_eq!(n.byte(3, 255, 0), 42);
    assert_eq!(n.byte(3, 0, 0), 3);
    n.command(6, 0, vec![], 81, 1_000_000);
    n.command(2, 255, vec![1], 81, 1_000_000);
    n.commit(161);
    assert_eq!(n.byte(3, 255, 0), 0);
}
