#!/bin/sh
# Usage: sh build.sh [plugin.c [output.part.wasm]]
set -eu
sdk=$(CDPATH='' cd -- "$(dirname "$0")" && pwd)
src=${1:-$sdk/encoder/quadrature.c}
out=${2:-${src%.c}.part.wasm}
if command -v "${ZIG:-zig}" >/dev/null; then
  set -- "${ZIG:-zig}" cc -target wasm32-freestanding
else
  set -- "${CLANG:-clang}" --target=wasm32-unknown-unknown
  if [ -n "${WASM_LD:-}" ]; then set -- "$@" -fuse-ld="$WASM_LD"; fi
fi
"$@" -O2 -std=c99 -nostdlib -ffreestanding -Wall -Wextra -DTB_PART_WASM_SHIM -I"$sdk/include" "$src" -Wl,--no-entry -Wl,--export-dynamic -Wl,--strip-all -o "$out"
