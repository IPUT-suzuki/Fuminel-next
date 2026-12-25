//! 目次：章と話の一覧と、名前の検索。中身は作品の文書に持つ。資料を変える口も、ここにまとめる。

use std::collections::BTreeSet;

use egpui::{
    ActiveTheme, Icon, IconButton, IconButtonSize, IconName, InlineField, ListRow, PanelHeading,
    PanelNote, PopupMenu, PopupMenuItem, SearchField, TextInput, TextInputEvent,
};
use fuminel_core::{Field, Id, Mirror, Parent, Value};
use fuminel_plugin::fold;
use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, ClipboardKind, Context, Entity, EventEmitter,
    Focusable, FontWeight, HitboxBehavior, LongPressEvent, MouseDownEvent, Pixels, Point,
    ScrollHandle, SharedString, Subscription, TouchPhase, Window, canvas, div, prelude::*, px,
};

use crate::{
    activity::added,
    assets::{NOTEBOOK, PENCIL},
    contents::{Chapter, Contents, Entry, Episode, chapter_name, episode_name},
    document::Document,
    frame::is_compact,
    rename::Rename,
    scroll::stop_at_ends,
};

/// 章と話に付ける印。
#[derive(Clone, Copy)]
enum Mark {
    Pinned,
    Locked,
    Hidden,
}

impl Mark {
    fn of(self, entry: &Entry) -> bool {
        match self {
            Mark::Pinned => entry.pinned,
            Mark::Locked => entry.locked,
            Mark::Hidden => entry.hidden,
        }
    }

    fn field(self) -> Field {
        match self {
            Mark::Pinned => Field::Pinned,
            Mark::Locked => Field::Locked,
            Mark::Hidden => Field::Hidden,
        }
    }
}

/// 一覧の中で、行を出している所。同じ章や話を2か所に出すことがある。
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// 「ピン留め済み」。
    Pinned,
    Contents,
}

/// 開いているメニュー。開く場所は、窓の左上から測る。
#[derive(Clone, Copy)]
struct Menu {
    id: Id,
    place: Place,
    at: Point<Pixels>,
}

/// 利用者が一覧で話か資料を選んだか、足した。
pub(crate) struct Selected {
    pub id: Id,
    /// 開いて、すぐ書けるようにする。
    pub write: bool,
}

/// 利用者が話か資料のメニューで、左か右の面へ移すことを選んだ。
pub(crate) struct Sent {
    pub id: Id,
    pub left: bool,
}

/// 利用者が一覧の話か資料をつかんだ。動かして置くのは、執筆面の側で行う。
pub(crate) struct Grabbed {
    pub id: Id,
    pub position: Point<Pixels>,
    /// 長押しでつかんだので、動かす前から引いているとみなす。
    pub moved: bool,
}

/// 利用者が、ゴミ箱にあるものを完全に消そうとしている。元に戻せないので、画面の枠が確かめてから
/// [`Outline::erase`] を呼ぶ。
#[derive(Clone, Copy)]
pub(crate) enum AskErase {
    /// 章か話か資料。
    Entry(Id),
    /// ぶつかった段落で選ばなかった文。番号は [`fuminel_core::State::scraps`] のもの。
    Scrap(Id, u64),
}

/// 文書が変わった。本文だけが変わったときは、目次を描き直さずに、これだけを知らせる。
pub(crate) struct Revised;

/// 本文に書いた字数。
pub(crate) struct Wrote(pub usize);

pub(crate) struct Outline {
    document: Entity<Document>,
    contents: Contents,
    /// `contents` を作ったときの、文書の版。
    revision: u64,
    /// 畳んでいる章と、「ピン留め済み」で開いている章。
    folded: BTreeSet<Id>,
    pins_open: BTreeSet<Id>,
    /// 執筆面にタブが無いときは `None`。
    selected: Option<Id>,
    /// 開いている間に、ほかの端末でロックされた話。
    locked_elsewhere: Option<Id>,
    /// 最後に押した章。新しい話はここに足す。話を選ぶか書き始めると外れる。
    chapter: Option<Id>,
    search: Entity<TextInput>,
    /// 行の下に出す、名前を変える欄。
    rename: Option<Rename<(Id, Place)>>,
    menu: Option<Menu>,
    scroll: ScrollHandle,
    /// 次に描くとき、足した章か話の行が見える所まで送る。
    reveal: Option<Id>,
    _events: [Subscription; 2],
}

