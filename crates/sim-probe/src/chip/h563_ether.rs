use super::*;
use crate::fabric::frame::{EthernetFault, EthernetFrame, FrameInput, FramePayload};
const E: u64 = 0x40028000;
const W: Width = Width::Word;
fn request() -> Vec<u8> {
    let mut f = vec![0; 60];
    f[..6].fill(255);
    f[6..12].copy_from_slice(&[2, 0, 0, 0, 0, 2]);
    f[12..22].copy_from_slice(&[8, 6, 0, 1, 8, 0, 6, 4, 0, 1]);
    f.copy_within(6..12, 22);
    f[28..32].copy_from_slice(&[192, 0, 2, 2]);
    f[38..42].copy_from_slice(&[192, 0, 2, 1]);
    f
}
#[test]
#[ignore = "Arm GCC"]
fn h563_ether_arp() {
    let mut r = fixture("ether", "elf", true);
    advance(&mut r, 30000);
    let id = r.peripherals().component_id("eth").unwrap();
    assert_eq!(r.read_u32(0x20040000).unwrap(), 7);
    assert_eq!(r.read_u32(0x20040004).unwrap() & 0xfff0, 0xc130);
    assert_eq!(r.read_u32(0x20040008).unwrap(), 65535);
    assert_eq!(r.read_u32(0x2004000c).unwrap(), 1);
    for (i, fault) in [EthernetFault::BadFcs, EthernetFault::None]
        .into_iter()
        .enumerate()
    {
        r.peripherals_mut()
            .schedule_frame(
                31000 + i as u64 * 4000,
                id,
                FrameInput::Ethernet(EthernetFrame::new(request(), fault).unwrap()),
            )
            .unwrap();
    }
    advance(&mut r, 4700);
    assert_eq!(r.read_u32(0x20040010).unwrap(), 0);
    let rep = r.run(
        RunBudget {
            instructions: 100000,
            positions: 100000,
            events: 100000,
        },
        &CancellationToken::default(),
    );
    assert_eq!(rep.reason, StopReason::Breakpoint);
    assert_eq!(r.read_u32(0x2004001c).unwrap(), 1);
    assert_eq!(r.read_u32(0x20040010).unwrap() & 0x8041, 0x8041);
    assert_eq!(r.read_u32(0x20040018).unwrap() >> 31, 0);
    assert_eq!(r.peek_mmio(E + 0x1160, W).unwrap() & 0x8041, 0);
    let frames: Vec<_> = r
        .peripherals_mut()
        .take_frames()
        .into_iter()
        .filter_map(|f| {
            if let FramePayload::EthernetTx(p) = f.payload {
                Some(p)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(frames.len(), 1);
    let f = &frames[0];
    assert!(f.position > 35000);
    assert_eq!(f.bytes.len(), 60);
    assert_eq!(&f.bytes[..12], &[2, 0, 0, 0, 0, 2, 2, 0, 0, 0, 0, 1]);
    assert_eq!(
        &f.bytes[20..42],
        &[0, 2, 2, 0, 0, 0, 0, 1, 192, 0, 2, 1, 2, 0, 0, 0, 0, 2, 192, 0, 2, 2]
    );
}
#[test]
#[ignore = "Arm GCC"]
fn h563_ether_no_phy() {
    let mut r = fixture("ether", "elf", false);
    advance(&mut r, 15000);
    assert_eq!(r.peek_mmio(E + 0x1000, W).unwrap() & 1, 1);
    assert_eq!(r.read_u32(0x2004000c).unwrap(), 0);
}
#[test]
fn ethernet_replay_validates_bytes_and_errors() {
    use crate::harness::InputEvent;
    let event = InputEvent::Ethernet {
        component: "eth".into(),
        frame: EthernetFrame::new(request(), EthernetFault::BadFcs).unwrap(),
    };
    let encoded = event.to_json();
    let parsed = InputEvent::from_json(&encoded).unwrap();
    assert_eq!(parsed.to_json(), encoded);
}
