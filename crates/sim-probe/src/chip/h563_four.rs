use super::*;
const W: Width = Width::Word;
const R: u64 = 0x44020c00;
const SBS: u64 = 0x44000400;
const RAM: u64 = 0x40026000;
const CRS: u64 = 0x40006000;
const VR: u64 = 0x44007400;
const DC: u64 = 0x40031400;
const DTS: u64 = 0x40008c00;
fn at(m: &mut Machine, p: u64) {
    m.advance_to(p, 4096).unwrap();
    assert_eq!(m.position(), p);
}
fn wr(m: &mut Machine, a: u64, v: u32) {
    m.write(a, v, W).unwrap();
    at(m, m.position());
}
fn setup() -> Machine {
    let mut m = Machine::new(Target::Stm32h563zi.peripherals()).unwrap();
    at(&mut m, 0);
    m
}
#[test]
fn sys_delayed() {
    let mut m = setup();
    wr(&mut m, VR, 1);
    wr(&mut m, R + 0xa8, 2 | 1 << 20);
    assert_eq!(m.peek(VR, W).unwrap(), 2);
    wr(&mut m, VR, 1);
    wr(&mut m, SBS + 0x110, 1);
    assert_eq!(m.peek(VR, W).unwrap() & 8, 0);
    assert_eq!(m.peek(SBS + 0x110, W).unwrap() & 256, 0);
    at(&mut m, 64000);
    assert_eq!(m.peek(VR, W).unwrap() & 8, 8);
    assert_eq!(m.peek(SBS + 0x110, W).unwrap() & 256, 256);
    wr(&mut m, VR, 0);
    assert_eq!(m.peek(VR, W).unwrap() & 8, 0);
    wr(&mut m, R + 0x88, 1 << 30);
    wr(&mut m, DC + 8, 2);
    wr(&mut m, DC, 2);
    assert_ne!(m.peek(DC + 4, W).unwrap() & 1, 0);
    at(&mut m, 66000);
    assert_eq!(m.irq_level(105), Some(true));
    wr(&mut m, DC + 12, 2);
    assert_eq!(m.irq_level(105), Some(false));
}
#[test]
fn dts_crs() {
    let mut m = setup();
    wr(&mut m, R + 0xa0, 8);
    wr(&mut m, R + 0x9c, 1 << 24);
    wr(&mut m, DTS + 36, 1);
    wr(&mut m, DTS, 0x40001);
    at(&mut m, 10000);
    assert_ne!(m.peek(DTS + 32, W).unwrap() & 0x8000, 0);
    wr(&mut m, DTS, 0x40011);
    assert_eq!(m.irq_level(113), Some(false));
    at(&mut m, 25000);
    assert_eq!(m.irq_level(113), Some(true));
    wr(&mut m, DTS + 40, 1);
    assert_eq!(m.irq_level(113), Some(false));
    wr(&mut m, R, 4097);
    at(&mut m, 26000);
    wr(&mut m, CRS, 0x24);
    at(&mut m, 180000);
    assert_eq!(m.irq_level(75), Some(true));
    assert_ne!(m.peek(CRS + 8, W).unwrap() & 512, 0);
    wr(&mut m, CRS + 12, 4);
    assert_eq!(m.irq_level(75), Some(false));
}
#[test]
fn ram_erase_keys() {
    let mut m = setup();
    wr(&mut m, R + 0x88, 1 << 17);
    wr(&mut m, RAM + 64, 256);
    assert_eq!(m.peek(RAM + 72, W).unwrap() & 256, 0);
    for k in [202, 83] {
        wr(&mut m, RAM + 104, k);
    }
    wr(&mut m, RAM + 64, 256);
    assert_ne!(m.peek(RAM + 72, W).unwrap() & 256, 0);
    at(&mut m, 32000);
    assert_eq!(m.peek(RAM + 72, W).unwrap() & 256, 0);
}
#[test]
#[ignore = "CubeH5"]
fn cube_temperature() {
    let mut r = fixture("DTS_GetTemperature", "elf", true);
    r.set_acceleration(crate::AccelerationConfig::fast());
    r.set_spin_ff(true);
    advance(&mut r, 2400000);
    let value = i32::from_le_bytes(variable(&mut r, "Temperature", 4).try_into().unwrap());
    eprintln!("DTS temp={value}");
    assert_eq!(value, 30);
}
#[test]
#[ignore = "CubeH5"]
fn cube_sram_size_mismatch() {
    // CubeH5 v1.6.0 configures BNDT=128, BRC=0 but checks eight copies per page.
    let mut r = fixture("RAMCFG_WriteProtection", "elf", true);
    advance(&mut r, 500000);
    let ram = r.read_ram_range(0x20040000, 65536).unwrap();
    let src = variable(&mut r, "aSRC_Buffer", 128);
    for page in ram.chunks_exact(1024) {
        assert_eq!(page[..128], src);
        assert!(page[128..].iter().all(|&b| b == 0));
    }
    assert_eq!(
        variable(&mut r, "TransferCompleteDetected", 4),
        64u32.to_le_bytes()
    );
    assert_eq!(variable(&mut r, "TransferErrorDetected", 4), [0; 4]);
    assert_eq!(r.peek_mmio(RAM + 88, W).unwrap(), 0);
}
#[test]
fn ram_dma_wp() {
    struct Sink(Vec<u32>);
    impl crate::dma::DmaMemory for Sink {
        fn read(&mut self, _: u32, _: u8) -> Option<u32> {
            Some(7)
        }
        fn write(&mut self, a: u32, _: u8, _: u32) -> bool {
            self.0.push(a);
            true
        }
    }
    for (page, protected) in [(0, false), (1, true), (32, true), (63, false)] {
        let mut m = setup();
        wr(&mut m, R + 0x88, (1 << 17) | 1);
        wr(&mut m, RAM + 88, 2);
        wr(&mut m, RAM + 88, 0);
        wr(&mut m, RAM + 92, 1);
        for (o, v) in [
            (0x90, 0x20002),
            (0x94, 512),
            (0x98, 4),
            (0x9c, 0x20000000),
            (0xa0, 0x20040000 + page * 1024),
            (0x64, 0x501),
        ] {
            wr(&mut m, 0x40020000 + o, v);
        }
        let mut sink = Sink(vec![]);
        m.advance_with_memory(100, 4096, &mut sink).unwrap();
        assert_eq!(sink.0.is_empty(), protected);
        assert_eq!(
            m.peek(0x40020060, W).unwrap() & 0x500,
            if protected { 0x400 } else { 0x100 }
        );
    }
}