impl EventEmitter<Selected> for Outline {}
impl EventEmitter<Grabbed> for Outline {}
impl EventEmitter<Sent> for Outline {}
impl EventEmitter<Wrote> for Outline {}
impl EventEmitter<Revised> for Outline {}
impl EventEmitter<AskErase> for Outline {}

impl Outline {
    pub fn new(document: Entity<Document>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("検索")
                .text_size(px(13.))
        });
        let events = cx.subscribe_in(&search, window, |_, search, event, _, cx| match event {
            TextInputEvent::Change => cx.notify(),
            TextInputEvent::Escape => {
                search.update(cx, |search, cx| search.clear(cx));
                cx.notify();
            }
            _ => {}
        });
        let changed = cx.observe(&document, |outline, _, cx| {
            // 自分で変えたときは、もう合わせてある。ここで変わるのは、ほかの端末が変えたとき。
            let open = outline.selected.filter(|id| !outline.locked(*id));
            outline.follow(cx);
            if let Some(id) = open.filter(|id| outline.locked(*id)) {
                outline.locked_elsewhere = Some(id);
            }
        });
        let contents = Contents::new(document.read(cx).replica());
        let selected = document
            .read(cx)
            .here()
            .filter(|id| contents.has_episode(*id));
        let selected = selected.or_else(|| contents.episodes().next().map(|(id, ..)| id));
        Self {
            revision: document.read(cx).replica().revision(),
            document,
            contents,
            folded: BTreeSet::new(),
            pins_open: BTreeSet::new(),
            selected,
            locked_elsewhere: None,
            chapter: None,
            search,
            rename: None,
            menu: None,
            scroll: ScrollHandle::new(),
            reveal: None,
            _events: [events, changed],
        }
    }

    /// 文書が変わったら、一覧も合わせる。
    fn follow(&mut self, cx: &mut Context<Self>) {
        let replica = self.document.read(cx).replica();
        if self.revision != replica.revision() {
            self.revision = replica.revision();
            if self.contents.update(replica) {
                // ほかの画面で捨てられたら、メニューを閉じる。
                self.menu = self.menu.filter(|menu| self.shows(menu.id));
                cx.notify();
            }
            cx.emit(Revised);
        }
    }

    pub fn document(&self) -> &Entity<Document> {
        &self.document
    }

    pub fn contents(&self) -> &Contents {
        &self.contents
    }

    /// 文書を変えて、一覧をすぐに合わせる。
    fn change<R>(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Document, &mut Context<Document>) -> R,
    ) -> R {
        let result = self.document.update(cx, change);
        self.follow(cx);
        result
    }

    /// 一覧で選んでいる話か資料。いま書いている面に開いているものと同じ。
    pub fn selected(&self) -> Option<Id> {
        self.selected
    }

    /// 書く面が替わったので、選んでいる話を合わせる。
    pub fn show(&mut self, id: Option<Id>, cx: &mut Context<Self>) {
        self.selected = id;
        self.chapter = None;
        // 本棚の「続きから」には、話だけを出す。
        let here = id.filter(|id| self.contents.has_episode(*id));
        self.document
            .update(cx, |document, cx| document.set_here(here, cx));
        cx.notify();
    }

    /// ゴミ箱に入れていない章。
    fn listed(&self) -> impl Iterator<Item = &Chapter> {
        self.contents.listed()
    }

    /// 一覧に出す名前。
    pub fn name(&self, id: Id) -> SharedString {
        self.contents.name(id)
    }

    /// 章の id と、一覧に出す名前。
    pub fn chapter_names(&self) -> Vec<(Id, SharedString)> {
        self.listed()
            .enumerate()
            .map(|(index, chapter)| (chapter.entry.id, chapter_name(index, chapter)))
            .collect()
    }

    /// 話か資料が、ゴミ箱に入らずに一覧にある。
    pub fn has(&self, id: Id) -> bool {
        self.contents.has(id)
    }

    /// 章か話か資料が、ゴミ箱に入らずに一覧にある。
    fn shows(&self, id: Id) -> bool {
        self.listed().any(|chapter| chapter.entry.id == id) || self.has(id)
    }

    /// 話の本文を書き換えられない。
    pub fn locked(&self, id: Id) -> bool {
        self.contents.locked(id)
    }

    /// 開いている間に、ほかの端末でロックされた話の名前。
    pub fn locked_elsewhere(&self) -> Option<SharedString> {
        let id = self.locked_elsewhere?;
        (self.selected == Some(id) && self.locked(id)).then(|| self.name(id))
    }

    /// ぶつかった段落の版から、`keep` 番を残す。
    pub fn choose(&mut self, paragraph: Id, keep: u64, cx: &mut Context<Self>) {
        self.change(cx, |document, cx| {
            document.change(cx, |replica| replica.choose(paragraph, keep))
        });
        cx.notify();
    }

    /// ゴミ箱に入れていない話の、名前と本文。
    pub fn episodes(&self) -> impl Iterator<Item = (Id, SharedString, &SharedString)> {
        self.contents.episodes()
    }

    /// 本文の欄で書いた文を写す。`typed` なら、足した字数を数える。資料の字数は数えない。
    pub fn write(
        &mut self,
        id: Id,
        mirror: &mut Mirror,
        text: &str,
        typed: bool,
        cx: &mut Context<Self>,
    ) {
        // 目次には、欄にまだ写していない、ほかの端末の文が入っていることがある。
        let before = mirror.text().to_owned();
        if self.change(cx, |document, cx| document.write(mirror, text, cx))
            && typed
            && !self.contents.is_material(id)
        {
            let count = added(&before, text);
            if count > 0 {
                cx.emit(Wrote(count));
            }
        }
    }

    /// 足したものが検索で隠れないようにする。
    fn clear_search(&self, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| search.clear(cx));
    }

    pub fn add_chapter(&mut self, cx: &mut Context<Self>) -> Id {
        let id = self.change(cx, |document, cx| document.add(Parent::Root, cx));
        self.chapter = Some(id);
        self.reveal = Some(id);
        self.clear_search(cx);
        cx.notify();
        id
    }

    /// 章の終わりに話を足す。執筆面に開くのは、呼んだ側で行う。
    pub fn add_episode(&mut self, chapter: Id, cx: &mut Context<Self>) -> Id {
        let id = self.change(cx, |document, cx| document.add(Parent::Node(chapter), cx));
        self.folded.remove(&chapter);
        self.reveal = Some(id);
        self.clear_search(cx);
        cx.notify();
        id
    }

    /// カテゴリに資料を足す。空なら、どこにも入れない。
    pub fn add_material(&mut self, category: SharedString, cx: &mut Context<Self>) -> Id {
        let id = self.change(cx, |document, cx| document.add(Parent::Materials, cx));
        self.set_category(id, category, cx);
        id
    }

    pub fn set_category(&mut self, id: Id, category: SharedString, cx: &mut Context<Self>) {
        let category = (!category.is_empty()).then(|| Value::Text(category.as_ref().into()));
        self.change(cx, |document, cx| {
            document.set(id, Field::Category, category, cx)
        });
    }

    /// 空なら、名前を付けていないことにする。
    pub fn set_title(&mut self, id: Id, title: String, cx: &mut Context<Self>) {
        let title = (!title.is_empty()).then(|| Value::Text(title.into()));
        self.change(cx, |document, cx| document.set(id, Field::Title, title, cx));
    }

    pub fn select(&mut self, id: Id, write: bool, cx: &mut Context<Self>) {
        self.selected = Some(id);
        self.chapter = None;
        cx.emit(Selected { id, write });
        cx.notify();
    }

    fn toggle_folded(&mut self, id: Id, place: Place, cx: &mut Context<Self>) {
        // 検索している間は、畳んだ章も開いて見せるので、見えない所で開け閉めを変えない。
        let searching = !self.search.read(cx).value().trim().is_empty();
        if !searching {
            let marked = match place {
                Place::Pinned => &mut self.pins_open,
                Place::Contents => &mut self.folded,
            };
            if !marked.remove(&id) {
                marked.insert(id);
            }
        }
        self.chapter = Some(id);
        cx.notify();
    }

    /// 印を付ける。付いていれば外す。
    fn toggle(&mut self, id: Id, mark: Mark, cx: &mut Context<Self>) {
        if let Some(entry) = self.contents.entry(id) {
            let value = (!mark.of(entry)).then_some(Value::Flag(true));
            self.change(cx, |document, cx| document.set(id, mark.field(), value, cx));
        }
    }

    /// ゴミ箱に入れる。章は、中の話ごと入れる。開いているタブは、執筆面の側で閉じる。
    pub fn trash(&mut self, id: Id, cx: &mut Context<Self>) {
        if !self.shows(id) {
            return;
        }
        let name = Value::Text(self.name(id).into());
        self.change(cx, |document, cx| {
            document.set(id, Field::Trashed, Some(name), cx)
        });
    }

    /// 完全に消す前に確かめる、題と文。もうゴミ箱に無ければ `None`。
    pub fn erase_question(&self, ask: AskErase, cx: &App) -> Option<(String, String)> {
        let id = match ask {
            AskErase::Entry(id) => id,
            AskErase::Scrap(id, seq) => {
                let state = self.document.read(cx).state();
                state.scraps().find(|(at, _)| *at == (id, seq))?;
                return Some(("この文を完全に消しますか".into(), "元に戻せません。".into()));
            }
        };
        let name = self.contents.entry(id)?.trashed.as_ref()?;
        let chapter = self.contents.chapters.iter().find(|c| c.entry.id == id);
        let episodes = chapter.map_or(&[][..], |chapter| &chapter.episodes);
        let inside = match episodes.len() {
            0 => String::new(),
            count if episodes.iter().all(|e| e.entry.listed()) => {
                format!("中の話{count}つも消えます。")
            }
            count => format!("先にゴミ箱に入れた話も含めて、中の話{count}つも消えます。"),
        };
        Some((
            format!("「{name}」を完全に消しますか"),
            format!("{inside}元に戻せません。"),
        ))
    }

    /// ゴミ箱にあるものを、完全に消す。章は、中の話ごと消す。元に戻せない。ゴミ箱に無ければ、何もしない。
    pub fn erase(&mut self, ask: AskErase, cx: &mut Context<Self>) {
        self.change(cx, |document, cx| {
            document.change(cx, |replica| match ask {
                AskErase::Entry(id) => {
                    replica.erase(id);
                }
                AskErase::Scrap(id, seq) => replica.drop_scrap((id, seq)),
            })
        });
    }

    /// ゴミ箱から元の場所に戻す。話の章もゴミ箱にあれば、章も戻す。
    fn restore(&mut self, id: Id, cx: &mut Context<Self>) {
        let has = |chapter: &&Chapter| chapter.episodes.iter().any(|e| e.entry.id == id);
        let chapter = self.contents.chapters.iter().find(has);
        let chapter = chapter.map(|chapter| chapter.entry.id);
        if let Some(chapter) = chapter {
            self.folded.remove(&chapter);
        }
        self.change(cx, |document, cx| {
            for id in [Some(id), chapter].into_iter().flatten() {
                document.set(id, Field::Trashed, None, cx);
            }
        });
    }

    fn start_rename(&mut self, id: Id, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.name(id);
        let Some(title) = self.contents.entry(id).map(|entry| entry.title.to_string()) else {
            return;
        };
        self.rename = Some(Rename::start(
            (id, place),
            title,
            shown,
            Self::end_rename,
            window,
            cx,
        ));
        cx.notify();
    }

    /// 欄を閉じる。`keep` なら書いた名前にし、`back` なら焦点を元の所へ戻す。
    fn end_rename(&mut self, keep: bool, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        // 閉じて欄が消えるときにも Blur が届く。
        let Some(rename) = self.rename.take() else {
            return;
        };
        let title = rename.title(cx);
        if keep {
            self.set_title(rename.target.0, title, cx);
        }
        if back {
            rename.give_back(window, cx);
        }
        cx.notify();
    }

    /// 名前を変えている行なら、その下に欄を出す。
    fn with_field(&self, id: Id, place: Place, row: ListRow) -> AnyElement {
        match &self.rename {
            Some(rename) if rename.target == (id, place) => div()
                .relative()
                .flex_none()
                .child(row)
                .child(InlineField::new(&rename.input).floating())
                .into_any_element(),
            _ => row.into_any_element(),
        }
    }

    /// いまの章に話を足して開く。
    pub fn add_here(&mut self, cx: &mut Context<Self>) {
        self.add_and_open(self.chapter_to_fill(), cx);
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.search.focus_handle(cx), cx);
    }

    /// 話を足して開く。章が1つも無ければ、章も作る。
    fn add_and_open(&mut self, chapter: Option<Id>, cx: &mut Context<Self>) {
        let chapter = chapter.unwrap_or_else(|| self.add_chapter(cx));
        let id = self.add_episode(chapter, cx);
        self.select(id, true, cx);
    }

    /// 新しい話を足す章。最後に押した章か、選んでいる話の章。どちらも無ければ終わりの章。
    fn chapter_to_fill(&self) -> Option<Id> {
        let id = |chapter: &Chapter| chapter.entry.id;
        self.listed()
            .map(id)
            .find(|id| Some(*id) == self.chapter)
            .or_else(|| {
                self.listed()
                    .find(|c| c.listed().any(|e| Some(e.entry.id) == self.selected))
                    .map(id)
            })
            .or_else(|| self.listed().last().map(id))
    }

    fn open_menu(&mut self, id: Id, place: Place, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = Some(Menu { id, place, at });
        cx.notify();
    }

    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        cx.notify();
    }

    fn menu_button(&self, id: Id, place: Place, cx: &mut Context<Self>) -> IconButton {
        IconButton::new(("menu", id), Icon::new(IconName::Ellipsis), "メニュー").on_click(
            cx.listener(move |outline, event: &ClickEvent, _, cx| {
                outline.open_menu(id, place, event.position(), cx)
            }),
        )
    }

    /// 付いている印。押すと外す。
    fn marks(&self, entry: &Entry, cx: &mut Context<Self>) -> Vec<IconButton> {
        let id = entry.id;
        [
            (
                entry.pinned,
                Mark::Pinned,
                "pinned",
                IconName::Pin,
                "ピン留めを外す",
            ),
            (
                entry.locked,
                Mark::Locked,
                "locked",
                IconName::Lock,
                "ロックを外す",
            ),
            (
                entry.hidden,
                Mark::Hidden,
                "hidden",
                IconName::EyeOff,
                "非表示を解除",
            ),
        ]
        .into_iter()
        .filter(|(marked, ..)| *marked)
        .map(|(_, mark, key, icon, label)| {
            IconButton::new((key, id), Icon::new(icon), label)
                .size(IconButtonSize::Sm)
                .on_click(cx.listener(move |outline, _, _, cx| outline.toggle(id, mark, cx)))
        })
        .collect()
    }

    /// 章か話のメニュー。
    fn menu(&mut self, compact: bool, cx: &mut Context<Self>) -> Option<PopupMenu> {
        let Menu { id, place, at } = self.menu?;
        let entry = self.contents.entry(id)?;
        let (locked, hidden, pinned) = (entry.locked, entry.hidden, entry.pinned);
        let outline = cx.entity();
        let toggle = |marked: bool, mark: Mark, set: (&str, IconName), unset: (&str, IconName)| {
            let outline = outline.clone();
            let (label, icon) = if marked { unset } else { set };
            PopupMenuItem::new(label.to_owned())
                .icon(Icon::new(icon))
                .on_select(move |_, cx| {
                    outline.update(cx, |outline, cx| outline.toggle(id, mark, cx))
                })
        };
        let lock = toggle(
            locked,
            Mark::Locked,
            ("ロック", IconName::Lock),
            ("ロックを外す", IconName::LockOpen),
        );
        let hide = toggle(
            hidden,
            Mark::Hidden,
            ("非表示", IconName::EyeOff),
            ("非表示を解除", IconName::Eye),
        );
        let pin = toggle(
            pinned,
            Mark::Pinned,
            ("ピン留め", IconName::Pin),
            ("ピン留めを外す", IconName::PinOff),
        );
        let menu = PopupMenu::new("outline-menu", at);
        let menu = if self.listed().any(|chapter| chapter.entry.id == id) {
            let outline = outline.clone();
            menu.item(
                PopupMenuItem::new("話を追加")
                    .icon(Icon::new(IconName::FilePlus))
                    .on_select(move |_, cx| {
                        outline.update(cx, |outline, cx| outline.add_and_open(Some(id), cx))
                    }),
            )
            .separator()
        } else if compact {
            // 狭い窓には、面を1つしか出せない。
            menu
        } else {
            let send = |label: &str, icon: IconName, left: bool| {
                let outline = outline.clone();
                PopupMenuItem::new(label.to_owned())
                    .icon(Icon::new(icon))
                    .on_select(move |_, cx| outline.update(cx, |_, cx| cx.emit(Sent { id, left })))
            };
            menu.item(
                PopupMenuItem::new("分割して移動")
                    .icon(Icon::new(IconName::Columns2))
                    .submenu([
                        send("左", IconName::ArrowLeft, true),
                        send("右", IconName::ArrowRight, false),
                    ]),
            )
            .separator()
        };
        let (rename, trash, close) = (outline.clone(), outline.clone(), outline);
        Some(
            menu.item(
                PopupMenuItem::new("名前を変更")
                    .icon(Icon::path(PENCIL))
                    .on_select(move |window, cx| {
                        rename.update(cx, |outline, cx| {
                            outline.start_rename(id, place, window, cx)
                        })
                    }),
            )
            .item(lock)
            .item(hide)
            .item(pin)
            .separator()
            .item(
                PopupMenuItem::new("削除")
                    .icon(Icon::new(IconName::Trash2))
                    .on_select(move |_, cx| trash.update(cx, |outline, cx| outline.trash(id, cx))),
            )
            .on_close(move |_, cx| close.update(cx, |outline, cx| outline.close_menu(cx))),
        )
    }

    fn chapter_row(
        &self,
        chapter: &Chapter,
        place: Place,
        name: SharedString,
        folded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let id = chapter.entry.id;
        let arrow = if folded {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        };
        let mut row = ListRow::new(("chapter", id))
            .selected(self.chapter == Some(id))
            .pl(px(6.))
            .gap(px(4.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_primary)
            .child(Icon::new(arrow).size(px(14.)).color(theme.text_muted))
            .child(row_name(name));
        for mark in self.marks(&chapter.entry, cx) {
            row = row.trailing(mark);
        }
        let row = row
            .on_click(cx.listener(move |outline, event: &ClickEvent, window, cx| {
                // ダブルクリックでは、1回目で変えた開け閉めを元に戻す。
                outline.toggle_folded(id, place, cx);
                if event.click_count() == 2 {
                    outline.start_rename(id, place, window, cx);
                }
            }))
            .on_menu(cx.listener(move |outline, event: &MouseDownEvent, _, cx| {
                outline.open_menu(id, place, event.position, cx)
            }))
            .trailing(self.menu_button(id, place, cx));
        self.with_field(id, place, row)
    }

    /// `indent` は、章の中に並べるときの字下げ。
    fn episode_row(
        &self,
        episode: &Episode,
        place: Place,
        name: SharedString,
        indent: bool,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().text_muted;
        let id = episode.entry.id;
        let selected = self.selected == Some(id);
        let mut row = ListRow::new(("episode", id))
            .selected(selected && self.chapter.is_none())
            .pl(px(if indent { 24. } else { 6. }))
            .on_click(cx.listener(move |outline, event: &ClickEvent, window, cx| {
                if event.click_count() == 2 {
                    outline.start_rename(id, place, window, cx);
                } else {
                    outline.select(id, false, cx);
                }
            }))
            .on_press(cx.listener(move |_, event: &MouseDownEvent, _, cx| {
                cx.emit(Grabbed {
                    id,
                    position: event.position,
                    moved: false,
                });
            }))
            .on_menu(cx.listener(move |outline, event: &MouseDownEvent, _, cx| {
                outline.open_menu(id, place, event.position, cx)
            }))
            .child(grab_by_touch(id, cx.entity()))
            .child(Icon::new(IconName::FileText).size(px(14.)).color(muted))
            .child(row_name(name));
        for mark in self.marks(&episode.entry, cx) {
            row = row.trailing(mark);
        }
        // 指では重ねて出すことができないので、選んでいる話と狭い窓では、いつも出す。
        let button = self.menu_button(id, place, cx);
        let row = if compact || selected || self.menu.is_some_and(|menu| menu.id == id) {
            row.trailing(button)
        } else {
            row.trailing_on_hover(button)
        };
        self.with_field(id, place, row)
    }

    /// 検索に当たる行だけを並べる。章の名前が当たれば、その章の話をすべて出す。
    ///
    /// `reveal` の行が出ていれば、その番号も返す。
    fn rows(
        &self,
        query: &str,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Option<usize>) {
        let hit = |name: &str| fold(name).contains(query);
        let mut rows = Vec::new();
        let mut new = None;
        let mut number = 0;
        for (index, chapter) in self.listed().enumerate() {
            let name = chapter_name(index, chapter);
            let whole = hit(&name);
            let first = number;
            number += chapter.listed().count();
            let episodes: Vec<_> = chapter
                .listed()
                .enumerate()
                .map(|(i, episode)| (episode, episode_name(first + i, episode)))
                .filter(|(_, name)| whole || hit(name))
                .collect();
            if !whole && episodes.is_empty() {
                continue;
            }
            // 検索している間は、畳んだ章の中も見せる。
            let folded = self.folded.contains(&chapter.entry.id) && query.is_empty();
            if self.reveal == Some(chapter.entry.id) {
                new = Some(rows.len());
            }
            rows.push(self.chapter_row(chapter, Place::Contents, name, folded, cx));
            if !folded {
                for (episode, name) in episodes {
                    if self.reveal == Some(episode.entry.id) {
                        new = Some(rows.len());
                    }
                    rows.push(self.episode_row(episode, Place::Contents, name, true, compact, cx));
                }
            }
        }
        (rows, new)
    }

    /// 「ピン留め済み」に並べる行。元の場所にも、そのまま残す。
    fn pinned_rows(&self, compact: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let place = Place::Pinned;
        let mut rows = Vec::new();
        let mut number = 0;
        for (index, chapter) in self.listed().enumerate() {
            let open = chapter.entry.pinned && self.pins_open.contains(&chapter.entry.id);
            if chapter.entry.pinned {
                let name = chapter_name(index, chapter);
                rows.push(self.chapter_row(chapter, place, name, !open, cx));
            }
            for episode in chapter.listed() {
                // 開いた章の中に出した話は、二重に出さない。
                if open || episode.entry.pinned {
                    let name = episode_name(number, episode);
                    rows.push(self.episode_row(episode, place, name, open, compact, cx));
                }
                number += 1;
            }
        }
        rows
    }
}

