//! Static pin/AF topology and digital resolution; all names disappear at assembly.
mod board_wiring;
mod ethernet;
mod octo;
use super::digital::{resolve, Drive, Level, Pull};
use crate::board::{Board, PartId};
use crate::diagnostics::{SoftWarningKind, SoftWarnings, WarningSource};
use crate::ip::eth_f4::EthSignal;
use crate::ip::spi_v1::SpiSignal;
use crate::{
    chip::{DigitalConfig, Instance, ModelConfig, UsartSignal},
    component::{ComponentId, Effects},
    ip::component::Component,
    ConfigError,
};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Debug)]
struct SpiAf {
    pin: PinId,
    af: u8,
    peripheral: ComponentId,
    signal: SpiSignal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PinId(pub usize);
type Propagation = (
    Vec<(PinId, Level)>,
    Vec<ComponentId>,
    Vec<(ComponentId, Effects)>,
    Vec<(PartId, bool)>,
);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Signature {
    drive: Drive,
    pull: Pull,
    mode: u8,
    af: u8,
}
#[derive(Clone, Debug)]
struct Pin {
    component: ComponentId,
    port: u8,
    index: u8,
    net: usize,
    external: Drive,
    signature: Option<Signature>,
}
#[derive(Clone, Debug)]
struct Net {
    pins: Vec<PinId>,
    parts: Vec<(PartId, u8)>,
    board_pulls: Vec<Pull>,
    level: Level,
    dirty: bool,
    strong_conflict: bool,
}
#[derive(Clone, Copy, Debug)]
struct Af {
    pin: PinId,
    af: u8,
    peripheral: ComponentId,
    signal: UsartSignal,
    warned_unknown: Option<Level>,
}
#[derive(Clone, Debug)]
struct TimerAf {
    pin: PinId,
    af: u8,
    peripheral: ComponentId,
    channel: u8,
    complementary: bool,
}
#[derive(Clone, Debug)]
struct ExtiRoute {
    exti: ComponentId,
    syscfg: ComponentId,
    levels: [Level; 16],
    warned_unknown: [Option<Level>; 16],
}
impl ExtiRoute {
    fn observe(
        &mut self,
        line: u8,
        e: &crate::ip::exti::Exti,
        now: u64,
        warnings: &mut SoftWarnings,
    ) {
        let level = self.levels[line as usize];
        let unknown = (e.monitors_line(line) && level.as_bool().is_none()).then_some(level);
        if let Some(level) = unknown.filter(|x| Some(*x) != self.warned_unknown[line as usize]) {
            warnings.record(
                now,
                WarningSource::Exti {
                    component: self.exti,
                    line,
                },
                SoftWarningKind::UnknownExtiInput { level },
            );
        }
        self.warned_unknown[line as usize] = unknown;
    }
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct BatchedSpiPin {
    pub pin: PinId,
    pub net: usize,
    pub signal: SpiSignal,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct FastSpiTarget {
    pub sck: BatchedSpiPin,
    pub mosi: BatchedSpiPin,
    pub part: PartId,
    pub scl_port: u8,
    pub sda_port: u8,
}

#[derive(Clone, Copy, Debug)]
enum OutputRoute {
    Uart(usize),
    Timer(usize),
    Spi(usize),
    I2c(usize),
    Eth(usize),
}

#[derive(Clone, Debug)]
pub(crate) struct PinMux {
    // Pure index into the immutable bindings. No sampled levels, drives or
    // time are cached; no additional state to serialize for a checkpoint.
    outputs: std::sync::Arc<[[Option<OutputRoute>; 16]]>,

    eth_af: Vec<(PinId, u8, ComponentId, EthSignal)>,
    chip_nets: Vec<Vec<PinId>>,
    i2c_af: Vec<(PinId, u8, ComponentId, u8)>,
    names: BTreeMap<String, PinId>,
    pins: Vec<Pin>,
    nets: Vec<Net>,
    af: Vec<Af>,
    timer_af: Vec<TimerAf>,
    spi_af: Vec<SpiAf>,
    component_pins: Vec<Vec<PinId>>,
    timer_unknown: BTreeMap<(ComponentId, u8), Level>,
    i2c_unknown: BTreeMap<(ComponentId, u8), Level>,
    spi_unknown: BTreeMap<(ComponentId, SpiSignal), Level>,
    now: u64,
    exti: Vec<ExtiRoute>,
}
impl PinMux {
    pub(crate) fn new(instances: &[Instance], config: &DigitalConfig) -> Result<Self, ConfigError> {
        let mut names = BTreeMap::new();
        let mut pins = Vec::new();
        let mut ports = BTreeSet::new();
        for (i, instance) in instances.iter().enumerate() {
            if let ModelConfig::Gpio(p) = instance.model {
                if !ports.insert(p.port) {
                    return Err(ConfigError::new(
                        format!("instances[{i}].gpio.port"),
                        "duplicate port number",
                    ));
                }
                for index in 0..16 {
                    if config
                        .bonded
                        .get(&p.port)
                        .is_some_and(|mask| mask & (1u16 << index) == 0)
                    {
                        continue;
                    }
                    let id = PinId(pins.len());
                    names.insert(format!("{}.{index}", instance.name), id);
                    pins.push(Pin {
                        component: ComponentId(i),
                        port: p.port,
                        index,
                        net: usize::MAX,
                        external: Drive::HighZ,
                        signature: None,
                    });
                }
            }
        }
        let mut nets = Vec::new();
        let mut seen = BTreeSet::new();
        for (i, group) in config.nets.iter().enumerate() {
            let path = format!("digital.nets[{i}]");
            if group.len() < 2 {
                return Err(ConfigError::new(&path, "net requires at least two pins"));
            }
            let mut members = Vec::new();
            for name in group {
                let id = *names
                    .get(name)
                    .ok_or_else(|| ConfigError::new(&path, "unknown pin"))?;
                if !seen.insert(id) {
                    return Err(ConfigError::new(&path, "duplicate pin membership"));
                }
                pins[id.0].net = nets.len();
                members.push(id);
            }
            nets.push(Net {
                pins: members,
                parts: Vec::new(),
                board_pulls: Vec::new(),
                level: Level::Floating,
                dirty: false,
                strong_conflict: false,
            });
        }
        for (i, pin) in pins.iter_mut().enumerate() {
            if pin.net == usize::MAX {
                pin.net = nets.len();
                nets.push(Net {
                    pins: vec![PinId(i)],
                    parts: Vec::new(),
                    board_pulls: Vec::new(),
                    level: Level::Floating,
                    dirty: false,
                    strong_conflict: false,
                });
            }
        }
        let component = |name: &str| {
            instances
                .iter()
                .position(|i| i.name == name)
                .map(ComponentId)
        };
        let mut af = Vec::new();
        let mut af_keys = BTreeSet::new();

        for (i, b) in config.af.iter().enumerate() {
            let path = format!("digital.af[{i}]");
            let pin = *names
                .get(&b.pin)
                .ok_or_else(|| ConfigError::new(&path, "unknown GPIO pin"))?;
            let peripheral = component(&b.peripheral)
                .ok_or_else(|| ConfigError::new(&path, "unknown peripheral"))?;
            if b.af > 15
                || !matches!(
                    instances[peripheral.0].model,
                    ModelConfig::Usart(_) | ModelConfig::UsartV2 | ModelConfig::Lpuart
                )
            {
                return Err(ConfigError::new(&path, "invalid AF or non-USART endpoint"));
            }
            if !af_keys.insert((pin, b.af)) {
                return Err(ConfigError::new(&path, "duplicate AF endpoint"));
            }
            af.push(Af {
                pin,
                af: b.af,
                peripheral,
                signal: b.signal,
                warned_unknown: None,
            });
        }
        let mut timer_af = Vec::new();

        for (i, b) in config.timer_af.iter().enumerate() {
            let path = format!("digital.timer_af[{i}]");
            let pin = *names
                .get(&b.pin)
                .ok_or_else(|| ConfigError::new(&path, "unknown GPIO pin"))?;
            let peripheral =
                component(&b.peripheral).ok_or_else(|| ConfigError::new(&path, "unknown Timer"))?;
            let valid = match instances[peripheral.0].model {
                ModelConfig::Timer(p) => {
                    b.channel < p.channels
                        && (!b.complementary
                            || p.advanced.is_some_and(|mask| mask & (1 << b.channel) != 0))
                }
                ModelConfig::Lptim => b.channel < 2 && !b.complementary,
                _ => false,
            };
            if !valid || b.af > 15 || !af_keys.insert((pin, b.af)) {
                return Err(ConfigError::new(
                    &path,
                    "invalid or duplicate timer AF endpoint",
                ));
            }
            timer_af.push(TimerAf {
                pin,
                af: b.af,
                peripheral,
                channel: b.channel,
                complementary: b.complementary,
            });
        }
        let mut exti = Vec::new();
        let mut i2c_af = Vec::new();
        for (i, b) in config.i2c_af.iter().enumerate() {
            let path = format!("digital.i2c_af[{i}]");
            let pin = *names
                .get(&b.pin)
                .ok_or_else(|| ConfigError::new(&path, "unknown GPIO pin"))?;
            let peripheral =
                component(&b.peripheral).ok_or_else(|| ConfigError::new(&path, "unknown I2C"))?;
            if b.af > 15
                || b.port > 1
                || !matches!(
                    instances[peripheral.0].model,
                    ModelConfig::I2c | ModelConfig::I2cV1
                )
                || !af_keys.insert((pin, b.af))
            {
                return Err(ConfigError::new(&path, "invalid or duplicate I2C endpoint"));
            }
            i2c_af.push((pin, b.af, peripheral, b.port));
        }
        let mut eth_af = Vec::new();
        for (i, b) in config.eth_af.iter().enumerate() {
            let path = format!("digital.eth_af[{i}]");
            let pin = *names
                .get(&b.pin)
                .ok_or_else(|| ConfigError::new(&path, "unknown GPIO pin"))?;
            let peripheral = component(&b.peripheral)
                .ok_or_else(|| ConfigError::new(&path, "unknown Ethernet instance"))?;
            if b.af > 15
                || !matches!(
                    instances[peripheral.0].model,
                    ModelConfig::Eth(_) | ModelConfig::EthQos
                )
                || !af_keys.insert((pin, b.af))
            {
                return Err(ConfigError::new(
                    &path,
                    "invalid Ethernet endpoint or duplicate AF",
                ));
            }
            eth_af.push((pin, b.af, peripheral, b.signal));
        }
        let mut spi_af = Vec::new();
        for (i, b) in config.spi_af.iter().enumerate() {
            let path = format!("digital.spi_af[{i}]");
            let pin = *names
                .get(&b.pin)
                .ok_or_else(|| ConfigError::new(&path, "unknown GPIO pin"))?;
            let peripheral =
                component(&b.peripheral).ok_or_else(|| ConfigError::new(&path, "unknown SPI"))?;
            if b.af > 15
                || !matches!(
                    instances[peripheral.0].model,
                    ModelConfig::SpiV1 | ModelConfig::SpiV2 { .. }
                )
                || !af_keys.insert((pin, b.af))
            {
                return Err(ConfigError::new(
                    &path,
                    "invalid SPI endpoint or duplicate AF",
                ));
            }
            spi_af.push(SpiAf {
                pin,
                af: b.af,
                peripheral,
                signal: b.signal,
            });
        }
        let mut seen = BTreeSet::new();
        for (i, b) in config.exti.iter().enumerate() {
            let path = format!("digital.exti[{i}]");
            let e = component(&b.exti).ok_or_else(|| ConfigError::new(&path, "unknown EXTI"))?;
            let s =
                component(&b.syscfg).ok_or_else(|| ConfigError::new(&path, "unknown SYSCFG"))?;
            let valid = match instances[e.0].model {
                ModelConfig::Exti(_) => matches!(instances[s.0].model, ModelConfig::Syscfg(_)),
                ModelConfig::ExtiV2 => e == s,
                _ => false,
            };
            if !valid || !seen.insert(e) {
                return Err(ConfigError::new(&path, "invalid or duplicate EXTI binding"));
            }
            exti.push(ExtiRoute {
                exti: e,
                syscfg: s,
                levels: [Level::Floating; 16],
                warned_unknown: [None; 16],
            });
        }
        // af_keys above rejects duplicate (pin, AF) across all protocols.
        let mut outputs = vec![[None; 16]; pins.len()];
        for (i, b) in af.iter().enumerate() {
            if b.signal == UsartSignal::Tx {
                outputs[b.pin.0][b.af as usize] = Some(OutputRoute::Uart(i));
            }
        }
        for (i, b) in timer_af.iter().enumerate() {
            outputs[b.pin.0][b.af as usize] = Some(OutputRoute::Timer(i));
        }
        for (i, b) in spi_af.iter().enumerate() {
            outputs[b.pin.0][b.af as usize] = Some(OutputRoute::Spi(i));
        }
        for (i, &(pin, af, _, _)) in i2c_af.iter().enumerate() {
            outputs[pin.0][af as usize] = Some(OutputRoute::I2c(i));
        }
        for (i, &(pin, af, _, _)) in eth_af.iter().enumerate() {
            outputs[pin.0][af as usize] = Some(OutputRoute::Eth(i));
        }
        let chip_nets = nets.iter().map(|net| net.pins.clone()).collect();
        let mut component_pin_sets = vec![BTreeSet::new(); instances.len()];
        for (i, pin) in pins.iter().enumerate() {
            component_pin_sets[pin.component.0].insert(PinId(i));
        }
        for b in &af {
            component_pin_sets[b.peripheral.0].insert(b.pin);
        }
        for b in &timer_af {
            component_pin_sets[b.peripheral.0].insert(b.pin);
        }
        for b in &spi_af {
            component_pin_sets[b.peripheral.0].insert(b.pin);
        }
        for &(pin, _, ip, _) in &i2c_af {
            component_pin_sets[ip.0].insert(pin);
        }
        for &(pin, _, ip, _) in &eth_af {
            component_pin_sets[ip.0].insert(pin);
        }
        let component_pins: Vec<Vec<PinId>> = component_pin_sets
            .into_iter()
            .map(|s| s.into_iter().collect())
            .collect();
        Ok(Self {
            outputs: outputs.into(),
            eth_af,
            chip_nets,
            names,
            i2c_af,
            spi_af,
            pins,
            nets,
            af,
            timer_af,
            component_pins,

            timer_unknown: BTreeMap::new(),
            i2c_unknown: BTreeMap::new(),
            spi_unknown: BTreeMap::new(),
            now: 0,
            exti,
        })
    }
    pub(crate) fn pin_id(&self, name: &str) -> Option<PinId> {
        self.names.get(name).copied().or_else(|| {
            let label = name.strip_prefix("mcu.P")?;
            let (&port, index) = label.as_bytes().split_first()?;
            let port = port.checked_sub(b'A')?;
            let index = std::str::from_utf8(index).ok()?.parse::<u8>().ok()?;
            self.pins
                .iter()
                .position(|p| p.port == port && p.index == index)
                .map(PinId)
        })
    }
    pub(crate) fn level(&self, pin: PinId) -> Level {
        self.nets[self.pins[pin.0].net].level
    }
    pub(crate) fn analog_value(
        &self,
        pin: PinId,
        components: &[Component],
        values: &BTreeMap<PinId, crate::ip::adc::AnalogValue>,
        vdda: f64,
        board: &Board,
        seconds: f64,
    ) -> crate::ip::adc::AnalogValue {
        use crate::ip::adc::AnalogValue as A;
        let p = &self.pins[pin.0];
        let Component::Gpio(g) = &components[p.component.0] else {
            unreachable!()
        };
        if g.mode(p.index) != 3 {
            return A::Disconnected;
        }
        let mut result = self.nets[p.net]
            .parts
            .iter()
            .find_map(|&(id, _)| {
                board
                    .get(id)
                    .ok()?
                    .generator()
                    .map(|g| A::Volts(g.volts(seconds)))
            })
            .unwrap_or(A::Floating);
        for id in &self.nets[p.net].pins {
            match values.get(id).copied().unwrap_or(A::Floating) {
                A::Floating | A::Disconnected => {}
                v => {
                    if result == A::Floating {
                        result = v;
                    } else if result != v {
                        return A::Conflict;
                    }
                }
            }
        }
        if result == A::Floating {
            for id in &self.nets[p.net].pins {
                let v = match self.pins[id.0].external {
                    Drive::High => A::Volts(vdda),
                    Drive::Low => A::Volts(0.0),
                    _ => continue,
                };
                if result == A::Floating {
                    result = v;
                } else if result != v {
                    return A::Conflict;
                }
            }
        }
        result
    }
    /// Each USARTv1 access unconditionally re-delivers all RX candidates.
    /// Count only private nets, with no clocked alternative consumers or
    /// time-dependent drivers. A real delivery must still witness the cost.
    pub(crate) fn uart_poll_cost(&self, id: ComponentId, enabled: &[bool]) -> Option<usize> {
        let mut cost = 0;
        for b in self.af.iter().filter(|b| b.peripheral == id) {
            let pin = b.pin;
            if self
                .timer_af
                .iter()
                .any(|a| a.pin == pin && enabled[a.peripheral.0])
            {
                return None;
            }
            if b.signal != UsartSignal::Rx {
                continue;
            }
            let net = self.pins[pin.0].net;
            let n = &self.nets[net];
            if n.pins.len() != 1
                || !n.parts.is_empty()
                || n.dirty
                || self.has_attached_net(net)
                || self
                    .spi_af
                    .iter()
                    .any(|a| a.pin == pin && enabled[a.peripheral.0])
                || self
                    .i2c_af
                    .iter()
                    .any(|&(p, _, i, _)| p == pin && enabled[i.0])
                || self
                    .af
                    .iter()
                    .any(|a| a.pin == pin && a.peripheral != id && enabled[a.peripheral.0])
            {
                return None;
            }
            cost += 1;
        }
        (cost > 0).then_some(cost)
    }
    pub(crate) fn uart_routes(
        &self,
        id: ComponentId,
        components: &[Component],
    ) -> Vec<crate::monitor::Route> {
        self.af
            .iter()
            .filter(|b| b.peripheral == id && self.wired_af(b.pin, b.af, components))
            .map(|b| {
                let pin = &self.pins[b.pin.0];
                crate::monitor::Route {
                    pin: format!("P{}{}", char::from(b'A' + pin.port), pin.index),
                    af: b.af,
                    tx: b.signal == UsartSignal::Tx,
                    level: self.level(b.pin),
                }
            })
            .collect()
    }
    pub(crate) fn wired_af(&self, pin: PinId, af: u8, components: &[Component]) -> bool {
        let p = &self.pins[pin.0];
        matches!(&components[p.component.0],Component::Gpio(g) if g.mode(p.index)==2 && g.alternate(p.index)==af)
    }
    pub(crate) fn analog_mode(&self, pin: PinId, components: &[Component]) -> bool {
        let p = &self.pins[pin.0];
        matches!(&components[p.component.0],Component::Gpio(g) if g.mode(p.index)==3)
    }
    pub(crate) fn unknown_gpio_read(
        &self,
        component: ComponentId,
        offset: u32,
        width: crate::component::Width,
        components: &[Component],
    ) -> Vec<(PinId, Level)> {
        if offset & !3 != crate::ip::gpio::IDR {
            return Vec::new();
        }
        let first = (offset & 3) * 8;
        let bits = match width {
            crate::component::Width::Byte => 8,
            crate::component::Width::Half => 16,
            crate::component::Width::Word => 32,
        };
        self.pins
            .iter()
            .enumerate()
            .filter_map(|(index, pin)| {
                if pin.component != component
                    || u32::from(pin.index) < first
                    || u32::from(pin.index) >= first + bits
                {
                    return None;
                }
                let Component::Gpio(g) = &components[component.0] else {
                    return None;
                };
                let level = self.level(PinId(index));
                (g.mode(pin.index) != 3 && level.as_bool().is_none())
                    .then_some((PinId(index), level))
            })
            .collect()
    }
    fn has_attached_net(&self, _net: usize) -> bool {
        #[allow(unreachable_code)]
        false
    }
    fn signature(&self, id: PinId, components: &[Component]) -> Signature {
        let pin = &self.pins[id.0];
        let Component::Gpio(g) = &components[pin.component.0] else {
            unreachable!()
        };
        let mode = g.mode(pin.index);
        let af = g.alternate(pin.index);
        let route = if mode == 2 {
            self.outputs[id.0][af as usize]
        } else {
            None
        };
        let alternate = match route {
            None => Drive::HighZ,
            Some(OutputRoute::Uart(i)) => {
                let b = &self.af[i];
                match &components[b.peripheral.0] {
                    Component::Usart(u) => u.tx_drive(),
                    Component::UsartV2(u) => u.tx_drive(),
                    _ => unreachable!(),
                }
            }
            Some(OutputRoute::Timer(i)) => {
                let b = &self.timer_af[i];
                let level = match &components[b.peripheral.0] {
                    Component::Timer(t) => {
                        t.output(usize::from(b.channel), b.complementary, self.now)
                    }
                    Component::Lptim(t) => t.output(usize::from(b.channel)),
                    _ => unreachable!(),
                };
                match level {
                    Some(true) => Drive::High,
                    Some(false) => Drive::Low,
                    None => Drive::HighZ,
                }
            }
            Some(OutputRoute::Spi(i)) => {
                let b = &self.spi_af[i];
                match components[b.peripheral.0].spi_drive(b.signal) {
                    Some(true) => Drive::High,
                    Some(false) => Drive::Low,
                    None => Drive::HighZ,
                }
            }
            Some(OutputRoute::I2c(i)) => {
                let (_, _, ip, port) = &self.i2c_af[i];
                let drive = match &components[ip.0] {
                    Component::I2c(m) => m.drive(*port),
                    Component::I2cV1(m) => m.drive(*port),
                    _ => unreachable!(),
                };
                if drive == Some(false) {
                    Drive::Low
                } else {
                    Drive::HighZ
                }
            }
            Some(OutputRoute::Eth(i)) => {
                let (_, _, ip, signal) = &self.eth_af[i];
                let Component::Eth(eth) = &components[ip.0] else {
                    unreachable!()
                };
                eth.drive(*signal)
            }
        };
        Signature {
            drive: g.drive(pin.index, alternate),
            pull: g.pull(pin.index),
            mode,
            af,
        }
    }
    fn dirty(&mut self, net: usize, queue: &mut Vec<usize>) {
        if !self.nets[net].dirty {
            self.nets[net].dirty = true;
            queue.push(net);
        }
    }
    pub(crate) fn refresh(
        &mut self,
        id: ComponentId,
        components: &[Component],
        now: u64,
    ) -> Vec<usize> {
        self.now = now;
        let mut queue = Vec::new();
        if matches!(components[id.0], Component::Rcc(_)) {
            for i in 0..self.pins.len() {
                let pin = PinId(i);
                let sig = self.signature(pin, components);
                if self.pins[i].signature != Some(sig) {
                    self.pins[i].signature = Some(sig);
                    self.dirty(self.pins[i].net, &mut queue);
                }
            }
        } else {
            for k in 0..self.component_pins[id.0].len() {
                let pin = self.component_pins[id.0][k];
                let sig = self.signature(pin, components);
                if self.pins[pin.0].signature != Some(sig) {
                    self.pins[pin.0].signature = Some(sig);
                    self.dirty(self.pins[pin.0].net, &mut queue);
                }
            }
        }
        // RE/UE changes and route changes must re-deliver the *current* digital level,
        // even when that network's electrical level itself did not change.
        let rx_nets: Vec<_> = self
            .af
            .iter()
            .filter(|b| b.peripheral == id && b.signal == UsartSignal::Rx)
            .map(|b| self.pins[b.pin.0].net)
            .collect();
        for net in rx_nets {
            self.dirty(net, &mut queue);
        }
        if matches!(components[id.0], Component::Syscfg(_))
            || self.exti.iter().any(|b| b.syscfg == id && b.exti == id)
        {
            for net in 0..self.nets.len() {
                self.dirty(net, &mut queue);
            }
        }
        queue
    }
    pub(crate) fn input(&mut self, pin: PinId, drive: Drive) -> Vec<usize> {
        self.pins[pin.0].external = drive;
        let mut queue = Vec::new();
        self.dirty(self.pins[pin.0].net, &mut queue);
        queue
    }
    /// Check whether an SPI master may defer edge propagation and return its active output pins.
    pub(crate) fn spi_batch_pins(
        &self,
        id: ComponentId,
        components: &[Component],
        board: &Board,
    ) -> Option<Vec<BatchedSpiPin>> {
        let outputs = match &components[id.0] {
            Component::SpiV1(s) if s.batchable() => s.batch_outputs(),
            Component::SpiV2(s) if s.batchable() => s.batch_outputs(),
            _ => return None,
        };
        let mut result = Vec::new();
        for b in &self.spi_af {
            if b.peripheral != id {
                continue;
            }
            let pin = &self.pins[b.pin.0];
            let Component::Gpio(g) = &components[pin.component.0] else {
                unreachable!()
            };
            if g.mode(pin.index) != 2 || g.alternate(pin.index) != b.af {
                continue;
            }
            if !outputs.contains(&b.signal) {
                return None;
            }
            let net = &self.nets[pin.net];
            if net.pins.len() != 1
                || self.has_attached_net(pin.net)
                || pin.external != Drive::HighZ
                || net.dirty
                || net.strong_conflict
                || net.level.as_bool().is_none()
            {
                return None;
            }
            for binding in &self.exti {
                let port = match &components[binding.syscfg.0] {
                    Component::Syscfg(s) => s.selected_port(pin.index),
                    Component::Exti(e) => e.selected_port(pin.index).expect("validated EXTI"),
                    _ => unreachable!(),
                };
                if port == pin.port {
                    let Component::Exti(e) = &components[binding.exti.0] else {
                        unreachable!()
                    };
                    if e.observes_line(pin.index) {
                        return None;
                    }
                }
            }
            for &(part, port) in &net.parts {
                let Ok(p) = board.get(part) else {
                    return None;
                };
                if p.pins()[usize::from(port)].direction != crate::parts::PinDirection::Input {
                    return None;
                }
            }
            result.push(BatchedSpiPin {
                pin: b.pin,
                net: pin.net,
                signal: b.signal,
            });
        }
        result.sort_by_key(|p| p.pin.0);
        Some(result)
    }
    /// Check whether a batched SPI master connects point-to-point to a single
    /// receive-only fast-SPI display part (e.g. ST7789) with no other parts,
    /// no extra MCU pins, no EXTI observers, and no cluster attachments.
    pub(crate) fn spi_fast_target(
        &self,
        pins: &[BatchedSpiPin],
        board: &Board,
    ) -> Option<FastSpiTarget> {
        let mut sck: Option<BatchedSpiPin> = None;
        let mut mosi: Option<BatchedSpiPin> = None;
        for &bp in pins {
            match bp.signal {
                SpiSignal::Sck => {
                    if sck.is_some() {
                        return None;
                    }
                    sck = Some(bp);
                }
                SpiSignal::Mosi => {
                    if mosi.is_some() {
                        return None;
                    }
                    mosi = Some(bp);
                }
                SpiSignal::Nss => {
                    // Hardware NSS is still fine as long as its net has no non-input / unknown parts,
                    // which `spi_batch_pins` already checked; fall back if hardware NSS drives a part
                    // that needs per-edge timing on NSS changes during transfer (NSS only changes on SPE).
                    if !self.nets[bp.net].parts.is_empty() {
                        return None;
                    }
                }
                SpiSignal::Miso => return None,
            }
        }
        let (sck, mosi) = (sck?, mosi?);
        let sck_net = &self.nets[sck.net];
        let mosi_net = &self.nets[mosi.net];
        if sck_net.parts.len() != 1 || mosi_net.parts.len() != 1 {
            return None;
        }
        let (part, scl_port) = sck_net.parts[0];
        let (part2, sda_port) = mosi_net.parts[0];
        if part != part2 {
            return None;
        }
        let model = board.get(part).ok()?;
        if !model.is_fast_spi_rx_only(scl_port, sda_port) {
            return None;
        }
        Some(FastSpiTarget {
            sck,
            mosi,
            part,
            scl_port,
            sda_port,
        })
    }
    /// Synchronize pin/net/GPIO/EXTI shadow levels after a transaction-level fast SPI burst
    /// so any subsequent fallback to per-edge mode or GPIO read observes exact final levels.
    pub(crate) fn sync_fast_spi_pins(
        &mut self,
        id: ComponentId,
        target: FastSpiTarget,
        components: &mut [Component],
        now: u64,
        final_sck: bool,
        final_mosi: bool,
    ) {
        self.now = now;
        for (bp, drive_high) in [(target.sck, final_sck), (target.mosi, final_mosi)] {
            let alt = if drive_high { Drive::High } else { Drive::Low };
            let (comp, idx, port) = {
                let p = &self.pins[bp.pin.0];
                (p.component, p.index, p.port)
            };
            let sig = {
                let Component::Gpio(g) = &components[comp.0] else {
                    unreachable!()
                };
                Signature {
                    drive: g.drive(idx, alt),
                    pull: g.pull(idx),
                    mode: g.mode(idx),
                    af: g.alternate(idx),
                }
            };
            self.pins[bp.pin.0].signature = Some(sig);
            let level = if self.nets[bp.net].board_pulls.is_empty() {
                resolve(&[sig.drive], &[sig.pull])
            } else {
                let mut pulls = self.nets[bp.net].board_pulls.clone();
                pulls.push(sig.pull);
                resolve(&[sig.drive], &pulls)
            };
            self.nets[bp.net].level = level;
            {
                let Component::Gpio(g) = &mut components[comp.0] else {
                    unreachable!()
                };
                g.sample(idx, level);
            }
            components[id.0].spi_input(bp.signal, level.as_bool(), now);
            for binding in &mut self.exti {
                let selected = match &components[binding.syscfg.0] {
                    Component::Syscfg(s) => s.selected_port(idx),
                    Component::Exti(e) => e.selected_port(idx).expect("validated EXTI"),
                    _ => unreachable!(),
                };
                if selected == port {
                    binding.levels[idx as usize] = level;
                }
            }
        }
    }
    /// Replay output pin changes of one batched SPI step without re-resolving unrelated pins.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn replay_spi_pins(
        &mut self,
        id: ComponentId,
        pins: &[BatchedSpiPin],
        components: &mut [Component],
        board: &mut Board,
        now: u64,
        hz: u64,
        warnings: &mut SoftWarnings,
        changes: &mut Vec<(PinId, Level)>,
        part_effects: &mut Vec<(PartId, bool)>,
    ) {
        self.now = now;
        changes.clear();
        part_effects.clear();
        for &bp in pins {
            let alt = match components[id.0].spi_drive(bp.signal) {
                Some(true) => Drive::High,
                Some(false) => Drive::Low,
                None => Drive::HighZ,
            };
            let (comp, idx, port) = {
                let p = &self.pins[bp.pin.0];
                (p.component, p.index, p.port)
            };
            let sig = {
                let Component::Gpio(g) = &components[comp.0] else {
                    unreachable!()
                };
                Signature {
                    drive: g.drive(idx, alt),
                    pull: g.pull(idx),
                    mode: g.mode(idx),
                    af: g.alternate(idx),
                }
            };
            if self.pins[bp.pin.0].signature == Some(sig) {
                continue;
            }
            self.pins[bp.pin.0].signature = Some(sig);
            let level = if self.nets[bp.net].board_pulls.is_empty() {
                resolve(&[sig.drive], &[sig.pull])
            } else {
                let mut pulls = self.nets[bp.net].board_pulls.clone();
                pulls.push(sig.pull);
                resolve(&[sig.drive], &pulls)
            };
            let changed = level != self.nets[bp.net].level;
            self.nets[bp.net].level = level;
            {
                let Component::Gpio(g) = &mut components[comp.0] else {
                    unreachable!()
                };
                g.sample(idx, level);
            }
            if changed {
                changes.push((bp.pin, level));
            }
            components[id.0].spi_input(bp.signal, level.as_bool(), now);
            for binding in &mut self.exti {
                let selected = match &components[binding.syscfg.0] {
                    Component::Syscfg(s) => s.selected_port(idx),
                    Component::Exti(e) => e.selected_port(idx).expect("validated EXTI"),
                    _ => unreachable!(),
                };
                if selected == port {
                    binding.levels[idx as usize] = level;
                }
            }
            for &(part, pport) in &self.nets[bp.net].parts {
                let d = board.deliver(part, pport, level, now, hz, warnings);
                part_effects.push((part, d));
            }
        }
    }
    pub(crate) fn observe_monitor(
        &mut self,
        id: ComponentId,
        components: &[Component],
        now: u64,
        warnings: &mut SoftWarnings,
    ) {
        if matches!(components[id.0], Component::SpiV1(_) | Component::SpiV2(_)) {
            for signal in [
                SpiSignal::Nss,
                SpiSignal::Sck,
                SpiSignal::Miso,
                SpiSignal::Mosi,
            ] {
                let (level, routed) = self.spi_input_level(id, signal, components);
                let key = (id, signal);
                if routed
                    && components[id.0].spi_consumes_input(signal)
                    && level.as_bool().is_none()
                {
                    if self.spi_unknown.get(&key) != Some(&level) {
                        warnings.record(
                            now,
                            WarningSource::Component(id),
                            SoftWarningKind::UnknownSpiInput { signal, level },
                        );
                    }
                    self.spi_unknown.insert(key, level);
                } else {
                    self.spi_unknown.remove(&key);
                }
            }
        }
        let i2c_inputs = match &components[id.0] {
            Component::I2c(i) => Some(i.inputs_enabled()),
            Component::I2cV1(i) => Some(i.inputs_enabled()),
            _ => None,
        };
        if let Some(enabled) = i2c_inputs {
            for port in 0..2 {
                let (level, routed) = self.i2c_input_level(id, port, components);
                let key = (id, port);
                if routed && enabled && level.as_bool().is_none() {
                    if self.i2c_unknown.get(&key) != Some(&level) {
                        warnings.record(
                            now,
                            WarningSource::Component(id),
                            SoftWarningKind::UnknownI2cInput { port, level },
                        );
                    }
                    self.i2c_unknown.insert(key, level);
                } else {
                    self.i2c_unknown.remove(&key);
                }
            }
        }
        if let Component::Exti(e) = &components[id.0] {
            for binding in self.exti.iter_mut().filter(|b| b.exti == id) {
                for line in 0..16 {
                    binding.observe(line, e, now, warnings);
                }
            }
        }
        if let Component::Timer(t) = &components[id.0] {
            let channels: BTreeSet<_> = self
                .timer_af
                .iter()
                .filter(|b| b.peripheral == id && !b.complementary)
                .map(|b| b.channel)
                .collect();
            for ch in channels {
                let (level, routed) = self.timer_input_level(id, ch, components);
                let key = (id, ch);
                if routed && t.consumes_input(usize::from(ch)) && level.as_bool().is_none() {
                    if self.timer_unknown.get(&key) != Some(&level) {
                        warnings.record(
                            now,
                            WarningSource::Component(id),
                            SoftWarningKind::UnknownTimerInput { channel: ch, level },
                        );
                    }
                    self.timer_unknown.insert(key, level);
                } else {
                    self.timer_unknown.remove(&key);
                }
            }
        }
    }
    fn spi_input_level(
        &self,
        id: ComponentId,
        signal: SpiSignal,
        components: &[Component],
    ) -> (Level, bool) {
        let mut levels = self
            .spi_af
            .iter()
            .filter(|b| b.peripheral == id && b.signal == signal)
            .filter_map(|b| {
                let pin = &self.pins[b.pin.0];
                let Component::Gpio(g) = &components[pin.component.0] else {
                    unreachable!()
                };
                (g.mode(pin.index) == 2 && g.alternate(pin.index) == b.af)
                    .then_some(self.nets[pin.net].level)
            });
        let Some(first) = levels.next() else {
            return (Level::Floating, false);
        };
        (
            if levels.all(|l| l == first) {
                first
            } else {
                Level::Conflict
            },
            true,
        )
    }
    fn i2c_input_level(
        &self,
        id: ComponentId,
        port: u8,
        components: &[Component],
    ) -> (Level, bool) {
        let mut levels = self
            .i2c_af
            .iter()
            .filter(|(_, _, ip, p)| *ip == id && *p == port)
            .filter_map(|(p, af, _, _)| {
                let pin = &self.pins[p.0];
                let Component::Gpio(g) = &components[pin.component.0] else {
                    unreachable!()
                };
                (g.mode(pin.index) == 2 && g.alternate(pin.index) == *af)
                    .then_some(self.nets[pin.net].level)
            });
        let Some(first) = levels.next() else {
            return (Level::Floating, false);
        };
        (
            if levels.all(|l| l == first) {
                first
            } else {
                Level::Conflict
            },
            true,
        )
    }
    fn timer_input_level(
        &self,
        id: ComponentId,
        ch: u8,
        components: &[Component],
    ) -> (Level, bool) {
        let mut levels = self
            .timer_af
            .iter()
            .filter(|b| b.peripheral == id && b.channel == ch && !b.complementary)
            .filter_map(|b| {
                let pin = &self.pins[b.pin.0];
                let Component::Gpio(g) = &components[pin.component.0] else {
                    unreachable!()
                };
                (g.mode(pin.index) == 2 && g.alternate(pin.index) == b.af)
                    .then_some(self.nets[pin.net].level)
            });
        let Some(first) = levels.next() else {
            return (Level::Floating, false);
        };
        (
            if levels.all(|l| l == first) {
                first
            } else {
                Level::Conflict
            },
            true,
        )
    }
    pub(crate) fn reset_timer_inputs(
        &self,
        id: ComponentId,
        components: &mut [Component],
        now: u64,
    ) {
        if !matches!(components[id.0], Component::Timer(_)) {
            return;
        }
        let levels: Vec<_> = (0..4)
            .map(|ch| self.timer_input_level(id, ch, components).0.as_bool())
            .collect();
        let Component::Timer(t) = &mut components[id.0] else {
            unreachable!()
        };
        for (ch, level) in levels.into_iter().enumerate() {
            t.input(ch, level, now);
        }
    }
    /// One queue unit resolves one finite static net, samples its endpoints, and fans out.
    pub(crate) fn propagate(
        &mut self,
        net: usize,
        components: &mut [Component],
        board: &mut Board,
        now: u64,
        hz: u64,
        warnings: &mut SoftWarnings,
    ) -> Propagation {
        self.now = now;
        self.nets[net].dirty = false;
        let mut drives = Vec::new();
        let mut pulls = self.nets[net].board_pulls.clone();
        for &id in &self.nets[net].pins {
            let pin = &self.pins[id.0];
            let s = self.signature(id, components);
            drives.push(s.drive);
            drives.push(pin.external);
            pulls.push(s.pull);
        }
        for &(part, port) in &self.nets[net].parts {
            drives.push(board.drive(part, port));
        }

        let level = resolve(&drives, &pulls);
        let strong_conflict = drives.contains(&Drive::High) && drives.contains(&Drive::Low);
        if strong_conflict && !self.nets[net].strong_conflict {
            for &(part, _) in &self.nets[net].parts {
                warnings.record(
                    now,
                    WarningSource::Part(part),
                    SoftWarningKind::StrongDriveConflict,
                );
            }
            for &pin in &self.nets[net].pins {
                warnings.record(
                    now,
                    WarningSource::Pin(pin),
                    SoftWarningKind::StrongDriveConflict,
                );
            }
        }
        self.nets[net].strong_conflict = strong_conflict;
        let changed = level != self.nets[net].level;
        self.nets[net].level = level;
        let mut changes = Vec::new();
        let mut affected = Vec::new();
        let mut timer_effects = Vec::new();
        for &id in &self.nets[net].pins {
            let pin = &self.pins[id.0];
            let Component::Gpio(g) = &mut components[pin.component.0] else {
                unreachable!()
            };
            g.sample(pin.index, level);
            if changed {
                changes.push((id, level));
            }
        }
        let mut rx_touched = BTreeSet::new();
        for b in &mut self.af {
            if self.pins[b.pin.0].net != net || b.signal != UsartSignal::Rx {
                continue;
            }
            let pin = &self.pins[b.pin.0];
            let Component::Gpio(g) = &components[pin.component.0] else {
                unreachable!()
            };
            let routed = g.mode(pin.index) == 2 && g.alternate(pin.index) == b.af;
            let delivered = if routed { level } else { Level::Floating };
            let enabled = match &components[b.peripheral.0] {
                Component::Usart(u) => u.external_rx_enabled(),
                Component::UsartV2(u) => u.external_rx_enabled(),
                _ => unreachable!(),
            };
            let unknown = (routed && enabled && delivered.as_bool().is_none()).then_some(delivered);
            if let Some(level) = unknown.filter(|x| Some(*x) != b.warned_unknown) {
                warnings.record(
                    now,
                    WarningSource::UartRx {
                        component: b.peripheral,
                        pin: b.pin,
                    },
                    SoftWarningKind::UnknownUartRx { level },
                );
            }
            b.warned_unknown = unknown;
            rx_touched.insert(b.peripheral);
        }
        for id in rx_touched {
            // An unselected candidate must not disconnect the selected pin.
            let mut inputs = self
                .af
                .iter()
                .filter(|b| b.peripheral == id && b.signal == UsartSignal::Rx)
                .filter_map(|b| {
                    let p = &self.pins[b.pin.0];
                    let Component::Gpio(g) = &components[p.component.0] else {
                        unreachable!()
                    };
                    (g.mode(p.index) == 2 && g.alternate(p.index) == b.af)
                        .then_some(self.nets[p.net].level)
                });
            let first = inputs.next().unwrap_or(Level::Floating);
            let level = if inputs.all(|v| v == first) {
                first
            } else {
                Level::Conflict
            };
            match &mut components[id.0] {
                Component::Usart(u) => u.rx_level(now, level),
                Component::UsartV2(u) => u.rx_level(now, level),
                _ => unreachable!(),
            }
            affected.push(id);
        }
        let touched: BTreeSet<_> = self
            .timer_af
            .iter()
            .filter(|b| self.pins[b.pin.0].net == net && !b.complementary)
            .map(|b| (b.peripheral, b.channel))
            .collect();
        let spi_touched: BTreeSet<_> = self
            .spi_af
            .iter()
            .filter(|b| self.pins[b.pin.0].net == net)
            .map(|b| b.peripheral)
            .collect();
        for id in spi_touched {
            self.observe_monitor(id, components, now, warnings);
            // Data roles before clock/select transitions: use resolved inputs.
            for signal in [
                SpiSignal::Miso,
                SpiSignal::Mosi,
                SpiSignal::Nss,
                SpiSignal::Sck,
            ] {
                let input = self.spi_input_level(id, signal, components).0.as_bool();
                components[id.0].spi_input(signal, input, now);
            }
            timer_effects.push((id, Effects::default()));
        }
        for (id, ch) in touched {
            if matches!(components[id.0], Component::Lptim(_)) {
                continue;
            }
            let input = self.timer_input_level(id, ch, components).0.as_bool();
            let Component::Timer(t) = &mut components[id.0] else {
                unreachable!()
            };
            let e = t.input(usize::from(ch), input, now);
            timer_effects.push((id, e));
        }
        for binding in &mut self.exti {
            // EXTI is a separate digital consumer.
            for line in 0..16u8 {
                let port = match &components[binding.syscfg.0] {
                    Component::Syscfg(s) => s.selected_port(line),
                    Component::Exti(e) => e.selected_port(line).expect("validated EXTI selector"),
                    _ => unreachable!(),
                };
                let level = self
                    .pins
                    .iter()
                    .find(|p| p.port == port && p.index == line)
                    .map(|p| {
                        let Component::Gpio(g) = &components[p.component.0] else {
                            unreachable!()
                        };
                        // Analog mode forces this pin's digital receiver low, not the raw net.
                        // Entering analog from high may therefore cause a configured falling
                        // edge; let the normal detector observe that configuration change.
                        if g.mode(p.index) == 3 {
                            Level::Low
                        } else {
                            self.nets[p.net].level
                        }
                    })
                    .unwrap_or(Level::Floating);
                let old = binding.levels[line as usize];
                binding.levels[line as usize] = level;
                let Component::Exti(e) = &mut components[binding.exti.0] else {
                    unreachable!()
                };
                binding.observe(line, e, now, warnings);
                if old != level {
                    e.edge(line, old, level);
                    affected.push(binding.exti);
                }
            }
        }
        let i2c_touched: BTreeSet<_> = self
            .i2c_af
            .iter()
            .filter(|(p, _, _, _)| self.pins[p.0].net == net)
            .map(|(_, _, ip, _)| *ip)
            .collect();
        for id in i2c_touched {
            self.observe_monitor(id, components, now, warnings);
            let values = [0, 1].map(|port| self.i2c_input_level(id, port, components).0.as_bool());
            match &mut components[id.0] {
                Component::I2c(m) => {
                    let [Some(scl), Some(sda)] = values else {
                        continue;
                    };
                    m.lines(scl, sda, now);
                }
                Component::I2cV1(m) => {
                    for (port, level) in values.into_iter().enumerate() {
                        m.input(port as u8, level, now);
                    }
                }
                _ => unreachable!(),
            }
            timer_effects.push((id, Effects::default()));
        }
        let eth_touched: BTreeSet<_> = self
            .eth_af
            .iter()
            .filter(|(p, _, _, signal)| self.pins[p.0].net == net && *signal == EthSignal::Mdio)
            .map(|(_, _, ip, _)| *ip)
            .collect();
        for id in eth_touched {
            let mut levels = self
                .eth_af
                .iter()
                .filter(|(_, _, ip, s)| *ip == id && *s == EthSignal::Mdio)
                .filter_map(|(p, af, _, _)| {
                    let pin = &self.pins[p.0];
                    let Component::Gpio(g) = &components[pin.component.0] else {
                        unreachable!()
                    };
                    (g.mode(pin.index) == 2 && g.alternate(pin.index) == *af)
                        .then_some(self.nets[pin.net].level.as_bool())
                });
            let first = levels.next().flatten();
            let value = if levels.all(|x| x == first) {
                first
            } else {
                None
            };
            let Component::Eth(eth) = &mut components[id.0] else {
                unreachable!()
            };
            eth.mdio_input(value);
        }
        affected.sort();
        affected.dedup();
        let mut part_effects = Vec::new();
        for &(part, port) in &self.nets[net].parts {
            let changed = board.deliver(part, port, level, now, hz, warnings);
            part_effects.push((part, changed));
        }
        (changes, affected, timer_effects, part_effects)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{chip::CortexM4Minimal, component::Width, EventKind, Machine};

    const PA_IDR: u64 = 0x4002_0010;
    const PB_MODER: u64 = 0x4002_0400;
    const PB_OTYPER: u64 = 0x4002_0404;
    const PB_ODR: u64 = 0x4002_0414;
    const PB_PUPDR: u64 = 0x4002_040c;
    const PB_IDR: u64 = 0x4002_0410;
    const EXTICR1: u64 = 0x4001_3808;
    const EXTI_IMR: u64 = 0x4001_3c00;
    const EXTI_RTSR: u64 = 0x4001_3c08;
    const EXTI_FTSR: u64 = 0x4001_3c0c;
    const EXTI_PR: u64 = 0x4001_3c14;

    fn write(machine: &mut Machine, address: u64, value: u32) {
        machine.write(address, value, Width::Word).unwrap();
        machine.advance_to(machine.position(), 10_000).unwrap();
    }

    fn configure_exti0(machine: &mut Machine, mode: u32) {
        machine.advance_to(0, 10_000).unwrap();
        write(machine, PB_PUPDR, 2);
        // PB0 is the EXTI0 source.
        write(machine, EXTICR1, 1);
        // Configure the receiver before enabling interrupts, isolating external edges
        // from the digital-level change caused by entering analog mode itself.
        write(machine, PB_MODER, mode);
        write(machine, EXTI_RTSR, 1);
        write(machine, EXTI_FTSR, 1);
        write(machine, EXTI_IMR, 1);
        write(machine, EXTI_PR, 1);
        machine.take_trace();
    }

    fn ready(mode: u32) -> Machine {
        let mut machine = Machine::new(CortexM4Minimal::io_peripherals()).unwrap();
        configure_exti0(&mut machine, mode);
        machine
    }

    #[test]
    fn analog_gpio_digital_receiver_does_not_forward_external_edges_to_exti() {
        let mut machine = ready(3);
        machine.schedule_pin(10, "gpiob.0", Drive::Low).unwrap();
        machine.schedule_pin(20, "gpiob.0", Drive::High).unwrap();
        machine.advance_to(20, 10_000).unwrap();
        assert_eq!(machine.pin_level("gpiob.0").unwrap(), Level::High);
        assert_eq!(machine.read(PB_IDR, Width::Word).unwrap() & 1, 0);
        assert_eq!(
            machine.read(EXTI_PR, Width::Word).unwrap() & 1,
            0,
            "analog mode disables the digital input buffer; external edges cannot reach EXTI"
        );
        assert_eq!(machine.irq_level(6), Some(false));
        let pin = machine.pin_id("gpiob.0").unwrap();
        let levels: Vec<_> = machine
            .take_trace()
            .into_iter()
            .filter_map(|event| match event.kind {
                EventKind::Pin { pin: actual, level } if actual == pin => {
                    Some((event.position, level))
                }
                _ => None,
            })
            .collect();
        assert_eq!(levels, vec![(10, Level::Low), (20, Level::High)]);

        // Returning to input with an externally high net may itself be a rising
        // configuration edge. Clear it before checking subsequent external edges.
        write(&mut machine, PB_MODER, 0);
        write(&mut machine, EXTI_PR, 1);
        machine.schedule_pin(30, "gpiob.0", Drive::Low).unwrap();
        machine.schedule_pin(40, "gpiob.0", Drive::High).unwrap();
        machine.advance_to(40, 10_000).unwrap();
        assert_eq!(machine.read(PB_IDR, Width::Word).unwrap() & 1, 1);
        assert_eq!(machine.read(EXTI_PR, Width::Word).unwrap() & 1, 1);
        assert_eq!(machine.irq_level(6), Some(true));
    }

    #[test]
    fn mode_changes_reach_exti_without_rewriting_the_raw_net() {
        let mut machine = ready(0);
        machine.schedule_pin(10, "gpiob.0", Drive::High).unwrap();
        machine.advance_to(10, 10_000).unwrap();
        write(&mut machine, EXTI_PR, 1);
        machine.take_trace();
        let pin = machine.pin_id("gpiob.0").unwrap();

        // FTSR is already enabled: forcing the high digital receiver low is a
        // configuration-induced falling edge even though the electrical net stays high.
        write(&mut machine, PB_MODER, 3);
        assert_eq!(machine.pin_level("gpiob.0").unwrap(), Level::High);
        assert_eq!(machine.peek(PB_IDR, Width::Word).unwrap() & 1, 0);
        assert_eq!(machine.peek(EXTI_PR, Width::Word).unwrap() & 1, 1);
        assert_eq!(machine.irq_level(6), Some(true));
        assert!(!machine.take_trace().iter().any(|event| {
            matches!(event.kind, EventKind::Pin { pin: actual, .. } if actual == pin)
        }));

        // Actual falling and rising external edges remain invisible while analog.
        write(&mut machine, EXTI_PR, 1);
        machine.schedule_pin(20, "gpiob.0", Drive::Low).unwrap();
        machine.schedule_pin(30, "gpiob.0", Drive::High).unwrap();
        machine.advance_to(30, 10_000).unwrap();
        assert_eq!(machine.peek(EXTI_PR, Width::Word).unwrap() & 1, 0);
        assert_eq!(machine.irq_level(6), Some(false));
        machine.take_trace();

        // Re-enabling the receiver also delivers its current high level, rather
        // than waiting for a raw net transition or silently resetting edge history.
        write(&mut machine, PB_MODER, 0);
        assert_eq!(machine.pin_level("gpiob.0").unwrap(), Level::High);
        assert_eq!(machine.peek(PB_IDR, Width::Word).unwrap() & 1, 1);
        assert_eq!(machine.peek(EXTI_PR, Width::Word).unwrap() & 1, 1);
        assert_eq!(machine.irq_level(6), Some(true));
        assert!(!machine.take_trace().iter().any(|event| {
            matches!(event.kind, EventKind::Pin { pin: actual, .. } if actual == pin)
        }));
    }

    fn assert_pure_peeks(machine: &Machine, idr: u32, pending: u32) {
        let state = || {
            (
                machine.position(),
                machine.pending_count(),
                machine.earliest_deadline(),
                machine.pin_level("gpiob.0").unwrap(),
                machine.irq_level(6),
                machine.pins.exti[0].levels,
                machine.trace.clone(),
            )
        };
        let before = state();
        for _ in 0..3 {
            assert_eq!(machine.peek(PB_IDR, Width::Word).unwrap() & 1, idr);
            assert_eq!(machine.peek(EXTI_PR, Width::Word).unwrap() & 1, pending);
        }
        assert_eq!(state(), before);
    }

    #[test]
    fn gpio_exti_peek_does_not_advance_inputs_or_clear_pending() {
        let mut machine = ready(3);
        for (position, drive) in [
            (10, Drive::Low),
            (20, Drive::High),
            (30, Drive::Low),
            (40, Drive::High),
            (50, Drive::Low),
            (60, Drive::High),
        ] {
            machine.schedule_pin(position, "gpiob.0", drive).unwrap();
        }
        assert_pure_peeks(&machine, 0, 0);
        machine.advance_to(20, 10_000).unwrap();
        assert_pure_peeks(&machine, 0, 0);

        write(&mut machine, PB_MODER, 0);
        write(&mut machine, EXTI_PR, 1);
        machine.advance_to(40, 10_000).unwrap();
        assert_pure_peeks(&machine, 1, 1);
        write(&mut machine, EXTI_PR, 1);
        assert_pure_peeks(&machine, 1, 0);
        machine.advance_to(60, 10_000).unwrap();
        assert_pure_peeks(&machine, 1, 1);
    }

    #[test]
    fn gpio_receiver_modes_preserve_shared_net_levels_and_nonanalog_unknowns() {
        for mode in 0..=3 {
            let mut config = CortexM4Minimal::io_peripherals();
            config.digital.nets = vec![vec!["gpioa.0".into(), "gpiob.0".into()]];
            let mut machine = Machine::new(config).unwrap();
            configure_exti0(&mut machine, mode);
            // Release an output-mode pin too, so each mode sees the same raw net.
            write(&mut machine, PB_OTYPER, 1);
            write(&mut machine, PB_ODR, 1);
            write(&mut machine, PB_PUPDR, 0);
            write(&mut machine, EXTI_PR, 1);

            for (position, pin, drive, level) in [
                (10, "gpiob.0", Drive::High, Level::High),
                (20, "gpiob.0", Drive::HighZ, Level::Floating),
                (30, "gpiob.0", Drive::Low, Level::Low),
                (40, "gpioa.0", Drive::High, Level::Conflict),
                (50, "gpiob.0", Drive::HighZ, Level::High),
                (60, "gpiob.0", Drive::Low, Level::Conflict),
                (70, "gpioa.0", Drive::HighZ, Level::Low),
            ] {
                machine.schedule_pin(position, pin, drive).unwrap();
                machine.advance_to(position, 10_000).unwrap();
                assert_eq!(machine.pin_level("gpiob.0").unwrap(), level);
                assert_eq!(machine.pin_level("gpioa.0").unwrap(), level);
                assert_eq!(
                    machine.pins.exti[0].levels[0],
                    if mode == 3 { Level::Low } else { level }
                );
                assert_eq!(
                    machine.peek(PA_IDR, Width::Word).unwrap() & 1,
                    u32::from(level == Level::High)
                );
                assert_eq!(
                    machine.peek(PB_IDR, Width::Word).unwrap() & 1,
                    u32::from(mode != 3 && level == Level::High)
                );
                assert_eq!(
                    machine.peek(EXTI_PR, Width::Word).unwrap() & 1,
                    0,
                    "mode {mode}: unknown levels must not create edges at {position}"
                );
                assert_eq!(machine.irq_level(6), Some(false));
            }
            // Only a definite Low -> High is an edge, and only outside analog mode.
            machine.schedule_pin(80, "gpiob.0", Drive::High).unwrap();
            machine.advance_to(80, 10_000).unwrap();
            assert_eq!(
                machine.peek(EXTI_PR, Width::Word).unwrap() & 1,
                u32::from(mode != 3)
            );
            assert_eq!(machine.irq_level(6), Some(mode != 3));
        }
    }
}
