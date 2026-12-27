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

すべての画面の写真と遷移図は [docs/screens.md](docs/screens.md) にある。画面の見た目や行き先を足す・変える・消すときは、始める前に該当する所を読み、同じ変更の中で図・行・写真を直す。写真は `apps/web/e2e/screens.js` で、変えた画面だけを撮り直す（やり方は screens.md の初め）。新しい画面には、場面を台本に足す。

左の帯のボタンで開く面には、題と閉じるボタン（×）を付けない。開け閉めは帯のボタンで行う。

利用者へのお知らせは、すべて `crates/app/src/notices.rs` の `gather` に足す。左下に浮かべ、画面の配置は動かさない。閉じたものも、帯のベルの一覧に残る。消した直後の「元に戻す」だけは続くわけが無いので、`offer_back` で数秒出す。

ゴミ箱は作らない。章・話・資料は、窓で確かめてから消し（「二度と表示しない」を選べる）、消した直後のお知らせからだけ戻せる。付箋のような小さいものは、消した直後のお知らせと、ベルの一覧から戻せるようにする。作品とバージョンは元に戻せないので、必ず窓で確かめてから消す。作品は、クラウドを使っていれば、オンラインのときだけ消せる。

資料は、フォルダで分ける、行ごとに種類のあるページ（`crates/app/src/paper.rs`、欄は egpui の `PageEditor`）。いつも横書きで、見た目は設定の「表示」に関わらせない。テンプレートはどの作品でも同じもので、使うときに写すだけにする。

バージョンは、利用者が「今のバージョンを残す」を押したときと、オフラインで書いている間にオンラインのほうが進んでいたときにだけ作る。バージョンに戻すと、いまの中身は消えるので、窓で確かめる。

メニューで選ばれているものを示すチェックは、行の右端に置く（`PopupMenuItem::checked`）。

## 構成

- `crates/core`：作品の中身と、変更の重ね方。gpui にも、保存や通信にも依存させない
- `crates/crypto`：鍵、封、端末の証明、復元コード、新しい端末の承認
- `crates/protocol`：サーバーとやり取りするものの形
- `crates/sync`：同期とログインの進め方。通信はせず、送るものを作り、届いたものを扱う
- `crates/plugin`：プラグインと画面の枠の間の約束
- `crates/app`：本棚と、執筆画面の枠（左の帯、目次と資料のサイドバー、執筆面、右のサイドバー）。OS にもブラウザにも依存させない。同梱するプラグインは `src/lib.rs` の `plugins()` に並べる
- `plugins/*`：公式プラグイン。1つを1つの crate にする
- `apps/web`：Web 版の入口。`e2e/` はブラウザでの試験
- `apps/server`：サーバー（axum と PostgreSQL）。Web 版を配信し、端末どうしの同期を取り次ぐ

デスクトップ版とスマホ版も、このリポジトリの `apps/` に足す。

`crates/app` の中は、画面の枠（`shell.rs`）から本棚・設定・執筆面へ、執筆面と資料から目次・本文へと、一方向に使う。下の側が上に伝えることは gpui のイベントで送る。

## 書体

- 本文と画面の字は、1つの書体の中で太さをそろえる。ブラウザや OS の書体は、読み込みを待つ間と、絵文字・ハングルなど入れていない字にだけ使う
- よく使う字の入った書体を先に読む。ゴシックは画面を開くときに、明朝は選んだときに読む
- それに無い字は、画面に出たときに、選んでいる書体の分だけを読む（`crates/app/src/rare.rs`）。約400字ずつに分けたファイルが `crates/app/assets/fonts/more/` にあり、`tools/more-fonts.py` で作る
- 書体を足すときも、先に読む分と、出たときに読む分に分ける。両方を同じ書体の同じ版から作る。再配布できるものだけを使い、ライセンスの文を並べて置く
- 字を描く所には、書体の名前だけでなく `rare::full_font` を渡す。画面の根元で渡してあるので、書体を替える所だけでよい

## 中身と保存

