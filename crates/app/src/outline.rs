//! 目次：章と話の一覧と、名前の検索。話の本文もここに持つ。
//!
//! 中身はまだ保存しない。原稿の保存を作るときに、原稿の側へ移す。

use egpui::{
    ActiveTheme, Icon, IconButton, IconButtonSize, IconName, InlineField, ListRow, PanelHeading,
    PanelNote, PopupMenu, PopupMenuItem, SearchField, TextInput, TextInputEvent,
};
use fuminel_plugin::fold;
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, Focusable, FontWeight,
    HitboxBehavior, LongPressEvent, MouseDownEvent, Pixels, Point, ScrollHandle, SharedString,
    Subscription, TouchPhase, Window, canvas, div, prelude::*, px,
};

use jiff::Zoned;

use crate::{
    activity::added, assets::PENCIL, rename::Rename, scroll::stop_at_ends, shell::is_compact,
};

/// 章と話で重ならない番号。
pub(crate) type Id = usize;

/// 章と話に共通のもの。
struct Entry {
    id: Id,
    title: String,
    /// 本文を書き換えられない。章に掛けると、中の話すべてに効く。
    locked: bool,
    /// 通読のときに出さない。通読は、まだ無い。
    hidden: bool,
    pinned: bool,
    /// 消してゴミ箱にある。消したときに一覧に出ていた名前を持つ。
    trashed: Option<SharedString>,
}

impl Entry {
    fn new(id: Id) -> Self {
        Self {
            id,
            title: String::new(),
            locked: false,
            hidden: false,
            pinned: false,
            trashed: None,
        }
    }

    fn listed(&self) -> bool {
        self.trashed.is_none()
    }

    fn mark(&mut self, mark: Mark) -> &mut bool {
        match mark {
            Mark::Pinned => &mut self.pinned,
            Mark::Locked => &mut self.locked,
            Mark::Hidden => &mut self.hidden,
        }
    }
}

/// 章と話に付ける印。
#[derive(Clone, Copy)]
enum Mark {
    Pinned,
    Locked,
    Hidden,
}

struct Chapter {
    entry: Entry,
    folded: bool,
    /// 「ピン留め済み」に出した方を畳んでいる。
    pin_folded: bool,
    episodes: Vec<Episode>,
}

impl Chapter {
    fn new(id: Id, episodes: Vec<Episode>) -> Self {
        Self {
            entry: Entry::new(id),
            folded: false,
            pin_folded: true,
            episodes,
        }
    }

    /// ゴミ箱に入れていない話。
    fn listed(&self) -> impl Iterator<Item = &Episode> {
        self.episodes.iter().filter(|e| e.entry.listed())
    }
}

struct Episode {
    entry: Entry,
    text: SharedString,
}

impl Episode {
    fn new(id: Id) -> Self {
        Self {
            entry: Entry::new(id),
            text: SharedString::default(),
        }
    }
}

/// 名前を付けていなければ、並び順の番号で呼ぶ。
fn chapter_name(index: usize, chapter: &Chapter) -> SharedString {
    name(&chapter.entry.title, index, "章")
}

/// 話の番号は、章をまたいで続ける。
fn episode_name(index: usize, episode: &Episode) -> SharedString {
    name(&episode.entry.title, index, "話")
}

