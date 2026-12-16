#!/bin/sh
set -eu
cd "$(dirname "$0")"
out=${1:-.}
mkdir -p "$out"
sdk=../../../part-sdk
cc -std=c99 -shared -fPIC -O2 -ffreestanding -I"$sdk/include" pulse_counter.c -o "$out/pulse_counter.so"
if [ -n "${WASI_LLVM_ROOT:-}" ]; then export CLANG="$WASI_LLVM_ROOT/clang"; fi
sh "$sdk/build.sh" pulse_counter.c "$out/pulse_counter.part.wasm"
