use crate::{component::ComponentId, ConfigError};

#[derive(Clone, Debug)]
pub struct Region {
    pub base: u64,
    pub size: u64,
    pub component: ComponentId,
    pub device_offset: u32,
}
pub const TIMER_REGION_SIZE: u64 = 0x100;

#[derive(Clone, Debug)]
pub struct AddressMap(Vec<Region>);
impl AddressMap {
    pub(crate) fn new(mut regions: Vec<Region>) -> Result<Self, ConfigError> {
        for region in &regions {
            if region.size == 0
                || region.size > u32::MAX as u64
                || (region.device_offset == 0 && region.base % TIMER_REGION_SIZE != 0)
                || region.base % 4 != 0
                || u64::from(region.device_offset) + region.size > 1u64 << 32
                || region.base.checked_add(region.size).is_none()
            {
                return Err(ConfigError::new(
                    format!("instances[{}].base", region.component.0),
                    "region must be 0x100 aligned, have a nonzero size and fit the address domain",
                ));
            }
        }
        regions.sort_by_key(|r| r.base);
        for pair in regions.windows(2) {
            if pair[0].base + pair[0].size > pair[1].base {
                return Err(ConfigError::new(
                    format!("instances[{}].base", pair[1].component.0),
                    "overlapping regions",
                ));
            }
        }
        Ok(Self(regions))
    }
    pub(crate) fn regions(&self) -> &[Region] {
        &self.0
    }
    pub fn resolve(&self, address: u64) -> Option<(ComponentId, u32)> {
        self.resolve_access(address, 1)
    }
    pub fn resolve_access(&self, address: u64, bytes: u64) -> Option<(ComponentId, u32)> {
        let index = self
            .0
            .partition_point(|r| r.base <= address)
            .checked_sub(1)?;
        let r = &self.0[index];
        let offset = address - r.base;
        (bytes > 0 && offset.checked_add(bytes)? <= r.size)
            .then(|| (r.component, r.device_offset + offset as u32))
    }
}
