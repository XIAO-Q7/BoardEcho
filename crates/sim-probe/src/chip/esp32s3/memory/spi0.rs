//! SPI0 cache transport for SDR NOR and the board-selected SDR or DTR PSRAM.
//! Timing registers select the bus format; this model is not cycle accurate.
//! Sources: Espressif S3 SVD SPI0 and IDF v5.5 esp32s3/spi_mem_reg.h.
pub(in crate::chip::esp32s3) const BASE: u64 = 0x6000_3000;
// Sampling taps and additional dummy clocks are programmed during the IDF
// eye scan. The digital bus has no propagation delay or analog eye failures.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Sampling {
    flash: [u32; 4],
    ram: [u32; 4],
}
impl Sampling {
    pub(super) fn read(&self, off: u64) -> Option<u32> {
        match off {
            0xa8..=0xb4 => Some(self.flash[((off - 0xa8) / 4) as usize]),
            0xbc..=0xc8 => Some(self.ram[((off - 0xbc) / 4) as usize]),
            _ => None,
        }
    }
    pub(super) fn write(&mut self, off: u64, v: u32) -> bool {
        let (bank, base) = match off {
            0xa8..=0xb4 => (&mut self.flash, 0xa8),
            0xbc..=0xc8 => (&mut self.ram, 0xbc),
            _ => return false,
        };
        let i = ((off - base) / 4) as usize;
        bank[i] = v & [0x1f, 0x07ff_ffff, 0x3ffff, 0x1ff][i];
        true
    }
}
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
pub(in crate::chip::esp32s3) struct Spi0 {
    ctrl: u32,
    cs_timing: u32,
    pub(in crate::chip::esp32s3) psram_cs_timing: u32,
    clock: u32,
    core_clock: u32,
    psram_clock: u32,
    sram: [u32; 4],
    user: u32,
    user1: u32,
    user2: u32,
    // Common SPI_MEM register layout in esp-idf. ROM initializes these in both
    // banks. QEMU independently retains both values (spi_lengths.S); no SPI0
    // user transaction is implemented, and these do not set cache line size.
    user_bits: [u32; 2],
    cache: u32,
    misc: u32,
    ddr: u32,
    smem_ddr: u32,
    sampling: Sampling,
    date: u32,
    clock_gate: bool,
}
impl Default for Spi0 {
    fn default() -> Self {
        Self {
            ctrl: 0x002c_2000,
            cs_timing: 0x2c21,
            psram_cs_timing: 0xb084,
            clock: 0x30103,
            core_clock: 0,
            psram_clock: 0x30103,
            sram: [(1 << 22) | (1 << 20) | (23 << 14) | 0x70, 0, 0, 0],
            user: 0,
            user1: 0x5c00_0007,
            user2: 0x7000_0000,
            user_bits: [0; 2],
            cache: 0,
            misc: 0,
            ddr: 0x3020,
            smem_ddr: 0x3020,
            sampling: Default::default(),
            date: 0x108082 << 5,
            clock_gate: true,
        }
    }
}
impl Spi0 {
    pub(in crate::chip::esp32s3) fn psram_ready(
        &self,
        write: bool,
        chip: &super::psram::Psram,
    ) -> bool {
        let [ctrl, phases, rd, wr] = self.sram;
        let src = [80, 120, 160, 240][self.core_clock as usize];
        let div = src / 40;
        let clk = (div - 1) << 16 | (div / 2 - 1) << 8 | (div - 1);
        if chip.profile.is_octal() {
            let clock_ok = [40, 80].into_iter().any(|mhz| {
                let div = src / mhz;
                src % mhz == 0
                    && self.psram_clock
                        == if div == 1 {
                            1 << 31
                        } else {
                            (div - 1) << 16 | (div / 2 - 1) << 8 | (div - 1)
                        }
            });
            return self.cache & 1 != 0
                // SPI1 user transfers select CS explicitly. A cache miss selects
                // the SMEM chip from the MMU target; only its pin route matters.
                && self.misc & (1 << 8) == 0
                && clock_ok
                && ctrl & ((1 << 21) | (63 << 14) | 7) == (1 << 21) | (31 << 14) | 1
                && self.smem_ddr & 0x0200_001f == 3
                && phases & 0x7ffc00 == 0x7c0000
                && if write {
                    ctrl & ((1 << 20) | 8) == (1 << 20) | 8 && Some(ctrl >> 22 & 63) == chip.dummy_field(false,false)
                        && wr == 0xf0008080
                } else {
                    ctrl & 0x30 == 0x30 && Some(ctrl >> 6 & 63) == chip.dummy_field(true,false) && rd == 0xf0000000
                };
        }
        // QIO selects the quad phases; individual QUAD overrides are compatible.
        self.cache & 1 != 0
            && self.misc & 0x103 == 1
            && self.smem_ddr & 1 == 0
            && self.psram_clock == clk
            && ctrl & ((1 << 21) | (63 << 14) | 7) == (23 << 14) | 4
            && phases & !0x3c000 == 0
            && if write {
                ctrl & ((1 << 20) | 8) == 1 << 20 && wr == 0x70000038
            } else {
                ctrl & 0xff0 == (5 << 6) | 0x30 && rd == 0x700000eb
            }
    }
    pub(in crate::chip::esp32s3) fn ready(&self) -> bool {
        // CLK_EN forces the register clock on; zero permits automatic gating.
        self.cache & 1 != 0
            && (self.cache & 4 == 0
                || self.user2 >> 28 == 7
                    && matches!(self.user2 & 0xffff, 0x03 | 0x0b | 0x3b | 0x6b | 0xbb | 0xeb))
    }
    pub(in crate::chip::esp32s3) fn read(&self, off: u64) -> Option<u32> {
        Some(match off {
            8 => self.ctrl,
            0x10 => self.cs_timing,
            0xdc => self.psram_cs_timing,
            0x14 => self.clock,
            0x18 => self.user,
            0x1c => self.user1,
            0x20 => self.user2,
            0x24 | 0x28 => self.user_bits[((off - 0x24) / 4) as usize],
            0x34 => self.misc,
            0x3c => self.cache,
            0x54 => 0, // read-only FSM: cache accesses complete synchronously
            0xe0 => self.ddr,
            0xe4 => self.smem_ddr,
            0x3fc => self.date,
            0xe8 => self.clock_gate.into(),
            0xec => self.core_clock,
            0x40..=0x4c => self.sram[((off - 0x40) / 4) as usize],
            0x50 => self.psram_clock,
            _ => return self.sampling.read(off),
        })
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, off: u64, v: u32) -> bool {
        match off {
            // Two/four data lines supported only for standard hardware read commands.
            8 if v & 0x3f0 == 0 => self.ctrl = v & 0x01bc_6008,
            // CS setup/hold timing is programmable independently for the two
            // devices; a sync reset is not a timing update.
            0x10 if v & (1 << 31) == 0 => self.cs_timing = v & 0x7e00_7fff,
            0xdc => self.psram_cs_timing = v & 0x7f01_ffff,
            0x14 => self.clock = v & 0x80ff_ffff,
            0x18 => self.user = v & 0x2400_02c0,
            0x1c if v >> 26 == 23 => self.user1 = v & 0xfc00_003f,
            0x20 => self.user2 = v & 0xf000_ffff,
            0x24 | 0x28 => self.user_bits[((off - 0x24) / 4) as usize] = v & 1023,
            // SUBPIN flash routing / held chip select not wired on this board.
            0x34 if v & 0x480 == 0 => self.misc = v & 0x303,
            0x3c if v & 2 == 0 => self.cache = v & 0x1fd,
            // DDR timing fields may be programmed while SDR is selected.
            0xe0 if v & 0x0200_0001 == 0 => self.ddr = v & 0x7f7f_ffff,
            0xe4 => self.smem_ddr = v & 0x7f7f_ffff,
            0x3fc => self.date = v & 0x0fff_ffff,
            0xe8 => self.clock_gate = v & 1 != 0,
            0xec => self.core_clock = v & 3,
            0x40..=0x4c => {
                self.sram[((off - 0x40) / 4) as usize] =
                    v & [0xfffcfff, 0x7fffff, 0xf000ffff, 0xf000ffff][((off - 0x40) / 4) as usize]
            }
            0x50 => self.psram_clock = v & 0x80ffffff,
            _ => return self.sampling.write(off, v),
        }
        true
    }
}
