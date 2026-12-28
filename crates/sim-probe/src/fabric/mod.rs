pub mod address;
pub mod digital;
pub mod frame;
pub mod irq;
pub mod pinmux;
pub mod trigger;

use crate::component::ComponentId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Level,
    Pulse,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Input,
    Output,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Port {
    Update,
    Trigger,
    TimerOutput(u8),
    TimerInput(u8),
    TriggerInput(u8),
    DmaComplete(u8),
    Irq(u8),
    Line(usize),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    /// None only for a Fabric IRQ line, which has no IP state.
    pub component: Option<ComponentId>,
    pub port: Port,
    pub signal: Signal,
    pub direction: Direction,
}
impl Port {
    pub fn pulse_output(self) -> Option<u8> {
        match self {
            Self::Update => Some(0),
            Self::TimerOutput(n) | Self::DmaComplete(n) => Some(n),
            _ => None,
        }
    }
    pub fn pulse_input(self) -> Option<u8> {
        match self {
            Self::Trigger => Some(0),
            Self::TimerInput(n) | Self::TriggerInput(n) => Some(n),
            _ => None,
        }
    }
}