fn name(title: &str, index: usize, unit: &str) -> SharedString {
    if title.is_empty() {
        format!("第{}{unit}", index + 1).into()
    } else {
        title.to_owned().into()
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

/// 利用者が一覧で話を選んだか、足した。
pub(crate) struct Selected {
    pub id: Id,
    /// 開いて、すぐ書けるようにする。
    pub write: bool,
}

/// 利用者が話のメニューで、左か右の面へ移すことを選んだ。
pub(crate) struct Sent {
    pub id: Id,
    pub left: bool,
}

/// 利用者が一覧の話をつかんだ。動かして置くのは、執筆面の側で行う。
pub(crate) struct Grabbed {
    pub id: Id,
    pub position: Point<Pixels>,
    /// 長押しでつかんだので、動かす前から引いているとみなす。
    pub moved: bool,
}

/// 本文に書いた字数。
pub(crate) struct Wrote(pub usize);

pub(crate) struct Outline {
    chapters: Vec<Chapter>,
    /// 執筆面にタブが無いときは `None`。
    selected: Option<Id>,
    /// 最後に押した章。新しい話はここに足す。話を選ぶか書き始めると外れる。
    chapter: Option<Id>,
    next: Id,
    /// 章と話に、保存していない変更が無い。保存する仕組みを作ったら、保存できたときに `true` に戻す。
    saved: bool,
    /// 最後に変えた日時。
    edited: Zoned,
    /// 書いた字数をまだ数えていない話と、その変える前の本文。
    uncounted: Option<(Id, SharedString)>,
    search: Entity<TextInput>,
    /// 行の下に出す、名前を変える欄。
    rename: Option<Rename<(Id, Place)>>,
    menu: Option<Menu>,
    scroll: ScrollHandle,
    /// 次に描くとき、足した章か話の行が見える所まで送る。
    reveal: Option<Id>,
    _search: Subscription,
}

impl EventEmitter<Selected> for Outline {}
impl EventEmitter<Grabbed> for Outline {}
impl EventEmitter<Sent> for Outline {}
impl EventEmitter<Wrote> for Outline {}

impl Outline {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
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
        Self {
            chapters: vec![Chapter::new(0, vec![Episode::new(1)])],
            selected: Some(1),
            chapter: None,
            next: 2,
            saved: true,
            edited: Zoned::now(),
            uncounted: None,
            search,
            rename: None,
            menu: None,
            scroll: ScrollHandle::new(),
            reveal: None,
            _search: events,
        }
    }

    /// 一覧で選んでいる話。いま書いている面に開いている話と同じ。
    pub fn selected(&self) -> Option<Id> {
        self.selected
    }

    /// 書く面が替わったので、選んでいる話を合わせる。
    pub fn show(&mut self, id: Option<Id>, cx: &mut Context<Self>) {
        self.selected = id;
        self.chapter = None;
        cx.notify();
    }

    /// ゴミ箱に入れていない章。
    fn listed(&self) -> impl Iterator<Item = &Chapter> {
        self.chapters.iter().filter(|c| c.entry.listed())
    }

    /// 一覧に出す名前。
    pub fn name(&self, id: Id) -> SharedString {
        let chapter = self
            .listed()
            .enumerate()
            .find(|(_, chapter)| chapter.entry.id == id)
            .map(|(index, chapter)| chapter_name(index, chapter));
        let episode = || {
            self.listed()
                .flat_map(Chapter::listed)
                .enumerate()
                .find(|(_, episode)| episode.entry.id == id)
                .map(|(index, episode)| episode_name(index, episode))
        };
        chapter.or_else(episode).unwrap_or_default()
    }

    /// 章の id と、一覧に出す名前。
    pub fn chapter_names(&self) -> Vec<(Id, SharedString)> {
        self.listed()
            .enumerate()
            .map(|(index, chapter)| (chapter.entry.id, chapter_name(index, chapter)))
            .collect()
    }

    /// 話が、ゴミ箱に入らずに一覧にある。
    pub fn has(&self, id: Id) -> bool {
        self.listed()
            .flat_map(Chapter::listed)
            .any(|episode| episode.entry.id == id)
    }

    /// 話の本文を書き換えられない。
    pub fn locked(&self, id: Id) -> bool {
        self.chapters.iter().any(|chapter| {
            let mut episodes = chapter.episodes.iter();
            episodes.any(|e| e.entry.id == id && (e.entry.locked || chapter.entry.locked))
        })
    }

    pub fn text(&self, id: Id) -> SharedString {
        self.chapters
            .iter()
            .flat_map(|chapter| &chapter.episodes)
            .find(|episode| episode.entry.id == id)
            .map(|episode| episode.text.clone())
            .unwrap_or_default()
    }

    /// 保存していない変更が無い。
    pub fn saved(&self) -> bool {
        self.saved
    }

    /// 最後に変えた日時。
    pub fn edited(&self) -> &Zoned {
        &self.edited
    }

    fn change(&mut self) {
        self.saved = false;
        self.edited = Zoned::now();
    }

    /// ゴミ箱に入れていない話の、名前と本文。
    pub fn episodes(&self) -> impl Iterator<Item = (Id, SharedString, &SharedString)> {
        self.listed()
            .flat_map(Chapter::listed)
            .enumerate()
            .map(|(index, episode)| {
                (
                    episode.entry.id,
                    episode_name(index, episode),
                    &episode.text,
                )
            })
    }

    pub fn write(&mut self, id: Id, text: SharedString, cx: &mut Context<Self>) {
        let episode = self
            .chapters
            .iter_mut()
            .flat_map(|chapter| &mut chapter.episodes)
            .find(|episode| episode.entry.id == id);
        if let Some(episode) = episode {
            let before = std::mem::replace(&mut episode.text, text);
            if self.uncounted.as_ref().is_none_or(|(of, _)| *of != id) {
                self.count(cx);
                self.uncounted = Some((id, before));
            }
            self.change();
            cx.notify();
        }
    }

    /// 書いた字数を数える。変換の途中の読みを数えないように、変換が終わってから呼ぶ。
    pub fn count(&mut self, cx: &mut Context<Self>) {
        if let Some((id, before)) = self.uncounted.take() {
            let count = added(&before, &self.text(id));
            if count > 0 {
                cx.emit(Wrote(count));
            }
        }
    }

    fn new_id(&mut self) -> Id {
        self.next += 1;
        self.next - 1
    }

    /// 足したものが検索で隠れないようにする。
    fn clear_search(&self, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| search.clear(cx));
    }

    pub fn add_chapter(&mut self, cx: &mut Context<Self>) -> Id {
        let id = self.new_id();
        self.chapters.push(Chapter::new(id, Vec::new()));
        self.chapter = Some(id);
        self.reveal = Some(id);
        self.change();
        self.clear_search(cx);
        cx.notify();
        id
    }

    /// 章の終わりに話を足す。執筆面に開くのは、呼んだ側で行う。
    pub fn add_episode(&mut self, chapter: Id, cx: &mut Context<Self>) -> Option<Id> {
        let id = self.new_id();
        let chapter = self.chapters.iter_mut().find(|c| c.entry.id == chapter)?;
        chapter.folded = false;
        chapter.episodes.push(Episode::new(id));
        self.reveal = Some(id);
        self.change();
        self.clear_search(cx);
        cx.notify();
        Some(id)
    }

    fn select(&mut self, id: Id, write: bool, cx: &mut Context<Self>) {
        self.selected = Some(id);
        self.chapter = None;
        cx.emit(Selected { id, write });
        cx.notify();
    }

    fn toggle_folded(&mut self, id: Id, place: Place, cx: &mut Context<Self>) {
        // 検索している間は、畳んだ章も開いて見せるので、見えない所で開け閉めを変えない。
        let searching = !self.search.read(cx).value().trim().is_empty();
        if let Some(chapter) = self.chapters.iter_mut().find(|c| c.entry.id == id) {
            let folded = match place {
                Place::Pinned => &mut chapter.pin_folded,
                Place::Contents => &mut chapter.folded,
            };
            *folded ^= !searching;
            self.chapter = Some(id);
            cx.notify();
        }
    }

    fn entry_mut(&mut self, id: Id) -> Option<&mut Entry> {
        self.chapters.iter_mut().find_map(|chapter| {
            if chapter.entry.id == id {
                return Some(&mut chapter.entry);
            }
            chapter
                .episodes
                .iter_mut()
                .map(|episode| &mut episode.entry)
                .find(|entry| entry.id == id)
        })
    }

    /// 印を付ける。付いていれば外す。
    fn toggle(&mut self, id: Id, mark: Mark, cx: &mut Context<Self>) {
        if let Some(entry) = self.entry_mut(id) {
            let marked = entry.mark(mark);
            *marked = !*marked;
            self.change();
            cx.notify();
        }
    }

    /// ゴミ箱に入れる。章は、中の話ごと入れる。開いているタブは、執筆面の側で閉じる。
    fn trash(&mut self, id: Id, cx: &mut Context<Self>) {
        let name = self.name(id);
        if let Some(entry) = self.entry_mut(id) {
            entry.trashed = Some(name);
            self.change();
            cx.notify();
        }
    }

    /// ゴミ箱から元の場所に戻す。話の章もゴミ箱にあれば、章も戻す。
    fn restore(&mut self, id: Id, cx: &mut Context<Self>) {
        for chapter in &mut self.chapters {
            let episode = chapter.episodes.iter_mut().find(|e| e.entry.id == id);
            if let Some(episode) = episode {
                episode.entry.trashed = None;
                chapter.folded = false;
            } else if chapter.entry.id != id {
                continue;
            }
            chapter.entry.trashed = None;
        }
        self.change();
        cx.notify();
    }

    fn start_rename(&mut self, id: Id, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.name(id);
        let Some(title) = self.entry_mut(id).map(|entry| entry.title.clone()) else {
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
        if keep
            && let Some(entry) = self.entry_mut(rename.target.0)
            && entry.title != title
        {
            entry.title = title;
            self.change();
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
        if let Some(id) = self.add_episode(chapter, cx) {
            self.select(id, true, cx);
        }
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
        let entry = self.entry_mut(id)?;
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
        // 指では重ねて出すことができないので、選んでいる話にはいつも出す。
        let button = self.menu_button(id, place, cx);
        let row = if selected || self.menu.is_some_and(|menu| menu.id == id) {
            row.trailing(button)
        } else {
            row.trailing_on_hover(button)
        };
        self.with_field(id, place, row)
    }

    /// 検索に当たる行だけを並べる。章の名前が当たれば、その章の話をすべて出す。
    ///
    /// `reveal` の行が出ていれば、その番号も返す。
    fn rows(&self, query: &str, cx: &mut Context<Self>) -> (Vec<AnyElement>, Option<usize>) {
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
            let folded = chapter.folded && query.is_empty();
            if self.reveal == Some(chapter.entry.id) {
                new = Some(rows.len());
            }
            rows.push(self.chapter_row(chapter, Place::Contents, name, folded, cx));
            if !folded {
                for (episode, name) in episodes {
                    if self.reveal == Some(episode.entry.id) {
                        new = Some(rows.len());
                    }
                    rows.push(self.episode_row(episode, Place::Contents, name, true, cx));
                }
            }
        }
        (rows, new)
    }

    /// 「ピン留め済み」に並べる行。元の場所にも、そのまま残す。
    fn pinned_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let place = Place::Pinned;
        let mut rows = Vec::new();
        let mut number = 0;
        for (index, chapter) in self.listed().enumerate() {
            let open = chapter.entry.pinned && !chapter.pin_folded;
            if chapter.entry.pinned {
                let name = chapter_name(index, chapter);
                rows.push(self.chapter_row(chapter, place, name, !open, cx));
            }
            for episode in chapter.listed() {
                // 開いた章の中に出した話は、二重に出さない。
                if open || episode.entry.pinned {
                    let name = episode_name(number, episode);
                    rows.push(self.episode_row(episode, place, name, open, cx));
                }
                number += 1;
            }
        }
        rows
    }
}

