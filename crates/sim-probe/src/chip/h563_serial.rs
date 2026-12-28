use super::*;
use crate::{
    chip::{ChipPack, Stm32, Stm32Pack},
    fabric::digital::Level,
    parts::PartInput,
};
const R: u64 = 0x44020c00;
const I1: u64 = 0x40005400;
const I2: u64 = 0x40005800;
const W: Width = Width::Word;
const BUS: [(&str, &str); 2] = [("gpiob.6", "gpiof.1"), ("gpiob.7", "gpiof.0")];
fn wr(m: &mut Machine, a: u64, v: u32) {
    m.write(a, v, W).unwrap();
    m.advance_to(m.position(), 4096).unwrap();
}
fn connect(c: &mut crate::chip::ChipConfig, wires: &[(&str, &str)]) {
    for &(x, y) in wires {
        c.digital.nets.push(vec![x.into(), y.into()]);
    }
}
fn board(case: &str, wires: &[(&str, &str)]) -> Runtime {
    configured_board(
        case,
        wires,
        crate::ip::rcc::RccParams::h5().live_pll_outputs,
    )
}
pub(super) fn configured_board(
    case: &str,
    wires: &[(&str, &str)],
    live_pll_outputs: bool,
) -> Runtime {
    let mut p = Stm32Pack::builtin(Stm32::Stm32h563zi);
    for i in &mut p.chip_config.instances {
        if let crate::chip::ModelConfig::Rcc(params) = &mut i.model {
            params.live_pll_outputs = live_pll_outputs;
        }
    }
    connect(&mut p.chip_config, wires);
    let image = std::fs::read(format!(
        "{}/../../target/h5/{case}/app.elf",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let mut b = p.reference_board.clone();
    // A wired SPI fixture using PA7 needs the PHY's actively driven CRS_DV
    // disconnected. Keep the default board and Ethernet topology unchanged.
    if wires.iter().any(|&(a, b)| a == "gpioa.7" || b == "gpioa.7") {
        b.nets
            .retain(|net| !net.pins.iter().any(|pin| pin == "phy.CRS_DV"));
    }
    let mut r = Runtime::for_chip_pack(
        &processors(),
        &image,
        &ChipPack::Stm32(p.into()),
        b,
        Default::default(),
    )
    .unwrap();
    r.set_acceleration(crate::AccelerationConfig::fast());
    r.set_spin_ff(true);
    r
}
#[test]
#[ignore = "CubeH5"]
fn h563_cube_spi_strict_gate() {
    let mut r = spi_master(false);
    assert_eq!(r.peek_mmio(R + 0x28, W).unwrap() & (1 << 17), 0);
    assert_eq!(r.peek_mmio(0x40013014, W).unwrap() >> 16, 117);
    assert_eq!(variable(&mut r, "aRxBuffer", 117), [0; 117]);
}
fn spi_master(live: bool) -> Runtime {
    // Passive MOSI->MISO wire, no byte injection. This does not test the remote slave example.
    let mut r = configured_board(
        "SPI_FullDuplex_ComIT_Master",
        &[("gpioa.7", "gpioa.6")],
        live,
    );
    let b = r.peripherals().part_id("b1").unwrap();
    r.peripherals_mut()
        .schedule_part_input(1, b, PartInput::Press(true))
        .unwrap();
    super::uart::run_positions(&mut r, 400000);
    eprintln!(
        "spi pc={:x} sr={:x?} cr={:x?}",
        r.pc(),
        r.peek_mmio(0x40013014, W),
        r.peek_mmio(0x40013000, W)
    );
    r
}
#[test]
#[ignore = "CubeH5; simulated jumper"]
fn h563_cube_spi_rev_x_loopback() {
    let mut r = spi_master(crate::ip::rcc::RccParams::h5().live_pll_outputs);
    assert_eq!(r.peek_mmio(R + 0x28, W).unwrap(), 0x30417);
    let tx = variable(&mut r, "aTxBuffer", 117);
    assert_eq!(variable(&mut r, "aRxBuffer", 117), tx);
    assert_eq!(r.pin_level("gpiob.0").unwrap(), Level::High);
    assert_eq!(r.pin_level("gpiof.4").unwrap(), Level::High);
    assert_eq!(r.pin_level("gpiog.4").unwrap(), Level::Low);
}
fn master(m: &mut Machine) {
    let b = 0x42020400;
    for (a, v) in [(R + 0x8c, 2), (R + 0x9c, 1 << 21)] {
        wr(m, a, m.peek(a, W).unwrap() | v);
    }
    for (a, v) in [
        (b + 4, 0xc0),
        (b + 12, 5 << 12),
        (b + 32, 0x44000000),
        (b, m.peek(b, W).unwrap() & !(15 << 12) | (10 << 12)),
        (I1 + 16, 0x303),
        (I1, 1),
    ] {
        wr(m, a, v);
    }
}
fn pair(addr: u32) -> Machine {
    let mut c = Target::Stm32h563zi.peripherals();
    connect(&mut c, &BUS);
    let mut m = Machine::new(c).unwrap();
    m.advance_to(0, 4096).unwrap();
    master(&mut m);
    let f = 0x42021400;
    for (a, v) in [
        (R + 0x8c, 34),
        (R + 0x9c, 3 << 21),
        (f + 4, 3),
        (f + 32, 0x44),
        (f, 10),
        (I2 + 8, (1 << 15) | addr),
        (I2, 9),
    ] {
        wr(&mut m, a, v);
    }
    m
}
#[test]
fn h563_i2c_10bit_stretch_and_read() {
    let mut m = pair(0x400 | 0x30f);
    wr(&mut m, I1 + 4, 0x02012c00 | 0x30f);
    for (at, dir) in [(500, 0), (1000, 1 << 16)] {
        m.advance_to(at, 8192).unwrap();
        assert_eq!(m.peek(I1 + 24, W).unwrap() & 16, 0);
        assert_eq!(m.peek(I2 + 24, W).unwrap() & 0x10008, 8 | dir);
        assert_eq!(m.pin_level("gpiof.1").unwrap(), Level::Low);
        assert_eq!(m.irq_level(53), Some(true));
        wr(&mut m, I2 + 28, 8);
    }
    wr(&mut m, I2 + 40, 0x56);
    m.advance_to(1500, 8192).unwrap();
    assert_eq!(m.peek(I1 + 24, W).unwrap() & 0x34, 0x24);
    assert_eq!(m.peek(I1 + 36, W).unwrap(), 0x56);
    assert_eq!(m.read(I1 + 36, W).unwrap(), 0x56);
    assert_eq!(m.peek(I1 + 24, W).unwrap() & 4, 0);
}
#[test]
fn h563_i2c_reject_wrong_low_address() {
    let mut m = pair(0x400 | 0x30f);
    wr(&mut m, I1 + 4, 0x02012800 | 0x30e);
    m.advance_to(500, 8192).unwrap();
    assert_eq!(m.peek(I2 + 24, W).unwrap() & 8, 0);
    assert_eq!(m.peek(I1 + 24, W).unwrap() & 0x8030, 0x30);
}

// Controlled master drives I2C1 via real MMIO. Only SCL/SDA connect it to
// the unmodified default Cube slave on I2C2. Neither side writes guest RAM.
fn exchange_i2c(case: &str, payload: &[u8]) {
    let mut r = board(case, &BUS);
    super::uart::run_positions(&mut r, 50000);
    master(&mut r.peripherals_mut());
    let mut result = Vec::new();
    for reading in [false, true] {
        let cmd = 0x02002800 | 0x30f | ((reading as u32) << 10) | ((payload.len() as u32) << 16);
        wr(&mut r.peripherals_mut(), I1 + 28, 0x3f38);
        wr(&mut r.peripherals_mut(), I1 + 4, cmd);
        let mut sent = 0;
        for _ in 0..3000 {
            super::uart::run_positions(&mut r, 128);
            let isr = r.peek_mmio(I1 + 24, W).unwrap();
            assert_eq!(
                isr & 0x1f10,
                0,
                "{case} master error {isr:x} at byte {sent}, peer={:x?}",
                r.peek_mmio(I2 + 24, W)
            );
            if !reading && isr & 2 != 0 {
                wr(&mut r.peripherals_mut(), I1 + 40, payload[sent].into());
                sent += 1;
            }
            if reading && isr & 4 != 0 {
                let mut m = r.peripherals_mut();
                result.push(m.read(I1 + 36, W).unwrap() as u8);
                let at = m.position();
                m.advance_to(at, 4096).unwrap();
            }
            if isr & 32 != 0 {
                break;
            }
        }
        let master_status = r.peek_mmio(I1 + 24, W).unwrap();
        eprintln!("{case} read={reading} sent={sent} got={} pc={:x} master={master_status:x} slave={:x?} dma={:x?}",result.len(),r.pc(),r.peek_mmio(I2+24,W),[0x400202e0,0x40020360].map(|a|r.peek_mmio(a,W)));
        assert_ne!(master_status & 32, 0);
        super::uart::run_positions(&mut r, 10000);
        if !reading {
            assert_eq!(sent, payload.len());
            assert_eq!(variable(&mut r, "aRxBuffer", sent), payload);
        }
    }
    assert_eq!(result, payload);
    assert_eq!(r.pin_level("gpiog.4").unwrap(), Level::Low);
}
#[test]
#[ignore = "CubeH5"]
fn h563_cube_i2c_polling() {
    exchange_i2c(
        "I2C_TwoBoards_ComPolling",
        &b" ****I2C_TwoBoards communication based on Polling**** ".repeat(3),
    );
}
#[test]
#[ignore = "CubeH5"]
fn h563_cube_i2c_dma() {
    exchange_i2c(
        "I2C_TwoBoards_ComDMA",
        &b" ****I2C_TwoBoards communication based on DMA**** ".repeat(3),
    );
}

#[test]
#[ignore = "CubeH5"]
fn h563_cube_spi_slave() {
    // Master SPI2 drives SCK/MOSI. The slave must shift MISO and service IRQ55.
    let mut r = board(
        "SPI_FullDuplex_ComIT_Slave",
        &[
            ("gpiob.13", "gpioa.5"),
            ("gpiob.14", "gpioa.6"),
            ("gpiob.15", "gpioa.7"),
        ],
    );
    super::uart::run_positions(&mut r, 50000);
    let s = 0x40003800;
    let b = 0x42020400;
    let payload=b"****SPI - Two Boards communication based on Interrupt **** SPI Message ******** SPI Message ******** SPI Message ****";
    {
        let mut m = r.peripherals_mut();
        for (a, v) in [(R + 0x8c, 2), (R + 0x9c, 1 << 14)] {
            let old = m.peek(a, W).unwrap();
            wr(&mut m, a, old | v);
        }
        let mode = (m.peek(b, W).unwrap() & !(0x3f << 26)) | (0x2a << 26);
        for (a, v) in [
            (R + 0xe0, 4 << 3),
            (b + 36, 0x55500000),
            (b, mode),
            (s + 8, 7 | (4 << 28)),
            (s, 0x1000),
            (s + 12, 0x4400000),
            (s + 4, payload.len() as u32),
            (s, 0x1001),
        ] {
            wr(&mut m, a, v);
        }
    }
    let mut reply = Vec::new();
    let mut sent = 0;
    for _ in 0..5000 {
        let status = r.peek_mmio(s + 20, W).unwrap();
        if status & 1 != 0 {
            let mut m = r.peripherals_mut();
            reply.push(m.read(s + 48, Width::Byte).unwrap() as u8);
            let at = m.position();
            m.advance_to(at, 4096).unwrap();
        }
        if status & 2 != 0 && sent < payload.len() {
            wr(&mut r.peripherals_mut(), s + 32, payload[sent].into());
            sent += 1;
            if sent == 1 {
                wr(&mut r.peripherals_mut(), s, 0x1201);
            }
        }
        if reply.len() == payload.len() {
            break;
        }
        super::uart::run_positions(&mut r, 128);
    }
    super::uart::run_positions(&mut r, 10000);
    eprintln!(
        "SPI2 peer sent {sent}, got {} pc={:x} SR1={:x?} SR2={:x?}",
        reply.len(),
        r.pc(),
        r.peek_mmio(0x40013014, W),
        r.peek_mmio(s + 20, W)
    );
    assert_eq!(reply, payload);
    assert_eq!(variable(&mut r, "aRxBuffer", payload.len()), payload);
    assert_eq!(r.pin_level("gpiob.0").unwrap(), Level::High);
    assert_eq!(r.pin_level("gpiof.4").unwrap(), Level::High);
    assert_eq!(r.pin_level("gpiog.4").unwrap(), Level::Low);
}

#[test]
fn h563_spi_modes_both_orders_and_peek() {
    for mode in 0..4 {
        for order in 0..2 {
            let mut c = Target::Stm32h563zi.peripherals();
            connect(&mut c, &[("gpioa.6", "gpioa.7")]);
            let mut m = Machine::new(c).unwrap();
            m.advance_to(0, 4096).unwrap();
            let s = 0x40013000;
            for (a, v) in [
                (R + 0x8c, 1),
                (R + 0xa4, 1 << 12),
                (R + 0xe0, 4),
                (0x42020020, 0x55500000),
                (0x42020000, 0xa800),
                (s, 0x1000),
                (s + 8, 7 | (2 << 28)),
                (s + 12, 0x4400000 | (mode << 24) | (order << 23)),
                (s + 4, 2),
                (s + 16, 8),
                (s, 0x1001),
                (s + 32, 0xd3),
                (s + 32, 0x4a),
                (s, 0x1201),
            ] {
                wr(&mut m, a, v);
            }
            m.advance_to(150, 8192).unwrap();
            assert_eq!(m.irq_level(55), Some(true));
            for data in [0xd3, 0x4a] {
                for _ in 0..2 {
                    assert_eq!(
                        m.peek(s + 48, Width::Byte).unwrap(),
                        data,
                        "mode {mode} order {order}"
                    );
                }
                assert_eq!(m.read(s + 48, Width::Byte).unwrap(), data);
                m.advance_to(150, 4096).unwrap();
            }
            wr(&mut m, s + 24, 8);
            assert_eq!(m.irq_level(55), Some(false));
        }
    }
}
