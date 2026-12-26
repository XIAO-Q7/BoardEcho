#!/usr/bin/env bash
# Run the same single-board checks as a release, without publishing anything.
set -euo pipefail
cd "$(dirname "$0")/.."
if (( $# > 1 )) || [[ $# == 1 && $1 != --package ]]; then
  printf 'Usage: npm run ci:local [-- --package]\n' >&2
  exit 2
fi

require_clean() {
  local changes
  changes=$(git status --porcelain -uall)
  if [[ -n $changes ]]; then
    printf 'Preview packaging needs a clean checkout. Omit --package to verify working changes.\n' >&2
    exit 1
  fi
}

if [[ ${1:-} == --package ]]; then
  require_clean
  revision=$(git rev-parse --verify HEAD)
fi
npm ci --include=dev --no-audit --no-fund
npm run verify
if [[ ${1:-} == --package ]]; then
  require_clean
  [[ $(git rev-parse HEAD) == "$revision" ]] || { printf 'HEAD changed during verification.\n' >&2; exit 1; }
  mkdir -p dist
  out=$(mktemp -d "dist/preview-${revision:0:12}-XXXXXXXX")
  bash tools/preview.sh "$out"
  (cd "$out" && sha256sum --check --strict SHA256SUMS)
  require_clean
  [[ $(git rev-parse HEAD) == "$revision" ]] || { printf 'HEAD changed during packaging.\n' >&2; exit 1; }
  printf 'Verified local preview: %s/%s\n' "$PWD" "$out"
fi
