# Fuminel-next

次のリポジトリを使って作る。

- [fuminel-egpui](https://github.com/IPUT-suzuki/fuminel-egpui)：UI の部品
- [fuminel-gpui](https://github.com/IPUT-suzuki/fuminel-gpui)：縦書きに必要な修正を足した gpui（ブランチ `fuminel`）
- [fuminel-jlreq](https://github.com/IPUT-suzuki/fuminel-jlreq)：日本語の組版（ブランチ `fuminel`）

fuminel-gpui と fuminel-jlreq は非公開。使う版は `Cargo.toml` の `rev` で固定する。

## UI

部品は fuminel-egpui のものを使い、足りなければそこに足す。

どこが egpui の部品を使い、どこが手書きのままかは、台帳 [docs/ui-parts.md](docs/ui-parts.md) にまとめてある。UI を足す・変える・消すときは、次の順で進める。

1. 台帳で、触る場所の行を読む
2. 使える部品を fuminel-egpui の `src/lib.rs` で探す
3. 部品がまだ無く、先に手書きで作るときは「仮実装」にする
4. 同じ変更の中で台帳の行を直す。触った場所のすべてに行があり、状態がコードと合っていれば終わり

左の帯のボタンで開く面には、題と閉じるボタン（×）を付けない。開け閉めは帯のボタンで行う。

メニューで選ばれているものを示すチェックは、行の右端に置く（`PopupMenuItem::checked`）。

## 構成

- `crates/plugin`：プラグインと画面の枠の間の約束
- `crates/app`：本棚と、執筆画面の枠（左の帯、目次のサイドバー、執筆面、右のサイドバー）。OS にもブラウザにも依存させない。同梱するプラグインは `src/lib.rs` の `plugins()` に並べる
- `plugins/*`：公式プラグイン。1つを1つの crate にする
- `apps/web`：Web 版の入口
- `apps/server`：サーバー（axum）。いまは Web 版を配信するだけ

デスクトップ版とスマホ版も、このリポジトリの `apps/` に足す。

## プラグイン

- 本体に無くてよい機能は、プラグインにする
- プラグインは `crates/plugin` だけに依存し、`crates/app` やほかのプラグインに依存しない
- 差し込む場所が足りなければ、使うプラグインを作るときに `Contributions` へ足す
- 中身は基本は作品ごとに分け、全部の作品で使うものだけ共通にする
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
