# 画面と遷移

すべての画面の写真と、どの画面からどの画面へ移るかの一覧。**画面や遷移を足す・変える・消すときは、同じ変更の中で、ここの図・行・写真を直す。**

写真の名前は、撮影の台本 `apps/web/e2e/screens.js` の名前と同じ。写真に出ているアドレスと24語は、使い捨ての試験サーバーのもの。

## 写真の撮り直し

```sh
./apps/web/build.sh && cargo build -p fuminel-server
cd apps/web/e2e && npm ci && npx playwright install chromium
./services.sh down && ./services.sh    # login・account・notice のときだけ。空のサーバーから始める
npm run screens -- desk shelf-delete  # 名前がこれで始まるものだけ。何も付けなければ全部
npm run screens -- desk-sticky.png    # 拡張子を付けると、その1枚だけ
./services.sh down
```

画面は1枚の絵なので、台本は座標で押す。部品の場所が変わって撮れなくなったら、台本の座標も直す。変えた画面の名前だけを渡し、関係の無い写真を変えない。

## 全体

```mermaid
flowchart TD
  open([アドレスを開く]) --> loading[開いています]
  loading -->|読み込めない・描けない| failed[開けませんでした]
  loading -->|本体を読めない| unread[本体を読めませんでした]
  unread -->|再読み込み| loading
  loading -->|鍵かログインが無い<br>Google から戻った| login[ログイン]
  loading -->|鍵とログインがある<br>クラウドを使わない設定| shelf
  login -->|済んだ・あとでログインする| shelf
  subgraph app[ふだんの画面]
    shelf[本棚] <-->|作品を選ぶ・帯の本棚| desk[執筆面]
    desk <-->|帯の設定| settings[設定]
    shelf <-->|帯の設定| settings
  end
  app -->|ログアウト・アカウントを削除<br>ほかの端末から外された・削除された<br>お知らせの「ログイン」| login
  app -.->|panic した・描けなくなった| stopped[止まりました]
  app -.->|切り替えに失敗| broken[切り替えられなかったわけ]
```

「止まりました」は「再読み込み」で、「切り替えられなかったわけ」は「開き直す」で、初めから開き直す。どちらも、ログインの画面からも出ることがある。

「設定」を閉じると、開く前の画面（本棚か執筆面）に戻る。アカウントを切り替えている間は、何も無い画面が一瞬出る（`root.rs` `Page::Blank`）。アカウントの削除を頼んでから済んだと分かるまでは、ふだんの画面の代わりに、下の「アカウントを削除しています」が出る。

## 入口

wasm が動く前と、動かなくなった後の画面。HTML で描く。形はどれも同じで、ログインの札にそろえてある（`apps/web/www/index.html` `#card`）。

| 写真 | 画面と、そこからの行き先 |
|---|---|
| <img src="screens/entry-loading.png" width="420" alt="開いています"> | **開いています**（`entry-loading`）<br>コード：`apps/web/www/index.html` `:root[data-loading]`<br><br>0.8秒たっても開いていなければ、印が出て、縦の行を書く動きを繰り返す。開けたら、本棚かログインへ。 |
| <img src="screens/entry-failed.png" width="420" alt="開けませんでした"> | **開けませんでした**（`entry-failed`）<br>コード：`apps/web/www/main.js` `fail`<br><br>読み込みに失敗した、ブラウザが古い、残したものを読めない、描けない。わけに合わせて、できることを出す。「再読み込み」で開き直す。 |
| <img src="screens/entry-unread.png" width="420" alt="本体を読めませんでした"> | **本体を読めませんでした**（`entry-unread`）<br>コード：`apps/web/www/index.html` `#card`、`apps/web/www/theme.js`<br><br>`main.js` か、そこから読むファイルを読めない。「再読み込み」で入口から開き直す。 |
| <img src="screens/entry-stopped.png" width="420" alt="止まりました"> | **止まりました**（`entry-stopped`）<br>コード：`apps/web/www/main.js` `stop`<br><br>開いたあとに panic したか、描けなくなった。「再読み込み」で開き直す。**ふつうの操作で出たら不具合。** |

## ログイン

`crates/app/src/gate.rs` の `Step` が1つの画面にあたる。

```mermaid
flowchart TD
  start[初めの画面 Email] -->|Google でログイン| google([Google の画面])
  google -->|許した| busy[待っています Busy]
  google -->|やめた・失敗| start
  start -->|メールで番号を受け取る| code[番号を入力 Code]
  code -->|違う番号| code
  code -->|メールアドレスを変える| start
  code -->|正しい番号| busy
  busy -->|サーバーにつながらない| retry[もう一度試す Retry]
  retry --> busy
  busy -->|この端末に鍵がある| enter{{前のアカウントの<br>ものが残っている？}}
  busy -->|初めてのアカウント| words[24語を控える Create]
  words -->|次へ進む| check[3語を確かめる Create]
  check -->|24語に戻る| words
  check -->|正しい| enter
  busy -->|ほかの端末で使っている| join[この端末を加える Join]
  join -->|QR で承認| qr[QR Scan]
  join -->|番号で承認| asking[番号を待つ Asking]
  asking -->|ログイン済みの端末で「確かめる」| number[番号 Number]
  join -->|使える端末が無い| recovery[復元コードで入る Words]
  qr & asking & number & recovery -->|戻る| join
  qr -->|承認された| enter
  number -->|承認されたあと「承認しました」と出た| enter
  recovery -->|正しい24語| enter
  enter -->|いいえ| shelf([本棚])
  enter -->|はい| switch[残すか消すか Switch]
  switch -->|残して続ける・消して続ける| shelf
  start -->|写しの「消す」| erase[写しを消す Erase]
  erase -->|やめる・この端末から消す| start
  start -->|あとでログインする| back([前の画面])
```

「戻る」は、「ほかの方法にする」を押した、承認されなかった、時間がたちすぎた、のどれか。メールアドレスが下に出ている画面では、「別のアカウント」で初めの画面に戻る。待っている間と、残すか消すかを選ぶ画面（加わり終えている）では、このボタンも「あとでログインする」も出ない。復元コードで入る画面で「この端末を加える」を押したあとも、終わるまでは、この2つと「ほかの方法にする」を出さない。

