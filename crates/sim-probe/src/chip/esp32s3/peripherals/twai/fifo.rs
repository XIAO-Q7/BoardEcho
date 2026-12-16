use super::wire::Frame;
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Fifo {
    ring: [u8; 64],
    head: u8,
    used: u8,
    // Each descriptor owns a prefix of one record, possibly zero bytes.
    lens: [(u8, u8); 64],
    first: u8,
    pub count: u8,
    episode: bool,
    pub dos: bool,
}
impl Default for Fifo {
    fn default() -> Self {
        Self {
            ring: [0; 64],
            head: 0,
            used: 0,
            lens: [(0, 0); 64],
            first: 0,
            count: 0,
            episode: false,
            dos: false,
        }
    }
}
impl Fifo {
    pub fn miss(&self) -> bool {
        let (n, s) = self.lens[self.first as usize];
        self.count != 0 && n != s
    }
    pub fn byte(&self, i: usize) -> u8 {
        if self.count != 0 && i < usize::from(self.lens[self.first as usize].1) {
            self.ring[(usize::from(self.head) + i) % 64]
        } else {
            0
        }
    }
    pub fn push(&mut self, f: Frame) -> bool {
        let (r, n) = f.record();
        let size = n.min(usize::from(64 - self.used));
        if self.count < 64 {
            for (i, &b) in r[..size].iter().enumerate() {
                self.ring[(usize::from(self.head + self.used) + i) % 64] = b
            }
            self.lens[((self.first + self.count) % 64) as usize] = (n as u8, size as u8);
            self.count += 1;
            self.used += size as u8;
            if n == size {
                return false;
            }
        }
        self.dos = true;
        !std::mem::replace(&mut self.episode, true)
    }
    pub fn pop(&mut self) {
        if self.count != 0 {
            let (_, n) = self.lens[self.first as usize];
            self.head = (self.head + n) % 64;
            self.used -= n;
            self.first = (self.first + 1) % 64;
            self.count -= 1;
            if self.count == 0 {
                self.episode = false
            }
        }
    }
    #[cfg(test)]
    pub(super) fn corrupt(&mut self) {
        self.first = 255;
    }
    pub fn valid(&self) -> bool {
        if self.count > 64
            || self.used > 64
            || self.head >= 64
            || self.first >= 64
            || self.episode && self.count == 0
        {
            return false;
        }
        let mut used = 0usize;
        for i in 0..self.count {
            let (len, n) = self.lens[((self.first + i) % 64) as usize];
            if !(3..=13).contains(&len) || n > len || n < len && !self.episode {
                return false;
            }
            if n > 0 {
                let fi = self.ring[(usize::from(self.head) + used) % 64];
                if fi & 0x30 != 0
                    || len
                        != (if fi & 128 != 0 { 5 } else { 3 })
                            + (if fi & 64 != 0 { 0 } else { (fi & 15).min(8) })
                {
                    return false;
                }
            }
            used += usize::from(n)
        }
        used == usize::from(self.used)
    }
}
