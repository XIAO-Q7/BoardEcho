//! Execution-slot snapshot and exact period-retirement helpers for bounded
//! steady-state spin fast-forward (`runtime::spin`).
use super::*;

impl Core {
    /// Advance `icount` by an exact integer multiple of a certified read-only
    /// spin period while leaving the materialized VM cursor untouched.
    pub(crate) fn retire_spin_periods(&mut self, markers: u64) -> Result<(), CoreError> {
        let c = &mut self.vm.cpu;
        if c.fuel.start != 0
            || c.fuel.remaining != 0
            || c.exit_requested
            || c.pending_exception.is_some()
        {
            return Err(CoreError::Execution {
                pc: c.read_pc(),
                exit: "in-flight spin retirement".into(),
            });
        }
        c.icount = c
            .icount
            .checked_add(markers)
            .ok_or_else(|| CoreError::Execution {
                pc: c.read_pc(),
                exit: "spin retirement overflow".into(),
            })?;
        Ok(())
    }

    fn spin_slots(&self) -> impl Iterator<Item = u128> + '_ {
        let c = &self.vm.cpu;
        (0..c.arch.sleigh.num_registers())
            .map(|id| c.read_var::<u128>(pcode::VarNode::new(id as i16, 16)))
            .chain(c.args)
            .chain([
                u128::from(c.exception.code),
                c.exception.value.into(),
                c.block_id.into(),
                c.block_offset.into(),
                c.isa_mode().into(),
            ])
    }

    pub(crate) fn spin_fixed(&self, out: &mut Vec<u128>) {
        out.extend(self.spin_slots());
    }

    pub(crate) fn spin_matches(&self, saved: &[u128]) -> bool {
        self.spin_slots().eq(saved.iter().copied())
    }
}
