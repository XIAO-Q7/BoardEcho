#!/bin/sh
set -eu
cd "$(dirname "$0")"
for id in ssd1306 w25q128 bme280 ds3231 lcd1602;do
  sh ../build.sh "$id.c" "$id.part.wasm"
done