| 写真 | 画面と、そこからの行き先 |
|---|---|
| <img src="screens/login-start.png" width="420" alt="初めの画面"> | **初めの画面**（`login-start`）<br>コード：`gate.rs` `Step::Email`<br><br>Google の画面へ、またはメールの番号へ。 |
| <img src="screens/login-busy.png" width="420" alt="待っています"> | **待っています**（`login-busy`）<br>コード：`gate.rs` `Step::Busy`<br><br>文は「番号を送っています」「Google に移っています」「ログインしています」「確かめています」「アカウントを作っています」「頼んでいます」「鍵を受け取っています」「消しています」「開いています」のどれか。終わると次へ、失敗すると元の画面に戻ってわけを出す。 |
| <img src="screens/login-code.png" width="420" alt="番号を入力"> | **番号を入力**（`login-code`）<br>コード：`gate.rs` `Step::Code`<br><br>6桁を入力して「次へ」か Enter を押すと、確かめる。「もう一度送る」は60秒たつと押せる。「メールアドレスを変える」で初めの画面へ。 |
| <img src="screens/login-code-wrong.png" width="420" alt="番号が違う"> | **番号が違う**（`login-code-wrong`）<br>コード：`gate.rs` `enter_code`<br><br>同じ札が赤くなり、もう一度入力できる。 |
| <img src="screens/login-retry.png" width="420" alt="つながらなかった"> | **つながらなかった**（`login-retry`）<br>コード：`gate.rs` `Step::Retry`<br><br>ログインは済んだが、同期のサーバーにつながらない。加わったあとでログインを端末に残せなかったときと、前のアカウントのものを調べられなかったときも、ここに戻ってわけを出す。「もう一度試す」。 |
| <img src="screens/login-words.png" width="420" alt="24語を控える"> | **24語を控える**（`login-words`）<br>コード：`gate.rs` `Step::Create`、`recovery.rs` `NewWords`<br><br>印刷、ダウンロード、コピーのどれかをすると「次へ進む」を押せる。印刷は、24語と使い方を1枚の紙にして、ブラウザの印刷の画面を開く（`apps/web/www/net.js` `print`）。<br>「Fuminelの暗号化技術」は、まだ押せないので、下線を付けない。**サービスページができたら、暗号化の説明へのリンクにする。** |
| <img src="screens/login-words-check.png" width="420" alt="3語を確かめる"> | **3語を確かめる**（`login-words-check`）<br>コード：`recovery.rs` `NewWords`<br><br>「確かめる」を押したときだけ確かめる。Enter では進まない。合っていればアカウントを作り、本棚へ。違えば同じ画面でわけを出す。 |
| <img src="screens/login-join.png" width="420" alt="この端末を加える"> | **この端末を加える**（`login-join`）<br>コード：`gate.rs` `Step::Join`<br><br>QR、番号、復元コードのどれかへ。 |
| <img src="screens/login-qr.png" width="420" alt="QR を読んで承認"> | **QR を読んで承認**（`login-qr`）<br>コード：`gate.rs` `Step::Scan`<br><br>ログイン済みのスマホで読むと、スマホに承認の窓（`notice-approve-qr`）が出る。承認されると、押さなくても本棚へ進む。 |
| <img src="screens/login-asking.png" width="420" alt="番号を待つ"> | **番号を待つ**（`login-asking`）<br>コード：`gate.rs` `Step::Asking`<br><br>ログイン済みの端末のお知らせ（`notice-ask`）で「確かめる」を押すと、番号が出る。 |
| <img src="screens/login-number.png" width="420" alt="番号"> | **番号**（`login-number`）<br>コード：`gate.rs` `Step::Number`<br><br>この番号を、ログイン済みの端末の窓（`notice-approve-code`）に入力する。承認されたあとに「「承認しました」と出た」を押せる。 |
| <img src="screens/login-recovery.png" width="420" alt="復元コードで入る"> | **復元コードで入る**（`login-recovery`）<br>コード：`gate.rs` `Step::Words`、`recovery.rs` `OldWords`<br><br>正しければ本棚へ。ほかの端末には `notice-joined` が出る。 |
| <img src="screens/login-switch.png" width="420" alt="前のアカウントのものが残っている"> | **前のアカウントのものが残っている**（`login-switch`）<br>コード：`gate.rs` `Step::Switch`<br><br>別のアカウントで入ったとき。残しても消しても、新しいアカウントの本棚へ。 |
| <img src="screens/login-remains.png" width="420" alt="ログアウトしたあと"> | **ログアウトしたあと**（`login-remains`）<br>コード：`root.rs` `leave`、`gate.rs` `find_remains`<br><br>作品の写しが端末に残っていると、下に出る。いま開けるアカウントが無ければ、残した前のアカウントの鍵も出る。「消す」で `login-erase` へ。 |
| <img src="screens/login-removed.png" width="420" alt="ほかの端末から外された"> | **ほかの端末から外された**（`login-removed`）<br>コード：`root.rs` `leave`<br><br>使っている途中でも、この画面に戻る。青い札の文は、下の表のとおり。 |
| <img src="screens/login-erase.png" width="420" alt="写しを消す"> | **写しを消す**（`login-erase`）<br>コード：`gate.rs` `Step::Erase`<br><br>鍵も残っていれば、消したあとに要るものも書く。「やめる」で戻る。「この端末から消す」で消して、初めの画面へ。 |
| <img src="screens/login-again.png" width="420" alt="ログインし直す"> | **ログインし直す**（`login-again`）<br>コード：`root.rs` `log_in_again`、`gate.rs` `later`<br><br>お知らせの「ログイン」から、または、端末の作品を開けるまま Google のログインをやめたとき。「あとでログインする」で、作品をそのまま開く。 |

初めの画面に戻ったわけは、青い札で出る。

| わけ | 文 |
|---|---|
| ログアウトした（写しは残す） | 札は出ない |
| ログアウトし、作品も消した | ログアウトし、この端末の作品も消しました |
| ほかの端末から外された | ほかの端末から、この端末が外されました |
| ほかの端末でアカウントを削除した | ほかの端末から、アカウントが削除されました |
| この端末でアカウントを削除した | アカウントを削除しました |
| 削除を頼んだが、済んだかを確かめられない | アカウントを削除できたかを、確かめられませんでした。この端末の鍵と作品は、残してあります。もう一度ログインして、前の作品が開けば、削除されていません。 |
| 写しを消した | この端末から、作品の写しを消しました |

