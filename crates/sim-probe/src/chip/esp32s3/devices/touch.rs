//! Only a scheduled touch aperture, status transition or wait enters the bus loop.
use super::{Devices, TOUCH_TIMED};
use crate::{
    adapters::json::JsonValue,
    chip::esp32s3::{touch::IRQ, RamMachine},
};
impl Devices {
    pub(super) fn touch_summary(&mut self) {
        self.clock_ports = (self.clock_ports & !TOUCH_TIMED)
            | if self.touch.deadline().is_some() {
                TOUCH_TIMED
            } else {
                0
            };
    }
    pub(in crate::chip::esp32s3) fn touch_distance(&self, now: u64) -> Option<u64> {
        if self.clock_ports & TOUCH_TIMED == 0 {
            return None;
        }
        #[cfg(test)]
        crate::chip::esp32s3::p8_idle_controls::work(74);
        self.touch.deadline().map(|v| v - now)
    }
    pub(super) fn touch_edge(&mut self, now: u64, slow: u32) {
        #[cfg(test)]
        crate::chip::esp32s3::p8_idle_controls::work(75);
        let events = self.touch.edge(now, slow);
        if events != 0 {
            self.rtc.latch_touch(events)
        }
        self.touch_summary()
    }
    pub(super) fn touch_write(&mut self, addr: u64, v: u32) -> bool {
        if !self
            .touch
            .write(addr, v, self.system.tree.time, self.rtc.phase as u32)
        {
            self.reject_reason = Some("unsupported touch register write");
            return false;
        }
        if matches!(addr, 0x6000810c | 0x60008110 | 0x6000885c) {
            self.touch_summary()
        }
        true
    }
    pub(in crate::chip::esp32s3) fn valid_touch(&self) -> bool {
        self.rtc.phase < 60000
            && self.adc.valid_pads()
            && self.touch.valid(self.system.tree.time, self.rtc.phase)
            && self.touch.deadline().is_some() == (self.clock_ports & TOUCH_TIMED != 0)
            && self.rtc.touch_irq == (self.rtc.read(0x48).unwrap() & IRQ != 0)
    }
    fn set_touch_pad_count(&mut self, n: usize, count: u32) -> Result<(), String> {
        self.touch.set(n, count)
    }
    fn touch_state(&self) -> JsonValue {
        self.touch.state(
            self.system.tree.time,
            self.rtc.read(0x44).unwrap(),
            self.rtc.read(0x40).unwrap(),
        )
    }
}
impl RamMachine {
    pub fn set_touch_pad_count(&mut self, channel: usize, count: u32) -> Result<(), String> {
        self.devices
            .borrow_mut()
            .set_touch_pad_count(channel, count)
    }
    pub fn touch_state(&self) -> JsonValue {
        self.devices.borrow().touch_state()
    }
}
