# UI 部品の台帳

画面のどこが fuminel-egpui の部品を使っているかの一覧。UI を足す・変える・消すときに、同じ変更の中で該当する行を直す。

## 状態

| 状態 | 意味 |
|---|---|
| 対応済み | egpui の部品を使っている |
| 仮実装 | このリポジトリに手書きしていて、egpui の部品に置き換える予定。使う部品がまだ無ければ「未作成」と書く |
| 対象外 | egpui に移さない。理由を書く |

## 画面の枠（`crates/app`）

| 場所 | コード | 状態 | egpui の部品・理由 |
|---|---|---|---|
| 左の帯のボタンと、その名前（帯を広げている間は横に、ほかは吹き出しで出す） | `shell.rs` `rail`・`rail_button` | 対応済み | `IconButton` |
| 字を打つ所の、右クリックのメニュー（切り取り・コピー・貼り付け・すべて選択） | `lib.rs` `open`（項目の名前）、`editor.rs` `render`、`vertical.rs` `render_menu` | 対応済み | 入力欄は `InputFrame::input_frame` を付けた枠、横書きの本文は `TextInput::open_menu`、縦書きは `text_menu` |
| 右のサイドバーを開く・閉じるボタン | `shell.rs` `right`、`desk.rs` `tabs` | 対応済み | `IconButton` |
| 右のサイドバーの空のときの文 | `shell.rs` `right` | 対応済み | `PanelNote` |
| サイドバーの幅を変える境目 | `shell.rs` `handles` | 対応済み | `ResizeHandle` |
| 保存状態の札と、鼓動する丸 | `status.rs` `badge` | 対応済み | `Badge`・`StatusDot` |
| 左下に浮かべるお知らせの札（承認の頼み、オフライン、オンラインのほうが進んでいた、作品が消された、ロック、ログイン切れ、容量、画像を追加できない理由、知らない端末、話や付箋を消した直後の「元に戻す」など） | `notices.rs` `floating` | 対応済み | `Alert`・`Button` |
| 帯のベルに重ねる丸 | `notices.rs` `dot` | 対応済み | `StatusDot` |
| お知らせの一覧の見出し、ボタン、空のときの文 | `notices.rs` `panel` | 対応済み | `PanelHeading`・`Button`・`PanelNote` |
| お知らせの一覧の、1件ずつの並べ方 | `notices.rs` `panel` | 対象外 | このアプリだけの配置。`NotificationStack` と `NotificationBell` は、件ごとのボタンを置けない |
| 新しい端末を承認する窓 | `notices.rs` `approval`・`dialog` | 対応済み | `Dialog`・`OTPInput`・`Loader`・`Button` |
| 本棚の題の横の、Fuminel の印 | `shell.rs` `top_left`、`logo.rs` `mark` | 対象外 | このアプリだけの絵 |
| 作品・章・話・資料・バージョンを消すか、バージョンに戻すかを確かめる窓、作品名を入力する欄、「二度と表示しない」 | `shell.rs` `delete_dialog` | 対応済み | `Dialog`・`Button`・`form::Input`・`form::Checkbox` |
| 帯・サイドバー・執筆面・下のバーの配置と、本棚・設定の面の枠 | `shell.rs` `render`、`frame.rs` | 対象外 | このアプリだけの配置 |

## ログインと復元コード（`crates/app`）

| 場所 | コード | 状態 | egpui の部品・理由 |
|---|---|---|---|
| ログインの欄とボタン、待っている間の印 | `gate.rs` `body` | 対応済み | `form::Input`・`Button`・`Loader` |
| 端末に残っている作品の写しを消すボタンと、消すかを聞く画面 | `gate.rs` `body` | 対応済み | `Button`・`Alert` |
| メールの番号のカード | `gate.rs` `body` | 対応済み | `OTPCard` |
| うまくいかなかった理由と、この画面に戻ったわけ | `recovery.rs` `message`、`gate.rs` `card` | 対応済み | `Alert`。`form::FormMessage` は長い文を折り返せない |
| ログインを切り替えられなかったわけと、開き直すボタン | `root.rs` `render` | 対応済み | `Alert`・`Button` |
| アカウントの削除を待っている間と、届かなかったときの画面 | `root.rs` `deletion` | 対応済み | `Button` |
| 承認してもらう QR | `qr.rs` | 仮実装 | 未作成 |
| 24語の注意の文、印刷・ダウンロード・コピー、確かめる欄、入力する欄 | `recovery.rs` `NewWords`・`OldWords` | 対応済み | `Alert`・`form::Input`・`form::Textarea`・`Button` |
| 「Fuminelの暗号化技術」の印と文 | `recovery.rs` `NewWords` | 仮実装 | 行き先のページができたら、リンクの部品にする |
| 札の中の、Fuminel の印 | `gate.rs` `heading`・`body`、`logo.rs` `mark` | 対象外 | このアプリだけの絵 |
| ログインの札の枠、24語の並べ方 | `gate.rs` `card`、`recovery.rs` `sheet` | 対象外 | このアプリだけの配置 |