## 本棚・執筆面・設定

枠は `crates/app/src/shell.rs`。左の帯は、上が作品の中（執筆、資料、バージョン、プラグイン）、下が作品の外（お知らせ、本棚、設定）。カーソルを乗せると、隣の面の上に広がって、ボタンの名前を出す（`desk-rail`）。押すか、カーソルが離れると戻る。設定の「表示」でオフにすると、広がらずに、名前を吹き出しで出す。

```mermaid
flowchart LR
  subgraph shelf[本棚]
    empty[空] -->|新しい作品を書く| first([執筆面])
    works[作品の並び] <-->|表示の切り替え| list[一覧]
    works -->|右クリック・…| workmenu[作品のメニュー]
    workmenu -->|削除| shelfdelete[作品名を入力して確かめる窓]
    shelfdelete -->|削除する・やめる| works
  end
  subgraph desk[執筆面]
    text[本文と目次] <-->|縦書きと横書き| vertical[縦書き]
    text -->|目次の「章を追加」「話を追加」| text
    text <-->|左右に分割| split[分割]
    text -->|右クリック・…| menus[章・話・タブのメニュー]
    menus -->|削除| delete[確かめる窓]
    delete -->|削除する| deleted[消したお知らせ]
    menus -->|削除（窓を出さないとき）| deleted
    deleted -->|元に戻す| text
    text <-->|帯のバージョン| versions[バージョンの一覧]
    versions -->|話か資料を選ぶ| read[読む面]
    read -->|閉じる| text
    read -->|この話だけ戻す| restore[確かめる窓]
    versions -->|作品ごと戻す| restore
    restore -->|戻す| text
    versions -->|削除| forget[確かめる窓]
    text -->|付箋の×| removed[付箋を消したお知らせ]
    removed -->|元に戻す| text
    text <-->|帯の資料| materials[資料の一覧]
    materials -->|「フォルダを追加」・フォルダを開け閉め| materials
    materials -->|資料かテンプレートを開く| page[資料・テンプレートの編集面]
    materials -->|資料を追加・テンプレートなし| page
    materials -->|テンプレートの＋| page
    materials -->|資料を追加・自作テンプレートあり| start[新しい資料の始め方]
    start -->|空の資料・自作テンプレート| page
    page -->|行頭の記号で見出しの大きさを変える| page
    page -->|スラッシュ| slash[挿入メニュー]
    slash -->|見出し・リスト・装飾| choices[種類を選ぶ]
    choices -->|選択| page
    slash -->|引用・表・区切り線| page
    slash -->|画像| frames[本文幅に対する割合を選ぶ]
    frames -->|割合を指定| slot[画像の空枠]
    slot -->|左右をドラッグ・キーで幅を調整| slot
    slot -->|そのまま保存・画像を選ぶ・貼り付け・ドロップ| page
    page -->|画像を貼り付け・ドロップ| page
    page -->|画像の左右をドラッグ・キーで幅を調整| page
    page -->|画像を変更・説明欄でAlt＋Shift＋Enter| replaceImage[画像ファイルを選ぶ]
    replaceImage -->|選択して差し替え・キャンセル| page
    page -->|画像の右上のはさみ| crop[切り抜き]
    crop -->|比率を選ぶ・四隅や枠をドラッグ・元に戻す| crop
    crop -->|確定・キャンセル・Esc| page
    page -->|画像を押す| preview[元画像の拡大表示]
    preview -->|画像・背景・×・Esc| page
    slash -->|リンク| destination[リンク先を選ぶ]
    destination -->|選択・閉じる| page
    page -->|資料へのリンク| page
    text -->|資料の名前を右クリック| page
    materials -->|フォルダの「一覧表で見る」| table[フォルダの一覧表]
    table -->|行を選ぶ| page
    materials -->|削除| deleted
    text <-->|帯の付箋| notes[付箋の一覧]
    text <-->|右上のボタン| right[右のサイドバー]
  end
  subgraph settings[設定]
    account[アカウント] ~~~ plugins[プラグイン] ~~~ display[表示] ~~~ shortcuts[ショートカット]
  end
  works -->|作品・続きから| text
  text -->|本棚| works
  shelf & desk <-->|設定| settings
```

