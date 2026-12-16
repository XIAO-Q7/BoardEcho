#!/bin/sh
# Argument: directory with pinned upstream checkouts (see README). Build from source; no board access.
set -eu
up=$(cd "$1" && pwd)
cd "$(dirname "$0")"
arm=${ARM:-arm-none-eabi}
scratch=$(mktemp -d);trap 'rm -rf "$scratch"' EXIT
for id in ${2:-ssd1306 w25q128 bme280 ds3231 lcd1602};do
 if [ "$id" = lcd1602 ];then
  "$arm-gcc" -mcpu=cortex-m4 -mthumb -Os -std=c99 -ffreestanding -fdata-sections -ffunction-sections -Wall -Wextra -Wno-unused-function -nostdlib -T../../encoder/stm32f429.ld -Wl,--build-id=none,--gc-sections lcd1602.c -lgcc -o ../lcd1602.elf
  sha256sum ../lcd1602.elf
  continue
 fi
 driver=$id; if [ "$id" = w25q128 ];then driver=w25qxx;fi
 inc=$up/$driver/src;src=$inc/driver_$driver.c
 if [ "$id" = bme280 ];then inc=$up/bme280;src=$inc/bme280.c;fi
 for key in driver main;do
  file=$src; if [ "$key" = main ];then file=$id.c;fi
  "$arm-gcc" -mcpu=cortex-m4 -mthumb -Os -std=c99 -ffreestanding -fdata-sections -ffunction-sections -Wall -Wextra -Wno-unused-function -DBME280_64BIT_ENABLE -I"$inc" -c "$file" -o "$scratch/$key.o"
 done
 "$arm-gcc" -mcpu=cortex-m4 -mthumb -nostdlib -T../../encoder/stm32f429.ld -Wl,--build-id=none,--gc-sections "$scratch/main.o" "$scratch/driver.o" -lc -lgcc -o ../"$id".elf
 "$arm-objcopy" -O binary ../"$id".elf "$scratch/$id.bin"
 sha256sum ../"$id".elf
 done
