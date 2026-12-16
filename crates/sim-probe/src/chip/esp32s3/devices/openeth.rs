//! QEMU's optional OpenCores MAC at the S3 Wi-Fi interrupt source. Descriptor
//! RAM is separate from the resettable register bank: IDF populates it BEFORE
//! asserting MODER.RST. The switch supplies no FCS. QEMU counts four zero
//! bytes in the RX length, which IDF forwards unchanged to lwIP.
use super::{extmem, Devices, Mmu};
use crate::chip::esp32s3::{within, RamMachine, D1, END_D};
use icicle_vm::cpu::mem::perm;

pub(super) const BASE: u64 = 0x600c_d000;
const OWN: u32 = 1 << 15;
const IRQ: u32 = 1 << 14;
const WRAP: u32 = 1 << 13;
const PHY: u32 = 1;

#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct OpenEth {
    reset_mac: [u8; 6],
    regs: [u32; 20],
    bd: [[u32; 2]; 128],
    phy: [u16; 32],
    tx: usize,
    rx: usize,
    link: bool,
    frames: Vec<(u64, Vec<u8>)>,
}

impl OpenEth {
    fn new(mac: [u8; 6]) -> Self {
        let mut s = Self {
            reset_mac: mac,
            regs: [0; 20],
            bd: [[0; 2]; 128],
            phy: [0; 32],
            tx: 0,
            rx: 64,
            link: true,
            frames: vec![],
        };
        s.reset();
        s
    }
    fn reset_phy(&mut self) {
        self.phy = [0; 32];
        self.phy[..6].copy_from_slice(&[0x3100, 0x786d, 0x2000, 0x5c90, 0x01e1, 0x45e1]);
        self.phy[0x19] = 0x8021;
    }
    pub(super) fn reset(&mut self) {
        self.reset_phy();
        self.regs.fill(0);
        self.regs[16] = u32::from_be_bytes(self.reset_mac[2..].try_into().unwrap());
        self.regs[17] = u16::from_be_bytes([self.reset_mac[0], self.reset_mac[1]]).into();
        self.regs[3..6].copy_from_slice(&[0x12, 0xc, 0x12]);
        self.regs[7] = 0xf003f;
        self.regs[10] = 0x64;
        self.regs[0] = 0xa000;
        self.regs[6] = 0x0040_0600;
        self.regs[8] = 64;
        self.tx = 0;
        self.rx = 64;
    }
    pub(super) fn peek(&self, off: usize) -> Option<u32> {
        match off {
            0x3c => Some(u32::from(!self.link)),
            0..=0x4c => Some(self.regs[off / 4]),
            0x400..0x800 => Some(self.bd[(off - 0x400) / 8][off / 4 % 2]),
            _ => None,
        }
    }
    fn mii(&mut self, cmd: u32) {
        let addr = self.regs[12];
        let r = ((addr >> 8) & 31) as usize;
        if cmd & 4 != 0 && addr & 31 == PHY {
            match r {
                0 if self.regs[13] & 0x8000 != 0 => self.reset_phy(),
                0 => self.phy[0] = self.regs[13] as u16 & !0x0200,
                4 | 0x19 => self.phy[r] = self.regs[13] as u16,
                _ => (),
            }
        }
        if cmd & 3 != 0 {
            self.regs[14] = if addr & 31 != PHY {
                0xffff
            } else {
                match r {
                    1 if !self.link => self.phy[r] & !4,
                    0x10 => {
                        if self.link {
                            0x15
                        } else {
                            0
                        }
                    }
                    _ => self.phy[r],
                }
            }
            .into();
        }
    }
    pub(super) fn write(&mut self, off: usize, v: u32) -> bool {
        match off {
            0 if v & (1 << 11) != 0 => self.reset(),
            0 => {
                let set = v & !self.regs[0];
                if set & 1 != 0 {
                    self.rx = self.regs[8] as usize;
                }
                if set & 2 != 0 {
                    self.tx = 0;
                }
                self.regs[0] = v;
            }
            4 => self.regs[1] &= !v,
            0x20 => {
                self.regs[8] = v.min(128);
                self.tx = 0;
                self.rx = self.regs[8] as usize;
            }
            0x2c => self.mii(v),
            0x34 => {
                self.regs[13] = v & 0xffff;
                self.mii(4);
            }
            0x38 | 0x3c => (),
            8..=0x1c | 0x24 | 0x28 | 0x30 | 0x40..=0x4c => self.regs[off / 4] = v,
            0x400..0x800 => self.bd[(off - 0x400) / 8][off / 4 % 2] = v,
            _ => return false,
        }
        true
    }
    pub(super) fn irq(&self) -> bool {
        self.regs[1] & self.regs[2] != 0
    }
    fn tx_ready(&self) -> bool {
        self.regs[0] & 2 != 0 && self.tx < self.regs[8] as usize && self.bd[self.tx][0] & OWN != 0
    }
    fn address_match(&self, dest: &[u8]) -> bool {
        if dest == [0xff; 6] {
            return self.regs[0] & 8 == 0;
        }
        if dest[0] & 1 != 0 || self.regs[0] & (1 << 4) != 0 {
            // OpenCores uses the six most significant bits of the MSB-first CRC.
            let idx = (!crate::ip::eth_frame::crc32(dest)).reverse_bits() >> 26;
            return self.regs[18 + (idx / 32) as usize] & (1 << (idx % 32)) != 0;
        }
        dest[..2] == self.regs[17].to_be_bytes()[2..] && dest[2..] == self.regs[16].to_be_bytes()
    }
}