| 操作 | キー（初めの割り当て） |
|---|---|
| 本棚へ | Ctrl + O |
| 設定の開け閉め | Ctrl + , |
| 左／右のサイドバー | Ctrl + B ／ Ctrl + Shift + B |
| 縦書きと横書き、左右に分割 | Ctrl + E、Ctrl + `\` |

承認や確認の窓が開いている間は、このキーは効かない。

### 本棚

| 写真 | 画面と、そこからの行き先 |
|---|---|
| <img src="screens/shelf-empty.png" width="420" alt="空の本棚"> | **空の本棚**（`shelf-empty`）<br>コード：`library.rs`<br><br>「新しい作品を書く」で、作品を作って執筆面へ。 |
| <img src="screens/shelf-works.png" width="420" alt="作品の並び"> | **作品の並び**（`shelf-works`）<br>コード：`library.rs`<br><br>作品か「続きから」を押すと執筆面へ。左で、すべて・執筆中・完結に絞る。 |
| <img src="screens/shelf-work-menu.png" width="420" alt="作品のメニュー"> | **作品のメニュー**（`shelf-work-menu`）<br>コード：`library.rs`<br><br>題名を変更、完結にする、削除（`shelf-delete` へ）。 |
| <img src="screens/shelf-sort-menu.png" width="420" alt="並べ替え"> | **並べ替え**（`shelf-sort-menu`）<br>コード：`library.rs`<br><br>更新日時、題名、文字数。 |
| <img src="screens/shelf-list.png" width="420" alt="一覧"> | **一覧**（`shelf-list`）<br>コード：`library.rs`<br><br>フォルダの表示と切り替える。 |
| <img src="screens/shelf-delete.png" width="420" alt="作品を消す窓"> | **作品を消す窓**（`shelf-delete`）<br>コード：`shell.rs` `delete_dialog`<br><br>作品名を入力すると、「削除する」を押せる。クラウドを使っていてオフラインなら、欄の代わりにわけを出し、押せない。すべての端末とクラウドから消え、元に戻せない。 |

### 執筆面

| 写真 | 画面と、そこからの行き先 |
|---|---|
| <img src="screens/desk-text.png" width="420" alt="横書き"> | **横書き**（`desk-text`）<br>コード：`desk.rs`、`outline.rs`、`tree.rs`、`editor.rs`<br><br>左が目次、右が本文。「目次」の右に「章を追加」「話を追加」が並ぶ。章を開くと、丸く曲がる線で章と各話がつながる。 |
| <img src="screens/desk-vertical.png" width="420" alt="縦書き"> | **縦書き**（`desk-vertical`）<br>コード：`vertical.rs`<br><br>右上のボタンか Ctrl + E で切り替える。 |
| <img src="screens/desk-chapter-menu.png" width="420" alt="章のメニュー"> | **章のメニュー**（`desk-chapter-menu`）<br>コード：`outline.rs`<br><br>話を追加、名前を変更、ロック、ピン留め、削除。 |
| <img src="screens/desk-episode-menu.png" width="420" alt="話のメニュー"> | **話のメニュー**（`desk-episode-menu`）<br>コード：`outline.rs`<br><br>分割して移動、名前を変更、ロック、ピン留め、削除。 |
| <img src="screens/desk-tab-menu.png" width="420" alt="タブのメニュー"> | **タブのメニュー**（`desk-tab-menu`）<br>コード：`desk.rs`<br><br>右に分割して移動・コピー、閉じる。 |
| <img src="screens/desk-split.png" width="420" alt="分割"> | **分割**（`desk-split`）<br>コード：`desk.rs`<br><br>左右に別の話を並べる。 |
| <img src="screens/desk-right.png" width="420" alt="右のサイドバー"> | **右のサイドバー**（`desk-right`）<br>コード：`shell.rs` `right`<br><br>いまは中身が無い。 |
| <img src="screens/desk-delete.png" width="420" alt="話を消す窓"> | **話を消す窓**（`desk-delete`）<br>コード：`shell.rs` `delete_dialog`<br><br>章・話・資料のメニューの「削除」で出る。「二度と表示しない」を選んで消すと、その端末では次から出さずに消す。設定の「表示」の「消す前に確かめる」で、また出すようにできる。 |
| <img src="screens/desk-deleted.png" width="420" alt="話を消したお知らせ"> | **話を消したお知らせ**（`desk-deleted`）<br>コード：`notices.rs` `offer_back`<br><br>章・話・資料を消すと、8秒だけ出る。「元に戻す」で戻る。バージョンには残らない。 |
| <img src="screens/desk-versions.png" width="420" alt="バージョン"> | **バージョン**（`desk-versions`）<br>コード：`versions.rs`<br><br>帯のバージョンのボタンで開け閉めする。「今のバージョンを残す」で、いまの作品を丸ごと残す。オフラインで書いている間にオンラインのほうが進んでいたら、書いた分が自動で入る。行を押すと、中の章と話と資料が並び、話か資料を選ぶと `desk-version-read` へ。 |
| <img src="screens/desk-version-read.png" width="420" alt="バージョンの中の話を読む"> | **バージョンの中の話を読む**（`desk-version-read`）<br>コード：`versions.rs` `reader`<br><br>執筆面の代わりに出る。「この話だけ戻す」で `desk-version-restore` へ。ロックした話は戻せない。 |
| <img src="screens/desk-version-menu.png" width="420" alt="バージョンのメニュー"> | **バージョンのメニュー**（`desk-version-menu`）<br>コード：`versions.rs` `menu`<br><br>「作品ごと戻す」で、`desk-version-restore` で確かめてから、あとから足した話も無くして、その時のままに戻す。ロックした話は、いまのまま残す。「削除」で `desk-version-delete` へ。 |
| <img src="screens/desk-version-restore.png" width="420" alt="バージョンに戻す窓"> | **バージョンに戻す窓**（`desk-version-restore`）<br>コード：`shell.rs` `delete_dialog`<br><br>「戻す」で、いまの中身を消して戻し、執筆面に出す。 |
| <img src="screens/desk-version-delete.png" width="420" alt="バージョンを消す窓"> | **バージョンを消す窓**（`desk-version-delete`）<br>コード：`shell.rs` `delete_dialog`<br><br>「削除する」で、そのバージョンだけが消える。 |
| <img src="screens/desk-rail.png" width="420" alt="広げた左の帯"> | **広げた左の帯**（`desk-rail`）<br>コード：`shell.rs` `rail`<br><br>帯にカーソルを乗せている間だけ出る。本棚と設定でも同じ。 |
| <img src="screens/desk-materials.png" width="420" alt="資料"> | **資料**（`desk-materials`）<br>コード：`materials.rs`、`tree.rs`<br><br>帯の資料のボタンで開け閉めする。「資料」の右に「フォルダを追加」「資料を追加」が並ぶ。フォルダを開くと、中のフォルダや資料が丸みのある線でつながる。字下げは目次と同じく1階層につき18px。行をつかんで、ほかのフォルダに入れられる。<br><br>資料を足すと、一覧で名前を付けられる（`material-blank`）。自作テンプレートがあるときだけ、先に始め方を選ぶ（`material-new`）。押した資料は、話と同じようにタブに開き、左右にも並べられる。下に並ぶテンプレートは全作品で共通。資料とテンプレートは同じ操作で編集できる。名前は一覧で変更できる。 |
| <img src="screens/desk-material-menu.png" width="420" alt="資料のメニュー"> | **資料のメニュー**（`desk-material-menu`）<br>コード：`materials.rs` `menu`<br><br>分割して移動、名前を変更、フォルダへ移動、テンプレートにする、削除。フォルダのメニューでは、分割して移動の代わりに、「一覧表で見る」（`material-table`）と、中に資料かフォルダを足すことができる。フォルダの行を執筆面へ引いても、一覧表が開く。フォルダを消すと、中にあるものもすべて消える。テンプレートのメニューは、「これで資料を作る」、名前を変更、削除。 |
| <img src="screens/material-blank.png" width="420" alt="新しい資料の名前を入力する欄"> | **初めて資料を作る**（`material-blank`）<br>コード：`materials.rs` の `add`<br><br>テンプレートがないときは「資料を追加」で直接白紙が開く。フォルダの中でも同じ。 |
| <img src="screens/material-new.png" width="420" alt="空の資料と自作テンプレート"> | **新しい資料の始め方**（`material-new`）<br>コード：`materials.rs` の `menu`<br><br>テンプレートがあるときは「空の資料」と自分で作ったテンプレートから選べる。 |
| <img src="screens/material-template.png" width="420" alt="見出しを用意したテンプレート"> | **テンプレートのタブ**（`material-template`）<br>コード：`materials.rs`・`paper.rs`<br><br>「テンプレート」の＋で白紙が開く。名前を付け、見出しや画像枠などを用意する。テンプレートから作った資料は、元のテンプレートと別々に編集できる。 |
| <img src="screens/material-page.png" width="420" alt="見出しと本文、チェックリストのある資料"> | **資料のタブ**（`material-page`）<br>コード：`editor.rs`・`paper.rs`・`page.rs`<br><br>白紙にそのまま書き始める。Markdown の記号を打つと、見出しや太字などをその場で表示する。チェックボックスは押すと切り替わる。表示の設定にかかわらず横書き。 |
| <img src="screens/material-slash.png" width="420" alt="スラッシュで開いた挿入メニュー"> | **挿入メニュー**（`material-slash`）<br>コード：`paper.rs`・egpui の `PageEditor`<br><br>「/」「／」で開く。見出し、リスト、装飾、画像は右の「›」から種類や幅を選べる。引用、表、区切り線はその場で入る。Esc で閉じるとスラッシュを文字として残す。 |
| <img src="screens/material-headings.png" width="420" alt="見出しの大きさを選ぶ"> | **種類を選ぶ**（`material-headings`）<br>コード：egpui の `PageEditor`<br><br>ポインターを置くか押すと、記号を添えた選択肢が開く。上下キーで選び、右キーで次へ、左キーで前へ、Enter で決定。狭い窓では「戻る」で前の一覧へ戻れる。 |
| <img src="screens/material-heading.png" width="420" alt="中見出しの行頭でシャープを2つ編集している様子"> | **見出しを編集する**（`material-heading`）<br>コード：egpui の `PageEditor`<br><br>行頭で `#`、`##`、`###` に続けて空白を打つと見出しになる。編集中の行では、行頭の `#` を直接増減して大きさを変えられる。記号と空白を消すと本文に戻る。別の行へ移ると記号は隠れる。 |
| <img src="screens/material-link.png" width="420" alt="資料の名前かアドレスでリンク先を選ぶ"> | **リンク先を選ぶ**（`material-link`）<br>コード：`paper.rs` の `link_dialog`<br><br>挿入メニューの「リンク」から、ほかの資料かウェブのアドレスを選べる。本文に `[[港町]]` と直接書いた場合は、押したときに同名の資料を探して開く。 |
| <img src="screens/material-image-sizes.png" width="420" alt="本文の幅に対する画像の割合を選ぶ"> | **画像枠の幅を選ぶ**（`material-image-sizes`）<br>コード：`images.rs`・egpui の `PageEditor`<br><br>資料でもテンプレートでも「画像」の右にある「›」から、本文の幅の25%、50%、75%、100%を選べる。テンプレートから作った資料にも空枠と幅が引き継がれる。 |
| <img src="screens/material-image.png" width="420" alt="空の画像枠と説明欄"> | **画像の挿入**（`material-image`）<br>コード：`paper.rs` の `pick_image`・`receive_image`、`images.rs`<br><br>幅を選ぶと空枠が入る。画像を入れる前でも左右のつまみやキーで幅を変えて保存できる。画像を入れても指定した幅が引き継がれる。「ここに画像を挿入」を押すか、説明欄で Alt＋Enter を押すと画像を選べる。画像を貼り付けたりドロップしたりすると、その行の空枠に入る。空枠がない行にも挿入できる。 |
| <img src="screens/picture-quote.png" width="420" alt="写真と引用符のある文、下線付きリンク"> | **写真と引用のある資料**（`picture-quote`）<br>コード：egpui の `PageEditor`・`images.rs`<br><br>画像は元の縦横比で表示する。空枠を使わずに貼り付けると、幅は本文の75%になる。「/」から引用を選ぶか、行頭に `>` または `＞` と空白を打つと、薄い縦線と引用符が付く。リンクは青みを抑えた文字と下線で示す。 |
| <img src="screens/picture-size.png" width="420" alt="画像の左右のつまみと本文幅に対する割合"> | **画像の幅を調整する**（`picture-size`）<br>コード：egpui の `PageEditor`・`images.rs`<br><br>空枠や画像にポインターを置くと、左右のつまみと現在の割合が見える。画像の右上には「画像を変更」と「切り抜き」も出る。左右どちらからでもドラッグできる。説明欄では Alt（Mac は Option）と ＋ または － で調整し、Alt＋0 で75%に戻す。20〜100%の範囲で5%ずつ変わる。 |
| <img src="screens/picture-replace.png" width="420" alt="はさみの左にある画像を変更ボタン"> | **画像を変更する**（`picture-replace`）<br>コード：egpui の `PageEditor`・`paper.rs` の `pick_image`<br><br>画像にポインターを置き、はさみの左の丸い矢印を押す。説明欄で Alt＋Shift＋Enter（Mac は Option＋Shift＋Enter）を押しても選べる。幅と説明はそのままで、新しい画像の全体が入る。選択をやめると元の画像が残る。差し替えを取り消すと、切り抜き範囲も元に戻る。 |
| <img src="screens/picture-resized.png" width="420" alt="同じ写真を本文の半分の幅で表示"> | **幅を変えた画像**（`picture-resized`）<br>コード：`images.rs`<br><br>元の画像はそのまま残り、幅の割合は貼った場所ごとに保存する。本文の幅が変わると、画像も同じ割合で大きさが変わる。極端に縦長の画像は本文幅の3倍の高さまでに収める。 |
| <img src="screens/picture-crop.png" width="420" alt="正方形の枠を灯台に合わせる"> | **切り抜き**（`picture-crop`）<br>コード：egpui の `PageEditor`・`images.rs`<br><br>画像の右上のはさみで開く。比率は自由、1:1、4:3、16:9から選べる。四隅を引くと大きさが変わり、枠の中を引くと位置が変わる。「確定」で反映し、「キャンセル」か Esc で変更を破棄する。 |
| <img src="screens/picture-cropped.png" width="420" alt="灯台を中心に正方形に切り抜いた写真"> | **切り抜いた画像**（`picture-cropped`）<br>コード：`images.rs`<br><br>本文には選んだ範囲だけを表示する。表示範囲は貼った場所ごとに保存する。もう一度はさみを押して「元に戻す」→「確定」で元画像の全体に戻る。 |
| <img src="screens/picture-preview.png" width="420" alt="写真を拡大して表示"> | **画像の拡大表示**（`picture-preview`）<br>コード：egpui の `PageEditor`・`images.rs`<br><br>画像を押すか、説明欄で Alt（Mac は Option）と Enter を押すと、切り抜いた後でも元画像の全体が見える。画像・背景・右上の×を押すか、Esc で閉じる。 |
| <img src="screens/material-cells.png" width="420" alt="資料の本文中で表を編集する"> | **資料に入れた表**（`material-cells`）<br>コード：egpui の `PageEditor`<br><br>「表」で3行3列の表が入る。Tab で隣のマスに移動する。左のつまみを押すと行や列を増減できる。 |
| <img src="screens/material-mention.png" width="420" alt="本文から資料を開く"> | **本文から資料を開く**（`material-mention`）<br>コード：`editor.rs` `mentioned`<br><br>本文の中の、資料と同じ名前を右クリックすると、その資料を開ける。本文は変わらない。 |
| <img src="screens/material-table.png" width="420" alt="フォルダの一覧表"> | **フォルダの一覧表**（`material-table`）<br>コード：`table.rs`<br><br>フォルダの中の資料を、その中のフォルダの分も1つの表に並べる。資料名を表示し、保存済みの項目があれば列に加える。見出しを押すと並べ替え、行を押すとその資料が開く。見せるだけで、表の中では書き換えられない。 |
| <img src="screens/desk-sticky.png" width="420" alt="付箋"> | **付箋**（`desk-sticky`）<br>コード：`plugins/sticky-notes`<br><br>プラグインをオンにすると、右端の束から引き出せる。 |
| <img src="screens/desk-sticky-list.png" width="420" alt="付箋の一覧"> | **付箋の一覧**（`desk-sticky-list`）<br>コード：`plugins/sticky-notes`<br><br>帯の付箋のボタンで開く。 |
| <img src="screens/desk-sticky-removed.png" width="420" alt="付箋を消したお知らせ"> | **付箋を消したお知らせ**（`desk-sticky-removed`）<br>コード：`notices.rs` `offer_back`<br><br>付箋の×で消すと、8秒だけ出る。「元に戻す」で、消す前の場所に戻る。 |
| <img src="screens/desk-sticky-restore.png" width="420" alt="消した付箋の一覧"> | **消した付箋の一覧**（`desk-sticky-restore`）<br>コード：`plugins/sticky-notes/src/bin.rs`<br><br>帯のベルで開くお知らせの一覧の終わりに並ぶ。お知らせが消えたあとも、ここから戻せる。 |

