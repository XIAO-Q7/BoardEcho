use super::*;
const A: Access = Access {
    position: 0,
    width: Width::Word,
};
fn wr(d: &mut HashU5, o: u32, v: u32) {
    d.write(o, v, A).unwrap();
}
fn rd(d: &mut HashU5, o: u32) -> u32 {
    d.read(o, A).unwrap()
}
fn setup(cfg: u32) -> HashU5 {
    let mut d = HashU5::default();
    d.set_clock(true);
    wr(&mut d, 0, cfg | 4);
    d
}
fn push(d: &mut HashU5, data: &[u8], kind: u32) {
    for bytes in data.chunks(4) {
        let mut buf = [0; 4];
        buf[..bytes.len()].copy_from_slice(bytes);
        let w = u32::from_be_bytes(buf);
        wr(
            d,
            4,
            match kind {
                0 => w,
                1 => w.rotate_left(16),
                2 => w.swap_bytes(),
                _ => w.reverse_bits(),
            },
        );
    }
}
fn phase(d: &mut HashU5, data: &[u8], kind: u32) {
    push(d, data, kind);
    wr(d, 8, 256 | ((data.len() as u32 * 8) % 32));
}
fn digest(d: &mut HashU5, n: usize) -> String {
    (0..n)
        .map(|i| {
            let v = rd(d, 0x310 + 4 * i as u32);
            if i < 5 {
                assert_eq!(rd(d, 12 + 4 * i as u32), v);
            }
            format!("{v:08x}")
        })
        .collect()
}
#[test]
fn standard_digests_empty_abc_and_multiple_blocks() {
    let multi: Vec<_> = (0..129).collect();
    for (algo, size, expected) in [
        (
            0,
            5,
            [
                "da39a3ee5e6b4b0d3255bfef95601890afd80709",
                "a9993e364706816aba3e25717850c26c9cd0d89d",
                "3352e41cc30b40ae80108970492b21014049e625",
            ],
        ),
        (
            1,
            4,
            [
                "d41d8cd98f00b204e9800998ecf8427e",
                "900150983cd24fb0d6963f7d28e17f72",
                "46f986692847558fc38b0cece591c20f",
            ],
        ),
        (
            2,
            7,
            [
                "d14a028c2a3a2bc9476102bb288234c415a2b01f828ea62ac5b3e42f",
                "23097d223405d8228642a477bda255b32aadbce4bda0b3f7e36c9da7",
                "a80cb91e08a62f062bd17db00d0e1979d041edeb52b497b205266b9c",
            ],
        ),
        (
            3,
            8,
            [
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                "5099c6a56203f9687f7d33f4bfdf576d31dc91f6b695ecea38b2770c87631135",
            ],
        ),
    ] {
        for kind in 0..4 {
            for (data, answer) in [b"".as_slice(), b"abc", &multi].into_iter().zip(expected) {
                let mut d = setup(algo << 17 | kind << 4);
                phase(&mut d, data, kind);
                assert_eq!(digest(&mut d, size), answer);
            }
        }
    }
    let mut d = setup(0);
    wr(&mut d, 4, 0x7fffffff);
    wr(&mut d, 8, 257);
    assert_eq!(
        digest(&mut d, 5),
        "bb6b3e18f0115b57925241676f5b1ae88747b08a"
    );
}
fn swap_context(d: &mut HashU5) -> HashU5 {
    let (imr, nblw, cr) = (rd(d, 32), rd(d, 8), rd(d, 0));
    let mut other = HashU5::default();
    other.set_clock(true);
    wr(&mut other, 32, imr);
    wr(&mut other, 8, nblw);
    wr(&mut other, 0, cr);
    wr(&mut other, 0, cr | 4);
    for i in 0..54 {
        let o = 0xf8 + 4 * i;
        wr(&mut other, o, rd(d, o));
    }
    other
}
#[test]
fn rfc4231_hmac_key_message_key_and_context() {
    for (key, msg, answer) in [
        (
            vec![0x0b; 20],
            b"Hi There".as_slice(),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
        ),
        (
            vec![0xaa; 131],
            b"Test Using Larger Than Block-Size Key - Hash Key First",
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54",
        ),
    ] {
        let mut d = setup(3 << 17 | 64 | u32::from(key.len() > 64) << 16);
        phase(&mut d, &key, 0);
        assert_eq!(rd(&mut d, 36) & 3, 1);
        push(&mut d, &msg[..4], 0);
        d = swap_context(&mut d);
        phase(&mut d, &msg[4..], 0);
        assert_eq!(rd(&mut d, 36) & 3, 1);
        d = swap_context(&mut d);
        phase(&mut d, &key, 0);
        assert_eq!(rd(&mut d, 36) & 3, 3);
        assert_eq!(digest(&mut d, 8), answer);
    }
}
#[test]
fn context_restores_partial_second_block_flags_and_dma_boundary() {
    let mut d = setup(3 << 17 | 8 | 1 << 13);
    wr(&mut d, 32, 1);
    assert!(d.irq_level());
    wr(&mut d, 36, 0);
    assert!(!d.irq_level());
    let data: Vec<_> = (0..129).collect();
    push(&mut d, &data[..80], 0);
    assert!(d.dma_request());
    d.dma_done();
    assert!(d.dma_request()); // MDMAT: can immediately accept another buffer
    wr(&mut d, 0, 3 << 17 | 1 << 13); // HAL DMA completion callback clears DMAE
    assert!(!d.dma_request());
    assert_eq!(rd(&mut d, 36) & 2, 0);
    d = swap_context(&mut d);
    wr(&mut d, 0, 3 << 17 | 8);
    wr(&mut d, 32, 2);
    push(&mut d, &data[80..], 0);
    wr(&mut d, 8, 8);
    d.dma_done();
    assert!(d.irq_level());
    assert_eq!(
        digest(&mut d, 8),
        "5099c6a56203f9687f7d33f4bfdf576d31dc91f6b695ecea38b2770c87631135"
    );
    wr(&mut d, 36, 1);
    assert!(!d.irq_level());
    d.set_clock(false);
    wr(&mut d, 0, 4);
    d.set_clock(true);
    assert_eq!(rd(&mut d, 0), 3 << 17 | 8);
    d.reset(0);
    assert_eq!(rd(&mut d, 36), 1);
    assert_eq!(rd(&mut d, 0x310), 0);
}

#[test]
fn exact_fifo_block_can_be_finalized_or_continued() {
    let mut d = setup(3 << 17);
    assert_eq!(rd(&mut d, 36) >> 16, 16);
    push(&mut d, &[b'a'; 64], 0);
    let sr = rd(&mut d, 36);
    assert_eq!((sr >> 9) & 31, 16);
    assert_eq!(sr >> 16, 0);
    assert_ne!(sr & (1 << 15), 0);
    let mut saved = swap_context(&mut d);
    wr(&mut d, 8, 256);
    assert_eq!(
        digest(&mut d, 8),
        "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb"
    );
    wr(&mut saved, 4, 0x62000000);
    assert_eq!(rd(&mut saved, 36) & 1, 1); // 17th DIN starts the compressor
    wr(&mut saved, 8, 264);
    assert_eq!(
        digest(&mut saved, 8),
        "3e63da2d835edc34e3bca8eef3a454427eae1b01381bbc01c6ca812e1066d660"
    );
}
