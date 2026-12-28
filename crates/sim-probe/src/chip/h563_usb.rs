//! External host: the guest stack, not this driver, owns descriptors and classes.
use super::*;
use crate::fabric::frame::{FrameInput, FramePayload, UsbHostEvent as Token};
const USB: u64 = 0x40016000;
const W: Width = Width::Word;
fn run(r: &mut Runtime, n: u64) {
    let rep = r.run(
        RunBudget {
            instructions: n,
            positions: n,
            events: 50000,
        },
        &CancellationToken::default(),
    );
    assert!(
        matches!(
            rep.reason,
            StopReason::InstructionBudget | StopReason::LogicalBudget
        ),
        "{:?} pc={:x}",
        rep.reason,
        r.pc()
    );
}
fn tx(r: &mut Runtime, event: Token) -> Option<Vec<u8>> {
    let id = r.peripherals().component_id("usb").unwrap();
    let at = r.peripherals().position() + 1;
    r.peripherals_mut()
        .schedule_frame(at, id, FrameInput::Usb(event))
        .unwrap();
    run(r, 16000);
    let frames = r.peripherals_mut().take_frames();
    frames.into_iter().find_map(|record| match record.payload {
        FramePayload::UsbIn(packet) => Some(packet.bytes),
        _ => None,
    })
}
fn receive(r: &mut Runtime, endpoint: u8) -> Vec<u8> {
    for _ in 0..4 {
        if let Some(bytes) = tx(r, Token::In { endpoint }) {
            return bytes;
        }
    }
    panic!(
        "missing IN ep={endpoint} pc={:x} ep0/cntr/istr/addr/bcdr={:x?}",
        r.pc(),
        [0, 64, 68, 76, 88].map(|o| r.peek_mmio(USB + o, W))
    );
}
fn control(r: &mut Runtime, data: [u8; 8]) -> Vec<u8> {
    tx(r, Token::Setup { endpoint: 0, data });
    let mut out = vec![];
    if data[0] & 128 != 0 {
        let n = u16::from_le_bytes([data[6], data[7]]) as usize;
        while out.len() < n {
            let pkt = receive(r, 0);
            out.extend(&pkt);
            if pkt.len() < 64 {
                break;
            }
        }
        tx(
            r,
            Token::Out {
                endpoint: 0,
                data: vec![],
            },
        );
    } else {
        assert!(receive(r, 0).is_empty());
    }
    out
}
fn enumerate(name: &str) -> (Runtime, Vec<u8>) {
    let mut r = fixture(name, "elf", false);
    run(&mut r, 180000);
    eprintln!(
        "{name} boot pc={:x} usb={:x?}",
        r.pc(),
        [0, 64, 68, 76, 88].map(|o| r.peek_mmio(USB + o, W))
    );
    assert_ne!(r.peek_mmio(USB + 88, W).unwrap() & 32768, 0);
    tx(&mut r, Token::Reset);
    let dev = control(&mut r, [128, 6, 0, 1, 0, 0, 18, 0]);
    assert_eq!(&dev[0..2], &[18, 1]);
    assert_eq!(dev.len(), 18);
    control(&mut r, [0, 5, 7, 0, 0, 0, 0, 0]);
    assert_eq!(r.peek_mmio(USB + 76, W).unwrap(), 135);
    let cfg = control(&mut r, [128, 6, 0, 2, 0, 0, 255, 0]);
    assert_eq!(cfg.len(), usize::from(u16::from_le_bytes([cfg[2], cfg[3]])));
    assert_eq!(cfg[1], 2);
    control(&mut r, [0, 9, 1, 0, 0, 0, 0, 0]);
    eprintln!("{name} descriptors {} {}", dev.len(), cfg.len());
    (r, cfg)
}
fn endpoint(cfg: &[u8], class: u8, input: bool) -> u8 {
    let mut active = false;
    let mut offset = 0;
    while offset < cfg.len() {
        let s = &cfg[offset..];
        assert!(s[0] >= 2);
        if s[1] == 4 {
            active = s[5] == class;
        }
        if s[1] == 5 && active && (s[2] & 128 != 0) == input {
            return s[2] & 15;
        }
        offset += usize::from(s[0]);
    }
    panic!("endpoint missing")
}
#[test]
#[ignore = "TinyUSB"]
fn tiny_hid() {
    let (mut r, cfg) = enumerate("hid_generic_inout");
    let data: Vec<_> = (1..=64).collect();
    tx(
        &mut r,
        Token::Out {
            endpoint: endpoint(&cfg, 3, false),
            data: data.clone(),
        },
    );
    assert_eq!(receive(&mut r, endpoint(&cfg, 3, true)), data);
    eprintln!("HID {} bytes; reset next", data.len());
    tx(&mut r, Token::Reset);
    assert_eq!(r.peek_mmio(USB + 76, W).unwrap() & 127, 0);
    assert!(tx(&mut r, Token::In { endpoint: 1 }).is_none());
}
#[test]
#[ignore = "TinyUSB"]
fn tiny_cdc_msc() {
    let (mut r, cfg) = enumerate("cdc_msc");
    let data = b"H563 CDC\0\r\n".to_vec();
    tx(
        &mut r,
        Token::Out {
            endpoint: endpoint(&cfg, 10, false),
            data: data.clone(),
        },
    );
    assert_eq!(receive(&mut r, endpoint(&cfg, 10, true)), data);
    let rx = endpoint(&cfg, 8, true);
    let out = endpoint(&cfg, 8, false);
    let mut cbw = vec![0; 31];
    cbw[..4].copy_from_slice(b"USBC");
    cbw[4] = 71;
    cbw[8] = 8;
    cbw[12] = 128;
    cbw[14] = 10;
    cbw[15] = 0x25;
    tx(
        &mut r,
        Token::Out {
            endpoint: out,
            data: cbw,
        },
    );
    let capacity = receive(&mut r, rx);
    assert_eq!(capacity, [0, 0, 0, 15, 0, 0, 2, 0]);
    let csw = receive(&mut r, rx);
    assert_eq!(&csw[..5], b"USBSG");
    assert_eq!(csw[12], 0);
    let block: Vec<_> = (0..512).map(|i| ((i * 31 + 13) & 255) as u8).collect();
    for (tag, op) in [(72, 0x2a), (73, 0x28)] {
        // WRITE(10), READ(10), one 512-byte block at LBA 12 of the guest RAM disk.
        let mut command = vec![0; 31];
        command[..4].copy_from_slice(b"USBC");
        command[4] = tag;
        command[9] = 2;
        command[12] = if op == 0x28 { 128 } else { 0 };
        command[14] = 10;
        command[15] = op;
        command[20] = 12;
        command[23] = 1;
        tx(
            &mut r,
            Token::Out {
                endpoint: out,
                data: command,
            },
        );
        for chunk in block.chunks_exact(64) {
            if op == 0x28 {
                assert_eq!(receive(&mut r, rx), chunk);
            } else {
                tx(
                    &mut r,
                    Token::Out {
                        endpoint: out,
                        data: chunk.to_vec(),
                    },
                );
            }
        }
        let status = receive(&mut r, rx);
        assert_eq!(status.len(), 13);
        assert_eq!(&status[..4], b"USBS");
        assert_eq!(status[4], tag);
        assert_eq!(&status[8..], &[0; 5]);
    }
    eprintln!("CDC {} bytes; MSC 512-byte write/read verified", data.len());
}
#[test]
fn drd_ownership() {
    let mut m = Machine::new(Target::Stm32h563zi.peripherals()).unwrap();
    m.advance_to(0, 4096).unwrap();
    let id = m.component_id("usb").unwrap();
    let write = |m: &mut Machine, a, v| {
        m.write(a, v, W).unwrap();
        m.advance_to(m.position(), 4096).unwrap();
    };
    write(&mut m, 0x44020c00, 4097);
    write(&mut m, 0x44020ce4, 48);
    write(&mut m, 0x44020ca4, 1 << 24);
    write(&mut m, 0x44020838, 3 << 24);
    m.advance_to(1000, 4096).unwrap();
    for (o, v) in [
        (64, 0x8000),
        (88, 32768),
        (76, 128),
        (0x400, 0x40040),
        (0x440, 0x12345678),
        (0, 0x31),
    ] {
        write(&mut m, USB + o, v);
    }
    assert!(m
        .schedule_frame(1001, id, FrameInput::Usb(Token::In { endpoint: 16 }))
        .is_err());
    m.schedule_frame(1001, id, FrameInput::Usb(Token::In { endpoint: 1 }))
        .unwrap();
    m.advance_to(1002, 4096).unwrap();
    let due = m.next_deadline(id).unwrap().unwrap();
    assert!(due > 1002);
    // Modifying a buffer after the device has begun transmitting cannot
    // retroactively alter data already put on the wire.
    write(&mut m, USB + 0x440, 0xfeed0000);
    m.advance_to(due - 1, 4096).unwrap();
    assert_eq!(m.irq_level(74), Some(false));
    m.advance_to(due, 4096).unwrap();
    assert_eq!(m.irq_level(74), Some(true));
    let sent = m
        .take_frames()
        .into_iter()
        .find_map(|r| {
            if let FramePayload::UsbIn(p) = r.payload {
                Some(p.bytes)
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(sent, 0x12345678u32.to_le_bytes());
    write(&mut m, USB, 1);
    assert_eq!(m.irq_level(74), Some(false));
    write(&mut m, USB, 0x11);
    m.schedule_frame(due + 2, id, FrameInput::Usb(Token::In { endpoint: 1 }))
        .unwrap();
    m.schedule_frame(due + 3, id, FrameInput::Usb(Token::Reset))
        .unwrap();
    m.advance_to(due + 3000, 4096).unwrap();
    assert!(m
        .take_frames()
        .iter()
        .all(|r| !matches!(r.payload, FramePayload::UsbIn(_))));
    assert_eq!(m.peek(USB + 68, W).unwrap(), 1024);
}

#[test]
fn external_sof_drives_crs() {
    use crate::{adapters::json::parse_json, harness::InputEvent};
    let json =
        parse_json(r#"{"kind":"usb_host","component":"usb","op":"sof","number":17}"#).unwrap();
    let input = InputEvent::from_json(&json).unwrap();
    assert_eq!(input.to_json(), json);
    let InputEvent::UsbHost { event, .. } = input else {
        panic!()
    };
    let mut m = Machine::new(Target::Stm32h563zi.peripherals()).unwrap();
    m.advance_to(0, 4096).unwrap();
    let id = m.component_id("usb").unwrap();
    for (addr, value) in [
        (0x44020c00, 4097),
        (0x44020ce4, 48),
        (0x44020ca4, 1 << 24),
        (0x44020838, 3 << 24),
        (0x44020c9c, 1 << 24),
        (USB + 64, 512),
        (USB + 88, 32768),
    ] {
        m.write(addr, value, W).unwrap();
        m.advance_to(0, 4096).unwrap();
    }
    m.advance_to(1000, 4096).unwrap();
    m.write(0x40006000, 33, W).unwrap();
    m.advance_to(1000, 4096).unwrap();
    m.schedule_frame(65000, id, FrameInput::Usb(event)).unwrap();
    m.advance_to(64999, 4096).unwrap();
    assert_eq!(m.irq_level(75), Some(false));
    m.advance_to(65000, 4096).unwrap();
    assert_eq!(m.peek(USB + 72, W).unwrap() & 2047, 17);
    assert_eq!(m.irq_level(74), Some(true));
    assert_eq!(m.irq_level(75), Some(true));
    assert_eq!(m.peek(0x40006008, W).unwrap() & 7, 1);
}
