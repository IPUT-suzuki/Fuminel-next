#!/usr/bin/env bash
# Web 版を target/site/ に作る。配信用は PROFILE=release で、小さく作ってよく圧縮する。
# いつ止まっても配信するものが残るように、target/site はリンクにし、別のフォルダに作ってから指す先を替える。
set -euo pipefail
cd "$(dirname "$0")/../.."
profile="${PROFILE:-fast}"
target="${CARGO_TARGET_DIR:-target}"

cargo build --locked --profile "$profile" --target wasm32-unknown-unknown -p fuminel-web
mkdir -p target
site=$(mktemp -d target/site-XXXXXX)
chmod 755 "$site"
mkdir "$site/app" "$site/fonts"
wasm-bindgen --target web --no-typescript --remove-name-section --out-dir "$site/app" \
  "$target/wasm32-unknown-unknown/$profile/fuminel_web.wasm"
cp apps/web/www/* "$site/"
mv "$site"/{main,disk,image,keys,net,theme}.js "$site/app/"
cp crates/app/assets/fonts/{LICENSE*,*.otf,more/*.otf} "$site/fonts/"

# Wasm に入る依存のすべてのライセンスを並べる。同じ文は1度だけ書く。
# Wasm には、panic したときに出すソースのパスが入る。作った機械のパスと、非公開の依存のファイル名は、同じ長さの
# 「_」で消す。RUSTFLAGS で替えると、すべて作り直しになる。
cargo metadata --locked --format-version 1 --filter-platform wasm32-unknown-unknown | SITE="$site" node -e '
  const fs = require("node:fs"), os = require("node:os"), path = require("node:path")
  const { SITE } = process.env
  const { packages, resolve } = JSON.parse(fs.readFileSync(0))
  const byId = new Map(packages.map((p) => [p.id, p]))
  const nodes = new Map(resolve.nodes.map((node) => [node.id, node]))
  // 組み立てるときだけ使うもの（build script、マクロ）は入らない。
  const isMacro = (id) => byId.get(id).targets.some((target) => target.kind.includes("proc-macro"))
  const used = new Set([packages.find((p) => p.name === "fuminel-web").id])
  for (const id of used)
    for (const { pkg, dep_kinds } of nodes.get(id).deps)
      if (dep_kinds.some(({ kind }) => kind === null) && !isMacro(pkg)) used.add(pkg)
  const order = (a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0)
  const outside = [...used].map((id) => byId.get(id)).filter((p) => p.source).sort(order)

  const texts = new Map()
  for (const { name, version, source, license, license_file, manifest_path } of outside) {
    const dir = path.dirname(manifest_path)
    console.log(`${name} ${version} (${license ?? license_file ?? "?"})\nSource: ${source}`)
    const files = fs.readdirSync(dir).filter((f) => /^(licen[cs]e|copying|copyright|notice|unlicense)/i.test(f))
    const all = new Set([...files, ...(license_file ? [license_file] : [])].map((f) => path.join(dir, f)))
    for (const file of [...all].filter((file) => fs.statSync(file).isFile()).sort()) {
      const text = fs.readFileSync(file, "utf8").trim()
      texts.set(text, [...(texts.get(text) ?? []), `${name} ${version} ${path.basename(file)}`])
    }
  }
  for (const [text, names] of texts) console.log(`\n---- ${names.join(", ")} ----\n${text}`)

  // 日本語の書体は egpui のものを使い、Wasm には入れずに並べて置く。
  const egpui = path.dirname(outside.find((p) => p.name === "egpui").manifest_path)
  const font = "NotoSansCJKjp-Regular-Subset.otf"
  fs.copyFileSync(path.join(egpui, "assets/fonts", font), path.join(SITE, "fonts", font))

  const wasm = path.join(SITE, "app/fuminel_web_bg.wasm")
  const escape = (text) => text.replace(/[^\w/]/g, "\\$&")
  const gpui = outside.find((p) => p.name === "gpui").manifest_path
  const checkouts = escape(gpui.slice(0, gpui.indexOf("/fuminel-gpui-")))
  const hide = (code, pattern) => code.replace(pattern, (found) => "_".repeat(found.length))
  let code = fs.readFileSync(wasm, "latin1")
  code = hide(code, new RegExp(`${checkouts}/fuminel-(gpui|jlreq)-[\\w./-]+?\\.rs`, "g"))
  for (const dir of [process.cwd(), os.homedir()]) code = hide(code, new RegExp(escape(dir), "g"))
  fs.writeFileSync(wasm, code, "latin1")
  ' >"$site/licenses.txt"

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
  fill("sw.js", { version, fonts, files: JSON.stringify(files) })

  const { BROTLI_PARAM_QUALITY } = zlib.constants
  const quality = PROFILE === "release" ? 11 : 5
  for (const file of [...list("."), ...list(app), ...list(fonts)]) {
    if (!/\.(wasm|js|html|txt|otf|webmanifest|svg)$/.test(file)) continue
    const bytes = read(file)
    const params = { [BROTLI_PARAM_QUALITY]: quality }
    fs.writeFileSync(path.join(SITE, `${file}.br`), zlib.brotliCompressSync(bytes, { params }))
    if (PROFILE === "release")
      fs.writeFileSync(path.join(SITE, `${file}.gz`), zlib.gzipSync(bytes, { level: 9 }))
  }'

# 前の build.sh が作ったものは、リンクではなくフォルダになっている。
if [[ -d target/site && ! -L target/site ]]; then mv target/site target/site-old; fi
ln -s "${site#target/}" "$site/link"
# mv は、リンクの指すフォルダの中に移してしまう。
SITE="$site" node -e 'require("node:fs").renameSync(`${process.env.SITE}/link`, "target/site")'
for old in target/site-*; do
  if [[ "$old" != "$site" ]]; then rm -rf "$old"; fi
done