## 設定（`crates/app/src/settings.rs` と `settings/`）

| 場所 | コード | 状態 | egpui の部品・理由 |
|---|---|---|---|
| 隣の面の検索欄と、当たりが無いときの文 | `side` | 対応済み | `SearchField`・`PanelNote` |
| 隣の面の見出しと分類の行 | `side` | 対応済み | `PanelHeading`・`ListRow` |
| 隣の面が閉じているときの、分類の切り替え | `render` | 対応済み | `chart::SegmentedControl` |
| 設定の面のスクロールバー | `render` | 対応済み | `Scrollbar` |
| プラグインの一覧とスイッチ | `plugins.rs` `plugins_page`・`plugin_card` | 対応済み | `PluginCard`・`StretchSwitch`・`Badge` |
| プラグインの絞り込みと検索欄、当たりが無いときの文 | `plugins.rs` `plugins_page` | 対応済み | `chart::SegmentedControl`・`SearchField`・`PanelNote` |
| クラウドを使わない設定のときの、アカウントの文 | `account.rs` `account_page` | 対応済み | `PanelNote` |
| アカウントの項目とボタン | `account.rs` `account_page` | 対応済み | `SettingGroup`・`SettingRow`・`Button` |
| 端末を外す・復元コード・ログアウト・削除の窓 | `account.rs` `account_dialog` | 対応済み | `Dialog`・`Button`・`form::Checkbox` |
| メールの番号で本人と確かめる窓の中身 | `prove.rs` `Prove` | 対応済み | `OTPInput`・`Button`・`Alert` |
| 明るさ・左の帯・消す前の確認・書体・はじめの向きの項目 | `display.rs` `page`・`choice` | 対応済み | `SettingGroup`・`SettingRow`・`chart::SegmentedControl`。左の帯と消す前の確認は `StretchSwitch`、書体は `form::Select` |
| 文字の大きさ・行間・最大字数の項目と、「詳細」で開くスライダーと数字の欄 | `display.rs` `Fields` | 対応済み | `SettingRow`・`chart::SegmentedControl`・`Button`・`WaveSlider`・`NumberField` |
| 本文の見え方の見本 | `display.rs` `page` | 対象外 | 本文と同じ字の大きさ・書体・行間で文を出すだけの枠 |
| ショートカットの一覧とキーを変えるボタン | `shortcuts.rs` `shortcuts_page`・`shortcut_row` | 対応済み | `SettingGroup`・`SettingRow`・`Button` |
| 分類の題と説明、配置 | `render` | 対象外 | このアプリだけの配置 |

## 本棚（`crates/app/src/library.rs`）

| 場所 | コード | 状態 | egpui の部品・理由 |
|---|---|---|---|
| 作品のフォルダ | `folder` | 対応済み | `PaperFolder`・`IconButton` |
| 一覧の作品の行 | `row` | 対応済み | `ListRow`・`PaperFolderSwatch`・`IconButton` |
| 作品のメニューと、並べ替えのメニュー | `work_menu`・`menu` | 対応済み | `PopupMenu` |
| 題名を変える欄 | `with_field` | 対応済み | `InlineField` の `floating`。中の入力は `TextInput` |
| 検索欄、表示の切り替え、並べ替えのボタン | `tools` | 対応済み | `SearchField`・`IconButton`・`Button` |
| 「続きから」の札 | `resume` | 対応済み | `ResumeCard` |
| 書いた字数の、ヒートマップとグラフ、長さの切り替え | `activity.rs` `card` | 対応済み | `ActivityHeatmap`・`BarChart`・`chart::SegmentedControl` |
| 書いた字数の札の縁と見出し | `activity.rs` `card` | 対象外 | このアプリだけの配置 |
| 先頭の「新しい作品」 | `add_tile` | 対応済み | `AddTile` |
| 作品が無いときの、名作の書き出しのフォルダ | `openings.rs` | 対応済み | `PaperFolder` |
| 作品が無いときのボタン | `empty` | 対応済み | `Button` |
| 当たりが無いときの文 | `render` | 対応済み | `PanelNote` |
| 本棚の面のスクロールバー | `render` | 対応済み | `Scrollbar` |
| 隣の面の「新しい作品」・絞り込み・最近の作品 | `side` | 対応済み | `ListRow`・`PanelHeading`・`PaperFolderSwatch` |
| 本棚の見出しと、フォルダの並べ方 | `heading`・`render` | 対象外 | このアプリだけの配置 |

## 目次（`crates/app/src/outline.rs`）

