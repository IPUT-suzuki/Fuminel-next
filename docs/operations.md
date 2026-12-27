# 運用・公開

自宅のサーバー（Proxmox・Coolify・Cloudflare）全体の正本は、my-home リポジトリ。

## 公開先

| 環境 | アドレス | ブランチ | 見られる人 |
|---|---|---|---|
| dev | `https://dev.fuminel.app` | `dev` | オーナーだけ（Cloudflare Access） |

本番は、まだ作っていない。アドレスは `https://fuminel.app` にする。

## 新しくなる仕組み

`dev` に push すると、Coolify が `Dockerfile` で Web 版とサーバーを組み立て、`/healthz` が返るのを待って入れ替える。組み立てに失敗したら、前の版が動き続ける。

データベースにつながらないときは、画面だけを配り、つながったら同期を始める。`/healthz` は、同期が止まっていても返る。

## Coolify の設定

| 項目 | 値 |
|---|---|
| プロジェクト / 環境 | `fuminel` / `dev` |
| アプリ（uuid） | `fuminel-next-dev`（`cweolsdmcjuwoj5gaba450fz`） |
| ソース | GitHub App `mochi-coolify`（`IPUT-suzuki/Fuminel-next`、ブランチ `dev`）、Auto Deploy オン |
| ポート / 確認先 | 80 / `/healthz` |
| Traefik のラベル | 手で書いたもの。`Host` だけで、ミドルウェアなし。画面でドメインを変えると作り直されるので、変えない |

環境変数は次のとおり。秘密は Coolify の中だけに置く。それぞれの意味は `apps/server/src/main.rs` の初めにある。

| 名前 | 使うとき | 秘密 |
|---|---|---|
| `FUMINEL_GPUI_DEPLOY_KEY`・`FUMINEL_JLREQ_DEPLOY_KEY` | 組み立て（Build Secrets）。読み取り専用の鍵を base64 にしたもの | はい |
| `FUMINEL_CLIENT_IP_HEADER` | 実行。`CF-Connecting-IP` | いいえ |
| `FUMINEL_SUPABASE_URL`・`FUMINEL_SUPABASE_KEY` | 実行。公開してよい鍵（`sb_publishable_…`）だけを入れる | いいえ |
| `FUMINEL_DATABASE_URL` | 実行。Supabase の Session pooler（5432 番）の接続文字列 | はい |
| `FUMINEL_STORAGE_KEY` | 実行。Supabase の秘密の鍵（`sb_secret_…`）。無ければ、資料の画像だけが使えない | はい |
| `FUMINEL_STORAGE_BUCKET` | 実行。画像を置くバケットの名前。`images` なら要らない | いいえ |

Supabase の3つは、そろえて入れる。1つも無ければ、ログイン無しで、端末の中だけに残す。

## Supabase（dev）

認証とデータは、クラウドの Supabase のプロジェクト `fuminel-dev`（東京）に置く。無料プランは、1週間使わないと止まる。

| 場所 | 値 |
|---|---|
| Data API | 無効 |
| URL Configuration の Site URL / Redirect URLs | `https://dev.fuminel.app/` / `https://dev.fuminel.app/**` |
| Sign In / Providers | Google と Email だけ。Email の番号は6桁、期限は600秒 |
| SMTP | Amazon SES 東京（`email-smtp.ap-northeast-1.amazonaws.com`、587）。送信元は `noreply@fuminel.app` |
| メールの文面（Magic link or OTP と Confirm sign up） | リンクを入れず、`{{ .Token }}` を入れる |

サーバーの証明書を確かめるための Supabase の証明書は、`apps/server/supabase-ca.crt` に置き、イメージに入れている（2031年4月まで）。

資料の画像を使えるようにするには、次の順で進める。

1. Supabase の Storage で「New bucket」を押し、名前を `images` にして、Public bucket をオフのまま作る。ファイルの大きさの上限は 10 MB にし、MIME type の制限は付けない（封をしたものなので、画像には見えない）。ポリシーも足さない
2. Supabase の Project Settings の API Keys で、秘密の鍵（`sb_secret_…`）を作る
3. その鍵を、Coolify の環境変数 `FUMINEL_STORAGE_KEY` に、実行のときだけ使う秘密として入れ、デプロイし直す

## 戻し方

Coolify の Rollback で前のイメージに戻し、必ず `git revert` で `dev` もそろえる。`apps/server/migrations` を足した版より前には、戻せない。

`apps/server/migrations` を足した版が動き出さないときは、次のようにする。

1. Coolify の記録で、表を変える途中で止まったか、変え終わってから止まったかを見る。1つのファイルは丸ごと取り消されるので、途中の形は残らない
2. 途中で止まったなら、前の版が動き続けている。ファイルを直して、もう一度 `dev` に push する
3. 変え終わっていたら、前の版には戻さず、直した版を `dev` に push する

## データベースの控え

| プラン | Supabase が取る控え |
|---|---|
| 無料（いま） | 無し |
| Pro（公開の前に上げる） | 毎日。7日分 |

いまは、データベースを控えから戻さない。戻すと、端末が持つ番号より前に戻り、そのあとに外した端末や替えた復元コードも元に戻る。戻す必要が出たら、先にオーナーと決める。