### 設定

| 写真 | 画面と、そこからの行き先 |
|---|---|
| <img src="screens/settings-plugins.png" width="420" alt="プラグイン"> | **プラグイン**（`settings-plugins`）<br>コード：`settings/plugins.rs`<br><br>オンにすると、帯や執筆面に差し込まれる。 |
| <img src="screens/settings-display.png" width="420" alt="表示"> | **表示**（`settings-display`）<br>コード：`settings/display.rs`<br><br>明るさ、左の帯を広げるか、消す前に確かめるか、書体、文字の大きさ、行間、1行の字数、はじめの向き。 |
| <img src="screens/settings-shortcuts.png" width="420" alt="ショートカット"> | **ショートカット**（`settings-shortcuts`）<br>コード：`settings/shortcuts.rs`<br><br>キーを押して割り当てを変える。 |
| <img src="screens/account-top.png" width="420" alt="アカウント（上）"> | **アカウント（上）**（`account-top`）<br>コード：`settings/account.rs`<br><br>同期の様子、容量、ログイン中の端末、復元コード。クラウドを使わない設定では、説明の文だけになる（`narrow-settings`）。 |
| <img src="screens/account-bottom.png" width="420" alt="アカウント（下）"> | **アカウント（下）**（`account-bottom`）<br>コード：`settings/account.rs`<br><br>ログアウトと削除。つながっていない間は、ボタンを押せない。 |

