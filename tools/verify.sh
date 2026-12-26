#!/usr/bin/env bash
# Local and release verification share the same build. Run npm ci --include=dev first.
set -euo pipefail
cd "$(dirname "$0")/.."
unset TEST_VENDOR MONITOR_KERNEL
python3 tests/test-release.py
npm ci --prefix tools/version --ignore-scripts --no-audit --no-fund
node --test tests/test-version.mjs
python3 tools/setup_dependencies.py
node tests/product-version.mjs
cargo fmt -p boardecho-runtime -p sim-probe -- --check
npm run assets
npm run kernel
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/build --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$PWD=/src"
cargo build --locked --release -p boardecho-runtime --features native-host --bin boardecho-board
target=$(cargo metadata --locked --no-deps --format-version 1 | node -pe "JSON.parse(require('fs').readFileSync(0)).target_directory")
export BOARDECHO_BOARD_BIN="$target/release/boardecho-board"
test -x "$BOARDECHO_BOARD_BIN"
cargo test --locked --release --workspace --all-features
npm test
npm run test:native
npm run test:browser
node tests/workbench-locale.mjs
node website/build.mjs
node tests/catalog.mjs
npm run test:site
python3 tools/setup_dependencies.py --check
