//! STM32H5 Ethernet QoS: normal descriptors (four little-endian words plus
//! DMACCR.DSL). Share only the PHY, media clock, line and frame processing
//! with the older MAC. The host CPU never lends us a pointer to a guest buffer.
use super::*;
const TX: u32 = 0x1104;
const RX: u32 = 0x1108;
const OWN: u32 = 1 << 31;
const FD: u32 = 1 << 29;
const LD: u32 = 1 << 28;
const NORM: u32 = 1 | 4 | 64 | 2048;
const ABN: u32 = 2 | 128 | 256 | 512 | 1024 | 4096 | 8192;
#[derive(Clone, Debug, Default)]
pub(super) struct Qos {
    regs: BTreeMap<u32, u32>,
    pub(super) reset_due: Option<u64>,
    job: Option<Job>,
    rx_offset: usize,
    tx_bytes: Vec<u8>,
    cic: u32,
    stalled: [bool; 2],
}
#[derive(Clone, Debug)]
struct Job {
    rx: bool,
    desc: u32,
    words: [u32; 4],
    phase: Phase,
}
#[derive(Clone, Copy, Debug)]
enum Phase {
    Fetch(usize),
    Payload { address: u32, left: usize },
    Release(u32),
}
impl Qos {
    fn get(&self, o: u32) -> u32 {
        self.regs.get(&o).copied().unwrap_or(0)
    }
    fn start(&self, rx: bool) -> u32 {
        self.get(if rx { 0x111c } else { 0x1114 })
    }
    fn head(&self, rx: bool) -> u32 {
        self.get(if rx { 0x114c } else { 0x1144 })
    }
    fn tail(&self, rx: bool) -> u32 {
        self.get(if rx { 0x1128 } else { 0x1120 })
    }
    fn step(&mut self, rx: bool) {
        let stride = 16 + 4 * ((self.get(0x1100) >> 18) & 7);
        let base = self.start(rx);
        let len = 1 + (self.get(if rx { 0x1130 } else { 0x112c }) & 1023);
        let next = self.head(rx).wrapping_add(stride);
        self.regs.insert(
            if rx { 0x114c } else { 0x1144 },
            if next.wrapping_sub(base) >= stride * len {
                base
            } else {
                next
            },
        );
    }
    fn flags(&self) -> u32 {
        let events = self.get(0x1160);
        let mask = self.get(0x1134);
        events
            | (u32::from(events & mask & NORM != 0) << 15)
            | (u32::from(events & mask & ABN != 0) << 14)
    }
    pub(super) fn irq(&self) -> bool {
        self.flags() & self.get(0x1134) & 0xc000 != 0
    }
    pub(super) fn flag(&mut self, bits: u32) {
        *self.regs.entry(0x1160).or_default() |= bits;
    }
    pub(super) fn known(o: u32) -> bool {
        matches!(
            o,
            0 | 8 | 0x10 | 0x14 | 0x200 | 0x204 | 0x300
                ..=0x31c
                    | 0x1000
                    | 0x1008
                    | 0x1100
                    | TX
                    | RX
                    | 0x1114
                    | 0x111c
                    | 0x1120
                    | 0x1128
                    | 0x112c
                    | 0x1130
                    | 0x1134
                    | 0x1144
                    | 0x114c
                    | 0x1154
                    | 0x115c
                    | 0x1160
        )
    }
}
impl Eth {
    pub fn qos() -> Self {
        let mut mac = Self::new(PhyMode::Pins);
        mac.qos = Some(Qos::default());
        mac.soft_reset();
        mac
    }
    pub(super) fn qos_value(&self, o: u32) -> u32 {
        let q = self.qos.as_ref().unwrap();
        match o {
            0x1000 => q.get(o) | u32::from(self.sr_pending),
            0x1008 => u32::from(q.irq()),
            0x1160 => q.flags(),
            0x200 => q.get(o) | u32::from(self.smi.is_some()),
            0x204 => self.reg(0x14),
            0x300..=0x31c => self.reg(0x40 + o - 0x300),
            _ => q.get(o),
        }
    }
    pub(super) fn qos_write(&mut self, o: u32, v: u32, mask: u32) {
        if o == 0x1000 && v & 1 != 0 {
            self.soft_reset();
            self.sr_pending = true;
            self.update();
            return;
        }
        if self.sr_pending || (matches!(o, 0x200 | 0x204) && self.smi.is_some()) {
            return;
        }
        let val = (self.qos_value(o) & !mask) | (v & mask);
        let q = self.qos.as_mut().unwrap();
        let stored = match o {
            0x1008 | 0x1144 | 0x114c | 0x1154 | 0x115c => return,
            0x1160 => q.get(o) & !v,
            0x1134 => val & 0xffff,
            0x112c | 0x1130 => val & 1023,
            0x1114 | 0x111c => {
                let rx = o == 0x111c;
                if q.get(if rx { RX } else { TX }) & 1 != 0 {
                    return;
                }
                q.regs.insert(if rx { 0x114c } else { 0x1144 }, val & !3);
                val & !3
            }
            0x1120 | 0x1128 => {
                q.stalled[usize::from(o == 0x1128)] = false;
                val & !3
            }
            TX | RX => {
                let rx = o == RX;
                if val & 1 != 0 {
                    q.stalled[usize::from(rx)] = false;
                }
                if q.get(o) & 1 != 0 && val & 1 == 0 {
                    if q.job.as_ref().is_some_and(|job| job.rx == rx) {
                        q.job = None;
                    }
                    if rx {
                        q.rx_offset = 0;
                    } else {
                        q.tx_bytes.clear();
                    }
                    q.flag(if rx { 256 } else { 2 });
                }
                val
            }
            0x200 => {
                if v & 1 != 0 {
                    let op = (val >> 2) & 3;
                    if val & 2 != 0 || !matches!(op, 1 | 3) {
                        self.logs
                            .push((self.now, "unsupported MDIO operation".into()));
                        return;
                    }
                    let control = (((val >> 21) & 31) << 11)
                        | (((val >> 16) & 31) << 6)
                        | (u32::from(op == 1) << 1);
                    let div = [42, 62, 16, 26, 102, 124, 0, 0, 4, 6, 8, 10, 12, 14, 16, 18]
                        [((val >> 8) & 15) as usize];
                    if div == 0 {
                        self.logs.push((self.now, "reserved MDIO divider".into()));
                        return;
                    }
                    self.smi = Some(Smi::with_divider(
                        control,
                        self.regs.get(&0x14).copied().unwrap_or_default() as u16,
                        self.now,
                        div,
                    ));
                }
                val & !1
            }
            0x204 => {
                self.regs.insert(0x14, val & 65535);
                val & 65535
            }
            0x300..=0x31c => {
                let v = if o == 0x300 { val | OWN } else { val };
                self.regs.insert(0x40 + o - 0x300, v);
                v
            }
            // Convert only the fields consumed by the shared wire/CRC/filter engine.
            0 => {
                self.regs.insert(
                    0,
                    (val & 3) << 2
                        | (val & 0x4000)
                        | (val & 0x2000) >> 2
                        | (val & 0x07000000) >> 7
                        | (val & 0x08000000) >> 17,
                );
                val
            }
            8 => {
                self.regs.insert(4, val);
                val
            }
            0x10 | 0x14 => {
                self.regs.insert(if o == 0x10 { 12 } else { 8 }, val);
                val
            }
            0xd00 => val & !1,
            0xd30 => {
                self.regs.insert(OMR, (val & 0x18) << 3);
                val
            }
            0x1000 => val & !1,
            _ => val,
        };
        q.regs.insert(o, stored);
    }
    fn qos_available(&self, rx: bool) -> bool {
        let q = self.qos.as_ref().unwrap();
        !self.sr_pending
            && !q.stalled[usize::from(rx)]
            && self.clock_present(rx)
            && q.get(if rx { RX } else { TX }) & 1 != 0
            && q.get(0) & if rx { 1 } else { 2 } != 0
            && q.head(rx) != q.tail(rx)
            && if rx {
                !self.rx_fifo.is_empty()
            } else {
                self.busy.is_none()
            }
    }
    pub(super) fn qos_plan(&self) -> Option<DmaOperation> {
        let q = self.qos.as_ref()?;
        if let Some(job) = &q.job {
            if !self.qos_available(job.rx) {
                return None;
            }
            return Some(match job.phase {
                Phase::Fetch(n) => DmaOperation::Read {
                    address: job.desc.wrapping_add(4 * n as u32),
                    width: 4,
                },
                Phase::Payload { address, left } => {
                    let width = if address & 3 == 0 && left >= 4 { 4 } else { 1 };
                    if job.rx {
                        let mut word = [0; 4];
                        let start = q.rx_offset;
                        word[..width]
                            .copy_from_slice(self.rx_fifo.front()?.0.get(start..start + width)?);
                        DmaOperation::Write {
                            address,
                            width: width as u8,
                            value: u32::from_le_bytes(word),
                        }
                    } else {
                        DmaOperation::Read {
                            address,
                            width: width as u8,
                        }
                    }
                }
                Phase::Release(value) => DmaOperation::Write {
                    address: job.desc.wrapping_add(12),
                    width: 4,
                    value,
                },
            });
        }
        (self.qos_available(false) || self.qos_available(true)).then_some(DmaOperation::Boundary)
    }
    pub(super) fn qos_fail(&mut self, bits: u32) {
        let q = self.qos.as_mut().unwrap();
        q.flag(bits);
        q.job = None;
        q.tx_bytes.clear();
        q.rx_offset = 0;
        for a in [TX, RX] {
            *q.regs.entry(a).or_default() &= !1;
        }
        self.logs
            .push((self.now, format!("QoS DMA error: {bits:#x}")));
    }
    pub(super) fn qos_commit(&mut self, op: DmaOperation, result: Result<u32, ()>) {
        let Ok(value) = result else {
            self.qos_fail(4096);
            return;
        };
        let rx = !self.qos_available(false);
        let q = self.qos.as_mut().unwrap();
        let Some(mut job) = q.job.take() else {
            q.job = Some(Job {
                rx,
                desc: q.head(rx),
                words: [0; 4],
                phase: Phase::Fetch(0),
            });
            return;
        };
        let rx = job.rx;
        match job.phase {
            Phase::Fetch(i) => {
                job.words[i] = value;
                if i < 3 {
                    job.phase = Phase::Fetch(i + 1);
                    q.job = Some(job);
                    return;
                }
                if value & OWN == 0 {
                    q.stalled[usize::from(rx)] = true;
                    q.flag(if rx { 128 } else { 4 });
                    return;
                }
                let len = if rx {
                    if value & (1 << 24) == 0 {
                        self.qos_fail(8192);
                        return;
                    }
                    let cap = ((q.get(RX) >> 1) & 0x3fff) as usize;
                    cap.min(self.rx_fifo[0].0.len() - q.rx_offset)
                } else {
                    if value & (1 << 30) != 0
                        || (value & FD != 0) != q.tx_bytes.is_empty()
                        || job.words[2] & 0x3fff0000 != 0
                    {
                        self.qos_fail(8192);
                        return;
                    }
                    if value & FD != 0 {
                        q.cic = (value >> 16) & 3;
                    }
                    (job.words[2] & 0x3fff) as usize
                };
                if len == 0
                    || (!rx && q.tx_bytes.len() + len > 1518)
                    || job.words[0].checked_add((len - 1) as u32).is_none()
                {
                    self.qos_fail(8192);
                    return;
                }
                job.phase = Phase::Payload {
                    address: job.words[0],
                    left: len,
                };
            }
            Phase::Payload { address, left } => {
                let n = match op {
                    DmaOperation::Read { width, .. } | DmaOperation::Write { width, .. } => {
                        width as usize
                    }
                    _ => unreachable!(),
                };
                let next = address.wrapping_add(n as u32);
                q.regs.insert(if rx { 0x115c } else { 0x1154 }, next);
                if rx {
                    q.rx_offset += n;
                } else {
                    q.tx_bytes.extend_from_slice(&value.to_le_bytes()[..n]);
                }
                if left > n {
                    job.phase = Phase::Payload {
                        address: next,
                        left: left - n,
                    };
                } else if rx {
                    let (data, error) = &self.rx_fifo[0];
                    let size = ((q.get(RX) >> 1) & 0x3fff) as usize;
                    let mut status = if q.rx_offset <= size { FD } else { 0 };
                    if q.rx_offset == data.len() {
                        status |= LD | data.len() as u32 | (error & 0x8000);
                    }
                    job.phase = Phase::Release(status);
                } else if job.words[3] & LD == 0 {
                    job.phase = Phase::Release(job.words[3] & FD);
                } else {
                    let mut bytes = std::mem::take(&mut q.tx_bytes);
                    let err = eth_frame::tx_insert(&mut bytes, q.cic) != 0;
                    if bytes.len() < 60 {
                        bytes.resize(60, 0);
                    }
                    self.busy = Some(TxBusy {
                        descriptor: job.desc.wrapping_add(12),
                        status: (job.words[3] & (FD | LD)) | (u32::from(err) << 15),
                        interrupt: job.words[2] & OWN != 0,
                        bytes,
                        end: None,
                        ready: false,
                    });
                    q.step(false);
                    self.schedule_tx();
                    return;
                }
            }
            Phase::Release(status) => {
                q.step(rx);
                if rx && status & LD != 0 {
                    self.fifo_bytes -= self.rx_fifo.pop_front().unwrap().0.len();
                    q.rx_offset = 0;
                    if job.words[3] & (1 << 30) != 0 {
                        q.flag(64);
                    }
                }
                return;
            }
        }
        q.job = Some(job);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn descriptor_skip_wrap_and_summary() {
        let mut q = Qos::default();
        q.regs.extend([
            (0x1100, 2 << 18),
            (0x1114, 0x20000000),
            (0x1144, 0x20000000),
            (0x112c, 1),
        ]);
        q.step(false);
        assert_eq!(q.head(false), 0x20000018);
        q.step(false);
        assert_eq!(q.head(false), 0x20000000);
        q.flag(1);
        assert!(!q.irq());
        q.regs.insert(0x1134, 0x8001);
        assert!(q.irq());
    }
    #[test]
    fn ownership_bus_fault_and_reset() {
        let mut e = Eth::qos();
        let q = e.qos.as_mut().unwrap();
        q.regs.insert(0x1134, 0xd004);
        q.job = Some(Job {
            rx: false,
            desc: 0x20000000,
            words: [0; 4],
            phase: Phase::Fetch(3),
        });
        e.qos_commit(
            DmaOperation::Read {
                address: 0x2000000c,
                width: 4,
            },
            Ok(0),
        );
        assert_eq!(e.qos_value(0x1160) & 4, 4);
        assert!(e.irq_level());
        e.qos_write(0x1160, 4, u32::MAX);
        assert!(!e.irq_level());
        e.qos_commit(
            DmaOperation::Read {
                address: 0,
                width: 4,
            },
            Err(()),
        );
        assert_eq!(e.qos_value(0x1160) & 0x5000, 0x5000);
        assert!(e.irq_level());
        e.reset(50);
        assert!(!e.irq_level());
        assert!(e.dma_plan().is_none());
    }
}
