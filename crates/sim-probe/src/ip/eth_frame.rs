//! Project-owned algorithms adapted from legacy ip/eth_frame.rs at
//! 4981cbc20f16e58e5753b6049dd592da37f1f3dc.
//! Frame-level processing of the STM32F4 Ethernet MAC (RM0090 Rev 19 ch. 33.5): frame check sequence,
//! destination / source address filtering and the IPv4 checksum offload engine. Pure functions on
//! frame bytes and register values; `eth_f4.rs` calls them on the transmit and receive paths.
//!
//! Rules (RM0090 section):
//! * FCS (33.5.3, IEEE 802.3 3.2.9): CRC-32 polynomial 0x04C11DB7, reflected, initial value and
//!   final complement all ones, appended least significant byte first (`zlib`-compatible CRC-32).
//! * Hash filter index (33.8.1 ETH_MACHTHR): the upper 6 bits of the CRC of the 6 destination
//!   address bytes, bit order reversed; bit 5 selects HTHR (1) / HTLR (0), bits 4:0 the bit. The
//!   formula below reproduces both worked examples of the manual (DA 1F52419CB6AF -> 0x2C,
//!   A00A98000045 -> 0x07).
//! * Address filter (33.5.4, Tables 191 / 192): `filter` returns (pass, DA fail, SA fail) for
//!   MACFFR and the MAC address registers; RA passes every frame but still reports the result.
//!   MAC address n register pair: high (0x40 + 8n) AE 31, SA 30, MBC 29:24, address bytes 5..4;
//!   low (0x44 + 8n) bytes 3..0, byte 0 = the first byte on the wire. Address 0 is always enabled
//!   and always a DA. Without any address register enabled for SA comparison the SA filter
//!   reports pass (Table 192 does not cover this case -- inferred).
//! * Transmit checksum insertion (33.5.2 "Transmit checksum offload", TDES0.CIC 23:22): 01 IPv4
//!   header checksum; 10 header + TCP / UDP / ICMP checksum with the pseudo-header assumed already
//!   in the checksum field (included in the sum as it is); 11 header + payload with the
//!   pseudo-header computed (field ignored). ICMP over IPv4 has no pseudo-header: the manual
//!   requires its field to be 0 in both modes, "otherwise an incorrect checksum may be inserted"
//!   -- with CIC 10 a non-zero field is summed as it is (wrong result, as on the chip), with CIC
//!   11 it is ignored (inferred: the manual does not say which of the two goes wrong). Fragmented
//!   datagrams and other protocols are left as they are. Requires DMAOMR.TSF (store-and-forward);
//!   without it the payload checksum is bypassed (the manual: "the Transmit checksum offload is
//!   bypassed") -- here the whole insertion is skipped then.
//! * Receive checksum offload (33.5.3 "Receive checksum offload", MACCR.IPCO, Table 193): IPv4
//!   header checksum and TCP / UDP / ICMP checksum checked; results in RDES0 bits 7 (IPHCE), 5
//!   (FT) and 0 (PCE) as Table 193 encodes them.
//!
//! IPv6 is not handled by the checksum engine here (bypassed: Table 193 row "payload check
//! bypassed") -- not used by the firmware in use; reported by the caller.

/// zlib-compatible CRC-32 (IEEE 802.3 FCS).
pub fn crc32(data: &[u8]) -> u32 {
    let mut c: u32 = 0xffff_ffff;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xedb8_8320
            } else {
                c >> 1
            };
        }
    }
    !c
}

/// Hash table index of a destination address (0..63).
pub fn hash_index(da: &[u8]) -> u32 {
    crc32(&da[..6]).reverse_bits() >> 26
}

/// One's-complement 16-bit sum (not complemented), big-endian words.
fn sum16(mut s: u32, b: &[u8]) -> u32 {
    let mut i = 0;
    while i + 1 < b.len() {
        s += u16::from_be_bytes([b[i], b[i + 1]]) as u32;
        i += 2;
    }
    if i < b.len() {
        s += (b[i] as u32) << 8;
    }
    s
}
fn fold(mut s: u32) -> u16 {
    while s >> 16 != 0 {
        s = (s & 0xffff) + (s >> 16);
    }
    s as u16
}