| 場所 | コード | 状態 | egpui の部品・理由 |
|---|---|---|---|
| 検索欄 | `render` | 対応済み | `SearchField` |
| 章と話の行、資料と共通の字下げと丸い線、行のボタン | `chapter_row`・`episode_row`・`tree.rs` | 対応済み | `ListRow`・`ListRow::tree_line`・`IconButton` |
| 行の「・・・」と右クリックのメニュー | `menu_button`・`menu` | 対応済み | `IconButton`・`PopupMenu`。話の行では、選んでいる話と狭い窓のほかは `ListRow` の `trailing_on_hover` で出す。右クリックは `ListRow` の `on_menu`、「分割して移動」の左右は `PopupMenuItem` の `submenu` |
| ピン留め・ロックの印 | `marks` | 対応済み | `IconButton`（`IconButtonSize::Sm`） |
| 「ピン留め済み」の見出しと行 | `render`・`pinned_rows` | 対応済み | `PanelHeading`・`ListRow` |
| 名前を変える欄 | `with_field` | 対応済み | `InlineField` の `floating`。中の入力は `TextInput` |
| 「目次」の見出しと、章・話を足すボタン | `render` | 対応済み | `PanelHeading`・`IconButton` |
| 当たりが無いとき・章が無いときの文 | `render` | 対応済み | `PanelNote` |

## 資料（`crates/app/src/materials.rs`）

| 場所 | コード | 状態 | egpui の部品・理由 |
|---|---|---|---|
| 検索欄 | `render` | 対応済み | `SearchField` |
| 「資料」の見出し、フォルダ・資料を足すボタン、自作テンプレートがあるときだけ空の資料かテンプレートを選ぶメニュー | `render`・`menu` | 対応済み | `PanelHeading`・`IconButton`・`PopupMenu` |
| フォルダと資料の行、目次と共通の字下げと丸い線、行のボタン | `row`・`tree.rs` | 対応済み | `ListRow`・`ListRow::tree_line`・`IconButton` |
| 行の「・・・」と右クリックのメニュー | `row`・`menu` | 対応済み | `IconButton`・`PopupMenu` |
| つかんだものを、離すと入る所の枠 | `with_field`・`render` | 対応済み | `DropHighlight` |
| 名前を入力する欄 | `with_field` | 対応済み | `InlineField` の `floating`。中の入力は `TextInput` |
| 資料が無いとき・当たりが無いときの文 | `render` | 対応済み | `PanelNote` |
| 「テンプレート」の見出し、白紙を足すボタン、行 | `render`・`templates` | 対応済み | `PanelHeading`・`IconButton`・`ListRow` |
| ページの画像の描画、縦横比を保った表示、切り抜き範囲の描画、読めるまでの枠と文 | `images.rs` `draw` | 対象外 | 画像は `canvas` に描く。見えた所だけを読むため |

## バージョン（`crates/app/src/versions.rs`）

| 場所 | コード | 状態 | egpui の部品・理由 |
|---|---|---|---|
| 「今のバージョンを残す」 | `render` | 対応済み | `ListRow` |
| 見出しと、1つも無いときの文 | `render` | 対応済み | `PanelHeading`・`PanelNote` |
| バージョンの行と、行の「・・・」と右クリックのメニュー | `version_row`・`menu` | 対応済み | `ListRow`・`IconButton`・`PopupMenu` |
| 行の下の、残したわけ | `version_row` | 対象外 | このアプリだけの配置 |
| 中の章・話・資料の行 | `inside` | 対応済み | `ListRow` |
| 話や資料を読む面の、「閉じる」「この話だけ戻す」のボタン | `reader` | 対応済み | `Button` |
| 読む面の、資料の中身 | `read`・`reader`・`paper.rs` の `editor` | 対応済み | `PageEditor`（読むだけ） |
| 話や資料を読む面の配置と、話の文 | `reader` | 対象外 | このアプリだけの配置 |

## 執筆面（`crates/app`）

