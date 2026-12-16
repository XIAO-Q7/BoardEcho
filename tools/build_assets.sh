#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
bash examples/build-all.sh
sh part-sdk/devices/build.sh
sh part-sdk/build.sh
sh part-sdk/encoder/build-firmware.sh
arm=${ARM:-arm-none-eabi}
fixture=tests/firmware/tb_chip/discovery
"$arm-gcc" -mcpu=cortex-m4 -mthumb -nostdlib -Wl,-Ttext=0x08000000,-e,reset,--build-id=none "$fixture.S" -o "$fixture.elf"
"$arm-objcopy" -O binary -j .text "$fixture.elf" "$fixture.thumb"
sh part-sdk/devices/firmware/build.sh . lcd1602
pulse=examples/extensions-pulse-counter
sh part-sdk/build.sh "$pulse/plugin/pulse_counter.c" "$pulse/pulse_counter.part.wasm"
mkdir -p examples/parts
cp "$pulse/pulse_counter.part.wasm" examples/parts/