/// 行の名前。
pub(crate) fn row_name(name: SharedString) -> impl IntoElement {
    div().flex_1().min_w_0().truncate().child(name)
}

fn erase_button(outline: &Entity<Outline>, ask: AskErase) -> IconButton {
    let id = match ask {
        AskErase::Entry(id) => ("erase", id),
        AskErase::Scrap(id, seq) => ("erase-scrap", id ^ seq),
    };
    let outline = outline.clone();
    IconButton::new(id, Icon::new(IconName::Trash2), "完全に消す")
        .on_click(move |_, _, cx| outline.update(cx, |_, cx| cx.emit(ask)))
}

/// ゴミ箱に入れたものの行。`inside` は、名前の後ろに出す、一緒に戻るものの数。
fn trashed_row(
    outline: &Entity<Outline>,
    id: Id,
    icon: Icon,
    name: SharedString,
    inside: Option<impl IntoElement>,
    cx: &App,
) -> ListRow {
    let restore = outline.clone();
    ListRow::new(("trashed", id))
        .child(icon.size(px(14.)).color(cx.theme().text_muted))
        .child(row_name(name))
        .children(inside)
        .trailing(
            IconButton::new(("restore", id), Icon::new(IconName::Undo2), "戻す").on_click(
                move |_, _, cx| restore.update(cx, |outline, cx| outline.restore(id, cx)),
            ),
        )
        .trailing(erase_button(outline, AskErase::Entry(id)))
}

