//! 目次：章と話の一覧と、名前の検索。中身は作品の文書に持つ。資料を変える口も、ここにまとめる。

use std::collections::BTreeSet;

use egpui::{
    ActiveTheme, Icon, IconButton, IconButtonSize, IconName, InlineField, ListRow, PanelHeading,
    PanelNote, PopupMenu, PopupMenuItem, SearchField, TextInput, TextInputEvent,
};
use fuminel_core::{Field, Id, Mirror, Parent, Value};
use fuminel_plugin::fold;
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, Focusable, FontWeight,
    HitboxBehavior, LongPressEvent, MouseDownEvent, Pixels, Point, ScrollHandle, SharedString,
    Subscription, TouchPhase, Window, canvas, div, prelude::*, px,
};

use crate::{
    activity::added,
    assets::PENCIL,
    contents::{Chapter, Contents, Entry, Episode, chapter_name, episode_name},
    display::Display,
    document::Document,
    frame::is_compact,
    page,
    rename::Rename,
    scroll::stop_at_ends,
    tree,
};

/// 章と話に付ける印。
#[derive(Clone, Copy)]
enum Mark {
    Pinned,
    Locked,
}

impl Mark {
    fn of(self, entry: &Entry) -> bool {
        match self {
            Mark::Pinned => entry.pinned,
            Mark::Locked => entry.locked,
        }
    }

