//! Bounded normal-descriptor walkers for the Ethernet MAC. A plan contains one
//! memory access; commit never reads or writes memory behind the bus's back.
//! TX gather rules follow legacy eth_f4.rs run_tx at
//! 4981cbc20f16e58e5753b6049dd592da37f1f3dc. Last OWN belongs to wire completion.
pub use super::eth_rx_dma::{RxDma, RxOutcome};
use super::gpdma::DmaOperation;
const OWN: u32 = 1 << 31;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TxFrame {
    pub descriptor: u32,
    pub next: u32,
    pub buffer: u32,
    pub first_control: u32,
    pub last_control: u32,
    pub bytes: Vec<u8>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TxOutcome {
    Frame(TxFrame),
    Suspended { descriptor: u32 },
    BusError { address: u32 },
    DescriptorLimit { next: u32 },
}
#[derive(Clone, Copy, Debug)]
enum TxPhase {
    Header(usize),
    Buffer { index: u8, offset: u32 },
    Close,
    Done,
}
#[derive(Clone, Debug)]
pub struct TxDma {
    descriptor: u32,
    ring_start: u32,
    layout: Option<u32>,
    header: [u32; 4],
    phase: TxPhase,
    first_control: u32,
    bytes: Vec<u8>,
    visited: usize,
    outcome: Option<TxOutcome>,
    /// Legacy ignores descriptor words 1..3 read faults and intermediate
    /// writeback faults. Retain that policy, but expose the actual bus failures.
    pub ignored_bus_faults: Vec<u32>,
}
impl TxDma {
    pub fn new(descriptor: u32, ring_start: u32) -> Self {
        Self {
            descriptor,
            ring_start,
            layout: None,
            header: [0; 4],
            phase: TxPhase::Header(0),
            first_control: 0,
            bytes: Vec::new(),
            visited: 0,
            outcome: None,
            ignored_bus_faults: Vec::new(),
        }
    }
    pub fn with_layout(mut self, bmr: u32) -> Self {
        let format = bmr & 0xfc;
        self.layout = (format != 0).then_some(format);
        self
    }
    pub fn outcome(&self) -> Option<&TxOutcome> {
        self.outcome.as_ref()
    }
    fn finish(&mut self, outcome: TxOutcome) {
        self.phase = TxPhase::Done;
        self.outcome = Some(outcome);
    }
    fn buffer(&self, index: u8) -> (u32, u32) {
        if index == 0 {
            (self.header[2], self.header[1] & 0x1fff)
        } else {
            (
                self.header[3],
                if self.header[0] & (1 << 20) == 0 {
                    (self.header[1] >> 16) & 0x1fff
                } else {
                    0
                },
            )
        }
    }
    fn next_descriptor(&self) -> u32 {
        if self.header[0] & (1 << 21) != 0 {
            self.ring_start
        } else if self.header[0] & (1 << 20) != 0 {
            self.header[3]
        } else {
            self.descriptor
                .wrapping_add(super::eth_dma::descriptor_stride(self.layout.unwrap_or(0)))
        }
    }
    fn select_buffer(&mut self, first: u8) {
        for index in first..2 {
            if self.buffer(index).1 != 0 {
                self.phase = TxPhase::Buffer { index, offset: 0 };
                return;
            }
        }
        if self.header[0] & (1 << 29) != 0 {
            let bytes = std::mem::take(&mut self.bytes);
            self.finish(TxOutcome::Frame(TxFrame {
                descriptor: self.descriptor,
                next: self.next_descriptor(),
                buffer: self.header[2],
                first_control: self.first_control,
                last_control: self.header[0],
                bytes,
            }));
        } else {
            self.phase = TxPhase::Close;
        }
    }
    /// Pure, repeatable peek at the next operation. Bus addresses are 32-bit.
    pub fn plan(&self) -> Option<DmaOperation> {
        Some(match self.phase {
            TxPhase::Header(n) => DmaOperation::Read {
                address: self.descriptor.wrapping_add(n as u32 * 4),
                width: 4,
            },
            TxPhase::Buffer { index, offset } => DmaOperation::Read {
                address: self.buffer(index).0.wrapping_add(offset),
                width: 1,
            },
            TxPhase::Close => DmaOperation::Write {
                address: self.descriptor,
                width: 4,
                value: self.header[0] & !OWN & 0xfff00000,
            },
            TxPhase::Done => return None,
        })
    }
    /// Commit exactly the operation returned by plan, before changing MMIO state.
    pub fn commit(&mut self, result: Result<u32, ()>) {
        let Some(op) = self.plan() else { return };
        let address = match op {
            DmaOperation::Read { address, .. } | DmaOperation::Write { address, .. } => address,
            _ => unreachable!(),
        };
        if result.is_err() {
            if matches!(self.phase, TxPhase::Header(0) | TxPhase::Buffer { .. }) {
                self.finish(TxOutcome::BusError { address });
                return;
            }
            self.ignored_bus_faults.push(address);
        }
        let value = result.unwrap_or(0);
        match self.phase {
            TxPhase::Header(0) if value & OWN == 0 => self.finish(TxOutcome::Suspended {
                descriptor: self.descriptor,
            }),
            TxPhase::Header(n) => {
                self.header[n] = value;
                if n < 3 {
                    self.phase = TxPhase::Header(n + 1);
                } else {
                    self.visited += 1;
                    if self.header[0] & (1 << 28) != 0 {
                        self.bytes.clear();
                        self.first_control = self.header[0];
                    }
                    self.select_buffer(0);
                }
            }
            TxPhase::Buffer { index, offset } => {
                self.bytes.push(value as u8);
                if offset + 1 < self.buffer(index).1 {
                    self.phase = TxPhase::Buffer {
                        index,
                        offset: offset + 1,
                    };
                } else {
                    self.select_buffer(index + 1);
                }
            }
            TxPhase::Close => {
                self.descriptor = self.next_descriptor();
                if self.visited >= 1024 {
                    self.finish(TxOutcome::DescriptorLimit {
                        next: self.descriptor,
                    });
                } else {
                    self.header = [0; 4];
                    self.phase = TxPhase::Header(0);
                }
            }
            TxPhase::Done => {}
        }
    }
}

/// DMABMR.EDFE doubles the hardware descriptor; DSL counts additional words.
/// The explicit chained pointer bypasses both, including software backup words.
pub(super) fn descriptor_stride(bmr: u32) -> u32 {
    (if bmr & (1 << 7) != 0 { 32 } else { 16 }) + ((bmr >> 2) & 31) * 4
}