### アカウントの窓

`settings/account.rs` の `Ask` が1つの窓にあたる。

```mermaid
flowchart LR
  account[アカウント] -->|外す| remove[端末を外しますか] -->|外す| prove[メールの番号で確かめます] -->|番号が合う| account
  account -->|確かめる| check[控えを確かめる] -->|正しい| checked[控えは正しいです] --> account
  account -->|作り直す| proveRenew[メールの番号で確かめます] -->|番号が合う| renew[作り直す] -->|3語を確かめる| renewing[替えています] -->|サーバーの返事| renewed[替えました] --> account
  account -->|ログアウト（ほかの端末がある）| signout[ログアウトしますか]
  account -->|ログアウト（この端末だけ）| signwords
  signout -->|復元コードで確かめる| signwords[24語を入力]
  signout -->|ほかの端末で読めた| login([ログイン])
  signwords --> login
  account -->|端末の登録が無いときのログアウト| giveup[鍵を消してログアウト] --> login
  account -->|削除| delete[アカウントを削除しますか] -->|すべて削除する| proveDelete[メールの番号で確かめます] -->|番号が合う| deleting[削除しています]
  deleting -->|削除できた・確かめられない・外されていた| login
  deleting -->|届いていなかった| undone[削除されていません] -->|もう一度削除する| deleting
  deleting & undone -->|作品に戻る| account
```