impl Devices {
    pub(in crate::chip::esp32s3) fn valid_openeth(&self, mac: Option<[u8; 6]>) -> bool {
        let Some(e) = &self.openeth else {
            return mac.is_none();
        };
        let split = e.regs[8] as usize;
        mac == Some(e.reset_mac)
            && split <= 128
            && e.tx < split.max(1)
            && (if split == 128 {
                e.rx == 128
            } else {
                (split..128).contains(&e.rx)
            })
            && e.frames.len() <= 4096
            && e.frames
                .iter()
                .all(|(q, b)| *q <= self.system.tree.time && (14..=1518).contains(&b.len()))
            && e.frames.windows(2).all(|p| p[0].0 <= p[1].0)
    }
    fn eth_dma(&mut self, mem: &mut Mmu, addr: u32, bytes: &mut [u8], write: bool) -> bool {
        if within(addr, bytes.len() as u32, D1, END_D) {
            return if write {
                mem.write_bytes(addr.into(), bytes, perm::WRITE)
            } else {
                mem.read_bytes(addr.into(), bytes, perm::READ)
            }
            .is_ok();
        }
        if within(
            addr,
            bytes.len() as u32,
            extmem::D as u32,
            extmem::D as u32 + 0x2000000,
        ) {
            // Resolve every byte through the guest PSRAM view (including cache
            // and page boundaries); never re-enter this MMIO handler via Mmu.
            return bytes.iter_mut().enumerate().all(|(i, b)| {
                self.psram_access(u64::from(addr) + i as u64, std::slice::from_mut(b), write)
            });
        }
        false
    }
    pub(in crate::chip::esp32s3) fn eth_transmit(&mut self, mem: &mut Mmu) -> Result<(), String> {
        while let Some(e) = self.openeth.as_ref().filter(|e| e.tx_ready()) {
            if e.frames.len() == 4096 {
                return Err("undrained open_eth TX queue full".into());
            }
            let [flags, addr] = e.bd[e.tx];
            let len = (flags >> 16) as usize;
            let mut frame = vec![0; len.min(1518)];
            let send =
                e.link && (14..=1518).contains(&len) && self.eth_dma(mem, addr, &mut frame, false);
            let e = self.openeth.as_mut().unwrap();
            e.bd[e.tx][0] &= !(OWN | 0x1ff);
            if send {
                let min = (e.regs[6] >> 16) as usize;
                if flags & (1 << 12) != 0 {
                    frame.resize(frame.len().max(min.min(1518)), 0);
                } else if e.regs[0] & (1 << 15) != 0 {
                    frame.resize(frame.len().max(min.saturating_sub(4).min(1518)), 0);
                }
                e.frames.push((self.system.tree.time, frame));
                if flags & IRQ != 0 {
                    e.regs[1] |= 1;
                }
            } else {
                e.bd[e.tx][0] |= 1 << 8;
                if flags & IRQ != 0 {
                    e.regs[1] |= 2;
                }
            }
            e.tx = if flags & WRAP != 0 || e.tx + 1 == e.regs[8] as usize {
                0
            } else {
                e.tx + 1
            };
        }
        Ok(())
    }
    fn eth_receive(
        &mut self,
        mem: &mut Mmu,
        mut frame: Vec<u8>,
        damaged: bool,
    ) -> Result<(), String> {
        let e = self.openeth.as_mut().ok_or("open_eth disabled")?;
        if !(14..=1518).contains(&frame.len()) {
            return Err("Ethernet frames require 14..1518 bytes without FCS".into());
        }
        let miss = !e.address_match(&frame[..6]);
        if !e.link || e.regs[0] & 1 == 0 || (miss && e.regs[0] & 32 == 0) {
            return Ok(());
        }
        if e.rx == 128 || e.bd[e.rx][0] & OWN == 0 {
            e.regs[1] |= 16;
            return Ok(());
        }
        let [flags, addr] = e.bd[e.rx];
        if damaged {
            if flags & IRQ != 0 {
                e.regs[1] |= 8;
            }
            return Ok(());
        }
        // Match open_eth_receive: cap the frame at MAXFL (unless HUGEN),
        // fill the missing FCS with zeroes and pad to MINFL when PAD is set.
        let max = (e.regs[6] & 0xffff) as usize;
        let oversized = frame.len() > max && e.regs[0] & (1 << 14) != 0;
        let fcs = if e.regs[0] & (1 << 14) == 0 && frame.len() >= max {
            frame.truncate(max);
            0
        } else {
            4
        };
        let padded = if e.regs[0] & (1 << 15) != 0 {
            (e.regs[6] >> 16) as usize
        } else {
            0
        };
        frame.resize((frame.len() + fcs).max(padded), 0);
        let ok = self.eth_dma(mem, addr, &mut frame, true);
        let e = self.openeth.as_mut().unwrap();
        if !ok {
            e.regs[1] |= 16;
            return Ok(());
        }
        e.bd[e.rx][0] = (flags & (IRQ | WRAP))
            | (u32::from(miss) << 7)
            | (u32::from(oversized) << 3)
            | ((frame.len() as u32) << 16);
        if flags & IRQ != 0 {
            e.regs[1] |= 4;
        }
        e.rx = if flags & WRAP != 0 || e.rx == 127 {
            e.regs[8] as usize
        } else {
            e.rx + 1
        };
        Ok(())
    }
}

