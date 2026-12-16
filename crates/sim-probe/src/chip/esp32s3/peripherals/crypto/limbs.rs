//! Little-endian base-2^32 operands. Each MAC is at most 2^64 - 1.
pub(in crate::chip::esp32s3) type Bank = [u32; 128];
fn add_product(t: &mut [u32], a: &[u32], b: u32) {
    let mut carry = 0;
    for (v, &x) in t.iter_mut().zip(a) {
        let z = u64::from(x) * u64::from(b) + u64::from(*v) + carry;
        *v = z as u32;
        carry = z >> 32;
    }
    for v in &mut t[a.len()..] {
        if carry == 0 {
            break;
        }
        let z = u64::from(*v) + carry;
        *v = z as u32;
        carry = z >> 32;
    }
}
pub(in crate::chip::esp32s3) fn product(t: &mut [u32], a: &[u32], b: &[u32]) {
    t.fill(0);
    for (i, &v) in b.iter().enumerate() {
        add_product(&mut t[i..], a, v);
    }
}
/// REDC with two guard limbs. At least one factor must be reduced.
pub(in crate::chip::esp32s3) fn mont(a: &Bank, b: &Bank, m: &Bank, prime: u32, n: usize) -> Bank {
    let mut t = [0; 258];
    product(&mut t, &a[..n], &b[..n]);
    for i in 0..n {
        let k = t[i].wrapping_mul(prime);
        add_product(&mut t[i..], &m[..n], k);
    }
    let mut out = [0; 128];
    let mut borrow = false;
    for i in 0..n {
        let (v, b1) = t[n + i].overflowing_sub(m[i]);
        let (v, b2) = v.overflowing_sub(u32::from(borrow));
        out[i] = v;
        borrow = b1 || b2;
    }
    if borrow && t[n * 2] == 0 {
        out[..n].copy_from_slice(&t[n..2 * n]);
    }
    out
}
