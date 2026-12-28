//! Register storage for IPs that had no behavioral model in the reference target.
use super::{
    connections::ClockBinding, target::Stm32 as Target, ChipConfig, Instance, ModelConfig,
};
use crate::ip::sysblock::{SysKind, SysParams};
mod tables;
struct Window {
    name: &'static str,
    base: u64,
    size: u32,
    gate: Option<(u32, u8, u8)>,
    words: &'static [(u32, u32)],
}
pub(super) fn connect(c: &mut ChipConfig, target: Target) {
    let windows = match target {
        Target::Stm32f429zi => tables::F4,
        Target::Stm32h563zi => return,
        Target::Stm32u585ci => tables::U5,
    };
    for w in windows {
        let mut p = SysParams::new(SysKind::Registers);
        p.size = w.size;
        p.reset.extend(w.words.iter().copied());
        c.instances.push(Instance {
            name: w.name.into(),
            base: w.base,
            model: ModelConfig::System(p),
        });
        if let Some((enable, bit, bus)) = w.gate {
            c.connections.clocks.push(ClockBinding {
                rcc: "rcc".into(),
                target: w.name.into(),
                enable,
                bit,
                bus,
                kernel: None,
            });
        }
    }
}
