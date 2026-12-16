#!/usr/bin/env bash
# Build the single-board WASI engine and regenerate the workbench resources.
set -euo pipefail
cd "$(dirname "$0")/.."
python3 tools/setup_dependencies.py --check
export CC_wasm32_wasip1=${CC_wasm32_wasip1:-${WASI_LLVM_ROOT:+$WASI_LLVM_ROOT/}clang}
export AR_wasm32_wasip1=${AR_wasm32_wasip1:-llvm-ar}
if [[ -z ${CFLAGS_wasm32_wasip1:-} ]]; then
  includes=${WASI_INCLUDE_DIR:-/usr/include/wasm32-wasi}
  [[ -d $includes ]] || { printf '%s\n' 'Set WASI_INCLUDE_DIR to the wasi-libc headers' >&2; exit 1; }
  export CFLAGS_wasm32_wasip1="-isystem $includes"
fi
export CARGO_PROFILE_RELEASE_STRIP=debuginfo
export CARGO_TARGET_WASM32_WASIP1_RUSTFLAGS="${CARGO_TARGET_WASM32_WASIP1_RUSTFLAGS:-} --remap-path-prefix=$HOME=/build --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$PWD=/src"
cargo build --locked --release --target wasm32-wasip1 -p boardecho-runtime
target=$(cargo metadata --locked --offline --no-deps --format-version 1 | node -pe "JSON.parse(require('fs').readFileSync(0)).target_directory")
mkdir -p vendor
stage=$(mktemp -d vendor/.build.XXXXXXXX)
trap 'rm -rf -- "$stage"' EXIT
node tools/package_browser_wasm.mjs "$target/wasm32-wasip1/release/boardecho_runtime.wasm" "$stage/core.wasm"
node tools/public_kernel_bundle.mjs "$stage"
if [[ -e vendor/kernel ]]; then mv vendor/kernel "$stage.old"; fi
if mv "$stage" vendor/kernel; then
  rm -rf -- "$stage.old"
else
  if [[ -d $stage.old ]]; then mv "$stage.old" vendor/kernel; fi
  exit 1
fi
