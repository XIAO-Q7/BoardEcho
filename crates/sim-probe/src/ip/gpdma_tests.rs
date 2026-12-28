use super::*;

fn wr(d: &mut Gpdma, o: u32, v: u32) {
    d.write(
        o,
        v,
        Access {
            position: 0,
            width: Width::Word,
        },
    )
    .unwrap();
}

#[test]
fn link_step_without_register_updates_stops_after_one_block() {
    let mut d = Gpdma::new(1, 1);
    for (o, v) in [
        (0x90, 0xa000a),
        (0x94, 512 | (2 << 30)),
        (0x98, 4),
        (0x9c, 0x20000000),
        (0xa0, 0x20000080),
        (0xcc, 0x40),
        (0x64, 0x10001),
    ] {
        wr(&mut d, o, v);
    }
    for _ in 0..3 {
        let p = d.plan(&[false; 128]).unwrap();
        d.commit(p, Ok(1));
    }
    assert!(d.plan(&[false; 128]).is_none());
    assert_eq!(
        d.peek(
            0x60,
            Access {
                position: 0,
                width: Width::Word
            }
        )
        .unwrap()
            & 256,
        256
    );
}

#[test]
fn failed_source_read_still_acknowledges_the_taken_event_request() {
    let mut d = Gpdma::new(1, 1);
    for (o, v) in [
        (0x90, 0x20002),
        (0x94, 7),
        (0x98, 4),
        (0x9c, 0x50000000),
        (0xa0, 0x20000080),
        (0x64, 1),
    ] {
        wr(&mut d, o, v);
    }
    let p = d.plan(&[true; 128]).unwrap();
    assert_eq!(d.commit(p, Err(())).ack, Some(7));
}
#[test]
fn source_read_and_destination_write_are_separate_committed_transactions() {
    let mut d = Gpdma::new(2, 1);
    for (o, v) in [
        (0x90, 0x000a000a),
        (0x94, 512),
        (0x98, 8),
        (0x9c, 0x20000000),
        (0xa0, 0x20000100),
        (0x64, 0x301),
    ] {
        wr(&mut d, o, v);
    }
    let req = [false; 128];
    let p = d.plan(&req).unwrap();
    assert_eq!(
        p.operation,
        DmaOperation::Read {
            address: 0x20000000,
            width: 4
        }
    );
    d.commit(p, Ok(0x12345678));
    let p = d.plan(&req).unwrap();
    assert_eq!(
        p.operation,
        DmaOperation::Write {
            address: 0x20000100,
            width: 4,
            value: 0x12345678
        }
    );
    d.commit(p, Ok(0));
    assert!(d.irq(0));
    let p = d.plan(&req).unwrap();
    assert_eq!(
        p.operation,
        DmaOperation::Read {
            address: 0x20000004,
            width: 4
        }
    );
    d.commit(p, Ok(0xabcdef01));
    let p = d.plan(&req).unwrap();
    d.commit(p, Err(()));
    assert_eq!(
        d.peek(
            0x60,
            Access {
                position: 0,
                width: Width::Word
            }
        )
        .unwrap()
            & 0x400,
        0x400
    );
    assert!(d.plan(&req).is_none());
}

#[test]
fn failed_link_read_reports_descriptor_address() {
    let mut d = Gpdma::new(1, 1);
    for (o, v) in [
        (0x50, 0x70000000),
        (0x94, 512),
        (0xcc, LLR_UB1 | 0x40),
        (0x64, 1),
    ] {
        wr(&mut d, o, v);
    }
    let boundary = d.plan(&[false; 128]).unwrap();
    assert!(matches!(boundary.operation, DmaOperation::Boundary));
    d.commit(boundary, Ok(0));
    let link = d.plan(&[false; 128]).unwrap();
    assert!(link.link);
    d.commit(link, Err(()));
    assert_ne!(d.ch[0].sr & F_ULE, 0);
    assert_eq!(
        d.warning,
        Some(crate::diagnostics::SoftWarningKind::DmaTransferError {
            channel: 0,
            address: 0x70000040
        })
    );
}

#[test]
fn link_trigger_loads_the_entire_descriptor_before_testing_its_new_request() {
    let mut d = Gpdma::new(1, 1);
    d.connect_trigger(34);
    for (o, v) in [
        (0x50, 0x20000000),
        (0x94, (1 << 24) | (34 << 16) | (2 << 14)),
        (0xcc, 0xf8010080),
        (0x64, 257),
    ] {
        wr(&mut d, o, v);
    }
    let requests = [false; 128];
    let first = d.plan(&requests).unwrap();
    assert_eq!(first.operation, DmaOperation::Boundary);
    d.commit(first, Ok(0));
    assert!(d.plan(&requests).is_none());
    d.trigger_edge(34, None);
    for (n, word) in [0xa000a, 512, 4, 0x20001000, 0x20002000, 0]
        .into_iter()
        .enumerate()
    {
        let p = d.plan(&requests).unwrap();
        assert_eq!(
            p.operation,
            DmaOperation::Read {
                address: 0x20000080 + 4 * n as u32,
                width: 4
            }
        );
        d.commit(p, Ok(word));
    }
    for _ in 0..3 {
        let p = d.plan(&requests).unwrap();
        d.commit(p, Ok(7));
    }
    assert!(d.irq(0));
}

#[test]
fn block_and_repeated_block_require_different_trigger_counts() {
    for mode in [0, 1] {
        let mut d = Gpdma::new(1, 0);
        d.connect_trigger(35);
        for (o, v) in [
            (0x90, 0xa000a),
            (0x94, 512 | (35 << 16) | (1 << 24) | (mode << 14)),
            (0x98, (1 << 16) | 4),
            (0x9c, 0x20000000),
            (0xa0, 0x20002000),
            (0x64, 1),
        ] {
            wr(&mut d, o, v);
        }
        let idle = [false; 128];
        assert!(d.plan(&idle).is_none());
        d.trigger_edge(34, None);
        assert!(d.plan(&idle).is_none());
        d.trigger_edge(35, None);
        for i in 0..6 {
            if i == 3 && mode == 0 {
                assert!(d.plan(&idle).is_none());
                d.trigger_edge(35, None);
            }
            let p = d.plan(&idle).unwrap();
            d.commit(p, Ok(1));
        }
        assert!(!d.active());
    }
}
#[test]
fn single_burst_needs_both_trigger_and_peripheral_request() {
    let mut d = Gpdma::new(1, 1);
    d.connect_request(26);
    d.connect_trigger(34);
    for (o, v) in [
        (0x90, 0xa000a),
        (0x94, 26 | (1 << 10) | (34 << 16) | (1 << 24) | (3 << 14)),
        (0x98, 8),
        (0x9c, 0x20000000),
        (0xa0, 0x40004828),
        (0x64, 1),
    ] {
        wr(&mut d, o, v);
    }
    let idle = [false; 128];
    let mut req = idle;
    req[26] = true;
    for _ in 0..2 {
        assert!(d.plan(&req).is_none());
        d.trigger_edge(34, None);
        assert!(d.plan(&idle).is_none());
        let read = d.plan(&req).unwrap();
        d.commit(read, Ok(1));
        assert!(d.plan(&idle).is_none());
        let write = d.plan(&req).unwrap();
        assert_eq!(d.commit(write, Ok(0)).ack, Some(26));
    }
    let end = d.plan(&idle).unwrap();
    assert_eq!(end.operation, DmaOperation::Boundary);
    d.commit(end, Ok(0));
    assert!(!d.active());
}