impl RamMachine {
    pub fn openeth_enabled(&self) -> bool {
        self.signature.openeth_mac.is_some()
    }

    /// Install the optional QEMU Ethernet device before the first CPU cycle.
    pub fn enable_openeth(&mut self, mac: [u8; 6]) -> Result<(), String> {
        if self.signature.openeth_mac.is_some() || self.cursor().cycle != 0 {
            return Err("enable open_eth once before execution".into());
        }
        if mac[0] & 1 != 0 || mac == [0; 6] {
            return Err("expected individual open_eth MAC address".into());
        }
        self.devices.borrow_mut().openeth = Some(Box::new(OpenEth::new(mac)));
        self.signature.openeth_mac = Some(mac);
        Ok(())
    }
    /// Deliver one Ethernet frame (without preamble or FCS) at the current fence.
    pub fn openeth_receive(&mut self, bytes: Vec<u8>, damaged: bool) -> Result<(), String> {
        self.devices.borrow_mut().eth_receive(
            &mut self.cores[self.bus_owner].cpu.mem,
            bytes,
            damaged,
        )
    }
    pub fn openeth_link(&mut self, link: bool) -> Result<(), String> {
        self.devices
            .borrow_mut()
            .openeth
            .as_mut()
            .ok_or("open_eth disabled")?
            .link = link;
        Ok(())
    }
    /// Drain published wire bytes and their timestamps in 480 MHz quanta.
    pub fn take_openeth_tx(&mut self) -> Result<Vec<(u64, Vec<u8>)>, String> {
        Ok(std::mem::take(
            &mut self
                .devices
                .borrow_mut()
                .openeth
                .as_mut()
                .ok_or("open_eth disabled")?
                .frames,
        ))
    }
}
