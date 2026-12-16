//! RMII sideband resolution from actual compiled nets and selected MCU AFs.
use super::{Board, Component, ComponentId, PinMux};
use crate::component::{Access, MmioDevice, Width};
use crate::ip::eth_f4::{EthSignal, RmiiPath};

impl PinMux {
    pub(crate) fn rmii_path(
        &self,
        id: ComponentId,
        components: &[Component],
        board: &Board,
    ) -> RmiiPath {
        // Resolve just the selected AFs. At most one PHY is legal, so a peer
        // and a bit per signal suffice; no allocation or cached board state.
        let mut peer = None;
        let mut path = RmiiPath::default();
        for &(pin, af, owner, signal) in &self.eth_af {
            if owner != id {
                continue;
            }
            let p = &self.pins[pin.0];
            let Component::Gpio(g) = &components[p.component.0] else {
                unreachable!()
            };
            if g.mode(p.index) != 2 || g.alternate(p.index) != af {
                continue;
            }
            let Some(i) = EthSignal::RMII.iter().position(|&(s, _)| s == signal) else {
                continue;
            };
            let name = EthSignal::RMII[i].1;
            if i >= 4
                && (g
                    .peek(
                        8,
                        Access {
                            position: self.now,
                            width: Width::Word,
                        },
                    )
                    .unwrap_or(0)
                    >> (2 * p.index))
                    & 3
                    < 2
            {
                path.slow_outputs |= 1 << i;
            }
            for &(part, port) in &self.nets[p.net].parts {
                let Ok(model) = board.get(part) else {
                    continue;
                };
                if let Some(line) = model.phy_line() {
                    if model.pins()[usize::from(port)].name != name {
                        continue;
                    }
                    // Cross-wired PHYs must not form one imaginary endpoint.
                    if peer.is_some_and(|other| other != part) {
                        return RmiiPath::default();
                    }
                    peer = Some(part);
                    path.phy = Some(line);
                    path.wired[i] = true;
                }
            }
        }
        if peer.is_some() {
            path
        } else {
            RmiiPath::default()
        }
    }
}
