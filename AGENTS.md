# Fuminel-next

次のリポジトリを使って作る。

- [fuminel-egpui](https://github.com/IPUT-suzuki/fuminel-egpui)：UI の部品
- [fuminel-gpui](https://github.com/IPUT-suzuki/fuminel-gpui)：縦書きに必要な修正を足した gpui（ブランチ `fuminel`）
- [fuminel-jlreq](https://github.com/IPUT-suzuki/fuminel-jlreq)：日本語の組版（ブランチ `fuminel`）

fuminel-gpui と fuminel-jlreq は非公開。使う版は `Cargo.toml` の `rev` で固定する。

ボタン、一覧の行、検索欄、タブなどの部品は fuminel-egpui のものを使い、足りなければそこに足す。

## 構成

- `crates/plugin`：プラグインと画面の枠の間の約束
- `crates/app`：執筆画面の枠（左の帯、目次のサイドバー、執筆面、右のサイドバー）。OS にもブラウザにも依存させない。同梱するプラグインは `src/lib.rs` の `plugins()` に並べる
- `plugins/*`：公式プラグイン。1つを1つの crate にする
- `apps/web`：Web 版の入口
- `apps/server`：サーバー（axum）。いまは Web 版を配信するだけ

デスクトップ版とスマホ版も、このリポジトリの `apps/` に足す。

## プラグイン

- 本体に無くてよい機能は、プラグインにする
- プラグインは `crates/plugin` だけに依存し、`crates/app` やほかのプラグインに依存しない
- 差し込む場所が足りなければ、使うプラグインを作るときに `Contributions` へ足す
- オフにしても、利用者が書いた中身は消さない
- 料金の判定は `fuminel_plugin::access` だけで行い、プラグインは渡された `Access` に従う。画面側の判定は書き換えられるので、守る必要のあるものはサーバーで確かめる

## 動かす

Rust のほかに、Node.js と `wasm-bindgen-cli` 0.2.130 が要る。

```sh
./apps/web/build.sh           # target/site/ に作る。配信用は PROFILE=release を付ける
cargo run -p fuminel-server   # http://127.0.0.1:8080
```

検査は、パソコン用と Web 用の両方で行う。

```sh
cargo clippy --workspace
cargo clippy -p fuminel-web --target wasm32-unknown-unknown
```
