//! Flash controller/memory boundary. The model authorizes operations; Runtime
//! applies them to the real executor memory without granting guest write access.
use crate::{
    component::{ComponentId, Effects},
    diagnostics::{SoftWarningKind, WarningSource},
    ip::{component::Component, flash_f4::FlashOperation},
    Error, EventKind, Machine, PeripheralLog,
};

// Shared host-memory boundary for the two different flash sequencers.
pub(crate) trait Controller {
    fn set_time(&mut self, position: u64, seconds: f64, hz: u64);
    fn program(
        &mut self,
        address: u32,
        data: &[u8],
        old: &[u8],
        now: u64,
    ) -> Result<(), crate::component::AccessError>;
    fn take_operations(&mut self) -> Vec<FlashOperation>;
    fn take_limits(&mut self) -> Vec<(u32, crate::component::AccessLimitation)>;
}
impl Component {
    pub(crate) fn flash_mut(&mut self) -> Option<&mut dyn Controller> {
        match self {
            Self::FlashF4(f) => Some(f.as_mut()),
            Self::FlashH5(f) => Some(f.as_mut()),
            Self::FlashU5(f) => Some(f.as_mut()),
            _ => None,
        }
    }
}
impl Machine {
    pub(crate) fn flash_ranges(&self) -> Vec<(ComponentId, u32)> {
        self.components
            .iter()
            .enumerate()
            .filter_map(|(i, c)| match c {
                Component::FlashH5(f) => Some((ComponentId(i), f.base)),
                Component::FlashU5(f) => Some((ComponentId(i), f.base)),
                Component::FlashF4(f) => Some((ComponentId(i), f.base)),
                _ => None,
            })
            .collect()
    }
    pub(crate) fn program_flash(
        &mut self,
        id: ComponentId,
        address: u32,
        data: &[u8],
        old: &[u8],
    ) -> Result<(), Error> {
        let seconds = self.simulated_seconds();
        let hz = self.clock_hz();
        let Some(f) = self.components.get_mut(id.0).and_then(Component::flash_mut) else {
            return Err(Error::UnsupportedCapability("Flash controller"));
        };
        f.set_time(self.now, seconds, hz);
        f.program(address, data, old, self.now)?;
        self.effects(id, Effects::default());
        Ok(())
    }
    pub(crate) fn take_flash_operations(&mut self) -> Vec<(ComponentId, FlashOperation)> {
        self.flash_due = false;
        let mut out = Vec::new();
        for (i, c) in self.components.iter_mut().enumerate() {
            if let Some(f) = c.flash_mut() {
                out.extend(
                    f.take_operations()
                        .into_iter()
                        .map(|op| (ComponentId(i), op)),
                );
            }
        }
        out
    }
    pub(crate) fn flash_memory_result(
        &mut self,
        id: ComponentId,
        address: u32,
        length: u32,
        error: Option<String>,
    ) {
        self.record(EventKind::FlashMemory {
            component: id,
            address,
            length,
            applied: error.is_none(),
        });
        if let Some(error) = error {
            self.soft_warnings.record(
                self.now,
                WarningSource::Component(id),
                SoftWarningKind::FlashMemoryChangeFailed { address },
            );
            self.peripheral_logs.push(PeripheralLog{component:id,position:self.now,kind:Some("partial_model"),message:format!("Flash change at 0x{address:08x}, {length} bytes could not be fully applied: {error}")});
        }
    }
}

macro_rules! flash_controller {
    ($ty:ty) => {
        impl Controller for $ty {
            fn set_time(&mut self, p: u64, s: f64, hz: u64) {
                self.set_time(p, s, hz);
            }
            fn program(
                &mut self,
                address: u32,
                data: &[u8],
                old: &[u8],
                now: u64,
            ) -> Result<(), crate::component::AccessError> {
                self.program(address, data, old, now)
            }
            fn take_operations(&mut self) -> Vec<FlashOperation> {
                self.take_operations()
            }
            fn take_limits(&mut self) -> Vec<(u32, crate::component::AccessLimitation)> {
                self.take_limits()
            }
        }
    };
}
flash_controller!(crate::ip::flash_f4::FlashF4);
flash_controller!(crate::ip::flash_h5::FlashH5);
flash_controller!(crate::ip::flash_u5::FlashU5);
