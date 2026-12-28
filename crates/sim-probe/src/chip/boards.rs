//! Reference board wiring from SimulationSystem@4981cbc2, separate from MCU state.
use super::target::Stm32 as Target;
use crate::{
    board::{BoardConfig, NetConfig, PartConfig},
    fabric::digital::Pull,
    parts::PartModel,
};
impl Target {
    pub fn reference_board(self) -> BoardConfig {
        let mut board = BoardConfig::default();
        let mut part = |name: &str, model| {
            board.parts.push(PartConfig {
                name: name.into(),
                model,
            })
        };
        let mut net = |pin: &str, endpoint: &str, pull| {
            board.nets.push(NetConfig {
                pins: vec![pin.into(), endpoint.into()],
                pull,
            })
        };
        match self {
            Self::Stm32f429zi => {
                part(
                    "phy",
                    PartModel::Lan8742a {
                        address: 0,
                        link_up: true,
                    },
                );
                for (pin, port) in [
                    ("gpioc.1", "MDC"),
                    ("gpioa.2", "MDIO"),
                    ("gpioa.1", "REF_CLK"),
                    ("gpioa.7", "CRS_DV"),
                    ("gpioc.4", "RXD0"),
                    ("gpioc.5", "RXD1"),
                    ("gpiog.11", "TX_EN"),
                    ("gpiog.13", "TXD0"),
                    ("gpiob.13", "TXD1"),
                ] {
                    net(
                        pin,
                        &format!("phy.{port}"),
                        if port == "MDIO" { Pull::Up } else { Pull::None },
                    );
                }
                for (name, pin, color) in [
                    ("ld1", "gpiob.0", "green"),
                    ("ld2", "gpiob.7", "blue"),
                    ("ld3", "gpiob.14", "red"),
                ] {
                    part(
                        name,
                        PartModel::Led {
                            active_high: true,
                            color: color.into(),
                        },
                    );
                    net(pin, &format!("{name}.IN"), Pull::None);
                }
                part(
                    "b1",
                    PartModel::Button {
                        active_high: true,
                        bounce_ns: 0,
                    },
                );
                net("gpioc.13", "b1.OUT", Pull::Down);
            }
            Self::Stm32h563zi => {
                part(
                    "phy",
                    PartModel::Lan8742a {
                        address: 0,
                        link_up: true,
                    },
                );
                for (pin, port) in [
                    ("gpioc.1", "MDC"),
                    ("gpioa.2", "MDIO"),
                    ("gpioa.1", "REF_CLK"),
                    ("gpioa.7", "CRS_DV"),
                    ("gpioc.4", "RXD0"),
                    ("gpioc.5", "RXD1"),
                    ("gpiog.11", "TX_EN"),
                    ("gpiog.13", "TXD0"),
                    ("gpiob.15", "TXD1"),
                ] {
                    net(
                        pin,
                        &format!("phy.{port}"),
                        if port == "MDIO" { Pull::Up } else { Pull::None },
                    );
                }

                for (name, pin, color) in [
                    ("ld1", "gpiob.0", "green"),
                    ("ld2", "gpiof.4", "yellow"),
                    ("ld3", "gpiog.4", "red"),
                ] {
                    part(
                        name,
                        PartModel::Led {
                            active_high: true,
                            color: color.into(),
                        },
                    );
                    net(pin, &format!("{name}.IN"), Pull::None);
                }
                part(
                    "b1",
                    PartModel::Button {
                        active_high: true,
                        bounce_ns: 0,
                    },
                );
                net("gpioc.13", "b1.OUT", Pull::Down);
            }
            Self::Stm32u585ci => {
                part(
                    "led",
                    PartModel::Led {
                        active_high: false,
                        color: "blue".into(),
                    },
                );
                net("gpioc.13", "led.IN", Pull::None);
                part(
                    "key",
                    PartModel::Button {
                        active_high: false,
                        bounce_ns: 0,
                    },
                );
                net("gpioa.0", "key.OUT", Pull::None);
            }
        }
        board
    }
}
