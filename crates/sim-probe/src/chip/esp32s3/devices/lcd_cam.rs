//! Request 5 is bidirectional; only the AHB arbiter touches guest memory.
use super::super::lcd_cam::BASE;
use super::{Devices, CAM_LISTEN, LCD_CAM_TIMED, LCD_ON};
impl Devices {
    pub(super) fn lcd_summary(&mut self) {
        let flags = self.lcd_flags();
        self.clock_ports = (self.clock_ports & !(LCD_ON | CAM_LISTEN | LCD_CAM_TIMED)) | flags;
        self.lcd_cam_irq = flags & LCD_ON != 0 && self.lcd_cam.irq();
    }
    pub(super) fn lcd_flags(&self) -> u32 {
        if !self.system.lcd_cam_clocked() {
            return 0;
        }
        LCD_ON
            | if self.lcd_cam.listen() { CAM_LISTEN } else { 0 }
            | if self.lcd_cam.due().is_some() {
                LCD_CAM_TIMED
            } else {
                0
            }
    }
    pub(super) fn lcd_write(&mut self, addr: u64, v: u32) -> bool {
        if !self.system.lcd_cam_clocked() {
            self.reject_reason = Some("LCD_CAM clock/reset inactive");
            return false;
        }
        let mut next = (*self.lcd_cam).clone();
        if let Err(e) = next.write(
            addr - BASE,
            v,
            self.system.tree.time,
            self.system.tree.pll_d2_period(),
        ) {
            self.reject_reason = Some(e);
            return false;
        }
        *self.lcd_cam = next;
        self.lcd_configure();
        true
    }
    pub(super) fn lcd_configure(&mut self) {
        if self.system.lcd_cam_clocked() {
            let now = self.system.tree.time;
            self.lcd_cam.configure_xclk(
                self.pads.exposes(149),
                now,
                self.system.tree.pll_d2_period(),
            );
            self.lcd_dma(now);
            self.lcd_cam.route(&self.pads);
        }
        self.lcd_summary();
    }
    pub(super) fn lcd_dma(&mut self, now: u64) {
        if self.system.gdma_clocked() && self.gdma.lcd_routed() {
            #[cfg(test)]
            super::super::p8_idle_controls::work(55);
            self.lcd_cam
                .dma(&mut self.gdma, now, self.system.tree.pll_d2_period());
            self.clock_ports = self.configured_ports();
        }
    }
    pub(super) fn lcd_distance(&self, now: u64) -> Option<u64> {
        if self.clock_ports & LCD_CAM_TIMED == 0 {
            return None;
        }
        #[cfg(test)]
        super::super::p8_idle_controls::work(52);
        self.lcd_cam.due().map(|q| q.saturating_sub(now))
    }
    pub(super) fn lcd_service(&mut self, now: u64, edge: bool) {
        self.lcd_dma(now);
        if edge {
            #[cfg(test)]
            super::super::p8_idle_controls::work(53);
            self.lcd_cam.event(now, self.system.tree.pll_d2_period());
            self.lcd_dma(now)
        }
        #[cfg(test)]
        super::super::p8_idle_controls::work(56);
        self.lcd_summary()
    }
}
