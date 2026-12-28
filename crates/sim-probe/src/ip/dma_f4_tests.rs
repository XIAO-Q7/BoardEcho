use super::{dma_f4::DmaF4, gpdma::DmaOperation};
use crate::{
    chip::Target, component::*, diagnostics::SoftWarningKind, dma::DmaMemory, EventKind, Machine,
};

const WORD: Access = Access {
    position: 0,
    width: Width::Word,
};
const DMA1: u64 = 0x4002_6000;
const DMA2: u64 = 0x4002_6400;
const RCC: u64 = 0x4002_3800;
const USART2: u64 = 0x4000_4400;
const RAM: u32 = 0x2000_0000;
const EN: u32 = 1;
const TCIE: u32 = 1 << 4;
const HTIE: u32 = 1 << 3;
const M2M: u32 = 2 << 6;
const MINC: u32 = 1 << 10;
const PINC: u32 = 1 << 9;
const DBM: u32 = 1 << 18;
const CT: u32 = 1 << 19;
const HT: u32 = 1 << 4;
const TC: u32 = 1 << 5;

fn base(stream: u32) -> u32 {
    0x10 + 0x18 * stream
}
fn program(d: &mut DmaF4, s: u32, n: u32, cr: u32) {
    let b = base(s);
    for (r, v) in [
        (4, n),
        (8, 0x1000),
        (12, 0x2000),
        (16, 0x3000),
        (0, cr | EN),
    ] {
        d.write(b + r, v, WORD).unwrap();
    }
}
fn beat(d: &mut DmaF4, levels: &[bool; 64], expected: DmaOperation, result: u32) {
    let tx = d.plan(levels).expect("ready stream");
    assert_eq!(tx.operation, expected);
    d.commit(tx, Ok(result));
}

#[test]
fn m2m_widths_increment_half_and_complete_flags() {
    for size in 0..=2 {
        let width = 1 << size;
        let v = [0x98, 0xba98, 0xfedcba98][size as usize];
        let mut d = DmaF4::new();
        program(
            &mut d,
            3,
            3,
            M2M | MINC | PINC | HTIE | TCIE | size << 11 | size << 13,
        );
        for i in 0..3 {
            beat(
                &mut d,
                &[false; 64],
                DmaOperation::Read {
                    address: 0x1000 + i * u32::from(width),
                    width,
                },
                v,
            );
            beat(
                &mut d,
                &[false; 64],
                DmaOperation::Write {
                    address: 0x2000 + i * u32::from(width),
                    width,
                    value: v,
                },
                0,
            );
            let flags = match i {
                0 => 0,
                1 => HT,
                _ => HT | TC,
            };
            assert_eq!(d.peek(0, WORD), Ok(flags << 22));
            assert_eq!(d.irq(3), i >= 1);
            assert_eq!(d.peek(base(3) + 4, WORD), Ok(2 - i));
        }
        assert_eq!(d.peek(base(3), WORD).unwrap() & EN, 0);
        assert!(d.plan(&[true; 64]).is_none());
        d.write(8, HT << 22, WORD).unwrap();
        assert_eq!(d.peek(0, WORD), Ok(TC << 22));
        d.write(8, TC << 22, WORD).unwrap();
        assert!(!d.irq(3));
    }
}
#[test]
fn double_buffer_reloads_both_addresses_and_toggles_ct() {
    let mut d = DmaF4::new();
    program(&mut d, 7, 2, M2M | DBM | MINC | PINC | CT);
    for dest in [0x3000, 0x2000, 0x3000] {
        for i in 0..2 {
            beat(
                &mut d,
                &[false; 64],
                DmaOperation::Read {
                    address: 0x1000 + i,
                    width: 1,
                },
                42,
            );
            beat(
                &mut d,
                &[false; 64],
                DmaOperation::Write {
                    address: dest + i,
                    width: 1,
                    value: 42,
                },
                0,
            );
        }
        assert_eq!(
            d.peek(base(7), WORD).unwrap() & (CT | EN),
            if dest == 0x3000 { EN } else { CT | EN }
        );
        assert_eq!(d.peek(base(7) + 4, WORD), Ok(2));
        assert_eq!(d.peek(4, WORD), Ok((HT | TC) << 22));
    }
}
#[test]
fn priority_then_lowest_stream_and_staged_write_survives_request_drop() {
    let mut d = DmaF4::new();
    for (s, pl) in [(1, 0), (2, 3), (6, 3)] {
        program(&mut d, s, 1, pl << 16 | 5 << 25);
    }
    let mut levels = [false; 64];
    for s in [1, 2, 6] {
        levels[s * 8 + 5] = true;
    }
    for s in [2, 6, 1] {
        let tx = d.plan(&levels).unwrap();
        assert_eq!(tx.channel, s);
        d.commit(tx, Ok(0x5a));
        levels[s * 8 + 5] = false;
        beat(
            &mut d,
            &levels,
            DmaOperation::Write {
                address: 0x2000,
                width: 1,
                value: 0x5a,
            },
            0,
        );
    }
}
#[test]
fn disable_flushes_staging_protects_config_and_invalidates_old_plan() {
    let mut d = DmaF4::new();
    let b = base(4);
    assert_eq!(d.peek(b + 20, WORD), Ok(0x21));
    program(&mut d, 4, 2, M2M | TCIE);
    let stale = d.plan(&[false; 64]).unwrap();
    d.commit(stale, Ok(42));
    let stale = d.plan(&[false; 64]).unwrap();
    for r in [4, 8, 12, 16, 20] {
        let old = d.peek(b + r, WORD);
        d.write(b + r, 0xffff, WORD).unwrap();
        assert_eq!(d.peek(b + r, WORD), old);
    }
    d.write(b, EN, WORD).unwrap();
    assert_eq!(d.peek(b, WORD), Ok(M2M | TCIE | EN));
    d.write(b, 0, WORD).unwrap();
    assert_eq!(d.peek(b, WORD), Ok(M2M | TCIE));
    assert_eq!(d.peek(4, WORD), Ok(TC));
    assert!(d.irq(4));
    d.set_clock(false);
    assert!(!d.irq(4));
    assert_eq!(
        d.access_limitation(b, Some(1), WORD),
        Some(AccessLimitation::ClockDisabledWrite)
    );
    d.write(12, TC, WORD).unwrap();
    d.set_clock(true);
    assert!(d.irq(4));
    d.write(b, M2M | EN, WORD).unwrap(); // stale status never blocks enabling
    d.commit(stale, Err(()));
    assert_eq!(d.peek(b + 4, WORD), Ok(2));
    assert!(matches!(
        d.plan(&[false; 64]).unwrap().operation,
        DmaOperation::Read { .. }
    ));
    d.reset(0);
    program(&mut d, 4, 0, M2M);
    assert_eq!(d.peek(b, WORD), Ok(M2M));
    assert_eq!(d.peek(4, WORD), Ok(0));
}

