# QEMU and OpenCores source boundaries

These are file-level comparisons, not dependency pins or proof of the exact revisions consulted during development. This record is not a licence clearance or an inventory of any release artifact.

## QEMU OpenETH MAC/PHY — BSD-3-Clause attribution

BoardEcho's [`openeth.rs`](../../crates/sim-probe/src/chip/esp32s3/devices/openeth.rs) matches the MAC reset values, descriptor defaults and PHY identifiers in `hw/net/opencores_eth.c` ([QEMU v9.2.0](https://github.com/qemu/qemu/blob/ae35f033b874c627d81d51070187fbf55f0bf1a7/hw/net/opencores_eth.c#L83-L94), [Espressif QEMU comparison revision](https://github.com/espressif/qemu/blob/39341cc54d06afe2fef277b51e855007cff34de3/hw/net/opencores_eth.c#L348-L374)). Some defaults are also in the hardware specification. The receive path explicitly follows `open_eth_receive` for maximum/minimum length handling, zero-filled FCS space and descriptor progression ([QEMU receive path](https://github.com/qemu/qemu/blob/ae35f033b874c627d81d51070187fbf55f0bf1a7/hw/net/opencores_eth.c#L404-L472)). BoardEcho builds a Rust frame buffer and uses its own DMA, rather than QEMU's staged physical-memory writes. These differences do not erase the matching data and model-specific logic; retain attribution and treat the matching portions as a potential BSD adaptation, not as merely a citation to the hardware manual.

The two compared file headers carry the same three-clause BSD notice, reproduced below. Preserve it with affected source and in the documentation or other materials accompanying affected binaries. This attribution does not cover the Espressif machine, other QEMU files or the OpenCores RTL.

## Non-BSD and other reference boundaries

Paths below are relative to `crates/sim-probe/src/`. No implementation expression from the non-BSD samples below was identified in the compared portions; that is a limited source comparison, not a claim of independent provenance for every line.

