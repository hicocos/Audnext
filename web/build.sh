#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
output="${1:-dist}"
compiler=node_modules/typescript/lib/tsc.js
checksum=10e108c9cf7d5f2879053dff18515fb405abf2ccef63eaaf017d9c571687a1d3
package=node_modules/typescript-5.9.3.tgz
mkdir -p node_modules
if [[ ! -f "$package" ]]; then
    download=$(mktemp)
    trap 'rm -f "$download"' EXIT
    curl -fsSL --retry 2 -o "$download" https://registry.npmjs.org/typescript/-/typescript-5.9.3.tgz
    printf '%s  %s\n' "$checksum" "$download" | sha256sum --check
    mv "$download" "$package"
fi
printf '%s  %s\n' "$checksum" "$package" | sha256sum --check --status
mkdir -p node_modules/typescript
tar -xzf "$package" -C node_modules/typescript --strip-components=1
node "$compiler" --version
compiled=$(mktemp -d)
trap 'rm -rf "$compiled"
  if [[ -n ${download:-} ]]; then rm -f "$download"; fi' EXIT
node "$compiler" --project tsconfig.json --outDir "$compiled"
cp ../docs/plugins/catalog-export.abplugin.json "$compiled/"
cp index.html plugins.css styles.css invite-registration.css app-icon.svg "$compiled/"
cp -R designs/shared/fonts "$compiled/"
python3 package-web.py "$compiled" "$output" "${AB_WEB_VARIANT:-}" "${AB_WEB_DESIGN:-}"