どの窓も、「やめる」か Esc か、窓の外を押すと閉じる。新しい24語を控えたあとの、番号で確かめる窓は、どれで閉じても24語の窓に戻る。番号で確かめてから10分の間は、番号の窓を出さずに次へ進む。

| 写真 | 画面と、そこからの行き先 |
|---|---|
| <img src="screens/account-remove.png" width="420" alt="端末を外しますか"> | **端末を外しますか**（`account-remove`）<br>コード：`Ask::RemoveDevice`<br><br>「外す」で `account-prove` へ。外された端末は `login-removed` になる。前の Fuminel で作った復元コードのままなら、「外す」の代わりに、先に作り直すように伝える。 |
| <img src="screens/account-prove.png" width="420" alt="メールの番号で確かめます"> | **メールの番号で確かめます**（`account-prove`）<br>コード：`settings/prove.rs`<br><br>ほかの端末を外す、復元コードを作り直す、アカウントを削除する前に出る。右のボタンの名前は、確かめたあとにすること。番号が違えば、同じ窓でわけを出す。 |
| <img src="screens/account-check.png" width="420" alt="控えを確かめる"> | **控えを確かめる**（`account-check`）<br>コード：`Ask::CheckWords`<br><br>正しければ `account-checked` へ。違えば同じ窓でわけを出す。 |
| <img src="screens/account-checked.png" width="420" alt="控えは正しいです"> | **控えは正しいです**（`account-checked`）<br>コード：`settings/account.rs`<br><br>「閉じる」で設定へ。 |
| <img src="screens/account-renew.png" width="420" alt="復元コードを作り直す"> | **復元コードを作り直す**（`account-renew`）<br>コード：`Ask::RenewWords`<br><br>控えて3語を確かめると替わる。ほかの端末には、作り直されたお知らせが出る。 |
| <img src="screens/account-sign-out.png" width="420" alt="ログアウトしますか"> | **ログアウトしますか**（`account-sign-out`）<br>コード：`Ask::SignOut`<br><br>「ほかの端末で読めたので、ログアウト」で `login-remains` へ。「復元コードで確かめる」で次の窓へ。 |
| <img src="screens/account-sign-out-words.png" width="420" alt="復元コードで確かめてログアウト"> | **復元コードで確かめてログアウト**（`account-sign-out-words`）<br>コード：`Ask::SignOutWords`<br><br>24語が正しければログアウトする。 |
| <img src="screens/account-delete.png" width="420" alt="アカウントを削除しますか"> | **アカウントを削除しますか**（`account-delete`）<br>コード：`Ask::Delete`<br><br>「すべて削除する」で `account-prove` へ、番号が合うと「アカウントを削除しています」へ。サーバーの返事が届いてから、ログインの画面へ。 |

## お知らせと、そこから開く窓

本棚・執筆面・設定のどこでも、左下の、帯のベルの隣に浮かぶ（`crates/app/src/notices.rs`）。面の配置は動かさない。急ぐものから3つまで並べる。本棚や設定を出している間は、最後に開いていた作品のお知らせも出る。「バージョンを見る」は、その作品に戻ってから開く。

出たお知らせは、閉じたものも済んだものも、帯のベルから開く一覧（`notice-list`）で見られる。まだわけが続いている間は、ベルに丸が付く（保存や同期ができないときは赤、ほかは青）。一覧は、端末とアカウントごとに新しい50件まで残る。

```mermaid
sequenceDiagram
  participant N as 新しい端末
  participant O as ログイン済みの端末
  participant P as ログイン済みのスマホ
  alt 番号
    N->>O: 番号で承認（login-asking）
    O->>O: お知らせの「確かめる」（notice-ask）
    O-->>N: 番号が出る（login-number）
    O->>O: 番号を入力（notice-approve-code）
    O-->>N: 承認
  else QR
    N->>P: QR を読む（login-qr）
    P->>P: 「承認する」（notice-approve-qr）
    P-->>N: 承認
  else 復元コード
    N->>N: 24語を入力（login-recovery）
    N-->>O: 加わったお知らせ（notice-joined）
  end
```

| 写真 | 画面と、そこからの行き先 |
|---|---|
| <img src="screens/notice-ask.png" width="420" alt="ログインの頼み"> | **ログインの頼み**（`notice-ask`）<br>コード：`notices.rs` `cloud_alerts`<br><br>「確かめる」で承認の窓へ。 |
| <img src="screens/notice-approve-code.png" width="420" alt="番号で承認する窓"> | **番号で承認する窓**（`notice-approve-code`）<br>コード：`notices.rs` `approval` `Stage::Enter`<br><br>6桁を入力して「承認する」か Enter を押す。正しい番号で `notice-approved`、「承認しない」で断る。 |
| <img src="screens/notice-approve-wrong.png" width="420" alt="番号が違う"> | **番号が違う**（`notice-approve-wrong`）<br>コード：`Stage::Enter`<br><br>残りの回数が出る。無くなると `notice-approve-failed`。 |
| <img src="screens/notice-approve-scan.png" width="420" alt="QR を待っている頼みの窓"> | **QR を待っている頼みの窓**（`notice-approve-scan`）<br>コード：`Stage::Scan`<br><br>新しい端末が QR を選んでいるとき。スマホで読むように案内する。 |
| <img src="screens/notice-approve-qr.png" width="420" alt="QR を読んだ端末の窓"> | **QR を読んだ端末の窓**（`notice-approve-qr`）<br>コード：`Stage::Confirm`<br><br>「承認する」で `notice-approved`。 |
| <img src="screens/notice-approved.png" width="420" alt="承認しました"> | **承認しました**（`notice-approved`）<br>コード：`Stage::Approved`<br><br>新しい端末は本棚へ進む。 |
| <img src="screens/notice-approve-failed.png" width="420" alt="承認できませんでした"> | **承認できませんでした**（`notice-approve-failed`）<br>コード：`Stage::Failed`<br><br>新しい端末がやめた、切れた、番号を間違えすぎた。 |
| <img src="screens/notice-joined.png" width="420" alt="知らない端末が加わった"> | **知らない端末が加わった**（`notice-joined`）<br>コード：`notices.rs` `cloud_alerts`<br><br>「自分の端末です」で済み、一覧に残る。 |
| <img src="screens/notice-aside.png" width="420" alt="オンラインのほうが進んでいた"> | **オンラインのほうが進んでいた**（`notice-aside`）<br>コード：`notices.rs` `set_aside`<br><br>オフラインで書いている間に、ほかの端末が同じ作品を書き進めていて、つながったときに出る。執筆面はオンラインの中身になる。「バージョンを見る」で `notice-versions` へ。 |
| <img src="screens/notice-versions.png" width="420" alt="オフラインで書いた分のバージョン"> | **オフラインで書いた分のバージョン**（`notice-versions`）<br>コード：`versions.rs`<br><br>オフラインで書いた作品が、丸ごと1つ残る。自動のものは、新しい20個まで残す。 |
| <img src="screens/notice-list.png" width="420" alt="お知らせの一覧"> | **お知らせの一覧**（`notice-list`）<br>コード：`notices.rs` `panel`<br><br>帯のベルで開け閉めする。上が、まだわけが続いているもの。ボタンは札と同じ。下が、済んだもの。一覧で見たお知らせは、札では出し直さない。 |
| <img src="screens/notice-offline.png" width="420" alt="つながっていない"> | **つながっていない**（`notice-offline`）<br>コード：`status.rs`、`notices.rs` `gather`<br><br>お知らせが出て、右下の状態が「オフライン」になる。書いたものは端末に残り、つながると送る。その間にほかの端末が書き進めていたら、`notice-aside` へ。 |

