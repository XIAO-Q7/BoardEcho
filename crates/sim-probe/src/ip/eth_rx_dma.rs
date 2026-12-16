//! RX descriptor preflight and bounded writes; follows legacy eth_f4.rs run_rx.
use super::gpdma::DmaOperation;
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RxOutcome {
    Complete {
        next: u32,
        buffer: u32,
        interrupt: bool,
    },
    Suspended {
        descriptor: u32,
    },
    BusError {
        address: u32,
    },
}
#[derive(Clone, Debug)]
struct Descriptor {
    address: u32,
    control: u32,
    buffers: [(u32, usize); 2],
}
#[derive(Clone, Copy, Debug)]
enum Phase {
    Header(usize),
    Data {
        descriptor: usize,
        buffer: usize,
        offset: usize,
    },
    ExtendedStatus(usize),
    Status(usize),
    BufferAddress(usize),
    Done,
}
#[derive(Clone, Debug)]
pub struct RxDma {
    first: u32,
    cursor: u32,
    ring: u32,
    layout: Option<(u32, bool)>,
    header: [u32; 4],
    descriptors: Vec<Descriptor>,
    data: Vec<u8>,
    status: u32,
    left: usize,
    written: usize,
    next: u32,
    phase: Phase,
    outcome: Option<RxOutcome>,
    pub preflight_complete: bool,
    /// Legacy ignored these secondary reads/status writes; the MAC can report
    /// their actual failure without silently changing old descriptor policy.
    pub ignored_bus_faults: Vec<u32>,
}
impl RxDma {
    pub fn new(first: u32, ring: u32, data: Vec<u8>, status: u32) -> Result<Self, &'static str> {
        if data.is_empty() {
            return Err("RX DMA requires frame bytes including FCS");
        }
        Ok(Self {
            first,
            cursor: first,
            ring,
            layout: None,
            header: [0; 4],
            descriptors: Vec::new(),
            left: data.len(),
            data,
            status,
            written: 0,
            next: first,
            phase: Phase::Header(0),
            outcome: None,
            preflight_complete: false,
            ignored_bus_faults: Vec::new(),
        })
    }
    pub fn with_layout(mut self, bmr: u32, checksum: bool) -> Self {
        let format = bmr & 0xfc;
        self.layout = (format != 0).then_some((format, checksum));
        self
    }
    pub fn outcome(&self) -> Option<&RxOutcome> {
        self.outcome.as_ref()
    }
    fn finish(&mut self, outcome: RxOutcome) {
        self.outcome = Some(outcome);
        self.phase = Phase::Done;
    }
    fn select_data(&mut self, descriptor: usize, first_buffer: usize) {
        for buffer in first_buffer..2 {
            if self.descriptors[descriptor].buffers[buffer].1 != 0 {
                self.phase = Phase::Data {
                    descriptor,
                    buffer,
                    offset: 0,
                };
                return;
            }
        }
        self.phase = if self.layout.is_some_and(|(bmr, _)| bmr & 128 != 0)
            && descriptor + 1 == self.descriptors.len()
        {
            Phase::ExtendedStatus(descriptor)
        } else {
            Phase::Status(descriptor)
        };
    }
    fn descriptor_status(&self, i: usize) -> u32 {
        let mut s = if i == 0 { 1 << 9 } else { 0 };
        if i + 1 == self.descriptors.len() {
            s |= (1 << 8) | ((self.data.len() as u32 & 0x3fff) << 16) | self.status;
        }
        s
    }
    // RDES4 describes the received network and transport protocols. PTP
    // timestamping is not enabled by these MAC configurations.
    fn extended_status(&self) -> u32 {
        match self.data.get(12..14) {
            Some([8, 0]) => {
                let kind = match self.data.get(23) {
                    Some(17) => 1,
                    Some(6) => 2,
                    Some(1) => 3,
                    _ => 0,
                };
                let bypass = !self.layout.is_some_and(|(_, checksum)| checksum)
                    || self.status & (1 << 5) == 0
                    || kind == 0;
                0x40 | kind
                    | (u32::from(bypass) << 5)
                    | (u32::from(!bypass && self.status & 1 != 0) << 4)
                    | (u32::from(self.status & 128 != 0) << 3)
            }
            Some([0x86, 0xdd]) => 0xa0,
            _ => 0,
        }
    }
    pub fn plan(&self) -> Option<DmaOperation> {
        Some(match self.phase {
            Phase::Header(i) => DmaOperation::Read {
                address: self.cursor.wrapping_add(i as u32 * 4),
                width: 4,
            },
            Phase::Data {
                descriptor,
                buffer,
                offset,
            } => DmaOperation::Write {
                address: self.descriptors[descriptor].buffers[buffer]
                    .0
                    .wrapping_add(offset as u32),
                width: 1,
                value: u32::from(self.data[self.written]),
            },
            Phase::ExtendedStatus(i) => DmaOperation::Write {
                address: self.descriptors[i].address.wrapping_add(16),
                width: 4,
                value: self.extended_status(),
            },
            Phase::Status(i) => DmaOperation::Write {
                address: self.descriptors[i].address,
                width: 4,
                value: self.descriptor_status(i),
            },
            Phase::BufferAddress(i) => DmaOperation::Read {
                address: self.descriptors[i].address.wrapping_add(8),
                width: 4,
            },
            Phase::Done => return None,
        })
    }
    pub fn commit(&mut self, result: Result<u32, ()>) {
        let Some(op) = self.plan() else { return };
        let address = match op {
            DmaOperation::Read { address, .. } | DmaOperation::Write { address, .. } => address,
            _ => unreachable!(),
        };
        if result.is_err() {
            if matches!(self.phase, Phase::Header(0) | Phase::Data { .. }) {
                self.finish(RxOutcome::BusError { address });
                return;
            }
            self.ignored_bus_faults.push(address);
        }
        let v = result.unwrap_or(0);
        match self.phase {
            Phase::Header(0) if v & (1 << 31) == 0 => self.finish(RxOutcome::Suspended {
                descriptor: self.cursor,
            }),
            Phase::Header(i) => {
                self.header[i] = v;
                if i < 3 {
                    self.phase = Phase::Header(i + 1);
                    return;
                }
                let r1 = self.header[1];
                let cap1 = (r1 & 0x1fff) as usize;
                let cap2 = if r1 & (1 << 14) == 0 {
                    ((r1 >> 16) & 0x1fff) as usize
                } else {
                    0
                };
                if cap1 + cap2 == 0 {
                    self.finish(RxOutcome::BusError {
                        address: self.cursor,
                    });
                    return;
                }
                let take = self.left.min(cap1 + cap2);
                let count1 = take.min(cap1);
                self.descriptors.push(Descriptor {
                    address: self.cursor,
                    control: r1,
                    buffers: [(self.header[2], count1), (self.header[3], take - count1)],
                });
                self.left -= take;
                self.next = if r1 & (1 << 15) != 0 {
                    self.ring
                } else if r1 & (1 << 14) != 0 {
                    self.header[3]
                } else {
                    self.cursor.wrapping_add(super::eth_dma::descriptor_stride(
                        self.layout.map_or(0, |(bmr, _)| bmr),
                    ))
                };
                if self.descriptors.len() > 256 {
                    self.finish(RxOutcome::BusError {
                        address: self.first,
                    });
                    return;
                }
                if self.left == 0 {
                    self.preflight_complete = true;
                    self.select_data(0, 0);
                } else if self.descriptors.iter().any(|d| d.address == self.next) {
                    // OWN stays set until preflight succeeds. Revisiting a
                    // descriptor does not give this frame fresh capacity.
                    self.finish(RxOutcome::Suspended {
                        descriptor: self.next,
                    });
                } else {
                    self.cursor = self.next;
                    self.header = [0; 4];
                    self.phase = Phase::Header(0);
                }
            }
            Phase::Data {
                descriptor,
                buffer,
                offset,
            } => {
                self.written += 1;
                if offset + 1 < self.descriptors[descriptor].buffers[buffer].1 {
                    self.phase = Phase::Data {
                        descriptor,
                        buffer,
                        offset: offset + 1,
                    };
                } else {
                    self.select_data(descriptor, buffer + 1);
                }
            }
            Phase::ExtendedStatus(i) => self.phase = Phase::Status(i),
            Phase::Status(i) => self.phase = Phase::BufferAddress(i),
            Phase::BufferAddress(i) => {
                if i + 1 == self.descriptors.len() {
                    self.finish(RxOutcome::Complete {
                        next: self.next,
                        buffer: v,
                        interrupt: self.descriptors[i].control & (1 << 31) == 0,
                    });
                } else {
                    self.select_data(i + 1, 0);
                }
            }
            Phase::Done => {}
        }
    }
}