| BoardEcho scope | Upstream comparison and observed boundary |
| --- | --- |
| **S3 OpenETH wiring** — `chip/esp32s3/devices/{openeth,mmio,mod,tick}.rs` | Espressif QEMU [`hw/xtensa/esp32s3.c`](https://github.com/espressif/qemu/blob/39341cc54d06afe2fef277b51e855007cff34de3/hw/xtensa/esp32s3.c#L428-L453) is GPL-2.0-or-later. Separate register and descriptor windows (descriptor offset `+0x400`) and interrupt routing match the interface. BoardEcho uses Rust MMIO dispatch and an interrupt-source bit, not QEMU's QOM realization and SysBus wiring. |
| **ARM floating-point fast path** — `core/fpu.rs`, `fast_*` | QEMU [`fpu/softfloat.c`](https://github.com/qemu/qemu/blob/ae35f033b874c627d81d51070187fbf55f0bf1a7/fpu/softfloat.c#L235-L242) uses an inexact/round-to-nearest gate. Its header identifies mixed SoftFloat 2a, BSD and GPL-2.0-or-later portions, not a blanket BSD grant. The sticky-IXC shortcut is a behavior reference; BoardEcho uses TwoSum and widened arithmetic checks and separately builds [Berkeley SoftFloat 3e](https://github.com/ucb-bar/berkeley-softfloat-3/tree/a0c6494cdc11865811dec815d5c0049fba9d82a8) (BSD-3-Clause), not QEMU SoftFloat. |
| **ARM vector fixed-to-float rounding** — `core/fpu.rs`, `fixed_to_float_v` | QEMU [`translate-neon.c`](https://github.com/qemu/qemu/blob/ae35f033b874c627d81d51070187fbf55f0bf1a7/target/arm/tcg/translate-neon.c#L1380-L1418) and [`vec_helper.c`](https://github.com/qemu/qemu/blob/ae35f033b874c627d81d51070187fbf55f0bf1a7/target/arm/tcg/vec_helper.c#L2495-L2515) (LGPL-2.1-or-later) are source comparisons. BoardEcho's QEMU comment records an output observation, not a source import. BoardEcho passes nearest-even to its own conversion helper rather than using QEMU's vector helper and FP status machinery. The cited observation was not reproduced here. |
| **S3 SPI0 lengths** — `chip/esp32s3/memory/spi0.rs`, `user_bits` | Espressif QEMU [`hw/ssi/esp32s3_spi.c`](https://github.com/espressif/qemu/blob/39341cc54d06afe2fef277b51e855007cff34de3/hw/ssi/esp32s3_spi.c#L414-L419) (GPL-2.0-or-later) provides a public comparison for retaining separate MOSI and MISO lengths. BoardEcho stores masked values in an indexed pair and does not execute SPI0 user transactions. This corroborates register behavior, not the exact provenance of the observation. |
| **S3 eFuse revision field** — `chip/esp32s3/peripherals/efuse.rs`, `PUBLIC_EFUSE` | The [ESP-IDF header](https://github.com/espressif/esp-idf/blob/8c750b088c7cd857d079c0eeb495da199b359461/components/soc/esp32s3/register/soc/efuse_reg.h#L798-L804) documents the field. BoardEcho records wafer minor `3` as a QEMU observation; the compared [S3 wrapper](https://github.com/espressif/qemu/blob/39341cc54d06afe2fef277b51e855007cff34de3/hw/nvram/esp32s3_efuse.c#L15-L37) delegates to the [shared controller](https://github.com/espressif/qemu/blob/39341cc54d06afe2fef277b51e855007cff34de3/hw/nvram/esp_efuse.c#L581-L595), which zero-initializes its no-drive backing store (both GPL-2.0-or-later). This does not establish the observed default or its exact revision/configuration. BoardEcho uses read shadows, not that controller. |
| **OpenCores multicast hash** — `chip/esp32s3/devices/openeth.rs`, `address_match`, and `ip/eth_frame.rs`, `crc32` | The [OpenCores ethmac project](https://opencores.org/projects/ethmac) is distinct from QEMU's C model. The [archived specification, rev. 1.19](https://github.com/freecores/ethmac/blob/dd26899086edf3b797d2775ef9502d204a9a8149/doc/eth_speci.pdf) documents the interface. In that archive, [`eth_rxethmac.v`](https://github.com/freecores/ethmac/blob/dd26899086edf3b797d2775ef9502d204a9a8149/rtl/verilog/eth_rxethmac.v#L303-L318) selects CRC bits 31:26; [`eth_crc.v`](https://github.com/freecores/ethmac/blob/dd26899086edf3b797d2775ef9502d204a9a8149/rtl/verilog/eth_crc.v) implements a parallel nibble CRC. The RTL headers include LGPL-2.1-or-later language and a separate notice-retention statement; neither is treated here as a licence for the specification. BoardEcho undoes the final complement of its shared reflected CRC result, reverses the bits and indexes the hash registers; it does not reproduce the sampled RTL equations or receive-state logic. QEMU selects the same bits from its [MIT-style C CRC helper](https://github.com/qemu/qemu/blob/ae35f033b874c627d81d51070187fbf55f0bf1a7/net/net.c#L1927-L1951), which BoardEcho does not call or port in the compared code. The archive is a comparison, not a verified development revision. |

## QEMU OpenETH notice

```text
Copyright (c) 2011, Max Filippov, Open Source and Linux Lab.
All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:
    * Redistributions of source code must retain the above copyright
      notice, this list of conditions and the following disclaimer.
    * Redistributions in binary form must reproduce the above copyright
      notice, this list of conditions and the following disclaimer in the
      documentation and/or other materials provided with the distribution.
    * Neither the name of the Open Source and Linux Lab nor the
      names of its contributors may be used to endorse or promote products
      derived from this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
ARE DISCLAIMED. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR ANY
DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES
(INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES;
LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND
ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```
