//! Clause-22 management frame generator, one MDC half-cycle per deadline.
use crate::fabric::digital::Drive;
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EthSignal {
    Mdc,
    Mdio,
    RefClk,
    CrsDv,
    Rxd0,
    Rxd1,
    TxEn,
    Txd0,
    Txd1,
}
impl EthSignal {
    pub const RMII: [(Self, &'static str); 7] = [
        (Self::RefClk, "REF_CLK"),
        (Self::CrsDv, "CRS_DV"),
        (Self::Rxd0, "RXD0"),
        (Self::Rxd1, "RXD1"),
        (Self::TxEn, "TX_EN"),
        (Self::Txd0, "TXD0"),
        (Self::Txd1, "TXD1"),
    ];
}
#[derive(Clone, Debug)]
pub(super) struct Smi {
    bits: Vec<Option<bool>>,
    cycle: usize,
    high: bool,
    half: u64,
    pub due: Option<u64>,
    read: bool,
    data: u16,
}
impl Smi {
    pub fn new(control: u32, value: u16, now: u64) -> Self {
        let half = match (control >> 2) & 7 {
            0 => 21,
            1 => 31,
            2 => 8,
            3 => 13,
            _ => 51,
        };
        Self::with_divider(control, value, now, half * 2)
    }
    pub(super) fn with_divider(control: u32, value: u16, now: u64, divider: u64) -> Self {
        let half = divider / 2;
        let mut bits = vec![Some(true); 32];
        let mut push = |value: u32, count: u32| {
            for i in (0..count).rev() {
                bits.push(Some(value & (1 << i) != 0));
            }
        };
        let read = control & 2 == 0;
        push(1, 2);
        push(if read { 2 } else { 1 }, 2);
        push((control >> 11) & 31, 5);
        push((control >> 6) & 31, 5);
        if read {
            bits.extend([None; 18]);
        } else {
            push(2, 2);
            push(u32::from(value), 16);
        }
        Self {
            bits,
            cycle: 0,
            high: false,
            half,
            due: now.checked_add(half),
            read,
            data: 0,
        }
    }
    pub fn drive(&self, signal: EthSignal) -> Drive {
        let value = match signal {
            EthSignal::Mdc => Some(self.high),
            EthSignal::Mdio => self.bits.get(self.cycle).copied().flatten(),
            _ => None,
        };
        match value {
            Some(true) => Drive::High,
            Some(false) => Drive::Low,
            None => Drive::HighZ,
        }
    }
    pub fn resume(&mut self, now: u64) {
        self.due = now
            .checked_add(self.half)
            .map(|t| self.due.unwrap_or(t).max(t));
    }
    pub fn sampling(&self) -> bool {
        !self.high && self.read && (48..64).contains(&self.cycle)
    }
    pub fn step(&mut self, now: u64, input: Option<bool>) -> Option<Option<u16>> {
        if !self.high {
            self.high = true;
            if self.read && (48..64).contains(&self.cycle) {
                self.data = (self.data << 1) | u16::from(input.unwrap_or(true));
            }
        } else {
            self.high = false;
            self.cycle += 1;
            if self.cycle == 64 {
                self.due = None;
                return Some(self.read.then_some(self.data));
            }
        }
        self.due = now.checked_add(self.half);
        None
    }
}
