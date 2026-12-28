//! Accepted frame events share the Machine input order, but never the UART API.
use crate::{
    component::{ComponentId, Effects},
    fabric::frame::{FrameInput, FramePayload, FrameRecord},
    ip::component::Component,
    Error, EventKind, Machine,
};
impl Machine {
    pub fn schedule_frame(
        &mut self,
        at: u64,
        component: ComponentId,
        input: FrameInput,
    ) -> Result<(), Error> {
        if at < self.now {
            return Err(Error::TimeReversal);
        }
        let model = self
            .components
            .get(component.0)
            .ok_or(Error::UnknownComponent(component))?;
        match (model, &input) {
            (Component::Eth(_), FrameInput::Ethernet(_))
            | (Component::FdCan(_), FrameInput::Can(_)) => {}
            (Component::BxCan(_), FrameInput::Can(f)) if !f.is_fd() => {}
            (Component::UsbDrd(_), FrameInput::Usb(t)) => {
                crate::ip::usb_drd::UsbDrd::validate(t).map_err(Error::UnsupportedCapability)?
            }
            (Component::OtgFs(usb), FrameInput::Usb(event)) => {
                usb.validate(event).map_err(Error::UnsupportedCapability)?
            }
            _ => return Err(Error::UnsupportedCapability("frame endpoint or protocol")),
        }
        let sequence = self.input_sequence;
        self.input_sequence = sequence
            .checked_add(1)
            .ok_or(Error::UnsupportedCapability("input sequence overflow"))?;
        self.frame_inputs.insert((at, sequence), (component, input));
        Ok(())
    }
    pub fn take_frames(&mut self) -> Vec<FrameRecord> {
        std::mem::take(&mut self.frames)
    }
    fn record_frame(&mut self, component: ComponentId, payload: FramePayload) {
        let sequence = self.sequence;
        let (kind, incoming, bytes) = payload.summary();
        self.record(EventKind::Frame {
            component,
            kind,
            incoming,
            bytes,
        });
        self.frames.push(FrameRecord {
            sequence,
            position: self.now,
            component,
            payload,
        });
    }
    pub(crate) fn deliver_frame(
        &mut self,
        component: ComponentId,
        input: FrameInput,
    ) -> Result<(), Error> {
        match (&mut self.components[component.0], &input) {
            (Component::FdCan(can), FrameInput::Can(f)) => can.inject(self.now, f.clone()),
            (Component::BxCan(can), FrameInput::Can(f)) => can.inject(self.now, f.clone()),
            (Component::Eth(eth), FrameInput::Ethernet(frame)) => {
                eth.inject(self.now, frame.clone())
            }
            (
                Component::UsbDrd(usb),
                FrameInput::Usb(crate::fabric::frame::UsbHostEvent::Sof { number }),
            ) => {
                // Only a received bus SOF is a reference edge. Disconnecting
                // the host leaves CRS to reach its own missing-clock deadline.
                if usb.receive_sof(*number) {
                    let crs = self.components.iter().position(|c| {
                        matches!(c,
                        Component::H5Control(ctrl) if ctrl.kind == crate::ip::h5_control::Kind::Crs)
                    });
                    if let Some(index) = crs {
                        if let Component::H5Control(ctrl) = &mut self.components[index] {
                            ctrl.usb_sync(self.now);
                        }
                        self.refresh_irqs(ComponentId(index));
                    }
                }
            }
            (Component::UsbDrd(usb), FrameInput::Usb(t)) => usb.token(self.now, t.clone()),
            (Component::OtgFs(usb), FrameInput::Usb(event)) => usb
                .host_event(self.now, event.clone())
                .map_err(Error::UnsupportedCapability)?,
            _ => return Err(Error::UnsupportedCapability("frame endpoint changed")),
        }
        self.record_frame(component, FramePayload::Input(input));
        self.effects(component, Effects::default());
        Ok(())
    }
    /// Explicit board wiring: nodes in one shared time domain, not an
    /// implicit loopback. An empty slice disconnects all external nodes.
    pub fn connect_fdcan_bus(&mut self, nodes: &[ComponentId]) -> Result<(), Error> {
        if self.pending_count() != 0 {
            return Err(Error::PendingEvents);
        }
        for (n, id) in nodes.iter().enumerate() {
            if nodes[..n].contains(id)
                || !matches!(self.components.get(id.0),Some(Component::FdCan(c)) if c.require_ack)
            {
                return Err(Error::UnsupportedCapability(
                    "expected distinct M_CAN nodes",
                ));
            }
        }
        for id in self.fd_bus.iter().chain(nodes) {
            if matches!(&self.components[id.0],Component::FdCan(c) if c.contender().is_some()) {
                return Err(Error::UnsupportedCapability("active CAN transfer"));
            }
        }
        self.fd_bus = nodes.to_vec();
        self.fd_bus.sort_by_key(|i| i.0);
        Ok(())
    }
    fn arbitrate(&mut self) {
        let winner = self
            .fd_bus
            .iter()
            .filter_map(|id| {
                let Component::FdCan(c) = &self.components[id.0] else {
                    return None;
                };
                Some((c.contender()?, id.0))
            })
            .min()
            .map(|x| x.1);
        for id in &self.fd_bus {
            if let Component::FdCan(c) = &mut self.components[id.0] {
                let hold = c.contender().is_some() && Some(id.0) != winner;
                c.defer(hold, self.now);
            }
        }
    }
    pub(crate) fn finish_can_bus(&mut self, source: ComponentId) {
        if !self.fd_bus.contains(&source) {
            return;
        }
        let Component::FdCan(tx) = &self.components[source.0] else {
            return;
        };
        let Some((frame, period)) = tx.offered() else {
            return;
        };
        // Equal arbitration fields leave *both* transmitters on the wire.
        // The scheduling leader owns the deadline, not an artificial ACK.
        let arbitration = tx.contender();
        let mut transmitters = vec![source];
        let mut conflict = false;
        for &id in &self.fd_bus {
            if id == source {
                continue;
            }
            let Component::FdCan(node) = &self.components[id.0] else {
                continue;
            };
            if node.contender() == arbitration {
                transmitters.push(id);
                conflict |= node.pending_frame() != Some(&frame);
            }
        }
        let mut ack = false;
        for &id in &self.fd_bus {
            if conflict || transmitters.contains(&id) {
                continue;
            }
            let Component::FdCan(rx) = &self.components[id.0] else {
                continue;
            };
            if let Some(active) = rx.compatible(&frame, period) {
                ack |= active;
                self.pending.push_back(crate::Work::Frame {
                    component: id,
                    input: FrameInput::Can(frame.clone()),
                });
            }
        }
        for id in transmitters {
            if let Component::FdCan(tx) = &mut self.components[id.0] {
                tx.bus_result(ack, conflict);
                if id != source {
                    tx.finish_co_transmission(self.now);
                }
            }
            if id != source {
                self.refresh_irqs(id);
            }
        }
    }
    pub(crate) fn frame_effects(&mut self, component: ComponentId) {
        if !self.fd_bus.is_empty() && self.fd_bus.contains(&component) {
            self.arbitrate();
        }
        let can_packets = match &mut self.components[component.0] {
            Component::BxCan(can) => Some(can.take_packets()),
            Component::FdCan(can) => Some(can.take_packets()),
            _ => None,
        };
        if let Some(packets) = can_packets {
            for packet in packets {
                self.record_frame(component, FramePayload::CanTx(packet));
            }
            return;
        }
        if let Component::Eth(eth) = &mut self.components[component.0] {
            let packets = eth.take_packets();
            for packet in packets {
                self.record_frame(component, FramePayload::EthernetTx(packet));
            }
            return;
        }
        let packets = match &mut self.components[component.0] {
            Component::UsbDrd(usb) => usb.packets(),
            Component::OtgFs(usb) => usb.take_packets(),
            _ => Vec::new(),
        };
        for packet in packets {
            self.record_frame(component, FramePayload::UsbIn(packet));
        }
    }
}