#[test]
fn peripheral_increment_offset_only_in_fifo_mode_and_width_conversion() {
    for fifo in [false, true] {
        let mut d = DmaF4::new();
        d.write(base(0) + 20, if fifo { 0xff } else { 0 }, WORD)
            .unwrap();
        assert_eq!(
            d.peek(base(0) + 20, WORD),
            Ok(if fifo { 0xa7 } else { 0x20 })
        );
        program(&mut d, 0, 2, M2M | PINC | MINC | 1 << 15 | 2 << 13);
        for i in 0..2 {
            beat(
                &mut d,
                &[false; 64],
                DmaOperation::Read {
                    address: 0x1000 + i * if fifo { 4 } else { 1 },
                    width: 1,
                },
                0x1ab,
            );
            beat(
                &mut d,
                &[false; 64],
                DmaOperation::Write {
                    address: 0x2000 + i * 4,
                    width: 4,
                    value: 0xab,
                },
                0,
            );
        }
    }
}

struct Memory([u8; 32]);
impl DmaMemory for Memory {
    fn read(&mut self, address: u32, width: u8) -> Option<u32> {
        let start = address.checked_sub(RAM)? as usize;
        let mut v = [0; 4];
        v[..width as usize].copy_from_slice(self.0.get(start..start + width as usize)?);
        Some(u32::from_le_bytes(v))
    }
    fn write(&mut self, address: u32, width: u8, value: u32) -> bool {
        let start = address.wrapping_sub(RAM) as usize;
        let Some(dst) = self.0.get_mut(start..start + width as usize) else {
            return false;
        };
        dst.copy_from_slice(&value.to_le_bytes()[..width as usize]);
        true
    }
}
fn put(m: &mut Machine, a: u64, v: u32) {
    m.write(a, v, Width::Word).unwrap();
    m.advance_to(m.position(), 10000).unwrap();
}
fn reg(m: &Machine, a: u64) -> u32 {
    m.peek(a, Width::Word).unwrap()
}
fn machine() -> Machine {
    let mut m = Machine::new(Target::Stm32f429zi.peripherals()).unwrap();
    for kind in ["dma_transfer_error", "uart_rx_overrun"] {
        m.set_diagnostic_action(kind, crate::diagnostics::DiagnosticAction::Log)
            .unwrap();
    }
    m.advance_to(0, 10000).unwrap();
    put(&mut m, RCC + 0x30, (1 << 21) | (1 << 22));
    put(&mut m, RCC + 0x40, 1 << 17);
    put(&mut m, USART2 + 8, 16);
    put(&mut m, USART2 + 12, (1 << 13) | (1 << 3) | (1 << 2));
    m
}
fn configure(m: &mut Machine, b: u64, par: u32, mem: u32, n: u32, cr: u32) {
    for (r, v) in [(8, par), (12, mem), (4, n), (0, cr | EN)] {
        put(m, b + r, v);
    }
}
#[test]
fn usart2_rx_circular_wraps_and_routes_stream5_irq16() {
    let mut m = machine();
    let mut mem = Memory([0; 32]);
    let b = DMA1 + u64::from(base(5));
    put(&mut m, USART2 + 20, 1 << 6);
    configure(
        &mut m,
        b,
        USART2 as u32 + 4,
        RAM,
        8,
        4 << 25 | MINC | 1 << 8 | TCIE | HTIE,
    );
    let uart = m.component_id("usart2").unwrap();
    for byte in 1..=19 {
        m.schedule_usart_byte(u64::from(byte) * 20, uart, byte, 0)
            .unwrap();
    }
    for (t, n, flags) in [(80, 4, HT), (160, 8, TC), (380, 5, TC | HT)] {
        // The injected byte is available at t. APB setup cannot consume DR;
        // the next position reads it and the following SRAM grant retires it.
        m.advance_with_memory(t, 10000, &mut mem).unwrap();
        assert_ne!(reg(&m, USART2) & 0x20, 0);
        let previous = if n == 8 { 1 } else { n + 1 };
        assert_eq!(reg(&m, b + 4), previous);
        m.advance_with_memory(t + 1, 10000, &mut mem).unwrap();
        assert_eq!(reg(&m, USART2) & 0x20, 0);
        assert_eq!(reg(&m, b + 4), previous);
        let t = t + 2;
        m.advance_with_memory(t, 10000, &mut mem).unwrap();
        assert_eq!(reg(&m, b + 4), n);
        assert_eq!(reg(&m, DMA1 + 4), flags << 6);
        assert_eq!(m.irq_level(16), Some(true));
        assert_eq!(reg(&m, USART2) & 0x28, 0); // no RXNE or ORE after DMA read
        put(&mut m, DMA1 + 12, flags << 6);
        m.advance_with_memory(t, 10000, &mut mem).unwrap();
        assert_eq!(m.irq_level(16), Some(false));
    }
    assert_eq!(&mem.0[..8], &[17, 18, 19, 12, 13, 14, 15, 16]);
    assert!(reg(&m, b) & EN != 0);
    assert!(!m.soft_warning_counts().contains_key("uart_rx_overrun"));
    assert!(!m.soft_warning_counts().contains_key("unmodeled_access"));
}
#[test]
fn usart2_tx_drains_memory_in_order_on_stream6() {
    let mut m = machine();
    let mut mem = Memory([0; 32]);
    mem.0[..4].copy_from_slice(b"midi");
    let b = DMA1 + u64::from(base(6));
    put(&mut m, USART2 + 20, 1 << 7);
    configure(
        &mut m,
        b,
        USART2 as u32 + 4,
        RAM,
        4,
        4 << 25 | MINC | 1 << 6 | TCIE,
    );
    m.advance_with_memory(3000, 10000, &mut mem).unwrap();
    assert_eq!(reg(&m, b + 4), 0);
    assert_eq!(m.irq_level(17), Some(true));
    let bytes: Vec<_> = m
        .take_trace()
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::SerialByte {
                byte,
                incoming: false,
                ..
            } => Some(byte),
            _ => None,
        })
        .collect();
    assert_eq!(bytes, b"midi");
}
#[test]
fn dma2_bus_errors_stop_the_stream_and_report_the_fault_address() {
    let bad = 0x7000_0000;
    for (src, dst) in [(bad, RAM), (RAM, bad)] {
        let mut m = machine();
        let mut mem = Memory([0; 32]);
        let b = DMA2 + u64::from(base(7));
        configure(&mut m, b, src, dst, 1, M2M | 1 << 2);
        m.advance_with_memory(0, 10000, &mut mem).unwrap();
        if dst == bad {
            // Destination faults are not visible at the successful source read.
            assert_eq!(reg(&m, DMA2 + 4), 0);
            assert_eq!(m.irq_level(70), Some(false));
            m.advance_with_memory(1, 10000, &mut mem).unwrap();
        }
        assert_eq!(reg(&m, DMA2 + 4), 8 << 22);
        assert_eq!(reg(&m, b) & EN, 0);
        assert_eq!(reg(&m, b + 4), 1);
        assert_eq!(m.irq_level(70), Some(true));
        assert_eq!(m.soft_warning_counts().get("dma_transfer_error"), Some(&1));
        assert!(m.soft_warnings().iter().any(|w| matches!(w.kind,SoftWarningKind::DmaTransferError{channel:7,address} if address==bad)));
    }
}

