//! Checked serial deadlines. An unrepresentable transition is never wrapped or
//! clamped to a fake completion; Machine reports the model-range limitation.
#[derive(Clone, Debug, Default)]
pub(crate) struct SerialTime {
    exhausted: bool,
}
impl SerialTime {
    pub fn after(&mut self, now: u64, duration: u64) -> Option<u64> {
        let result = if duration == u64::MAX {
            None
        } else {
            now.checked_add(duration)
        };
        self.exhausted |= result.is_none();
        result
    }
    pub fn take_exhausted(&mut self) -> bool {
        std::mem::take(&mut self.exhausted)
    }
}