    fn field(self) -> Field {
        match self {
            Mark::Pinned => Field::Pinned,
            Mark::Locked => Field::Locked,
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

/// つかんだ話か資料を動かしているか、離した。`at` が無ければ、動かすのをやめた。
pub(crate) struct Carried {
    pub id: Id,
    pub at: Option<Point<Pixels>>,
    pub released: bool,
}

/// 利用者が章か話か資料を消した。[`crate::notices`] が、すぐ元に戻せる札を出す。
pub(crate) struct Deleted {
    pub id: Id,
    pub name: SharedString,
}

/// 利用者が章か話か資料を消そうとしている。画面の枠が、消してよいか確かめる。
pub(crate) struct AskDelete(pub Id);

/// 文書が変わった。本文だけが変わったときは、目次を描き直さずに、これだけを知らせる。
pub(crate) struct Revised;

/// 本文に書いた字数。
pub(crate) struct Wrote(pub usize);

pub(crate) struct Outline {
    document: Entity<Document>,
    /// 本棚の文書。資料のテンプレートを持つ。
    shelf: Entity<Document>,
    contents: Contents,
    /// `contents` を作ったときの、2つの文書の版。
    revision: (u64, u64),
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
    /// 最後に消したものの写し。消した直後の「元に戻す」に使う。
    deleted: Option<(Entity<Document>, fuminel_core::Deleted)>,
    /// 画像を足せなかったわけ。次に足すまで持つ。
    refused: Option<SharedString>,
    scroll: ScrollHandle,
    /// 次に描くとき、足した章か話の行が見える所まで送る。
    reveal: Option<Id>,
    _events: [Subscription; 3],
}

impl EventEmitter<Selected> for Outline {}
impl EventEmitter<Grabbed> for Outline {}
impl EventEmitter<Carried> for Outline {}
impl EventEmitter<Sent> for Outline {}
impl EventEmitter<Wrote> for Outline {}
impl EventEmitter<Revised> for Outline {}
impl EventEmitter<Deleted> for Outline {}
impl EventEmitter<AskDelete> for Outline {}

impl Outline {
    pub fn new(
        document: Entity<Document>,
        shelf: Entity<Document>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
        let changed_shelf = cx.observe(&shelf, |outline, _, cx| outline.follow(cx));
        let mut contents = Contents::new(document.read(cx).replica());
        contents.update_templates(shelf.read(cx).state());
        let selected = document
            .read(cx)
            .here()
            .filter(|id| contents.has_episode(*id));
        let selected = selected.or_else(|| contents.episodes().next().map(|(id, ..)| id));
        Self {
            revision: Self::revision(&document, &shelf, cx),
            document,
            shelf,
            contents,
            folded: BTreeSet::new(),
            pins_open: BTreeSet::new(),
            selected,
            locked_elsewhere: None,
            chapter: None,
            search,
            rename: None,
            menu: None,
            deleted: None,
            refused: None,
            scroll: ScrollHandle::new(),
            reveal: None,
            _events: [events, changed, changed_shelf],
        }
    }

    /// 文書が変わったら、一覧も合わせる。
    fn follow(&mut self, cx: &mut Context<Self>) {
        let revision = Self::revision(&self.document, &self.shelf, cx);
        let before = std::mem::replace(&mut self.revision, revision);
        if before != revision {
            let replica = self.document.read(cx).replica();
            let changed = before.0 != revision.0 && self.contents.update(replica);
            let shelf = self.shelf.read(cx).state();
            if before.1 != revision.1 && self.contents.update_templates(shelf) || changed {
                // ほかの画面で消されたら、メニューを閉じる。
                self.menu = self.menu.filter(|menu| self.shows(menu.id));
                cx.notify();
            }
            cx.emit(Revised);
        }
    }

    fn revision(document: &Entity<Document>, shelf: &Entity<Document>, cx: &App) -> (u64, u64) {
        let of = |document: &Entity<Document>| document.read(cx).replica().revision();
        (of(document), of(shelf))
    }

    pub fn document(&self) -> &Entity<Document> {
        &self.document
    }

    /// 話か資料かテンプレートを持つ文書。
    pub fn document_of(&self, id: Id) -> &Entity<Document> {
        match self.contents.is_template(id) {
            true => &self.shelf,
            false => &self.document,
        }
    }

    /// 画像を足せなかったわけ。
    pub fn refused_image(&self) -> Option<SharedString> {
        self.refused.clone()
    }

    pub fn refuse_image(&mut self, why: Option<SharedString>, cx: &mut Context<Self>) {
        if self.refused != why {
            self.refused = why;
            cx.emit(Revised);
        }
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
        self.change_in(self.document.clone(), cx, change)
    }

    fn change_in<R>(
        &mut self,
        document: Entity<Document>,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Document, &mut Context<Document>) -> R,
    ) -> R {
        let result = document.update(cx, change);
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

    /// 話の入っている章か、何か入っているフォルダ。
    pub fn has_inside(&self, id: Id) -> bool {
        let mut chapters = self.contents.chapters.iter();
        let mut materials = self.contents.materials.iter();
        chapters.any(|chapter| chapter.entry.id == id && !chapter.episodes.is_empty())
            || materials.any(|material| material.within == Some(id))
    }

    /// 一覧に出す名前。
    pub fn name(&self, id: Id) -> SharedString {
        self.contents.name(id)
    }

    /// 章の id と、一覧に出す名前。
    pub fn chapter_names(&self) -> Vec<(Id, SharedString)> {
        let chapters = self.contents.chapters.iter().enumerate();
        chapters
            .map(|(index, chapter)| (chapter.entry.id, chapter_name(index, chapter)))
            .collect()
    }

    /// 話か資料かフォルダが一覧にある。どれも、執筆面に開ける。
    pub fn has(&self, id: Id) -> bool {
        self.contents.has(id)
    }

    /// 章か話か資料が一覧にある。
    pub fn shows(&self, id: Id) -> bool {
        self.contents.entry(id).is_some()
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

    /// 話の、名前と本文。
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
        let document = self.document_of(id).clone();
        if self.change_in(document, cx, |document, cx| {
            document.write(mirror, text, cx)
        }) && typed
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

    /// 資料を足す。`folder` なら、代わりにフォルダを足す。`within` が無ければ、いちばん上に置く。
    pub fn add_material(&mut self, within: Option<Id>, folder: bool, cx: &mut Context<Self>) -> Id {
        let parent = within.map_or(Parent::Materials, Parent::Folder);
        self.change(cx, |document, cx| {
            let id = document.add(parent, cx);
            if folder {
                document.set(id, Field::Folder, Some(Value::Flag(true)), cx);
            }
            id
        })
    }

    /// `from` の名前と文を写したテンプレートを足す。`from` が無ければ、空のものを足す。
    pub fn add_template(&mut self, from: Option<Id>, cx: &mut Context<Self>) -> Id {
        let shelf = self.shelf.clone();
        let id = self.change_in(shelf, cx, |shelf, cx| shelf.add(Parent::Materials, cx));
        if let Some(from) = from {
            let title = self.contents.entry(from).map(|entry| entry.title.clone());
            self.set_title(id, title.unwrap_or_default().into(), cx);
            let text = self.document_of(from).read(cx).replica().text(from);
            self.fill_new_page(id, &page::to_template(&text), cx);
        }
        id
    }

    /// 写したあとは、テンプレートと資料を別々に書ける。
    pub fn template_text(&self, from: Id, cx: &App) -> String {
        self.document_of(from).read(cx).replica().text(from)
    }

    /// 新しい資料かテンプレートに、最初の行を並べる。
    pub fn fill_new_page(&mut self, to: Id, text: &str, cx: &mut Context<Self>) {
        let document = self.document_of(to).clone();
        self.change_in(document, cx, |document, cx| {
            let mut mirror = Mirror::new(to, document.replica());
            document.write(&mut mirror, text, cx);
        });
    }

    /// 資料かフォルダを、`to` へ移してよいか。フォルダは、自分の中には入れられない。
    pub fn may_move(&self, id: Id, to: Option<Id>) -> bool {
        let mut found = self.contents.materials.iter();
        found.any(|material| material.entry.id == id && material.within != to)
            && to.is_none_or(|to| self.contents.is_folder(to) && !self.contents.is_under(to, id))
    }

    /// 資料かフォルダを、フォルダの中の終わりへ移す。`to` が無ければ、いちばん上へ。
    pub fn move_material(&mut self, id: Id, to: Option<Id>, cx: &mut Context<Self>) {
        if self.may_move(id, to) {
            let parent = to.map_or(Parent::Materials, Parent::Folder);
            self.change(cx, |document, cx| {
                document.change(cx, |replica| replica.add(id, parent))
            });
        }
    }

    /// 空なら、名前を付けていないことにする。
    pub fn set_title(&mut self, id: Id, title: String, cx: &mut Context<Self>) {
        let title = (!title.is_empty()).then(|| Value::Text(title.into()));
        let document = self.document_of(id).clone();
        self.change_in(document, cx, |document, cx| {
            document.set(id, Field::Title, title, cx)
        });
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

    /// 消す。章は、中の話ごと消す。開いているタブは、執筆面の側で閉じる。
    pub fn delete(&mut self, id: Id, cx: &mut Context<Self>) {
        if !self.shows(id) {
            return;
        }
        let name = self.name(id);
        let document = self.document_of(id).clone();
        let deleted = self.change_in(document.clone(), cx, |document, cx| {
            document.change(cx, |replica| replica.delete(id))
        });
        self.deleted = deleted.map(|deleted| (document, deleted));
        cx.emit(Deleted { id, name });
    }

    /// 確かめる窓を出してから消す。利用者が窓を出さないことにしていれば、すぐ消す。
    pub fn ask_delete(&mut self, id: Id, cx: &mut Context<Self>) {
        match Display::get(cx).confirms {
            true => cx.emit(AskDelete(id)),
            false => self.delete(id, cx),
        }
    }

    /// 最後に消したものを、元に戻す。
    pub fn undo_delete(&mut self, cx: &mut Context<Self>) {
        if let Some((document, deleted)) = self.deleted.take() {
            self.change_in(document, cx, |document, cx| {
                document.change(cx, |replica| replica.undelete(deleted))
            });
        }
    }

    /// いまの作品を、バージョンとして残す。
    pub fn keep_version(&mut self, cx: &mut Context<Self>) {
        self.change(cx, |document, cx| {
            document.change(cx, |replica| replica.keep())
        });
    }

    /// 作品を、バージョンの中身に戻す。`only` があれば、その話か資料だけ。
    pub fn restore_version(&mut self, version: Id, only: Option<Id>, cx: &mut Context<Self>) {
        self.change(cx, |document, cx| {
            document.change(cx, |replica| replica.restore_version(version, only))
        });
    }

    /// バージョンを消す。元に戻せない。
    pub fn forget_version(&mut self, version: Id, cx: &mut Context<Self>) {
        self.change(cx, |document, cx| {
            document.change(cx, |replica| replica.forget(version))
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
        let chapters = &self.contents.chapters;
        let pressed = |c: &&Chapter| Some(c.entry.id) == self.chapter;
        let selected = |e: &Episode| Some(e.entry.id) == self.selected;
        let has_selected = |c: &&Chapter| c.episodes.iter().any(selected);
        let found = chapters.iter().find(pressed);
        let found = found.or_else(|| chapters.iter().find(has_selected));
        found.or(chapters.last()).map(|chapter| chapter.entry.id)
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
        let (locked, pinned) = (entry.locked, entry.pinned);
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
        let pin = toggle(
            pinned,
            Mark::Pinned,
            ("ピン留め", IconName::Pin),
            ("ピン留めを外す", IconName::PinOff),
        );
        let menu = PopupMenu::new("outline-menu", at);
        let menu = if self.contents.chapters.iter().any(|c| c.entry.id == id) {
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
        let (rename, delete, close) = (outline.clone(), outline.clone(), outline);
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
            .item(pin)
            .separator()
            .item(
                PopupMenuItem::new("削除")
                    .icon(Icon::new(IconName::Trash2))
                    .on_select(move |_, cx| {
                        delete.update(cx, |outline, cx| outline.ask_delete(id, cx))
                    }),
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

    /// `more` は章の中に並べるとき、その下にまだ話があるか。話だけをピン留めしたときは `None`。
    fn episode_row(
        &self,
        episode: &Episode,
        place: Place,
        name: SharedString,
        more: Option<bool>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().text_muted;
        let id = episode.entry.id;
        let selected = self.selected == Some(id);
        let row = ListRow::new(("episode", id));
        let mut row = tree::row(row, more.as_slice())
            .selected(selected && self.chapter.is_none())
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
        for (index, chapter) in self.contents.chapters.iter().enumerate() {
            let name = chapter_name(index, chapter);
            let whole = hit(&name);
            let first = number;
            number += chapter.episodes.len();
            let episodes: Vec<_> = chapter
                .episodes
                .iter()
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
                let mut episodes = episodes.into_iter();
                while let Some((episode, name)) = episodes.next() {
                    if self.reveal == Some(episode.entry.id) {
                        new = Some(rows.len());
                    }
                    let more = Some(episodes.len() > 0);
                    rows.push(self.episode_row(episode, Place::Contents, name, more, compact, cx));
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
        for (index, chapter) in self.contents.chapters.iter().enumerate() {
            let open = chapter.entry.pinned && self.pins_open.contains(&chapter.entry.id);
            if chapter.entry.pinned {
                let name = chapter_name(index, chapter);
                rows.push(self.chapter_row(chapter, place, name, !open, cx));
            }
            for (index, episode) in chapter.episodes.iter().enumerate() {
                // 開いた章の中に出した話は、二重に出さない。
                if open || episode.entry.pinned {
                    let name = episode_name(number, episode);
                    let more = open.then_some(index + 1 < chapter.episodes.len());
                    rows.push(self.episode_row(episode, place, name, more, compact, cx));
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