/// The IPv4 datagram inside an Ethernet frame (no VLAN): (header start, header length, total
/// length, protocol, fragmented). None when the type is not 0x0800 or the header is malformed.
struct Ip4 {
    h: usize,
    hl: usize,
    total: usize,
    proto: u8,
    frag: bool,
}
fn ipv4(f: &[u8]) -> Option<Ip4> {
    if f.len() < 34 || f[12] != 0x08 || f[13] != 0x00 || f[14] >> 4 != 4 {
        return None;
    }
    let hl = (f[14] & 0xf) as usize * 4;
    let total = u16::from_be_bytes([f[16], f[17]]) as usize;
    if hl < 20 || 14 + hl > f.len() || total < hl {
        return None;
    }
    let frag = u16::from_be_bytes([f[20], f[21]]) & 0x3fff != 0; // MF or fragment offset
    Some(Ip4 {
        h: 14,
        hl,
        total,
        proto: f[23],
        frag,
    })
}

/// Offset of the checksum field inside the transport header, for the protocols the engine knows.
fn csum_off(proto: u8) -> Option<usize> {
    match proto {
        6 => Some(16), // TCP
        17 => Some(6), // UDP
        1 => Some(2),  // ICMP
        _ => None,
    }
}

fn pseudo(f: &[u8], ip: &Ip4, len: usize) -> u32 {
    let s = sum16(0, &f[ip.h + 12..ip.h + 20]);
    s + ip.proto as u32 + len as u32
}

/// Transmit checksum insertion for TDES0.CIC (1..3) on a complete frame (no FCS). Returns the
/// TDES0 status bits IHE (16) / IPE (12) the transmitter reports.
pub fn tx_insert(f: &mut [u8], cic: u32) -> u32 {
    if cic == 0 {
        return 0;
    }
    let Some(ip) = ipv4(f) else {
        // type 0x0800 but no usable IPv4 header: IP header error (33.5.2 a)
        return if f.len() >= 14 && f[12] == 0x08 && f[13] == 0x00 {
            1 << 16
        } else {
            0
        };
    };
    let mut st = 0;
    // IPv4 header checksum (field ignored during calculation)
    f[ip.h + 10] = 0;
    f[ip.h + 11] = 0;
    let c = !fold(sum16(0, &f[ip.h..ip.h + ip.hl]));
    f[ip.h + 10..ip.h + 12].copy_from_slice(&c.to_be_bytes());
    if cic == 1 || ip.frag {
        return st;
    }
    let Some(co) = csum_off(ip.proto) else {
        return st;
    };
    let start = ip.h + ip.hl;
    let end = ip.h + ip.total;
    if end > f.len() || start + co + 2 > end {
        // the packet ends before the payload length in the IP header: payload error, checksum
        // still inserted over what is there (33.5.2 note)
        st |= 1 << 12;
    }
    let end = end.min(f.len());
    if start + co + 2 > end {
        return st;
    }
    let len = end - start;
    let s = if ip.proto == 1 && cic == 3 {
        // ICMP, CIC 11: field ignored, no pseudo-header for ICMP over IPv4
        f[start + co] = 0;
        f[start + co + 1] = 0;
        sum16(0, &f[start..end])
    } else if cic == 2 {
        // pseudo-header sum assumed present in the checksum field: included as is
        sum16(0, &f[start..end])
    } else {
        f[start + co] = 0;
        f[start + co + 1] = 0;
        sum16(pseudo(f, &ip, len), &f[start..end])
    };
    let mut c = !fold(s);
    if c == 0 && ip.proto == 17 {
        c = 0xffff; // UDP: a computed 0 is sent as all ones (RFC 768)
    }
    f[start + co..start + co + 2].copy_from_slice(&c.to_be_bytes());
    st
}

/// Receive checksum check (MACCR.IPCO): RDES0 bits 7 (IPHCE), 5 (FT), 0 (PCE) per Table 193.
pub fn rx_check(f: &[u8]) -> u32 {
    if f.len() < 14 {
        return 0;
    }
    let ty = u16::from_be_bytes([f[12], f[13]]);
    if ty < 0x0600 {
        return 0; // IEEE 802.3 length frame
    }
    if ty != 0x0800 {
        // neither IPv4 nor IPv6 (IPv6 is not checked here either): bypassed, bits 7 and 0
        return if ty == 0x86dd { 1 } else { (1 << 7) | 1 };
    }
    let Some(ip) = ipv4(f) else {
        return (1 << 5) | (1 << 7);
    };
    // header error: checksum mismatch (a header shorter than IHL is rejected by `ipv4` above);
    // a datagram shorter than its total length is a payload error (PCE, 33.5.3)
    let hdr_bad = fold(sum16(0, &f[ip.h..ip.h + ip.hl])) != 0xffff;
    let mut r = 1 << 5;
    if hdr_bad {
        r |= 1 << 7;
    }
    let Some(co) = csum_off(ip.proto).filter(|_| !ip.frag) else {
        // payload check bypassed (unsupported / fragmented): FT 0, PCE 1 when the header is fine
        return if hdr_bad { r } else { 1 };
    };
    let start = ip.h + ip.hl;
    let end = ip.h + ip.total;
    if end > f.len() || start + co + 2 > end {
        return r | 1;
    }
    let len = end - start;
    let given = u16::from_be_bytes([f[start + co], f[start + co + 1]]);
    let ok = if ip.proto == 17 && given == 0 {
        true // UDP over IPv4: checksum not used
    } else if ip.proto == 1 {
        fold(sum16(0, &f[start..end])) == 0xffff
    } else {
        fold(sum16(pseudo(f, &ip, len), &f[start..end])) == 0xffff
    };
    if !ok {
        r |= 1;
    }
    r
}

