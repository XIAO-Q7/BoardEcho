use super::super::ulp::{riscv::Transfer, Edge, Effect};
use super::{Devices, ULP_SLEEP_TIMED};
use icicle_vm::cpu::mem::{perm, Mmu};
impl Devices {
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt_ulp(&mut self, n: usize) {
        if n == 9 {
            self.clock_ports ^= ULP_SLEEP_TIMED;
        } else {
            self.ulp.corrupt(n);
        }
    }

    pub(super) fn sleep_summary(&mut self) {
        self.clock_ports = (self.clock_ports & !ULP_SLEEP_TIMED)
            | if self.rtc.sleep_timed() || self.ulp.active() {
                ULP_SLEEP_TIMED
            } else {
                0
            };
    }
    pub(in crate::chip::esp32s3) fn valid_sleep_ulp(&self) -> bool {
        self.rtc.valid_sleep()
            && self.ulp.valid()
            && (self.clock_ports & ULP_SLEEP_TIMED != 0)
                == (self.rtc.sleep_timed() || self.ulp.active())
    }
    fn ext_levels(&self) -> (bool, u32) {
        #[cfg(test)]
        crate::chip::esp32s3::p8_idle_controls::work(79);
        let en = self.rtc.wake_mask() | ((self.rtc.read(0x68).unwrap() >> 12) & 3);
        if en & 3 == 0 {
            return (false, 0);
        }
        let (sel, l0, l1) = self.rtc.ext();
        let mask =
            if en & 2 != 0 { sel } else { 0 } | if en & 1 != 0 { 1 << self.adc.ext0() } else { 0 };
        let hold = self.pads.hold_register(0);
        let sig = self.signals();
        let mut bits = mask;
        let mut ext0 = false;
        let mut found = 0;
        while bits != 0 {
            let i = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let Some((cfg, _)) = self.adc.rtc_pad(i, hold) else {
                continue;
            };
            if cfg & (1 << if cfg & (1 << 16) != 0 { 15 } else { 13 }) == 0 {
                continue;
            }
            let level = self
                .pads
                .resolve_pad(i, &sig, |pin| self.adc.rtc_pad(pin, hold))
                .and_then(|l| l.as_bool());
            ext0 |= i == self.adc.ext0() && level == Some(l0);
            if level == Some(l1) {
                found |= 1 << i;
            }
        }
        (ext0, found & sel)
    }
    pub(in crate::chip::esp32s3) fn p21_distance(&self) -> Option<u64> {
        #[cfg(test)]
        crate::chip::esp32s3::p8_idle_controls::work(80);
        let watchdog = if self.rtc.sleeping() {
            self.rtc
                .wdt
                .remaining()
                .map(|n| self.rtc.slow_quanta(n))
                .into_iter()
                .chain(self.rtc.swd.remaining())
                .min()
        } else {
            None
        };
        self.rtc
            .sleep_distance()
            .into_iter()
            .chain(self.ulp.distance(&self.rtc))
            .chain(watchdog)
            .min()
    }
    fn ulp_edge(&mut self, edge: Edge, mem: Option<&mut Mmu>) -> Result<u32, &'static str> {
        match edge {
            Edge::None => (),
            Edge::Riscv => match self
                .ulp
                .rv
                .step(mem.ok_or("ULP-RISC-V requires owner MMU")?)?
            {
                Transfer::None => (),
                Transfer::Read(addr, rd) => {
                    let v = self
                        .peek(addr)
                        .ok_or("unsupported ULP-RISC-V peripheral read")?;
                    self.ulp.rv.set(rd, v);
                }
                Transfer::Write(addr, v) => {
                    if !self.write(addr, v) {
                        return Err(self
                            .reject_reason
                            .unwrap_or("unsupported ULP-RISC-V peripheral write"));
                    }
                    if addr == super::mmio::RTC + 0x18 && v & 1 != 0 {
                        return Ok(self.rtc.cocpu_interrupt(false));
                    }
                }
                Transfer::Trap => {
                    self.ulp.trap();
                    return Ok(self.rtc.cocpu_interrupt(true));
                }
            },
            Edge::Fetch(a) => {
                let w = mem
                    .ok_or("ULP instruction requires owner MMU")?
                    .read_u32(a, perm::READ)
                    .map_err(|_| "ULP fetch fault")?;
                let sample = if matches!(w >> 28, 5 | 10) {
                    if self.touch.measuring() {
                        return Err("ULP conversion conflicts with touch aperture");
                    }
                    Some(self.adc.ulp_sample(
                        w,
                        &self.entropy,
                        self.analog.sar(),
                        super::super::adc::Env {
                            rtc_clk: self.rtc.ulp_clk(),
                            ..self.adc_env()
                        },
                    )?)
                } else {
                    None
                };
                self.ulp.fetched(w, sample)?;
            }
            Edge::Execute(w) => match self
                .ulp
                .execute(w, mem.ok_or("ULP execution requires owner MMU")?)?
            {
                Effect::Wake => {
                    self.rtc.latch_adc(1 << 5);
                    return Ok(1 << 9); // qualified with all coincident sources by sleep_sources
                }
                Effect::Read(a, mask, lo) => {
                    self.ulp.r[0] =
                        ((self.peek(a).ok_or("unsupported ULP REG_RD")? & mask) >> lo) as u16
                }
                Effect::Write(a, mask, v) => {
                    let old = self.peek(a).ok_or("unsupported ULP REG_WR")?;
                    if !self.write(a, (old & !mask) | v) {
                        return Err("unsupported ULP register field write");
                    }
                }
                Effect::None => (),
            },
        }
        Ok(0)
    }
    // Called only for an active RTC domain. Every transaction is completed at
    // its integer quantum with the owner MMU; no CPU MMIO read settles time.
    pub(in crate::chip::esp32s3) fn advance_p21(
        &mut self,
        mut q: u64,
        mut mem: Option<&mut Mmu>,
        deep: bool,
    ) -> u64 {
        #[cfg(test)]
        crate::chip::esp32s3::p8_idle_controls::work(81);
        let end = self.system.tree.time;
        while q != 0 {
            let start = end - q;
            let d = self.p21_distance();
            let touch = deep.then(|| self.touch_distance(start)).flatten();
            let step = d.into_iter().chain(touch).min().unwrap_or(q).min(q);
            self.system.tree.time = start + step;
            let edges = (self.rtc.phase + 17 * step) / 60000;
            let edge = self.ulp.advance(
                step,
                edges,
                self.rtc.ulp_clk(),
                (self.rtc.read(0x20).unwrap() >> 15) & 511,
            );
            self.rtc.tick(step);
            let mut pulses = match self.ulp_edge(edge, mem.as_deref_mut()) {
                Ok(p) => p,
                Err(e) => {
                    self.ulp_fault = Some(e);
                    return q - step;
                }
            };
            if touch == Some(step) {
                let events = self.touch.edge(start + step, self.rtc.phase as u32);
                self.rtc.latch_touch(events);
                self.touch_summary();
                if events & (1 << 7) != 0 {
                    pulses |= 1 << 8;
                }
            }
            let (x0, x1) = if edges != 0
                && (self.rtc.capturing()
                    || self.rtc.sleeping()
                        && (self.rtc.wake_mask() | self.rtc.read(0x68).unwrap() >> 12) & 3 != 0)
            {
                self.ext_levels()
            } else {
                (false, 0)
            };
            self.rtc.sleep_sources(edges != 0, x0, x1, pulses);
            if deep && !self.rtc.sleeping() {
                self.touch.leave_sleep(start + step, self.rtc.phase as u32);
                self.touch_summary();
            }
            q -= step;
            if deep && (!self.rtc.sleeping() || !self.rtc.pending.is_empty()) {
                break;
            }
        }
        self.sleep_summary();
        q
    }
}
