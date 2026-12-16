#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
EXAMPLES="$ROOT/examples"
OUT="$ROOT/packages/web-app/public/samples"

find_tool() {
  local env_val="$1"
  shift
  if [[ -n "$env_val" && -x "$env_val" ]]; then
    printf '%s\n' "$env_val"
    return 0
  fi
  for candidate in "$@"; do
    if command -v "$candidate" >/dev/null 2>&1; then
      command -v "$candidate"
      return 0
    elif [[ -x "$candidate" ]]; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done
  return 1
}

ARM_GCC_BIN="$(find_tool "${ARM_GCC:-}" \
  arm-none-eabi-gcc \
  || true)"
XTENSA_S3_GCC_BIN="$(find_tool "${XTENSA_S3_GCC:-}" \
  xtensa-esp32s3-elf-gcc \
  || true)"

if [[ -z "$ARM_GCC_BIN" ]]; then
  echo "ERROR: arm-none-eabi-gcc not found. Set ARM_GCC=/path/to/arm-none-eabi-gcc" >&2
  exit 1
fi
if [[ -z "$XTENSA_S3_GCC_BIN" ]]; then
  echo "ERROR: xtensa-esp32s3-elf-gcc not found. Set XTENSA_S3_GCC=/path/to/xtensa-esp32s3-elf-gcc" >&2
  exit 1
fi

echo "Using ARM_GCC:       $ARM_GCC_BIN"
echo "Using XTENSA_S3_GCC: $XTENSA_S3_GCC_BIN"

mkdir -p "$OUT"
cp "$EXAMPLES/circuits/f429-switch.circuit.json" "$OUT/"

# Preserve source lines without embedding the SDK installation path.
arm_headers=$(realpath "$("$ARM_GCC_BIN" -print-file-name=include)")
arm_sysroot=$("$ARM_GCC_BIN" -print-sysroot)
arm_opts="-ffile-prefix-map=$arm_headers=/sdk/include"
if [[ -n $arm_sysroot && -d $arm_sysroot/include ]]; then
  arm_opts+=" -ffile-prefix-map=$(realpath "$arm_sysroot/include")=/sdk/libc/include"
fi
s3_headers=$(realpath "$("$XTENSA_S3_GCC_BIN" -print-file-name=include)")

ARM_DEMOS=(
  f429-button-led-uart
  f429-noop
  f429-st7789-dashboard
  f429-snake
  f429-ws2812-matrix
  f429-imu-tilt-display
  f429-freertos-multitask
  f429-diagnostics-lab
  u585-button-led-uart
  u585-st7789-spi-dma
)

S3_DEMOS=(
  esp32s3-ram-gpio-uart
  esp32s3-ram-st7789-bars
  esp32s3-ram-heartbeat
)

for d in "${ARM_DEMOS[@]}"; do
  echo "==> Building $d (ARM GCC)"
  make -C "$EXAMPLES/$d" CC="$ARM_GCC_BIN $arm_opts" clean all
  cp "$EXAMPLES/$d/$d.elf" "$OUT/$d.elf"
  cp "$EXAMPLES/$d/circuit.json" "$OUT/$d.circuit.json"
done

for d in "${S3_DEMOS[@]}"; do
  echo "==> Building $d (Xtensa ESP32-S3 GCC)"
  make -C "$EXAMPLES/$d" CC="$XTENSA_S3_GCC_BIN -ffile-prefix-map=$s3_headers=/sdk/include" clean all
  cp "$EXAMPLES/$d/$d.elf" "$OUT/$d.elf"
  cp "$EXAMPLES/$d/circuit.json" "$OUT/$d.circuit.json"
done

echo "==> Building extensions-pulse-counter (ARM GCC)"
make -C "$EXAMPLES/extensions-pulse-counter" CC="$ARM_GCC_BIN $arm_opts" clean all

echo "Done! Synced ${#ARM_DEMOS[@]} ARM demos + ${#S3_DEMOS[@]} ESP32-S3 demos into $OUT"
ls -lh "$OUT"/*.elf "$OUT"/*.circuit.json

mkdir -p "$ROOT/packages/web-app/public/notices"
cp "$EXAMPLES/f429-freertos-multitask/freertos/LICENSE.md" "$ROOT/packages/web-app/public/notices/FreeRTOS-LICENSE.md"
cp "$EXAMPLES/THIRD_PARTY_NOTICES.md" "$ROOT/packages/web-app/public/notices/FreeRTOS-NOTICE.md"
