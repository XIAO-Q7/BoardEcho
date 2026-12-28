//! A passive view of modeled serial state. No MMIO, queue reads or clock advance.
use crate::{fabric::digital::Level, ip::component::Component, Machine};

#[derive(Clone, Copy, Debug, Default)]
pub struct Traffic {
    pub tx: u64,
    pub rx: u64,
    pub overruns: u64,
}

// Diagnostic counters cannot influence a guest. Keep canonical v1 guest bytes stable.

pub struct Route {
    pub pin: String,
    pub af: u8,
    pub tx: bool,
    pub level: Level,
}

pub struct Config {
    pub model: &'static str,
    pub clock: bool,
    pub enabled: bool,
    pub cr1: u32,
    pub cr2: u32,
    pub cr3: u32,
    pub status: u32,
    pub brr: u32,
    pub presc: u32,
    pub bit_cycles: u64,
    pub traffic: Traffic,
}

impl Machine {
    /// Period in model positions, sampled once when a terminal write is accepted.
    /// Use the same word/parity, clock, prescaler and stop rules as the IP.
    pub fn uart_rx_period(&self, name: &str) -> Option<u64> {
        let id = self.component_id(name)?;
        if !self.domains.enabled[id.0] || self.domains.held[id.0] {
            return None;
        }
        let (cfg, period) = match &self.components[id.0] {
            Component::Usart(u) => (u.monitor(), u.frame_period()),
            Component::UsartV2(u) => {
                // Byte-only v2 IP does not model fractional stop bits.
                if u.cr2 & (1 << 12) != 0
                    || (u.cr1 & 0x1000_1000) == 0x1000_1000
                    || u.presc > 11
                    || (u.lpuart && u.brr < 0x300)
                {
                    return None;
                }
                (u.monitor(), u.frame_cycles())
            }
            _ => return None,
        };
        (cfg.clock
            && cfg.enabled
            && cfg.cr1 & 4 != 0
            && cfg.brr != 0
            && (cfg.cr1 & (1 << 15) == 0 || cfg.brr & !8 != 0)
            && period != 0
            && period != u64::MAX)
            .then_some(period)
    }

    /// Reserve no state here. Check the entire write before queuing its first byte.
    pub fn uart_rx_window(&self, name: &str, count: usize) -> Result<(u64, u64), &'static str> {
        const MAX_QUEUED: usize = 4096;
        if count == 0 || count > MAX_QUEUED.saturating_sub(self.serial_inputs.len()) {
            return Err("UART queue requires 1–4096 bytes including queued input");
        }
        let period = self
            .uart_rx_period(name)
            .ok_or("UART RX not ready: check enable, clock, divider and format")?;
        let id = self.component_id(name).ok_or("Unknown UART")?;
        let tail = self.last_uart_input(id).unwrap_or(self.now).max(self.now);
        let last = period
            .checked_mul(count as u64)
            .and_then(|len| tail.checked_add(len))
            .ok_or("UART input time overflow")?;
        if last > (1u64 << 53) - 1 || self.input_sequence.checked_add(count as u64).is_none() {
            return Err("UART input exceeds recording range");
        }
        Ok((tail + period, period))
    }

    /// None means a byte-only model; an empty list means no selected GPIO AF.
    pub fn uart_status(&self) -> impl Iterator<Item = (&str, Config, Option<Vec<Route>>)> {
        self.component_names.iter().filter_map(|(name, &id)| {
            let (cfg, routes) = match &self.components[id.0] {
                Component::Usart(u) => (
                    u.monitor(),
                    Some(self.pins.uart_routes(id, &self.components)),
                ),
                Component::UsartV2(u) => (
                    u.monitor(),
                    u.has_pins()
                        .then(|| self.pins.uart_routes(id, &self.components)),
                ),
                _ => return None,
            };
            Some((name.as_str(), cfg, routes))
        })
    }
}
