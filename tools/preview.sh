#!/usr/bin/env bash
# Package the verified host build. Keep intermediate cross-platform inputs out of release assets.
set -euo pipefail
cd "$(dirname "$0")/.."
out=${1:-dist/release}
tag=${2:-}
transfer=${3:-}
platform=$(python3 -c 'import sys, platform; sys.path.insert(0, "tools"); import release; print(release.platform_id(sys.platform, platform.machine()))')
[[ $platform == Linux-x64 ]] || { printf 'Use Linux x64 to assemble the common artifacts.\n' >&2; exit 1; }
target=$(cargo metadata --locked --offline --no-deps --format-version 1 | node -pe "JSON.parse(require('fs').readFileSync(0)).target_directory")
options=(--out "$out" --tag "$tag")
extra=()
if [[ -n $transfer ]]; then extra+=(--transfer "$transfer"); fi
python3 tools/release.py portable "${options[@]}" "${extra[@]}"
python3 tools/release.py native "${options[@]}" --target "$platform" --binary "$target/release/boardecho-board" "${extra[@]}"
python3 tests/release-smoke.py "$out"
python3 tests/release-smoke.py "$out" --target "$platform"
if [[ -z $transfer && -z $tag ]]; then
  python3 tools/release.py finish --out "$out" --target "$platform"
fi
