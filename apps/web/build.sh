#!/usr/bin/env bash
# Web 版を target/site/ に作る。配信用は PROFILE=release で、圧縮済みのファイルも作る。
set -euo pipefail
cd "$(dirname "$0")/../.."
profile="${PROFILE:-fast}"
target="${CARGO_TARGET_DIR:-target}"
site=target/site

cargo build --locked --profile "$profile" --target wasm32-unknown-unknown -p fuminel-web
rm -rf "$site"
mkdir -p "$site"
wasm-bindgen --target web --no-typescript --remove-name-section --out-dir "$site" \
  "$target/wasm32-unknown-unknown/$profile/fuminel_web.wasm"
cp apps/web/www/* "$site/"
mkdir "$site/fonts"
cp crates/app/assets/fonts/* "$site/fonts/"

# egpui・gpui と、Wasm に入るフォントやアイコンのライセンス
cargo metadata --locked --format-version 1 | node -e '
  const fs = require("node:fs"), path = require("node:path")
  const { packages } = JSON.parse(fs.readFileSync(0))
  for (const name of ["egpui", "gpui"]) {
    const { manifest_path, source, license } = packages.find((p) => p.name === name)
    const dir = path.dirname(manifest_path)
    console.log(`${name} (${license})\nSource: ${source}\n`)
    for (const file of fs.readdirSync(dir).filter((f) => f.startsWith("LICENSE")).sort())
      console.log(`---- ${file} ----\n${fs.readFileSync(path.join(dir, file), "utf8")}`)
  }' >"$site/licenses.txt"

if [ "$profile" = release ]; then
  node -e '
    const fs = require("node:fs"), zlib = require("node:zlib")
    for (const file of process.argv.slice(1)) {
      const bytes = fs.readFileSync(file)
      fs.writeFileSync(file + ".br", zlib.brotliCompressSync(bytes))
      fs.writeFileSync(file + ".gz", zlib.gzipSync(bytes, { level: 9 }))
    }' "$site"/*.{wasm,js,html,txt} "$site"/fonts/*.otf
fi
