#!/usr/bin/env bash
# Web 版を target/site/ に作る。配信用は PROFILE=release で、小さく作ってよく圧縮する。
set -euo pipefail
cd "$(dirname "$0")/../.."
profile="${PROFILE:-fast}"
target="${CARGO_TARGET_DIR:-target}"
site=target/site

cargo build --locked --profile "$profile" --target wasm32-unknown-unknown -p fuminel-web
rm -rf "$site"
mkdir -p "$site/app" "$site/fonts"
wasm-bindgen --target web --no-typescript --remove-name-section --out-dir "$site/app" \
  "$target/wasm32-unknown-unknown/$profile/fuminel_web.wasm"
cp apps/web/www/* "$site/"
mv "$site"/{main,disk,keys,net,theme}.js "$site/app/"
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
    // 日本語の書体は egpui のものを使い、Wasm には入れずに並べて置く。
    const font = path.join(dir, "assets/fonts/NotoSansCJKjp-Regular-Subset.otf")
    if (name === "egpui") fs.copyFileSync(font, "'"$site"'/fonts/" + path.basename(font))
  }' >"$site/licenses.txt"

# 中身が変わったときだけ名前が変わるようにして、変わらないものを何度も読ませない。圧縮したものも作る。
PROFILE="$profile" SITE="$site" node -e '
  const fs = require("node:fs"), path = require("node:path"), zlib = require("node:zlib")
  const { createHash } = require("node:crypto")
  const { SITE, PROFILE } = process.env
  const list = (dir) => fs.readdirSync(path.join(SITE, dir)).sort().map((name) => path.join(dir, name))
  const read = (file) => fs.readFileSync(path.join(SITE, file))
  const mark = (dir) => {
    const hash = createHash("sha256")
    for (const file of list(dir)) hash.update(file).update("\0").update(read(file))
    const named = `${dir}-${hash.digest("hex").slice(0, 16)}`
    fs.renameSync(path.join(SITE, dir), path.join(SITE, named))
    return named
  }
  const [app, fonts] = [mark("app"), mark("fonts")]
  const fill = (file, values) => {
    const text = read(file).toString().replace(/\{\{(\w+)\}\}/g, (_, key) => values[key])
    fs.writeFileSync(path.join(SITE, file), text)
  }
  fill("index.html", { app, fonts })
  // 明朝は選んだ人だけが読む。
  const files = ["./", ...list(app), ...list(fonts).filter((file) => /NotoSans.*otf$/.test(file))]
  const version = createHash("sha256").update(read("index.html")).digest("hex").slice(0, 16)
  fill("sw.js", { version, files: JSON.stringify(files) })

  const { BROTLI_PARAM_QUALITY } = zlib.constants
  const quality = PROFILE === "release" ? 11 : 5
  for (const file of [...list("."), ...list(app), ...list(fonts)]) {
    if (!/\.(wasm|js|html|txt|otf)$/.test(file)) continue
    const bytes = read(file)
    const params = { [BROTLI_PARAM_QUALITY]: quality }
    fs.writeFileSync(path.join(SITE, `${file}.br`), zlib.brotliCompressSync(bytes, { params }))
    if (PROFILE === "release")
      fs.writeFileSync(path.join(SITE, `${file}.gz`), zlib.gzipSync(bytes, { level: 9 }))
  }'