| 場所 | コード | 状態 | egpui の部品・理由 |
|---|---|---|---|
| タブの段、置く所の線 | `desk.rs` `tabs` | 対応済み | `TabStrip` |
| タブの横の＋ボタン | `desk.rs` `tabs` | 対応済み | `TabStrip` の `on_add` |
| タブの右クリックと、＋ボタンのメニュー | `desk.rs` `tab_menu`・`add_menu` | 対応済み | `PopupMenu` |
| 「元に戻す」「やり直す」のボタン | `desk.rs` `tabs` | 対応済み | `IconButton` |
| 縦書き・横書きの切り替えボタン | `desk.rs` `tabs` | 対応済み | `IconButton` |
| つかんで動かしているタブの札 | `desk.rs` `lifted` | 対応済み | `DragChip` |
| タブを離すと入る面の塗り | `desk.rs` `landing` | 対応済み | `DropHighlight` |
| 左右の面の境目 | `desk.rs` `handle` | 対応済み | `ResizeHandle` |
| タブが無いときの文 | `desk.rs` `render` | 対応済み | `PanelEmpty` |
| 横書きの本文とスクロールバー | `editor.rs` | 対応済み | `TextInput`・`Scrollbar` |
| 本文の右クリックのメニューの「資料「…」を開く」 | `editor.rs` `mentioned` | 対応済み | `TextInput` の `menu_items`・`text_menu` |
| 資料とテンプレートの編集面、見出しの行頭で直接編集できる記号、引用符と縦線、リンクの色と下線、選択中の装飾、画像枠と説明、表とチェックリスト | `desk.rs`・`editor.rs`・`paper.rs` | 対応済み | `PageEditor::live_markdown`・`PageWords` |
| 「/」「／」の挿入メニューと、見出し・リスト・装飾・画像幅の選択肢（資料とテンプレート共通） | `paper.rs`・`images.rs` | 対応済み | `PageEditor::image_slots`・`PageEditor::image_sizes`・`ImageSize`・`MarkdownLabels`・`PopupMenuItem` |
| 画像の空枠、貼り付け・ドロップ、空枠と画像の本文幅に対する割合の調整、拡大表示と閉じる操作 | `paper.rs`・`images.rs` | 対応済み | `PageEditor::interactive_image`・`PageEditor::receive_image`・`PageEditor::image_resizing`・`PageImage`・`PictureView`・`Dialog` |
| 画像の差し替えボタンと説明欄からのキー操作 | `paper.rs`・`images.rs` | 対応済み | `PageEditor`・`PageEditorEvent::FillImage`・`PageWords`・`IconButton` |
| 画像のはさみ、切り抜き範囲の移動と四隅の調整、比率の選択、元に戻す、キャンセルと確定 | `paper.rs`・`images.rs` | 対応済み | `PageEditor::image_cropping`・`CropArea`・`IconButton`・`Dialog`・`Button` |
| 資料のリンク先を選ぶ窓 | `paper.rs` の `link_dialog` | 対応済み | `Dialog`・`form::Input`・`ListRow`・`PanelNote` |
| フォルダの一覧表 | `table.rs` | 対応済み | `DataTable` |
| 縦書きの書体を読み込んでいる間と、読み込めなかったときの文 | `vertical.rs` `render` | 対応済み | `PanelNote` |
| 縦書きの本文 | `vertical.rs` `VerticalText` | 対象外 | 非公開の fuminel-jlreq に依存する。スクロールバーは `Scrollbar`、「元に戻す」は `TextHistory` |

## 付箋（`plugins/sticky-notes`）

| 場所 | コード | 状態 | egpui の部品・理由 |
|---|---|---|---|
| 付箋の文を書く欄、消すボタン | `board.rs` `add_field`・`note` | 対応済み | `TextInput`・`IconButton` |
| 付箋の紙と5色 | `board.rs` `note`・`pulled`・`lay` | 対応済み | `StickyNote`・`StickyNoteTone` |
| 画面の端にしまった付箋 | `board.rs` `ear` | 対応済み | `StickyNoteTab` |
| 設定の一覧に出す小さな絵 | `lib.rs` `cover` | 対応済み | `StickyNote` |
| 右下の束 | `board.rs` `pile` | 対応済み | `StickyNotePile` |
| 文字を付箋に収める計算 | `fit.rs` `fit` | 対応済み | `fit_text` |
| 付箋を貼る・動かす・しまう動き | `board.rs`、`place.rs` | 対象外 | 付箋の置き場所の決まりで、部品ではない |
| 一覧の検索欄、一覧・グリッドのボタン | `shelf.rs` `render`・`layout_button` | 対応済み | `SearchField`・`IconButton` |
| 検索欄の下の束 | `shelf.rs` `pile` | 対応済み | `StickyNotePile` |
| 一覧の付箋 | `shelf.rs` `render` | 対応済み | `StickyNote` |
| 一覧の空のときの文 | `shelf.rs` `render` | 対応済み | `PanelNote` |
| お知らせの一覧に出す、消した付箋の行と、戻すボタン | `bin.rs` | 対応済み | `ListRow`・`IconButton` |
| 消した付箋の行の色見本 | `bin.rs` | 対応済み | `StickyNoteSwatch` |
| 消した付箋の見出し | `bin.rs` | 対応済み | `PanelHeading` |

## Web 版の入口（`apps/web`）

| 場所 | コード | 状態 | egpui の部品・理由 |
|---|---|---|---|
| 読み込み中と、起動に失敗したとき・途中で止まったときの表示 | `www/index.html`・`www/theme.js`・`www/main.js` | 対象外 | gpui が動いていないときに出す |
