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
    materials -->|資料かテンプレートを開く| page[資料のページ]
    materials -->|資料を追加| start[新しい資料の始め方]
    materials -->|テンプレートの＋| createTemplate[テンプレートの作り方]
    createTemplate -->|空か基本の配置を選ぶ| page
    start -->|空の資料| page
    start -->|基本または自作のテンプレート| formPage[テンプレートから作った資料]
    formPage -->|区切り線の下に書く| notesArea[自由記入]
    notesArea -->|＋、/、／| addpart
    formPage -->|記入・配置を変える| page
    page -->|画像を挿入| imagepart
    page -->|プレビュー| profile[画像と項目を並べた資料]
    profile -->|編集| page
    page -->|MD| markdown[項目と本文の記法]
    markdown -->|編集| page
    profile <-->|MD・プレビュー| markdown
    page -->|白紙の右上か項目の下の「＋ 項目」| fields[項目名と入力欄]
    moreparts -->|項目| fields
    fields -->|つまみを押す| fieldWidth[項目の幅]
    fieldWidth -->|幅を選ぶ| fields
    fields -->|右端で幅を変える・つまみで並べ替える| fields
    fields -->|下の本文に書く| page
    text -->|資料の名前を右クリック| page
    materials -->|フォルダの「一覧表で見る」| table[フォルダの一覧表]
    table -->|行を選ぶ| page
    page -->|行の左の＋、/、／| addpart[ブロックを追加]
    addpart -->|もっと見る| moreparts[すべての追加項目]
    addpart -->|スラッシュに続けて入力して全項目から絞り込む| addpart
    moreparts -->|表・引用など| page
    addpart -->|見出し・箇条書き| page
    page -->|文章か見出しの字を選ぶ| selectedrow[選択した行の帯]
    selectedrow -->|帯の右端の見出し| textstyle[見出しの大きさ]
    textstyle -->|大・中・小・文章を選ぶ| page
    addpart -->|画像| imagepart[空の画像枠]
    imagepart -->|ここに画像を挿入| chooseimage[画像ファイルを選ぶ]
    chooseimage -->|キャンセル| imagepart
    chooseimage -->|画像を選ぶ| page
    page -->|行のつまみをドラッグ| dragging[移動先を示す線]
    dragging -->|横線で離す| page
    dragging -->|縦線で離す| parts[左右に並べた列]
    moreparts -->|右に列を追加| parts
    parts -->|列の境界をドラッグ| partwidth[列幅の調整]
    partwidth -->|離す| parts
    parts -->|＋、/、／| addpart
    moreparts -->|段組みの下に追加| page
    page -->|行のつまみを押す| partmenu[ブロックのメニュー]
    parts -->|行のつまみを押す| partmenu
    partmenu -->|縦に並べる| page
    page -->|選んだ字の帯のリンク| link[リンク先を選ぶ窓]
    page -->|リンク| page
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
| <img src="screens/desk-materials.png" width="420" alt="資料"> | **資料**（`desk-materials`）<br>コード：`materials.rs`、`tree.rs`<br><br>帯の資料のボタンで開け閉めする。「資料」の右に「フォルダを追加」「資料を追加」が並ぶ。フォルダを開くと、中のフォルダや資料が丸みのある線でつながる。字下げは目次と同じく1階層につき18px。行をつかんで、ほかのフォルダに入れられる。<br><br>資料を足すときは、始め方を選んでから名前を付ける（`material-new`）。押した資料は、話と同じようにタブに開き、左右にも並べられる。下に並ぶテンプレートは全作品で共通。資料と同じ画面で直せる。直しても、作った資料は変わらない。 |
| <img src="screens/desk-material-menu.png" width="420" alt="資料のメニュー"> | **資料のメニュー**（`desk-material-menu`）<br>コード：`materials.rs` `menu`<br><br>分割して移動、名前を変更、フォルダへ移動、テンプレートにする、削除。フォルダのメニューでは、分割して移動の代わりに、「一覧表で見る」（`material-table`）と、中に資料かフォルダを足すことができる。フォルダの行を執筆面へ引いても、一覧表が開く。フォルダを消すと、中にあるものもすべて消える。テンプレートのメニューは、「これで資料を作る」、名前を変更、削除。 |
| <img src="screens/starter-new.png" width="420" alt="空の資料と基本のテンプレート"> | **初めて資料を作る**（`starter-new`）<br>コード：`materials.rs` の `menu`<br><br>「空の資料」なら白紙から書ける。「登場人物」「場所」には、画像と短い項目、説明用の見出しが用意されている。 |
| <img src="screens/material-new.png" width="420" alt="自作のテンプレートもある場合の選択肢"> | **新しい資料の始め方**（`material-new`）<br>コード：`materials.rs` の `menu`<br><br>「資料を追加」を押すと、空の資料、自分で作ったテンプレート、基本のテンプレートから選べる。フォルダのメニューからも選べる。 |
| <img src="screens/starter-template.png" width="420" alt="テンプレートを空から作るか、基本の配置を使うか選ぶ"> | **テンプレートの作り方**（`starter-template`）<br>コード：`materials.rs` の `menu`<br><br>「テンプレート」の＋から白紙か基本の配置を選ぶ。目的に合わせて見出し、項目、案内の文、列幅を変える。ここに書いた内容は、このテンプレートで新しく作る資料に写る。 |
| <img src="screens/starter-page.png" width="420" alt="画像枠、項目、説明と自由記入が並んだ資料"> | **テンプレートから作った資料**（`starter-page`）<br>コード：`materials/starter.rs`・`page.rs`・`paper.rs`<br><br>項目や配置は、写したあとも自由に直せる。項目は名前が上、入力欄が下。項目や案内のある文章では Tab で次の欄、Shift+Tab で前の欄に移れる。広い画面では画像の横にも項目が並び、狭い画面では2列、1列に折り返す。 |
| <img src="screens/starter-width.png" width="420" alt="項目の幅を選ぶメニュー"> | **項目の追加と幅の変更**（`starter-width`）<br>コード：egpui の `PageEditor`、`page.rs`<br><br>白紙では右上、項目があるときはその下の「＋ 項目」を押す。項目名を入力し、Enter で中身に移る。項目名の右のつまみをドラッグすると並べ替え、押すと幅を4分の1、半分、4分の3、全幅から選べる。4列で表示しているときは入力欄の右端をドラッグしても幅を変えられる。 |
| <img src="screens/starter-notes.png" width="420" alt="自由記入に文章と箇条書きを追加した例"> | **自由記入**（`starter-notes`）<br>コード：`page.rs`・egpui の `PageEditor`<br><br>中身のあるテンプレートを写すと、最後に区切り線と「自由記入」が付く。ここでも「＋」と「/」を使える。この資料から「テンプレートにする」を選ぶと、自動で付いた自由記入の見出しより下は写さず、上に書いた内容と配置を写す。 |
| <img src="screens/material-page.png" width="420" alt="資料のページ"> | **資料のページ**（`material-page`）<br>コード：`paper.rs`<br><br>そのまま書き始め、Enter で次の行へ進める。本文で書いている行やポインターを置いた行の左に「＋」とつまみが出る。「/」や行頭の `# ` でも種類を選べる。字を選ぶと太字・取り消し線・色・リンクの帯が出る。文章と見出しの間で行の種類も変えられる。テンプレートも同じ操作。いつも横書きで、設定の「表示」には関わらない。 |
| <img src="screens/profile-edit.png" width="420" alt="場所の資料に岬の絵を入れた編集画面"> | **画像と項目の編集**（`profile-edit`）<br>コード：`paper.rs`・`materials/starter.rs`<br><br>「登場人物」「場所」は最初から画像枠がある。白紙や項目の中で「画像を挿入」を押すと小さい枠が加わる。本文で押すと挿絵用の枠がその行か行の下に入る。どちらも枠を押して画像を選ぶ。 |
| <img src="screens/profile-preview.png" width="420" alt="左に岬の絵、右に場所の項目、下に本文"> | **画像と項目を並べた資料**（`profile-preview`）<br>コード：`paper.rs`・`page/preview.rs`<br><br>「プレビュー」は読み取り専用。先頭に連続する項目と画像枠をまとめ、画像の隣に資料名と記入済みの項目を並べる。本文の挿絵はその位置に残る。空の枠と入力の案内は隠れる。「編集」に戻れば元の配置で続きを書ける。 |
| <img src="screens/profile-small.png" width="220" alt="狭い画面で画像の下に並ぶ項目"> | **狭い画面のプレビュー**（`profile-small`）<br>コード：`page/preview.rs`・egpui の `PageEditor`<br><br>画像の下に資料名と項目が続く。表示を切り替えても、保存されている配置は変わらない。 |
| <img src="screens/profile-md.png" width="420" alt="先頭の項目を YAML で、本文を Markdown で表示"> | **項目と本文の記法**（`profile-md`）<br>コード：`page/preview.rs`<br><br>「MD」で、先頭の項目を YAML、本文を Markdown 風の文として確認できる。同名の項目には連番を付ける。画像は資料内の番号で示す。表示用の写しなので、元の文書を変更せず、画像ファイルも書き出さない。 |
| <img src="screens/heading-select.png" width="420" alt="文章の一部を選ぶと帯の右端に見出しが出る"> | **選択した行の帯**（`heading-select`）<br>コード：egpui の `PageEditor`<br><br>文章か見出しの1行の中で文字を選ぶ。帯の右端を押すと、選んだ文字を含む行の種類を変えられる。 |
| <img src="screens/heading-size.png" width="420" alt="文章と大中小の見出しを選べるメニュー"> | **見出しの大きさ**（`heading-size`）<br>コード：egpui の `PageEditor`<br><br>文章を書いたあとでも、行をそのまま見出しにできる。大・中・小から大きさを選び、「文章」で普通の行に戻す。いまの種類には右端にチェックが付く。 |
| <img src="screens/parts-add.png" width="420" alt="行の左の＋で開いた追加メニュー"> | **ブロックを追加**（`parts-add`）<br>コード：egpui の `PageEditor`<br><br>空のページには「ここに書く」と出て、そのまま書き始められる。行の左の「＋」でも「/」「／」でも、最初は見出し・画像・箇条書きの3つが並ぶ。見出しは大で始まり、あとから大きさを変えられる。空行ではその場に、書いてある行では下に追加する。 |
| <img src="screens/parts-more.png" width="420" alt="もっと見るで広げた追加メニュー"> | **すべての追加項目**（`parts-more`）<br>コード：egpui の `PageEditor`<br><br>「もっと見る」で、最初の3つの下に、項目・右に列を追加・番号つき・チェック・引用・区切り線・表が並ぶ。列の中では「右に列を追加」が「段組みの下に追加」に替わる。次に開くときは最初の3つに戻る。 |
| <img src="screens/parts-image.png" width="420" alt="テンプレートに並べた空の画像枠"> | **空の画像枠**（`parts-image`）<br>コード：`paper.rs` `pick_image`、egpui の `PageEditor`<br><br>テンプレートに枠と説明を置くと、それを写して資料を作れる。「ここに画像を挿入」を押すか、説明の欄で Ctrl＋Enter（Mac は ⌘＋Enter）を押して画像を選ぶ。キャンセルや挿入の取り消しで説明と枠が残る。 |
| <img src="screens/parts-drag.png" width="420" alt="画像の右半分が薄い青で示される"> | **移動先を示す線**（`parts-drag`）<br>コード：egpui の `PageEditor`<br><br>行の左のつまみをドラッグする。上下の横線で離すと行を移動し、別の行の左右の端に寄せると、置き先の半分が薄く色づく。そこで離すと2列になる。 |
| <img src="screens/parts-page.png" width="420" alt="左に立ち絵、右に人物の情報、その下に見出しと本文"> | **左右に並べた列**（`parts-page`）<br>コード：egpui の `PageEditor`、`page.rs`<br><br>列の中でも「＋」や Enter で行を追加できる。「＋」の「段組みの下に追加」で左右の列の下に続けて書く。狭い画面では左列、右列の順に縦に表示する。 |
| <img src="screens/parts-width.png" width="420" alt="列の境界を左へ動かしたところ"> | **列幅の調整**（`parts-width`）<br>コード：egpui の `PageEditor`<br><br>左右の列の境界をドラッグして幅を調整する。離したときに保存し、一度の取り消しで元の幅に戻る。 |
| <img src="screens/parts-menu.png" width="420" alt="列の中のブロックのメニュー"> | **ブロックのメニュー**（`parts-menu`）<br>コード：egpui の `PageEditor`<br><br>つまみを押すと、種類の変更、移動、複製、削除などを選べる。「縦に並べる」で左右の列を解除して、すべての行を残す。 |
| <img src="screens/material-slash.png" width="420" alt="スラッシュで開いた追加メニュー"> | **スラッシュで絞り込む**（`material-slash`）<br>コード：egpui の `PageEditor`<br><br>「/」か「／」の後に名前や読みを入力すると、全項目から候補を絞れる。「/表」なら「もっと見る」を開かずに表を選べる。上下キーで移動し、Enter で選ぶ。 |
| <img src="screens/material-link.png" width="420" alt="リンク先を選ぶ窓"> | **リンク先を選ぶ窓**（`material-link`）<br>コード：`paper.rs` `link_dialog`<br><br>資料を選ぶか、`https://` で始まるアドレスを入れる。資料へのリンクは同じ面に、アドレスはブラウザの新しいタブに開く。 |
| <img src="screens/material-mention.png" width="420" alt="本文から資料を開く"> | **本文から資料を開く**（`material-mention`）<br>コード：`editor.rs` `mentioned`<br><br>本文の中の、資料と同じ名前を右クリックすると、その資料を開ける。本文は変わらない。 |
| <img src="screens/material-table.png" width="420" alt="フォルダの一覧表"> | **フォルダの一覧表**（`material-table`）<br>コード：`table.rs`<br><br>フォルダの中の資料を、その中のフォルダの分も1つの表に並べる。列は、資料に入れた「項目」から自動でできる。見出しを押すと並べ替え、行を押すとその資料が開く。見せるだけで、表の中では書き換えられない。資料を直すと、すぐに変わる。 |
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
| 資料に画像を足せない | 画像でないファイル、縮めても 8 MB を超える、クラウドの容量がいっぱい、端末に残せないなど | お知らせに、わけ。もう一度画像を足すと消える | `paper.rs` `pick_image`、`notices.rs` `gather` |
| 前の登録が残っている | 承認する端末に、同じ端末の登録がある | 承認の窓が「承認できませんでした」になる | `notices.rs` `Stage::Taken` |
| 復元コードを替えています・替えました | 作り直しの返事を待っている・届いた | 作り直す窓の続き。「もう一度試す」 | `settings/account.rs` |
