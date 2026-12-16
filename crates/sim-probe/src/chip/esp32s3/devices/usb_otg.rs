use super::{Devices, USB_OTG_TIMED};
use crate::{
    adapters::json::JsonValue,
    chip::esp32s3::{RamMachine, UsbOtgDeviceAction, UsbOtgHandshake, UsbOtgHostToken},
};
use icicle_vm::cpu::mem::Mmu;
impl Devices {
    pub(super) fn otg_owner(&self) -> bool {
        self.rtc.read(0x120) == Some(0x180000)
    }
    fn otg_env(&self) -> (bool, bool, u8) {
        let owner = self.otg_owner();
        if !owner {
            return (false, false, 0);
        }
        let tx = self.signals();
        (
            true,
            self.rtc.pll_power(),
            (0..5).fold(0, |m, s| {
                m | u8::from(
                    self.pads
                        .input_level(58 + s, &tx)
                        .as_bool()
                        .unwrap_or(s == 0),
                ) << s
            }),
        )
    }
    pub(super) fn otg_routes(&mut self) {
        let (o, p, s) = self.otg_env();
        self.usb_otg.environment(o, p, s);
        self.otg_summary()
    }
    fn otg_summary(&mut self) {
        let on = self.system.clocked(23);
        self.usb_otg_irq = on && self.usb_otg.irq();
        self.clock_ports = self.clock_ports & !USB_OTG_TIMED
            | if on && self.usb_otg.distance().is_some() {
                USB_OTG_TIMED
            } else {
                0
            }
    }
    pub(super) fn otg_read(&mut self, a: u64) -> Option<u32> {
        if !self.system.clocked(23) {
            return None;
        }
        let v = self.usb_otg.read(a);
        self.otg_summary();
        v
    }
    pub(super) fn otg_write(&mut self, a: u64, v: u32) -> bool {
        if !self.system.clocked(23) {
            return false;
        }
        let ok = self.usb_otg.write(a, v, self.system.tree.apb_period());
        self.otg_summary();
        ok
    }
    pub(super) fn otg_distance(&self) -> Option<u64> {
        if self.clock_ports & USB_OTG_TIMED == 0 {
            return None;
        }
        #[cfg(test)]
        super::super::p8_idle_controls::work(63);
        self.usb_otg.distance().map(|q| {
            q.min((super::super::usb_serial_jtag::SAFE + 1).saturating_sub(self.system.tree.time))
                .max(1)
        })
    }
    pub(super) fn otg_advance(&mut self, q: u64, mem: Option<&mut Mmu>, defer: bool) {
        #[cfg(test)]
        super::super::p8_idle_controls::work(64);
        self.usb_otg
            .advance(q, self.system.tree.apb_period(), mem, &mut self.pms, defer);
        #[cfg(test)]
        super::super::p8_idle_controls::work(68);
        self.otg_summary()
    }
    fn usb_otg_device(&mut self, a: UsbOtgDeviceAction) -> Result<(), String> {
        if self.system.tree.time > super::super::usb_serial_jtag::SAFE {
            return Err("USB OTG cursor exceeds exact public range".into());
        }
        self.usb_otg.action(a, self.system.clocked(23))?;
        self.otg_summary();
        Ok(())
    }
    pub(in crate::chip::esp32s3) fn valid_usb_otg(&self) -> bool {
        let (o, p, s) = self.otg_env();
        self.usb_otg.environment_matches(o, p, s)
            && self.usb_otg.valid()
            && self.pms.valid_otg()
            && self.usb_otg_irq == (self.system.clocked(23) && self.usb_otg.irq())
            && (self.clock_ports & USB_OTG_TIMED != 0)
                == (self.system.clocked(23) && self.usb_otg.distance().is_some())
    }
}
impl RamMachine {
    pub fn usb_otg_device(&mut self, a: UsbOtgDeviceAction) -> Result<(), String> {
        self.devices.borrow_mut().usb_otg_device(a)
    }
    pub fn usb_otg_state(&self) -> JsonValue {
        let d = self.devices.borrow();
        d.usb_otg.state(d.system.clocked(23))
    }
    pub fn usb_otg_host_token(&mut self, t: UsbOtgHostToken) -> Result<(), String> {
        let mut d = self.devices.borrow_mut();
        if !d.system.clocked(23) {
            return Err("USB OTG clock inactive".into());
        }
        d.usb_otg.host_token(t)?;
        d.otg_summary();
        Ok(())
    }
    pub fn usb_otg_host_result(&self) -> Option<UsbOtgHandshake> {
        self.devices.borrow().usb_otg.host_result()
    }
}
