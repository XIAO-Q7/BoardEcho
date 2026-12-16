#!/bin/sh
set -eu
cd "$(dirname "$0")"
arm=${ARM:-arm-none-eabi}
"$arm-gcc" -mcpu=cortex-m4 -mthumb -Os -ffreestanding -nostdlib -Wall -Wextra -Werror -c decoder.c -o decoder.o
"$arm-gcc" -mcpu=cortex-m4 -mthumb -nostdlib -Wl,--build-id=none -Tstm32f429.ld decoder.o -o decoder.elf
rm decoder.o