#[test]
fn peripheral_status_drives_f4_i2c_adc_and_spi_routes() {
    let mut m = machine();
    let mut mem = Memory([0; 32]);
    // Software cannot manufacture an I2C RX request by writing SR1.
    // ADC3 and SPI6, in contrast, both have hardware requests pending.
    let i2c = 0x4000_5800; // I2C2 RX, DMA1 stream 3 channel 7
    let adc = 0x4001_2200; // ADC3, DMA2 stream 1 channel 2
    let spi = 0x4001_5400; // SPI6 TX, DMA2 stream 5 channel 1
    put(&mut m, RCC + 0x40, 1 << 22);
    put(&mut m, RCC + 0x44, (1 << 10) | (1 << 21));
    put(&mut m, i2c, 1);
    put(&mut m, i2c + 4, 1 << 11);
    put(&mut m, i2c + 0x10, 0xd3);
    put(&mut m, i2c + 0x14, 1 << 6);
    put(&mut m, RCC + 0x30, (1 << 21) | (1 << 22) | 1);
    put(&mut m, 0x4002_0000, 3);
    m.schedule_voltage(
        0,
        "gpioa.0",
        crate::ip::adc::AnalogValue::Volts(3.3 * 291.0 / 4095.0),
    )
    .unwrap();
    put(&mut m, adc + 8, (1 << 30) | (1 << 8) | 1);
    put(&mut m, spi + 4, 2); // TXDMAEN while TXE is set
    let spi_tx = DMA2 + u64::from(base(5));
    mem.0[4] = 0xa5;
    configure(
        &mut m,
        DMA1 + u64::from(base(3)),
        i2c as u32 + 0x10,
        RAM,
        2,
        7 << 25 | MINC,
    );
    configure(
        &mut m,
        DMA2 + u64::from(base(1)),
        adc as u32 + 0x4c,
        RAM + 2,
        2,
        2 << 25 | MINC | 1 << 13 | 1 << 11,
    );
    configure(
        &mut m,
        spi_tx,
        spi as u32 + 12,
        RAM + 4,
        1,
        1 << 25 | 1 << 6,
    );
    m.advance_with_memory(30, 10000, &mut mem).unwrap();
    // ADC conversion -> APB data phase -> SRAM destination write.
    assert_eq!(reg(&m, adc) & 2, 2);
    assert_eq!(&mem.0[..4], &[0; 4]);
    m.advance_with_memory(31, 10000, &mut mem).unwrap();
    assert_eq!(reg(&m, adc) & 2, 0);
    assert_eq!(&mem.0[..4], &[0; 4]);
    m.advance_with_memory(32, 10000, &mut mem).unwrap();
    assert_eq!(&mem.0[..4], &[0, 0, 0x23, 1]);
    assert_eq!(reg(&m, i2c + 0x14) & (1 << 6), 0);
    assert_eq!(reg(&m, adc) & 2, 0);
    assert_eq!(reg(&m, DMA1 + u64::from(base(3)) + 4), 2);
    assert_eq!(reg(&m, DMA2 + u64::from(base(1)) + 4), 1);
    assert_eq!(reg(&m, spi_tx) & EN, 0);
    assert!(m.take_trace().iter().any(|e| matches!(
        e.kind,
        EventKind::Dma {
            channel: 5,
            operation: DmaOperation::Write {
                address: 0x4001_540c,
                width: 1,
                value: 0xa5
            },
            success: true,
            ..
        }
    )));
}