右下の状態は、保存中、同期中、保存済み、オフライン、同期できません、保存できません。

## 狭い画面（幅640px 未満）

サイドバーは、執筆面や本棚と並べずに、代わりに出る。右下の状態は出ない。設定の分類は、上に並ぶ。

| 写真 | 画面と、そこからの行き先 |
|---|---|
| <img src="screens/narrow-shelf-empty.png" width="200" alt="空の本棚"> | **空の本棚**（`narrow-shelf-empty`）<br>コード：`library.rs`<br><br>「新しい作品を書く」で執筆面へ。 |
| <img src="screens/narrow-shelf.png" width="200" alt="本棚"> | **本棚**（`narrow-shelf`）<br>コード：`library.rs`<br><br>左上のボタンで `narrow-shelf-side` へ。 |
| <img src="screens/narrow-shelf-side.png" width="200" alt="本棚の側"> | **本棚の側**（`narrow-shelf-side`）<br>コード：`shell.rs` `toggle_side`<br><br>左上のボタンで本棚へ戻る。 |
| <img src="screens/narrow-desk.png" width="200" alt="執筆面"> | **執筆面**（`narrow-desk`）<br>コード：`desk.rs`<br><br>帯の「執筆」か左上のボタンで、目次へ。 |
| <img src="screens/narrow-desk-side.png" width="200" alt="目次"> | **目次**（`narrow-desk-side`）<br>コード：`shell.rs` `show_sidebar`<br><br>話を選ぶか、左上のボタンで本文へ。 |
| <img src="screens/narrow-settings.png" width="200" alt="設定"> | **設定**（`narrow-settings`）<br>コード：`settings.rs`<br><br>写真は、クラウドを使わない設定のアカウント。 |

## 写真の無い状態

起こすのが難しく、写真を撮っていないもの。文と出る条件は、コードが正本。

| 状態 | 出る条件 | 出方と行き先 | コード |
|---|---|---|---|
| 切り替えられなかった | 鍵を消せない、前のアカウントの作品を消せない、始め直せない | 全面にわけと「開き直す」 | `root.rs` `Page::Failed` |
| アカウントを削除しています | 削除を頼んで、サーバーの返事を待っている | 作品の代わりに、わけだけを出す。返事が届くとログインの画面へ | `root.rs` `deletion` |
| アカウントを削除できたか、まだ分かりません | 返事が届く前に切れた | 同じ画面。つながると確かめる。「作品に戻る」で、頼んだことを取りやめる | `root.rs` `deletion` |
| アカウントは、削除されていません | つなぎ直すと、アカウントが残っていた | 同じ画面。「作品に戻る」「もう一度削除する」 | `root.rs` `deletion` |
| ログインが切れました | ログインの印が効かなくなった | お知らせの「ログイン」で `login-again` へ | `cloud.rs` `Halt::Login` |
| Fuminel が新しくなりました | サーバーと画面の版が違う | お知らせ。画面を読み直す | `cloud.rs` `Halt::Outdated` |
| この端末の登録がありません | サーバーが端末を知らない | お知らせ。設定のログアウトは「鍵を消してログアウト」になる | `cloud.rs` `Halt::Unknown` |
| クラウドの容量がいっぱい | 上限に達した | お知らせ。端末には残る | `notices.rs` `full` |
| 同期できない作品がある | 封が開かない、新しい版で書かれている、ほかの端末で消されている、一度に送る文が大きすぎる | お知らせに、わけ | `notices.rs` `trouble` |
| 作品が、ほかの端末で削除された | 開いている作品か、送っていない文のある作品が消された | お知らせ。送っていない文があれば、「書き出す」で作品の文を保存できる。×で閉じるまで端末に残し、開き直してもまた出す | `notices.rs` `gather` |
| 読んだ QR はもう使えない | QR を読むのが遅かった | お知らせ | `notices.rs` `late` |
| 復元コードが作り直された | ほかの端末で作り直した | お知らせの「自分でした」で済む | `notices.rs` `replaced` |
| ロックされた | ほかの端末で、開いている話をロックした | お知らせ | `notices.rs` `locked` |
| 本棚か作品を開けなかった | 端末に残したものを読めない | お知らせに、わけ。作品は、もう一度押すと読み直す | `library.rs` `trouble`、`notices.rs` `gather` |
| この端末に保存できない | 端末の空きが無い、書きかけを控えられない、新しい Fuminel が残したものを読めないなど | お知らせと、右下の「保存できません」。閉じる前に確かめる | `notices.rs` `failed` |
| 前の登録が残っている | 承認する端末に、同じ端末の登録がある | 承認の窓が「承認できませんでした」になる | `notices.rs` `Stage::Taken` |
| 復元コードを替えています・替えました | 作り直しの返事を待っている・届いた | 作り直す窓の続き。「もう一度試す」 | `settings/account.rs` |
