use super::{Board, BoardConfig, BoardLog, PartId};
use crate::{
    diagnostics::{SoftWarningKind, WarningSource},
    parts::{PartInput, PartValue},
    Error, EventKind, Machine, Work,
};
use std::collections::BTreeMap;

impl Machine {
    pub fn part_id(&self, name: &str) -> Result<PartId, Error> {
        self.board
            .id(name)
            .ok_or_else(|| Error::UnknownPart(name.into()))
    }
    pub fn part_names(&self) -> Vec<String> {
        self.board.parts.iter().map(|p| p.name.clone()).collect()
    }
    pub fn part_view(&self, id: PartId) -> Result<BTreeMap<String, PartValue>, Error> {
        self.board.view(id)
    }
    pub fn part_frame(&self, id: PartId) -> Result<Option<crate::parts::RgbFrame>, Error> {
        Ok(self.board.get(id)?.frame())
    }
    pub fn part_phy(&self, id: PartId) -> Result<Option<crate::fabric::frame::PhyLine>, Error> {
        Ok(self.board.get(id)?.phy_line())
    }
    pub fn take_board_logs(&mut self) -> Vec<BoardLog> {
        std::mem::take(&mut self.board_logs)
    }
    pub fn schedule_part_input(
        &mut self,
        at: u64,
        id: PartId,
        input: PartInput,
    ) -> Result<(), Error> {
        if at < self.now {
            return Err(Error::TimeReversal);
        }
        if !self.board.get(id)?.supports_input(&input) {
            return Err(Error::UnsupportedCapability("part input kind"));
        }
        let sequence = self.input_sequence;
        self.input_sequence = sequence
            .checked_add(1)
            .ok_or(Error::UnsupportedCapability("input sequence overflow"))?;
        self.part_inputs.insert((at, sequence), (id, input));
        Ok(())
    }
    pub fn install_board(&mut self, config: BoardConfig) -> Result<(), Error> {
        if self.pending_count() != 0
            || self.cpu_active
            || self.earliest_deadline().is_some_and(|p| p <= self.now)
        {
            return Err(Error::PendingEvents);
        }
        let generation = self
            .board
            .generation
            .checked_add(1)
            .ok_or(Error::UnsupportedCapability("board generation overflow"))?;
        let board = Board::construct(&config, generation, Some((self.now, self.clock_hz())))
            .map_err(Error::BoardConfiguration)?;
        let mut pins = self.pins.clone();
        let dirty = pins
            .configure_board(&config, &board, &self.domains.analog)
            .map_err(Error::BoardConfiguration)?;
        let cancelled_inputs = self.part_inputs.len();
        self.part_inputs.clear();
        self.pins = pins;
        self.board = board;
        self.bump_topology();
        self.refresh_ethernet_paths();
        self.pending.extend(dirty.into_iter().map(Work::Digital));
        self.record(EventKind::BoardChanged {
            generation,
            parts: self.board.parts.len(),
            cancelled_inputs,
        });
        Ok(())
    }
    pub(crate) fn part_effects(&mut self, id: PartId, drive_changed: bool) {
        self.refresh_ethernet_paths();
        let Some(part) = self.board.parts.get_mut(id.index) else {
            return;
        };
        if id.generation != self.board.generation {
            return;
        }
        for (position, message) in part.model.take_log() {
            self.board_logs.push(BoardLog {
                part: id,
                name: part.name.clone(),
                position,
                message,
            });
        }
        for diagnostic in part.model.take_diagnostics() {
            self.soft_warnings.record(
                diagnostic.position,
                WarningSource::Part(id),
                SoftWarningKind::PartProtocol(diagnostic.kind),
            );
            self.board_logs.push(BoardLog {
                part: id,
                name: part.name.clone(),
                position: diagnostic.position,
                message: format!("{}: {}", diagnostic.kind.legacy_kind(), diagnostic.message),
            });
        }
        if part.model.take_time_exhausted() {
            self.soft_warnings.record(
                self.now,
                WarningSource::Part(id),
                SoftWarningKind::TimeRangeExhausted,
            );
        }
        if drive_changed {
            self.pending
                .extend(self.pins.part_changed(id).into_iter().map(Work::Digital));
        }
    }
}