#[test]
fn dma_register_destination_can_enable_another_stream() {
    let mut m = machine();
    let mut mem = Memory([0; 32]);
    mem.0[..4].copy_from_slice(&(EN | M2M).to_le_bytes());
    mem.0[4] = 0x7b;
    let second = DMA2 + u64::from(base(1));
    put(&mut m, second + 4, 1);
    put(&mut m, second + 8, RAM + 4);
    put(&mut m, second + 12, RAM + 5);
    configure(
        &mut m,
        DMA2 + u64::from(base(0)),
        RAM,
        second as u32,
        1,
        M2M | 2 << 11 | 2 << 13,
    );
    m.advance_with_memory(0, 10000, &mut mem).unwrap();
    assert_eq!(reg(&m, second) & EN, 0);
    m.advance_with_memory(1, 10000, &mut mem).unwrap();
    assert_ne!(reg(&m, second) & EN, 0);
    assert_eq!(reg(&m, DMA2), TC);
    m.advance_with_memory(2, 10000, &mut mem).unwrap();
    assert_eq!(mem.0[5], 0);
    m.advance_with_memory(3, 10000, &mut mem).unwrap();
    assert_eq!(mem.0[5], 0x7b);
    assert_eq!(reg(&m, DMA2), TC | (TC << 6));
    assert_eq!(
        m.take_trace()
            .iter()
            .filter(|e| matches!(e.kind, EventKind::Dma { .. }))
            .count(),
        4
    );
}
