//! Optional workbench probes. Not part of the guest, the trace or the scheduler.
use crate::{fabric::digital::Level, EventKind, Machine};

pub const MAX_EVENTS: usize = 8192;

#[derive(Debug, Clone)]
pub enum Value {
    Pin(Level),
    UartByte {
        incoming: bool,
        byte: u8,
        flags: u32,
    },
    UartLine(bool),
}

#[derive(Debug, Clone)]
pub struct Sample {
    pub position: u64,
    pub seconds: f64,
    pub channel: String,
    pub value: Value,
}

#[derive(Debug, Default, Clone)]
pub struct Batch {
    pub events: Vec<Sample>,
    pub dropped: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct Probe {
    pins: Vec<(usize, String)>,
    pub(crate) uart: bool,
    batch: Batch,
}

impl Probe {
    pub(crate) fn new(pins: Vec<(usize, String)>, uart: bool) -> Self {
        Self {
            pins,
            uart,
            batch: Batch::default(),
        }
    }
    pub(crate) fn push(&mut self, position: u64, seconds: f64, channel: &str, value: Value) {
        if self.batch.events.len() >= MAX_EVENTS {
            self.batch.dropped = self.batch.dropped.saturating_add(1);
        } else {
            self.batch.events.push(Sample {
                position,
                seconds,
                channel: channel.to_owned(),
                value,
            });
        }
    }
    pub(crate) fn edge(&mut self, position: u64, seconds: f64, pin: usize, level: Level) {
        if let Some((_, channel)) = self.pins.iter().find(|(id, _)| *id == pin) {
            if self.batch.events.len() >= MAX_EVENTS {
                self.batch.dropped = self.batch.dropped.saturating_add(1);
            } else {
                self.batch.events.push(Sample {
                    position,
                    seconds,
                    channel: channel.clone(),
                    value: Value::Pin(level),
                });
            }
        }
    }
    pub(crate) fn drain(&mut self) -> Batch {
        std::mem::take(&mut self.batch)
    }
}

impl Machine {
    pub fn start_signals(&mut self, pins: &[&str], uart: bool) -> Result<(), String> {
        if self.probe.is_some() {
            return Err("signal capture already active".into());
        }
        let ids = pins
            .iter()
            .map(|name| {
                self.pin_id(name)
                    .map(|id| (id.0, (*name).to_owned()))
                    .map_err(|_| format!("unknown pin {name}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut probe = Probe::new(ids, uart);
        for name in pins {
            let level = self
                .pin_level(name)
                .map_err(|_| format!("unknown pin {name}"))?;
            probe.push(self.now, self.simulated_seconds(), name, Value::Pin(level));
        }
        self.probe = Some(Box::new(probe));
        Ok(())
    }
    pub fn stop_signals(&mut self) {
        self.probe = None;
    }
    pub fn drain_signals(&mut self) -> Option<Batch> {
        self.probe.as_mut().map(|p| p.drain())
    }
    pub(crate) fn transaction_spi(&self) -> bool {
        self.accel.spi_tx_fast && !self.probe.as_ref().is_some_and(|p| !p.pins.is_empty())
    }
    pub(crate) fn observe_signal(&mut self, kind: &EventKind) {
        match *kind {
            EventKind::Pin { pin, level } => {
                let seconds = self.simulated_seconds();
                if let Some(p) = &mut self.probe {
                    p.edge(self.now, seconds, pin.0, level);
                }
            }
            EventKind::SerialByte {
                component,
                byte,
                flags,
                incoming,
            } => {
                let seconds = self.simulated_seconds();
                if let Some(p) = &mut self.probe {
                    if p.uart {
                        if let Some((name, _)) = self
                            .component_names
                            .iter()
                            .find(|(_, cid)| **cid == component)
                        {
                            p.push(
                                self.now,
                                seconds,
                                name,
                                Value::UartByte {
                                    incoming,
                                    byte,
                                    flags,
                                },
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }
}