#[test]
#[ignore = "Arm GCC"]
fn stop_standby() {
    let mut r = fixture("deep", "elf", false);
    let rep = r.run(
        RunBudget {
            instructions: 150000,
            positions: 1000000,
            events: 100000,
        },
        &CancellationToken::default(),
    );
    let log: Vec<_> = (0..8)
        .map(|i| r.read_u32(0x20040000 + i * 4).unwrap())
        .collect();
    eprintln!(
        "deep {:?} pc={:x} pos={} {log:x?}",
        rep.reason,
        r.pc(),
        rep.position
    );
    assert_eq!(rep.reason, StopReason::Breakpoint);
    assert_eq!(log, [1, 32, 1, 0, 64, 0x56789abc, 0, 1]);
}
#[test]
fn flash_force() {
    let mut m = setup();
    let f = 0x40022000;
    let id = m.component_id("flash").unwrap();
    wr(&mut m, f + 4, 0x45670123);
    wr(&mut m, f + 4, 0xcdef89ab);
    wr(&mut m, f + 40, 2);
    m.program_flash(id, 0x08100004, &[1, 2, 3, 4], &[255; 4])
        .unwrap();
    assert_eq!(m.peek(f + 32, W).unwrap(), 2);
    wr(&mut m, f + 40, 18);
    assert_eq!(m.peek(f + 32, W).unwrap(), 1);
    at(&mut m, 10000);
    let mut data = vec![255; 16];
    data[4..8].copy_from_slice(&[1, 2, 3, 4]);
    assert_eq!(
        m.take_flash_operations(),
        [(
            id,
            crate::ip::flash_f4::FlashOperation::Write {
                address: 0x08100000,
                data
            }
        )]
    );
}
#[test]
#[ignore = "Arm GCC"]
fn flash_media_roundtrip() {
    let mut r = fixture("retain", "elf", false);
    let rep = r.run(
        RunBudget {
            instructions: 200000,
            positions: 1000000,
            events: 10000,
        },
        &CancellationToken::default(),
    );
    assert_eq!(rep.reason, StopReason::Breakpoint);
    let media = r.committed_flash().unwrap().unwrap();
    let mut next = fixture("retain", "elf", false);
    assert!(next.seed_flash(&media[..128]).is_err());
    next.seed_flash(&media).unwrap();
    assert_eq!(next.committed_flash().unwrap().unwrap(), media);
    assert_eq!(next.read_u32(0x081ffff0).unwrap(), 0x4770202a);
}

