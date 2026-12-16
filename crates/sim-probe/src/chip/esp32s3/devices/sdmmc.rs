//! Board contacts, register access and scheduler summaries for the separate SD bus master.
use super::{Devices, SDMMC_TIMED};
use crate::{
    adapters::json::JsonValue,
    chip::esp32s3::{CardAction, RamMachine},
    fabric::digital::Drive,
};
use icicle_vm::cpu::mem::Mmu;
// CLK, CMD, D0..3, CD_N, WP
const PINS: [[usize; 8]; 2] = [[4, 5, 6, 7, 8, 9, 10, 21], [12, 11, 13, 14, 15, 16, 17, 18]];
impl Devices {
    fn sd_summary(&mut self) {
        let on = self.system.sdmmc_clocked();
        self.sdmmc.pll = self.rtc.pll_power();
        self.sdmmc_irq = on && self.sdmmc.irq();
        self.clock_ports = (self.clock_ports & !SDMMC_TIMED)
            | if self.sdmmc.distance(on).is_some() {
                SDMMC_TIMED
            } else {
                0
            };
    }
    pub(super) fn sd_distance(&self) -> Option<u64> {
        if self.clock_ports & SDMMC_TIMED == 0 {
            None
        } else {
            #[cfg(test)]
            super::super::p8_idle_controls::work(57);
            self.sdmmc.distance(self.system.sdmmc_clocked())
        }
    }
    fn sd_sample(&self) -> (u8, u8, [(bool, u8); 2]) {
        let mut cd = 0;
        let mut wp = 0;
        let tx = self.signals();
        let routes = std::array::from_fn(|s| {
            let i = s as u8;
            let p = PINS[s];
            cd |= u8::from(
                self.pads
                    .input_level(194 + i, &tx)
                    .as_bool()
                    .unwrap_or(true),
            ) << s;
            wp |= u8::from(
                self.pads
                    .input_level(196 + i, &tx)
                    .as_bool()
                    .unwrap_or(false),
            ) << s;
            if self.sdmmc.sockets & (1 << i) == 0 {
                return (false, 0);
            }
            (
                self.pads.sd_pin(p[0], 172 + i, false, &tx)
                    && self.pads.sd_pin(p[1], 178 + i, true, &tx),
                (0..4).fold(0, |m, l| {
                    m | (u8::from(self.pads.sd_pin(
                        p[2 + l],
                        (if s == 0 { 180 } else { 213 }) + l as u8,
                        true,
                        &tx,
                    )) << l)
                }),
            )
        });
        (cd, wp, routes)
    }
    pub(super) fn sd_routes(&mut self) {
        if self.sdmmc_wired || self.system.sdmmc_clocked() {
            let (cd, wp, routes) = self.sd_sample();
            self.sdmmc.contacts(cd, wp);
            self.sdmmc.routes = routes;
        }
        self.sd_summary()
    }
    fn sd_contacts(&mut self, s: usize) {
        let (cd, wp) = self.sdmmc.contact(s);
        for (p, high) in [(PINS[s][6], cd), (PINS[s][7], wp)] {
            self.pads.part_drive[p] = if high { Drive::High } else { Drive::Low }
        }
        self.cache_uart_inputs();
        self.sd_routes()
    }
    pub(super) fn sd_peek(&self, off: u32) -> Option<u32> {
        let v = self.sdmmc.peek(off)?;
        if off != 0x48 {
            return Some(v);
        }
        let s = (self.sdmmc.peek(44)? >> 16) & 1;
        let dat3 = self
            .pads
            .input_level(if s == 0 { 183 } else { 216 }, &self.signals())
            .as_bool()
            == Some(true);
        Some(v | u32::from(dat3) << 8)
    }
    pub(super) fn sd_write(&mut self, o: u32, v: u32) -> bool {
        if !self.system.sdmmc_clocked() {
            self.reject_reason = Some("SDMMC clock/reset inactive");
            return false;
        }
        let ok = self.sdmmc.write(o, v, self.system.tree.apb_period());
        if ok {
            self.sd_summary()
        }
        ok
    }
    pub(super) fn sd_pop(&mut self) -> Option<u32> {
        if !self.system.sdmmc_clocked() {
            return None;
        }
        let v = self.sdmmc.pop(self.system.tree.apb_period());
        self.sd_summary();
        Some(v)
    }
    pub(super) fn sd_advance(&mut self, step: u64, now: u64, mem: Option<&mut Mmu>, defer: bool) {
        #[cfg(test)]
        super::super::p8_idle_controls::work(58);
        self.sdmmc.advance(
            step,
            now,
            self.system.sdmmc_clocked(),
            self.system.tree.apb_period(),
            (mem, &mut self.pms),
            defer,
        );
        #[cfg(test)]
        crate::chip::esp32s3::p8_idle_controls::work(62);
        self.sd_summary()
    }
    pub(in crate::chip::esp32s3) fn sdmmc_card(
        &mut self,
        s: usize,
        a: CardAction,
    ) -> Result<(), String> {
        self.sdmmc.card(s, a)?;
        self.sd_contacts(s);
        Ok(())
    }
    pub(in crate::chip::esp32s3) fn valid_sdmmc(&self, sockets: u8) -> bool {
        let on = self.system.sdmmc_clocked();
        self.sdmmc.pll == self.rtc.pll_power()
            && self.sdmmc.sockets == sockets
            && self.sdmmc_wired == (sockets != 0)
            && self.sdmmc.valid()
            && PINS.iter().enumerate().all(|(s, p)| {
                if sockets & (1 << s) == 0 {
                    return true;
                }
                let (cd, wp) = self.sdmmc.contact(s);
                [(p[6], cd), (p[7], wp)].into_iter().all(|(n, b)| {
                    self.pads.part_drive[n] == if b { Drive::High } else { Drive::Low }
                })
            })
            && self.sdmmc_irq == (on && self.sdmmc.irq())
            && (self.clock_ports & SDMMC_TIMED != 0) == self.sdmmc.distance(on).is_some()
            && self.pms.valid_sdmmc()
            && (!self.sdmmc_wired
                || self.sd_sample() == (self.sdmmc.cd, self.sdmmc.wp, self.sdmmc.routes))
    }
}
impl RamMachine {
    pub fn with_sdmmc_wiring(mut self, sockets: u8) -> Result<Self, String> {
        if self.virtual_quanta() != 0
            || !(1..=3).contains(&sockets)
            || self.signature.sdmmc_sockets != 0
            || self.devices.borrow().board.is_some()
            || self.devices.borrow().pads.wired()
        {
            return Err("incompatible SD socket wiring".into());
        }
        self.signature.sdmmc_sockets = sockets;
        {
            let mut d = self.devices.borrow_mut();
            d.sdmmc.sockets = sockets;
            d.sdmmc_wired = true;
            for s in 0..2 {
                if sockets & (1 << s) != 0 {
                    d.sd_contacts(s)
                }
            }
        }
        Ok(self)
    }
    pub fn sdmmc_card(&mut self, s: usize, a: CardAction) -> Result<(), String> {
        self.devices.borrow_mut().sdmmc_card(s, a)
    }
    pub fn sdmmc_state(&self, s: usize, sector: Option<u32>) -> Result<JsonValue, String> {
        let d = self.devices.borrow();
        d.sdmmc.state(s, sector, d.sdmmc_irq)
    }
}
