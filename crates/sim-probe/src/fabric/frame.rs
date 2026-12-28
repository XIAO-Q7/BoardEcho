//! Typed frame-path sideband. Clock presence is not a digital HIGH level;
//! link speed/duplex does not substitute for a packet or an IRQ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkSpeed {
    Mbps10,
    Mbps100,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkMode {
    pub speed: LinkSpeed,
    pub full_duplex: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhyLine {
    pub ref_clock: bool,
    pub mode: Option<LinkMode>,
    pub isolated: bool,
    pub loopback: bool,
}

/// The DLC is independent of the payload length on a remote request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanPayload {
    dlc: u8,
    data: Vec<u8>,
}
impl CanPayload {
    pub fn dlc(&self) -> u8 {
        self.dlc
    }
    pub fn data(&self) -> &[u8] {
        &self.data
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanFrame {
    id: u32,
    extended: bool,
    rtr: bool,
    fd: Option<FdFlags>,
    payload: CanPayload,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FdFlags {
    pub brs: bool,
    pub esi: bool,
}

pub(crate) const FD_LENGTH: [usize; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 12, 16, 20, 24, 32, 48, 64];

// Keep both CanFrame::data(...) and frame.data() available to callers.
impl std::ops::Deref for CanFrame {
    type Target = CanPayload;
    fn deref(&self) -> &CanPayload {
        &self.payload
    }
}
impl CanFrame {
    pub fn data(id: u32, extended: bool, data: Vec<u8>) -> Result<Self, &'static str> {
        let dlc = u8::try_from(data.len()).map_err(|_| "CAN payload exceeds 8 bytes")?;
        Self::new(id, extended, false, dlc, data)
    }
    pub fn new(
        id: u32,
        extended: bool,
        rtr: bool,
        dlc: u8,
        data: Vec<u8>,
    ) -> Result<Self, &'static str> {
        Self::validate(id, extended, rtr, dlc, &data)?;
        Ok(Self {
            id,
            extended,
            rtr,
            fd: None,
            payload: CanPayload { dlc, data },
        })
    }
    /// FD data frame; the wire DLC encodes one of sixteen legal lengths.
    pub fn fd(
        id: u32,
        extended: bool,
        flags: FdFlags,
        dlc: u8,
        data: Vec<u8>,
    ) -> Result<Self, &'static str> {
        Self::validate_id(id, extended)?;
        if FD_LENGTH.get(usize::from(dlc)) != Some(&data.len()) {
            return Err("invalid CAN FD DLC or payload length");
        }
        Ok(Self {
            id,
            extended,
            rtr: false,
            fd: Some(flags),
            payload: CanPayload { dlc, data },
        })
    }
    pub fn is_fd(&self) -> bool {
        self.fd.is_some()
    }
    pub fn fd_flags(&self) -> Option<FdFlags> {
        self.fd
    }

