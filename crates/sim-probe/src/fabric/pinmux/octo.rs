//! Resolve the selected AF on every transfer; an unpopulated bus reads high.
use super::{Board, Component, PartId, PinMux};
impl PinMux {
    pub(crate) fn octo_peer(
        &self,
        pads: &[(&str, u8, u8)],
        components: &[Component],
        board: &Board,
        lines: u32,
    ) -> Option<PartId> {
        let mut selected = None;
        let mut mask = 0u16;
        let need = if lines == 1 { 4 } else { lines + 2 };
        for &(name, af, index) in pads {
            if u32::from(index) >= need {
                continue;
            }
            let Some(id) = self.pin_id(name) else {
                continue;
            };
            let pin = &self.pins[id.0];
            let Component::Gpio(g) = &components[pin.component.0] else {
                continue;
            };
            if g.mode(pin.index) != 2 || g.alternate(pin.index) != af {
                continue;
            }
            for &(part, port) in &self.nets[pin.net].parts {
                if board.get(part).ok()?.nor().is_none() {
                    continue;
                }
                if index != port || selected.is_some_and(|x| x != part) {
                    return None;
                }
                mask |= 1 << index;
                selected = Some(part);
            }
        }
        selected.filter(|_| mask == (1 << need) - 1)
    }
}