/// 行の名前。
fn row_name(name: SharedString) -> impl IntoElement {
    div().flex_1().min_w_0().truncate().child(name)
}

/// ゴミ箱に入れた章と話の一覧。
pub(crate) fn trash(outline: &Entity<Outline>, cx: &App) -> impl IntoElement + use<> {
    let mut rows = Vec::new();
    for chapter in &outline.read(cx).chapters {
        let episodes = chapter
            .episodes
            .iter()
            .map(|e| (&e.entry, IconName::FileText));
        for (entry, icon) in std::iter::once((&chapter.entry, IconName::Folder)).chain(episodes) {
            let Some(name) = entry.trashed.clone() else {
                continue;
            };
            let id = entry.id;
            let outline = outline.clone();
            rows.push(
                ListRow::new(("trashed", id))
                    .child(Icon::new(icon).size(px(14.)).color(cx.theme().text_muted))
                    .child(row_name(name))
                    .trailing(
                        IconButton::new(("restore", id), Icon::new(IconName::Undo2), "戻す")
                            .on_click(move |_, _, cx| {
                                outline.update(cx, |outline, cx| outline.restore(id, cx))
                            }),
                    ),
            );
        }
    }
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
}

/// 指では、長押ししてから話をつかむ。すぐ動かすと、一覧を送る。
fn grab_by_touch(id: Id, outline: Entity<Outline>) -> impl IntoElement {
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
        let typed = self.search.read(cx).value().to_owned();
        let (rows, new) = self.rows(&fold(&typed), cx);
        let empty = rows.is_empty().then(|| match typed.trim() {
            "" => "章がありません。上のボタンで追加できます。".to_owned(),
            typed => format!("「{typed}」に当たる章と話はありません。"),
        });
        // 検索している間は、当たった行だけを見せる。
        let pinned = if typed.trim().is_empty() {
            self.pinned_rows(cx)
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
            .child(PanelNote::new(
                "まだ保存されません。再読み込みすると消えます。",
            ))
            .children(self.menu(is_compact(window), cx))
    }
}
