#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
output="${1:-dist}"
if [[ ! -x node_modules/.bin/vite || ! -x node_modules/.bin/tsc ]]; then
    npm ci --no-audit --no-fund
fi
compiled=$(mktemp -d)
trap 'rm -rf "$compiled"' EXIT
./node_modules/.bin/tsc --noEmit
./node_modules/.bin/vite build --emptyOutDir --outDir "$compiled"
python3 package-web.py "$compiled" "$output"
