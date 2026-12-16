//! One compression block of FIPS 180-4 or RFC 1321. Words at the input
//! boundary are always in message (big-endian) order, including for MD5.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Algorithm {
    Sha1,
    Md5,
    Sha224,
    Sha256,
}
use Algorithm::*;
impl Algorithm {
    pub fn from_cr(cr: u32) -> Self {
        [Sha1, Md5, Sha224, Sha256][((cr >> 17) & 3) as usize]
    }
    pub fn size(self) -> usize {
        match self {
            Sha1 => 5,
            Md5 => 4,
            Sha224 => 7,
            Sha256 => 8,
        }
    }
    pub fn initial(self) -> [u32; 8] {
        match self {
            Md5 | Sha1 => [
                0x67452301,
                0xefcdab89,
                0x98badcfe,
                0x10325476,
                if self == Sha1 { 0xc3d2e1f0 } else { 0 },
                0,
                0,
                0,
            ],
            Sha224 => [
                0xc1059ed8, 0x367cd507, 0x3070dd17, 0xf70e5939, 0xffc00b31, 0x68581511, 0x64f98fa7,
                0xbefa4fa4,
            ],
            Sha256 => [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
        }
    }
    pub fn compress(self, s: &mut [u32; 8], block: &[u32; 16]) {
        let mut v = *s;
        match self {
            Md5 => {
                let b = block.map(u32::swap_bytes);
                for i in 0..64 {
                    let [a, x, y, z, ..] = v;
                    let (f, g) = match i / 16 {
                        0 => ((x & y) | (!x & z), i),
                        1 => ((z & x) | (!z & y), (5 * i + 1) % 16),
                        2 => (x ^ y ^ z, (3 * i + 5) % 16),
                        _ => (y ^ (x | !z), (7 * i) % 16),
                    };
                    let rot = [
                        [7, 12, 17, 22],
                        [5, 9, 14, 20],
                        [4, 11, 16, 23],
                        [6, 10, 15, 21],
                    ][i / 16][i % 4];
                    let t = a
                        .wrapping_add(f)
                        .wrapping_add(MD5_K[i])
                        .wrapping_add(b[g])
                        .rotate_left(rot);
                    v[..4].copy_from_slice(&[z, x.wrapping_add(t), x, y]);
                }
            }
            Sha1 => {
                let mut w = [0; 80];
                w[..16].copy_from_slice(block);
                for i in 0..80 {
                    if i >= 16 {
                        w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
                    }
                    let [a, b, c, d, e, ..] = v;
                    let (f, k) = match i / 20 {
                        0 => ((b & c) | (!b & d), 0x5a827999),
                        1 => (b ^ c ^ d, 0x6ed9eba1),
                        2 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                        _ => (b ^ c ^ d, 0xca62c1d6),
                    };
                    let t = a
                        .rotate_left(5)
                        .wrapping_add(f)
                        .wrapping_add(e)
                        .wrapping_add(k)
                        .wrapping_add(w[i]);
                    v[..5].copy_from_slice(&[t, a, b.rotate_left(30), c, d]);
                }
            }
            Sha224 | Sha256 => {
                let mut w = [0; 64];
                w[..16].copy_from_slice(block);
                for i in 0..64 {
                    if i >= 16 {
                        let x = w[i - 15];
                        let y = w[i - 2];
                        w[i] = w[i - 16]
                            .wrapping_add(x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3))
                            .wrapping_add(w[i - 7])
                            .wrapping_add(y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10));
                    }
                    let [a, b, c, d, e, f, g, h] = v;
                    let t = h
                        .wrapping_add(e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25))
                        .wrapping_add((e & f) ^ (!e & g))
                        .wrapping_add(SHA_K[i])
                        .wrapping_add(w[i]);
                    let u = (a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22))
                        .wrapping_add((a & b) ^ (a & c) ^ (b & c));
                    v = [t.wrapping_add(u), a, b, c, d.wrapping_add(t), e, f, g];
                }
            }
        }
        for (a, x) in s.iter_mut().zip(v) {
            *a = a.wrapping_add(x);
        }
    }
}
const MD5_K: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
    0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
    0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x2441453, 0xd8a1e681, 0xe7d3fbc8,
    0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
    0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
    0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x4881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
    0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
    0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
];
const SHA_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];
