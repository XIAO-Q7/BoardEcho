//! FIPS 197 block transform. State bytes are in column-major (wire) order.
const fn mul(mut a: u8, mut b: u8) -> u8 {
    let mut c = 0;
    while b != 0 {
        if b & 1 != 0 {
            c ^= a;
        }
        a = (a << 1) ^ if a & 0x80 != 0 { 0x1b } else { 0 };
        b >>= 1;
    }
    c
}
const fn boxes() -> ([u8; 256], [u8; 256]) {
    let (mut s, mut inv) = ([0; 256], [0; 256]);
    let mut i = 0;
    while i < 256 {
        let (mut x, mut p, mut n) = (1, i as u8, 254);
        while n != 0 {
            if n & 1 != 0 {
                x = mul(x, p);
            }
            p = mul(p, p);
            n >>= 1;
        }
        let y =
            x ^ x.rotate_left(1) ^ x.rotate_left(2) ^ x.rotate_left(3) ^ x.rotate_left(4) ^ 0x63;
        s[i] = y;
        inv[y as usize] = i as u8;
        i += 1;
    }
    (s, inv)
}
const BOXES: ([u8; 256], [u8; 256]) = boxes();
fn schedule_term(mut v: u32, i: usize, nk: usize) -> u32 {
    if i.is_multiple_of(nk) {
        let mut rc = 1;
        for _ in 1..i / nk {
            rc = mul(rc, 2);
        }
        v = v.rotate_left(8);
        u32::from_be_bytes(v.to_be_bytes().map(|x| BOXES.0[x as usize])) ^ ((rc as u32) << 24)
    } else if nk == 8 && i % nk == 4 {
        u32::from_be_bytes(v.to_be_bytes().map(|x| BOXES.0[x as usize]))
    } else {
        v
    }
}
pub(super) struct Cipher {
    words: [u32; 60],
    len: usize,
}
impl Cipher {
    /// MODE=10 takes the *last* Nk expanded words as its decryption key.
    pub fn new(key: &[u32], derived: bool) -> Self {
        let nk = key.len();
        let len = 4 * (nk + 7);
        let mut words = [0; 60];
        if derived {
            words[len - nk..len].copy_from_slice(key);
            for i in (nk..len).rev() {
                words[i - nk] = words[i] ^ schedule_term(words[i - 1], i, nk);
            }
        } else {
            words[..nk].copy_from_slice(key);
            for i in nk..len {
                words[i] = words[i - nk] ^ schedule_term(words[i - 1], i, nk);
            }
        }
        Self { words, len }
    }
    pub fn tail(&self, n: usize) -> &[u32] {
        &self.words[self.len - n..self.len]
    }
    fn add(&self, s: &mut [u8; 16], r: usize) {
        for (c, w) in s
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(&self.words[4 * r..])
        {
            for (a, k) in c.iter_mut().zip(w.to_be_bytes()) {
                *a ^= k;
            }
        }
    }
    pub fn block(&self, input: u128, dec: bool) -> u128 {
        let last = self.len / 4 - 1;
        let mut s = input.to_be_bytes();
        self.add(&mut s, if dec { last } else { 0 });
        for step in 1..=last {
            let old = s;
            for (i, v) in s.iter_mut().enumerate() {
                let row = i % 4;
                let col = (i / 4 + if dec { 4 - row } else { row }) % 4;
                let x = old[4 * col + row] as usize;
                *v = if dec { BOXES.1[x] } else { BOXES.0[x] };
            }
            if dec {
                self.add(&mut s, last - step);
            }
            if step != last {
                let coeff = if dec { [14, 11, 13, 9] } else { [2, 3, 1, 1] };
                for col in s.as_chunks_mut::<4>().0 {
                    let a = *col;
                    for (r, x) in col.iter_mut().enumerate() {
                        *x = (0..4).fold(0, |v, j| v ^ mul(a[(r + j) % 4], coeff[j]));
                    }
                }
            }
            if !dec {
                self.add(&mut s, step);
            }
        }
        u128::from_be_bytes(s)
    }
}
