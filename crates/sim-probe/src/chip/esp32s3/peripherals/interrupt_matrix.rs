pub(in crate::chip::esp32s3) const UHCI0: usize = 14;
pub(in crate::chip::esp32s3) const ETS_SDIO_HOST_INTR_SOURCE: usize = 30;
pub(in crate::chip::esp32s3) const ETS_USB_INTR_SOURCE: usize = 38;
pub(in crate::chip::esp32s3) const TWAI: usize = 37;
pub(in crate::chip::esp32s3) const GDMA_IN: usize = 66;
pub(in crate::chip::esp32s3) const GDMA_OUT: usize = 71;
pub(in crate::chip::esp32s3) const GDMA_PMS: usize = 84;
pub(in crate::chip::esp32s3) const I2C: [usize; 2] = [42, 43];
pub(in crate::chip::esp32s3) const SPI: [usize; 2] = [21, 22];
const CPU_LINES: u32 = 0x8fbe333f;
// Sources produced by Devices::port_sources. A route to a masked CPU line
// cannot contribute to interrupt delivery, even if its raw source is high.
fn port_source(n: usize) -> bool {
    matches!(n, UHCI0 | 21 | 22 | 24 | 25 | 26 | ETS_SDIO_HOST_INTR_SOURCE | 31 | 32 | 35 | TWAI | ETS_USB_INTR_SOURCE | 40..=43 | 65..=78 | 96 | 98)
}
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
pub(in crate::chip::esp32s3) struct Matrix {
    routes: [[u8; 99]; 2],
    port_routes: [u8; 2],
    pub(in crate::chip::esp32s3) ipc_edges: [u32; 2],
}
impl Default for Matrix {
    fn default() -> Self {
        Self {
            routes: [[16; 99]; 2],
            port_routes: [0; 2],
            ipc_edges: [0; 2],
        }
    }
}
impl Matrix {
    // IDF stalls the other CPU by routing FROM_CPU2/3 to edge input 28.
    // Latch the rising wire even if the target has interrupts masked.
    pub(in crate::chip::esp32s3) fn ipc_change(&mut self, old: u8, new: u8) {
        for core in 0..2 {
            let wires = (0..4).fold(0, |bits, i| {
                bits | u8::from(self.routes[core][79 + i] == 28) << i
            });
            if old & wires == 0 && new & wires != 0 {
                self.ipc_edges[core] |= 1 << 28;
            }
        }
    }
    pub(in crate::chip::esp32s3) fn ports_routed(&self, core: usize) -> bool {
        self.port_routes[core] != 0
    }
    pub(in crate::chip::esp32s3) fn valid(&self) -> bool {
        self.ipc_edges.iter().all(|v| v & !(1 << 28) == 0)
            && self.routes.iter().enumerate().all(|(core, routes)| {
                routes.iter().all(|&line| line < 32)
                    && usize::from(self.port_routes[core])
                        == routes
                            .iter()
                            .enumerate()
                            .filter(|&(n, line)| port_source(n) && CPU_LINES & (1 << line) != 0)
                            .count()
            })
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt_port_routes(&mut self) {
        self.port_routes[1] ^= 1;
    }
    pub(in crate::chip::esp32s3) fn levels(&self, core: usize, mut active: u128) -> u32 {
        let mut lines = 0;
        while active != 0 {
            let n = active.trailing_zeros() as usize;
            lines |= 1 << self.routes[core][n];
            active &= active - 1
        }
        lines & CPU_LINES
    }
    pub(in crate::chip::esp32s3) fn read(&self, n: usize, sources: u128) -> Option<u32> {
        let core = n / 0x800;
        let off = n % 0x800;
        match off {
            0..=0x188 => Some(u32::from(self.routes[core][off / 4])),
            0x18c..=0x198 => Some((sources >> (8 * (off - 0x18c))) as u32),
            _ => None,
        }
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, n: usize, v: u32) -> bool {
        let off = n % 0x800;
        if off > 0x188 {
            return false;
        }
        let core = n / 0x800;
        let route = &mut self.routes[core][off / 4];
        let next = (v & 31) as u8;
        if port_source(off / 4) {
            self.port_routes[core] -= ((CPU_LINES >> *route) & 1) as u8;
            self.port_routes[core] += ((CPU_LINES >> next) & 1) as u8;
        }
        *route = next;
        true
    }
}
