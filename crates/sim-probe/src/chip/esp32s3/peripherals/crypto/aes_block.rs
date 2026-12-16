//! FIPS 197. A column is four adjacent bytes. Tables are generated at compile time.
const fn xtime(x: u8) -> u8 {
    (x << 1) ^ (0x1b & (0u8.wrapping_sub(x >> 7)))
}
const fn mul(mut x: u8, mut y: u8) -> u8 {
    let mut z = 0;
    while y != 0 {
        if y & 1 != 0 {
            z ^= x;
        }
        x = xtime(x);
        y >>= 1;
    }
    z
}
const fn tables() -> ([u8; 256], [u8; 256]) {
    let mut s = [0; 256];
    let mut inv = s;
    let mut i = 0;
    while i < 256 {
        let mut a = i as u8;
        let mut x = 1;
        let mut n = 254;
        while n != 0 {
            if n & 1 != 0 {
                x = mul(x, a);
            }
            a = mul(a, a);
            n >>= 1;
        }
        let y =
            0x63 ^ x ^ x.rotate_left(1) ^ x.rotate_left(2) ^ x.rotate_left(3) ^ x.rotate_left(4);
        s[i] = y;
        inv[y as usize] = i as u8;
        i += 1;
    }
    (s, inv)
}
const S: ([u8; 256], [u8; 256]) = tables();
pub(in crate::chip::esp32s3) struct Key {
    words: [[u8; 4]; 60],
    rounds: usize,
}
impl Key {
    pub fn new(key: &[u8]) -> Self {
        let nk = key.len() / 4;
        let rounds = nk + 6;
        let mut words = [[0; 4]; 60];
        words[..nk].copy_from_slice(key.as_chunks().0);
        let mut rc = 1;
        for i in nk..4 * (rounds + 1) {
            let mut w = words[i - 1];
            if i % nk == 0 {
                w.rotate_left(1);
                w = w.map(|x| S.0[x as usize]);
                w[0] ^= rc;
                rc = xtime(rc);
            } else if nk == 8 && i % nk == 4 {
                w = w.map(|x| S.0[x as usize]);
            }
            words[i] = std::array::from_fn(|j| words[i - nk][j] ^ w[j]);
        }
        Self { words, rounds }
    }
    fn add(&self, s: &mut [u8; 16], round: usize) {
        for (x, k) in s
            .iter_mut()
            .zip(self.words[round * 4..][..4].iter().flatten())
        {
            *x ^= k;
        }
    }
    pub fn block(&self, mut s: [u8; 16], decrypt: bool) -> [u8; 16] {
        self.add(&mut s, if decrypt { self.rounds } else { 0 });
        for step in 1..=self.rounds {
            let round = if decrypt { self.rounds - step } else { step };
            let table = if decrypt { &S.1 } else { &S.0 };
            s = std::array::from_fn(|i| {
                let row = i % 4;
                let col = i / 4;
                table[s[4 * ((col + if decrypt { 4 - row } else { row }) % 4) + row] as usize]
            });
            if decrypt {
                self.add(&mut s, round);
            }
            if step != self.rounds {
                for c in s.as_chunks_mut::<4>().0 {
                    // Inverse MixColumns is forward MixColumns after this preconditioning.
                    if decrypt {
                        let a = xtime(xtime(c[0] ^ c[2]));
                        let b = xtime(xtime(c[1] ^ c[3]));
                        c[0] ^= a;
                        c[2] ^= a;
                        c[1] ^= b;
                        c[3] ^= b;
                    }
                    let t = c[0] ^ c[1] ^ c[2] ^ c[3];
                    let old = *c;
                    for i in 0..4 {
                        c[i] ^= t ^ xtime(old[i] ^ old[(i + 1) % 4]);
                    }
                }
            }
            if !decrypt {
                self.add(&mut s, round);
            }
        }
        s
    }
}

impl Key {
    pub fn clear(&mut self) {
        self.words.fill([0; 4]);
        std::hint::black_box(&mut self.words);
    }
}