const CAN: u64 = 0x4000a400;
fn network() -> Machine {
    let mut m = setup();
    wr(&mut m, R + 0xa0, 512);
    wr(&mut m, R, 0x50001);
    at(&mut m, 2000);
    m
}
fn init_can(m: &mut Machine, i: u64, mode: u32) {
    let b = CAN + 1024 * i;
    for (o, v) in [
        (0x18, 3),
        (0x18, 3 | mode),
        (0x1c, 0x300),
        (0x54, 1 | (1 << 21)),
        (0x5c, 1),
        (0x18, mode),
    ] {
        wr(m, b + o, v);
    }
}
fn send(m: &mut Machine, i: u64, id: u32, val: u32) {
    let t = CAN + 0xa78 + i * 0x350;
    wr(m, t, id << 18);
    wr(m, t + 4, 4 << 16);
    wr(m, t + 8, val);
    wr(m, CAN + 1024 * i + 0xcc, 1);
}
#[test]
fn no_ack() {
    let mut m = network();
    init_can(&mut m, 0, 64);
    send(&mut m, 0, 0x110, 42);
    at(&mut m, 50000);
    assert_eq!(m.peek(CAN + 0xd4, W).unwrap(), 0);
    assert_eq!(m.peek(CAN + 0x44, W).unwrap() & 7, 3);
    assert_eq!(m.peek(CAN + 0x40, W).unwrap() & 255, 8);
    assert_eq!(m.irq_level(39), Some(true));
    wr(&mut m, CAN + 0x50, 1 << 21);
    assert_eq!(m.irq_level(39), Some(false));
}

#[test]
fn can_contend() {
    for reverse in [false, true] {
        let mut m = network();
        let a = m.component_id("fdcan1").unwrap();
        let b = m.component_id("fdcan2").unwrap();
        assert!(m.connect_fdcan_bus(&[a, a]).is_err());
        m.connect_fdcan_bus(&[b, a]).unwrap();
        init_can(&mut m, 0, 0);
        init_can(&mut m, 1, 0);
        for i in if reverse { [1, 0] } else { [0, 1] } {
            send(
                &mut m,
                i,
                if i == 0 { 0x622 } else { 0x101 },
                if i == 0 { 100 } else { 200 },
            );
        }
        let t = m.next_deadline(b).unwrap().unwrap();
        at(&mut m, t - 1);
        assert_eq!(m.peek(CAN + 0x90, W).unwrap() & 127, 0);
        at(&mut m, t);
        assert_eq!(m.peek(CAN + 0x8b8, W).unwrap(), 200);
        assert_eq!(m.peek(CAN + 0xc8, W).unwrap(), 1);
        assert_eq!(m.irq_level(39), Some(true));
        let t2 = m.next_deadline(a).unwrap().unwrap();
        assert!(t2 > t);
        at(&mut m, t2);
        assert_eq!(m.peek(CAN + 0xc08, W).unwrap(), 100);
        assert_eq!(m.irq_level(109), Some(true));
        assert_eq!(m.peek(CAN + 0xd4, W).unwrap(), 1);
    }
}
#[test]
fn can_silent() {
    let mut m = network();
    let ids = [
        m.component_id("fdcan1").unwrap(),
        m.component_id("fdcan2").unwrap(),
    ];
    m.connect_fdcan_bus(&ids).unwrap();
    init_can(&mut m, 0, 0);
    init_can(&mut m, 1, 32);
    send(&mut m, 0, 123, 678);
    at(&mut m, 200000);
    assert_eq!(m.peek(CAN + 0x40, W).unwrap() & 255, 128);
    assert_eq!(m.peek(CAN + 0x44, W).unwrap() & 0xe0, 96);
    assert_eq!(m.peek(CAN + 0xd4, W).unwrap(), 0);
    // A running controller needs a separate INIT request before setting CCE.
    wr(&mut m, CAN + 1024 + 0x18, 1);
    init_can(&mut m, 1, 0);
    assert_eq!(m.peek(CAN + 1024 + 0x18, W).unwrap() & 35, 0);
    at(&mut m, 250000);
    assert_eq!(m.peek(CAN + 0xd4, W).unwrap(), 1);
    assert_eq!(m.peek(CAN + 0x40, W).unwrap() & 255, 127);
}

#[test]
fn can_tied_identifier_does_not_create_ack() {
    for same in [false, true] {
        let mut m = network();
        let a = m.component_id("fdcan1").unwrap();
        let b = m.component_id("fdcan2").unwrap();
        m.connect_fdcan_bus(&[b, a]).unwrap();
        init_can(&mut m, 0, 64);
        init_can(&mut m, 1, 64);
        send(&mut m, 0, 0x205, 1);
        send(&mut m, 1, 0x205, if same { 1 } else { 2 });
        at(&mut m, 50000);
        for base in [CAN, CAN + 1024] {
            assert_eq!(m.peek(base + 0xd4, W).unwrap(), 0, "false TXBTO");
            assert_eq!(m.peek(base + 0x90, W).unwrap() & 127, 0);
            assert_eq!(m.peek(base + 0x40, W).unwrap() & 255, 8);
            let lec = m.peek(base + 0x44, W).unwrap() & 7;
            if same {
                assert_eq!(lec, 3);
            } else {
                assert!(matches!(lec, 4 | 5));
            }
        }
    }
}