/// Perfect filter: does `addr` (6 bytes as on the wire) match MAC address register pair `n`
/// (`hi`, `lo`) used for `sa` (true) or DA? Address 0 is always enabled and a DA.
fn perfect(n: usize, hi: u32, lo: u32, addr: &[u8], sa: bool) -> bool {
    if n > 0 && (hi & (1 << 31) == 0 || (hi & (1 << 30) != 0) != sa) {
        return false;
    }
    if n == 0 && sa {
        return false;
    }
    let reg = [
        lo as u8,
        (lo >> 8) as u8,
        (lo >> 16) as u8,
        (lo >> 24) as u8,
        hi as u8,
        (hi >> 8) as u8,
    ];
    let mbc = if n == 0 { 0 } else { (hi >> 24) & 0x3f };
    // MBC bit 29 masks byte 5 (MACAnHR[15:8]) ... bit 24 byte 0 (MACAnLR[7:0])
    (0..6).all(|k| mbc & (1 << k) != 0 || reg[k] == addr[k])
}

/// Address filter (Tables 191, 192). `macffr`, hash table (HTHR, HTLR), MAC address register
/// pairs 0..3 as (high, low). Returns (forward, DA filter failed, SA filter failed).
pub fn filter(
    f: &[u8],
    macffr: u32,
    hash: (u32, u32),
    addrs: &[(u32, u32); 4],
) -> (bool, bool, bool) {
    let (ra, pm) = (macffr & (1 << 31) != 0, macffr & 1 != 0);
    if pm {
        return (true, false, false);
    }
    let (da, sa) = (&f[0..6], &f[6..12]);
    let hpf = macffr & (1 << 10) != 0;
    let (saf, saif) = (macffr & (1 << 9) != 0, macffr & (1 << 8) != 0);
    let (bfd, pam, daif) = (
        macffr & (1 << 5) != 0,
        macffr & (1 << 4) != 0,
        macffr & (1 << 3) != 0,
    );
    let (hm, hu) = (macffr & (1 << 2) != 0, macffr & (1 << 1) != 0);
    let hash_hit = || {
        let i = hash_index(da);
        let w = if i & 0x20 != 0 { hash.0 } else { hash.1 };
        w & (1 << (i & 0x1f)) != 0
    };
    let perfect_hit =
        |sa_mode: bool, a: &[u8]| (0..4).any(|n| perfect(n, addrs[n].0, addrs[n].1, a, sa_mode));
    let da_pass = if da == [0xff; 6] {
        !bfd
    } else if da[0] & 1 != 0 {
        if pam {
            true
        } else {
            // multicast perfect filter: MAC address registers 1..3 only (33.5.4)
            let group = || (1..4).any(|n| perfect(n, addrs[n].0, addrs[n].1, da, false));
            let m = match (hm, hpf) {
                (false, _) => group(),
                (true, false) => hash_hit(),
                (true, true) => hash_hit() || group(),
            };
            m != daif
        }
    } else {
        let m = match (hu, hpf) {
            (false, _) => perfect_hit(false, da),
            (true, false) => hash_hit(),
            (true, true) => hash_hit() || perfect_hit(false, da),
        };
        m != daif
    };
    // SA status only when an address register is used for SA comparison (MACA1..3 with AE and
    // SA): Table 192 does not say what an unconfigured SA filter reports -- inferred: pass
    let sa_used = (1..4).any(|n| addrs[n].0 & (3 << 30) == 3 << 30);
    let sa_pass = !sa_used || perfect_hit(true, sa) != saif;
    let fwd = ra || (da_pass && (!saf || sa_pass));
    (fwd, !da_pass, !sa_pass)
}