/// ゴミ箱に入れた章と話の一覧。資料があれば、その後ろに分けて並べる。
pub(crate) fn trash(outline: &Entity<Outline>, cx: &App) -> impl IntoElement + use<> {
    let mut rows = Vec::new();
    for chapter in &outline.read(cx).contents.chapters {
        let episodes = chapter
            .episodes
            .iter()
            .map(|e| (&e.entry, IconName::FileText));
        for (entry, icon) in std::iter::once((&chapter.entry, IconName::Folder)).chain(episodes) {
            let Some(name) = entry.trashed.clone() else {
                continue;
            };
            let id = entry.id;
            // 章と一緒に戻る話の数。先にゴミ箱に入れた話は、別の行に出る。
            let inside = (id == chapter.entry.id).then(|| chapter.listed().count());
            let inside = inside.filter(|count| *count > 0).map(|count| {
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(cx.theme().text_muted)
                    .child(format!("話{count}つ"))
            });
            let row = trashed_row(outline, id, Icon::new(icon), name, inside, cx);
            rows.push(row);
        }
    }
    // ぶつかった段落で、選ばなかった文。置く場所はもう無いので、写して使ってもらう。
    let state = outline.read(cx).document.read(cx).state();
    for ((id, seq), scrap) in state.scraps() {
        let text = SharedString::from(scrap.text.to_string());
        let line: String = text.chars().take(60).filter(|c| *c != '\n').collect();
        rows.push(
            ListRow::new(SharedString::from(format!("scrap-{id}-{seq}")))
                .child(
                    Icon::new(IconName::FileText)
                        .size(px(14.))
                        .color(cx.theme().text_muted),
                )
                .child(row_name(line.into()))
                .trailing(
                    IconButton::new(
                        ("copy-scrap", id ^ seq),
                        Icon::new(IconName::Copy),
                        "コピー",
                    )
                    .on_click(move |_, _, cx| {
                        cx.write_clipboard(
                            ClipboardKind::Standard,
                            ClipboardItem::new_string(text.to_string()),
                        )
                    }),
                )
                .trailing(erase_button(outline, AskErase::Scrap(id, seq))),
        );
    }
    let materials = outline.read(cx).contents.materials.iter();
    let materials: Vec<_> = materials
        .filter_map(|material| {
            let name = material.entry.trashed.clone()?;
            let (id, icon) = (material.entry.id, Icon::path(NOTEBOOK));
            Some(trashed_row(outline, id, icon, name, None::<gpui::Div>, cx))
        })
        .collect();
    let empty = rows.is_empty();
    div()
        .id("trashed-outline")
        .flex()
        .flex_col()
        .gap(px(2.))
        .text_size(px(13.))
        .children(rows)
        .when(empty, |list| {
            list.child(PanelNote::new("何も入っていません。"))
        })
        .when(!materials.is_empty(), |list| {
            list.child(div().pt(px(6.)).child(PanelHeading::new("資料")))
                .children(materials)
        })
}

