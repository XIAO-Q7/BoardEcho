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
            (Component::OtgFs(usb), FrameInput::Usb(event)) => usb
                .host_event(self.now, event.clone())
                .map_err(Error::UnsupportedCapability)?,
            _ => return Err(Error::UnsupportedCapability("frame endpoint changed")),
        }
        self.record_frame(component, FramePayload::Input(input));
        self.effects(component, Effects::default());
        Ok(())
    }
    pub(crate) fn frame_effects(&mut self, component: ComponentId) {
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
            Component::OtgFs(usb) => usb.take_packets(),
            _ => Vec::new(),
        };
        for packet in packets {
            self.record_frame(component, FramePayload::UsbIn(packet));
        }
    }
}