    // A classic controller may transmit DLC 9..15, still carrying only eight bytes.
    pub(crate) fn classic_wire(id: u32, extended: bool, rtr: bool, dlc: u8, data: Vec<u8>) -> Self {
        let mut f = Self::new(id, extended, rtr, dlc.min(8), data).expect("valid classic element");
        f.payload.dlc = dlc;
        f
    }
    pub(crate) fn validate(
        id: u32,
        extended: bool,
        rtr: bool,
        dlc: u8,
        data: &[u8],
    ) -> Result<(), &'static str> {
        Self::validate_id(id, extended)?;
        if dlc > 8 || data.len() != if rtr { 0 } else { usize::from(dlc) } {
            return Err("invalid CAN DLC or payload length");
        }
        Ok(())
    }
    fn validate_id(id: u32, extended: bool) -> Result<(), &'static str> {
        if id > if extended { 0x1fff_ffff } else { 0x7ff } {
            return Err("CAN identifier out of range");
        }
        Ok(())
    }
    pub fn id(&self) -> u32 {
        self.id
    }
    pub fn extended(&self) -> bool {
        self.extended
    }
    pub fn rtr(&self) -> bool {
        self.rtr
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanPacket {
    pub position: u64,
    pub frame: CanFrame,
}

/// Host transactions, not an encoded byte stream pretending to be UART RX.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UsbHostEvent {
    Reset,
    /// A frame actually emitted by the external host. The device does not
    /// synthesize its own SOF when the host goes away.
    Sof {
        number: u16,
    },
    Setup {
        endpoint: u8,
        data: [u8; 8],
    },
    Out {
        endpoint: u8,
        data: Vec<u8>,
    },
    In {
        endpoint: u8,
    },
}
impl UsbHostEvent {
    /// Packetize one host transfer using the endpoint's advertised MPS. The
    /// caller schedules each transaction separately. An empty transfer is one
    /// ZLP; an exact multiple never implies an extra terminating ZLP.
    pub fn out_packets(
        endpoint: u8,
        mps: usize,
        data: &[u8],
    ) -> Result<impl Iterator<Item = Self> + '_, &'static str> {
        if endpoint > 5 {
            return Err("OTG FS supports endpoints 0..5");
        }
        if !(1..=1023).contains(&mps) || (endpoint == 0 && !matches!(mps, 8 | 16 | 32 | 64)) {
            return Err("invalid full-speed USB maximum packet size");
        }
        Ok(data
            .chunks(mps)
            .chain(data.is_empty().then_some(data))
            .map(move |packet| Self::Out {
                endpoint,
                data: packet.to_vec(),
            }))
    }
    pub fn endpoint(&self) -> u8 {
        match self {
            Self::Reset | Self::Sof { .. } => 0,
            Self::Setup { endpoint, .. } | Self::Out { endpoint, .. } | Self::In { endpoint } => {
                *endpoint
            }
        }
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        if matches!(self, Self::Sof { number } if *number >= 2048) {
            Err("USB frame number exceeds eleven bits")
        } else if self.endpoint() > 15 {
            Err("USB endpoint number exceeds four bits")
        } else {
            Ok(())
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsbPacket {
    pub position: u64,
    pub endpoint: u8,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EthernetPacket {
    pub position: u64,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameInput {
    Can(CanFrame),
    Usb(UsbHostEvent),
    Ethernet(EthernetFrame),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameKind {
    Can,
    Usb,
    Ethernet,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FramePayload {
    CanTx(CanPacket),
    EthernetTx(EthernetPacket),
    Input(FrameInput),
    UsbIn(UsbPacket),
}
impl FramePayload {
    pub fn summary(&self) -> (FrameKind, bool, usize) {
        match self {
            Self::CanTx(p) => (FrameKind::Can, false, p.frame.data().len()),
            Self::Input(FrameInput::Can(f)) => (FrameKind::Can, true, f.data().len()),
            Self::EthernetTx(packet) => (FrameKind::Ethernet, false, packet.bytes.len()),
            Self::Input(FrameInput::Ethernet(frame)) => {
                (FrameKind::Ethernet, true, frame.bytes().len())
            }
            Self::Input(FrameInput::Usb(event)) => (
                FrameKind::Usb,
                true,
                match event {
                    UsbHostEvent::Setup { .. } => 8,
                    UsbHostEvent::Out { data, .. } => data.len(),
                    _ => 0,
                },
            ),
            Self::UsbIn(packet) => (FrameKind::Usb, false, packet.bytes.len()),
        }
    }
}
/// Raw accepted input or actual output, tied to its summary in the hardware trace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameRecord {
    pub sequence: u64,
    pub position: u64,
    pub component: crate::component::ComponentId,
    pub payload: FramePayload,
}

/// Wire faults are not DMA errors or UART framing flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EthernetFault {
    None,
    BadFcs,
    PhyReceiveError,
}
/// Legacy supported ingress range, without preamble or FCS. Runt frames are
/// admitted here so the MAC, not the harness, applies its configured runt rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EthernetFrame {
    bytes: Vec<u8>,
    fault: EthernetFault,
}
impl EthernetFrame {
    pub fn new(bytes: Vec<u8>, fault: EthernetFault) -> Result<Self, &'static str> {
        if !(14..=1518).contains(&bytes.len()) {
            return Err("Ethernet ingress must contain 14..1518 bytes, excluding FCS");
        }
        Ok(Self { bytes, fault })
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn fault(&self) -> EthernetFault {
        self.fault
    }
}
