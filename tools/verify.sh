#!/usr/bin/env bash
# Local and PR verification share the same build. Run npm ci --include=dev first.
set -euo pipefail
cd "$(dirname "$0")/.."
unset TEST_VENDOR MONITOR_KERNEL
python3 tools/setup_dependencies.py
cargo fmt -p boardecho-runtime -p sim-probe -- --check
npm run assets
npm run kernel
cargo build --locked --release -p boardecho-runtime --features native-host --bin boardecho-board
target=$(cargo metadata --locked --no-deps --format-version 1 | node -pe "JSON.parse(require('fs').readFileSync(0)).target_directory")
export BOARDECHO_BOARD_BIN="$target/release/boardecho-board"
test -x "$BOARDECHO_BOARD_BIN"
cargo test --locked --release --workspace --all-features
npm test
npm run test:native
npm run test:browser
python3 tools/setup_dependencies.py --check