/// 指では、長押ししてから話か資料をつかむ。すぐ動かすと、一覧を送る。
pub(crate) fn grab_by_touch(id: Id, outline: Entity<Outline>) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
                if phase.bubble() && event.phase == TouchPhase::Started && hitbox.is_hovered(window)
                {
                    window.prevent_default();
                    outline.update(cx, |_, cx| {
                        cx.emit(Grabbed {
                            id,
                            position: event.position,
                            moved: true,
                        });
                    });
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

impl Render for Outline {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = is_compact(window);
        let typed = self.search.read(cx).value().to_owned();
        let (rows, new) = self.rows(&fold(&typed), compact, cx);
        let empty = rows.is_empty().then(|| match typed.trim() {
            "" => "章がありません。上のボタンで追加できます。".to_owned(),
            typed => format!("「{typed}」に当たる章と話はありません。"),
        });
        // 検索している間は、当たった行だけを見せる。
        let pinned = if typed.trim().is_empty() {
            self.pinned_rows(compact, cx)
        } else {
            Vec::new()
        };
        self.reveal = None;
        if let Some(new) = new {
            // ピン留めがあれば、その見出し・行・線が前に並ぶ。
            let before = if pinned.is_empty() { 0 } else { 3 };
            self.scroll.scroll_to_item(before + new);
        }
        let border = cx.theme().border;
        div()
            .size_full()
            .px(px(8.))
            .pt(px(6.))
            .pb(px(8.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_size(px(13.))
            .child(SearchField::new(&self.search).clear_label("検索をやめる"))
            .child(
                PanelHeading::new("目次")
                    .trailing(
                        IconButton::new("add-chapter", Icon::new(IconName::FolderPlus), "章を追加")
                            .on_click(cx.listener(|outline, _, _, cx| {
                                outline.add_chapter(cx);
                            })),
                    )
                    .trailing(
                        IconButton::new("add-episode", Icon::new(IconName::FilePlus), "話を追加")
                            .on_click(cx.listener(|outline, _, _, cx| {
                                outline.add_and_open(outline.chapter_to_fill(), cx)
                            })),
                    ),
            )
            .child(
                div()
                    .id("outline-rows")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    // 焦点の枠は行の外側に出るので、端で切れないように広げる。
                    .mx(px(-4.))
                    .mt(px(-4.))
                    .p(px(4.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .when(!pinned.is_empty(), |list| {
                        list.child(PanelHeading::new("ピン留め済み"))
                            .child(
                                // 同じ章と話を下にも出すので、行の id を分ける。
                                div()
                                    .id("pinned-rows")
                                    .flex_none()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .children(pinned),
                            )
                            .child(div().flex_none().h(px(1.)).my(px(6.)).bg(border))
                    })
                    .children(rows)
                    .children(empty.map(PanelNote::new)),
            )
            .child(stop_at_ends(&self.scroll))
            .children(self.menu(compact, cx))
    }
}