- 中身は「本棚」1つと、作品ごとの文書（`crates/app/src/document.rs`）に持つ。変えるときは必ず `Document` を通す。残すのは `Document` が行う
- 文書は、項目と段落だけでできている。どちらも、別々の端末で書いたら、あとからサーバーに届いたほうが残る。新しい中身も、このどちらかで表す
- 資料のページは、1行を1段落にし、行の種類と飾りを Markdown に近い記号で表す（`crates/app/src/page.rs`）。テンプレートは、本棚の文書に同じ形で持つ
- つなぎ直したとき、作品の番号が手元より進んでいたら、オンラインを優先する。オフラインで書いた分は当てずに、丸ごとバージョンに移す（`Replica::set_aside`）。本棚だけは、項目ごとに合わせる。容量いっぱいなどで送れないでいる間も、オフラインと同じに扱う
- 同じ端末のいくつものタブが、同じ文書を同時に書く。ほかのタブが先に残していたら、`Document` が読み直して自分の変更を重ね直す。設定やログインを変えたら、ほかのタブにも伝える
- 端末ごとに違うこと（残す場所、フォント）は、`crates/app/src/host.rs` の `Host` に足して `apps/*` で作る
- バージョンは、その時の作品の全部の写し（`crates/core/src/snapshot.rs`）。同じ文は使い回す。「今のバージョンを残す」で送るのは「残す」という変更だけで、オフラインで書いた分だけは中身も送る。オフラインの分は、新しい20個まで残す
- まだ開発中なので、残した中身の形を変えるときに、前の形を読めるようにしなくてよい。形の番号（`FORMAT`）を上げる

## クラウド

- 作品は、端末で封をしてから送る。サーバーに見せてよいのは、番号と大きさ、端末の名前だけ
- 保存は、データベースに変更を1行足すだけにする。いちばん新しい番号と使用量は、部屋の台帳（`apps/server/src/ledger.rs`）が覚える。書くときは台帳を取り出し、書けたと分かってから戻す。番号や使用量を変えるものは、必ず台帳を通す
- 書いている途中の文は、ほかの端末も同じ文書を開いている間だけ、残す前に「仮の文」として流す（`crates/core/src/draft.rs`）。見せるときにだけ重ね、残すものや送るものには混ぜない。サーバーでは、データベースにも部屋の錠にも触らずに渡す（`apps/server/src/flow.rs`）
- 資料の画像は `crates/app/src/images.rs` で扱う。端末で縮めて封をし、サーバーが作る期限つきのアドレスで、置き場（Supabase の Storage）と直接やり取りする。置き場とのやり取りは `apps/server/src/storage.rs` だけに書く
- 画像は、使っている文書がすべて消えるまで残し、大きさを使用量に数える。文書には番号だけを入れる。ほかの文書に写した画像は、写した先でも使っていると控える（`Use`）
- `crates/protocol` の形を変えるときは `VERSION` を上げる
- ログインは Supabase、同期は `apps/server`。端末の側は `crates/app/src/cloud.rs` が1本の接続で行う
- 元に戻せないこと（鍵の作り直し、削除）は、サーバーの返事が届いてから済んだと出す

## プラグイン

- 本体に無くてよい機能は、プラグインにする
- プラグインの中身は、渡された `Items` で作品の文書に残す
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

このままだと、ログイン無しで、端末の中だけに残す。クラウドも使うときの環境変数は `apps/server/src/main.rs` の初めにある。

`dev` に push すると、自宅の Coolify が `Dockerfile` で組み立てて公開する。設定と戻し方は [docs/operations.md](docs/operations.md) にある。

検査は、パソコン用と Web 用の両方で行う。

```sh
cargo clippy --workspace
cargo clippy -p fuminel-web --target wasm32-unknown-unknown
```

ブラウザでの試験は、Chromium と WebKit（Safari の仕組み）の両方で行う。GitHub Actions（`.github/workflows/ci.yml`）でも、同じ検査と試験をする。

字を打つ欄を足す・変えるときは、日本語入力の変換の窓が書いている所に出ることを、試験「変換の窓が、どの欄でも書いている所に出る」（`apps/web/e2e/test.js`）に足して確かめる。

字を打つ欄は、枠のどこを押しても書けるようにする。egpui の欄（`form::Input`、`SearchField` など）はそうなっている。`TextInput` を自分で枠に入れるときは、いちばん外の枠に `InputFrame::input_frame` を付ける。

```sh
./apps/web/e2e/services.sh    # 同期の試験に使う、使い捨てのサーバー（Docker）。止めるときは down を付ける
export FUMINEL_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:55439/postgres
cargo test --workspace        # 上の環境変数が無ければ、サーバーの試験は流さず、ignored と出る
cd apps/web/e2e && npm ci && npx playwright install chromium webkit && npm test -- chromium webkit cloud
```

## レビュー

コードやセキュリティのレビューでは、**Codex も Claude 版の書式を使う**。最初に[レビューのルール](docs/review.md) と [Claude 版の共通テンプレート](docs/review-template.md) を読み、テンプレートを `docs/reviews/` に複製して書く。結果はこのフォルダだけに置き、GitHub には公開しない。

9章の見出しと順番を保つ。第4章では対応状況を冒頭にまとめ、重大・高・中は個別に、低・要確認はそれぞれ1件1行の表で書く。提出前にテンプレートと照合する。
