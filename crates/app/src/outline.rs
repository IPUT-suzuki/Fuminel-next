//! 目次：章と話の一覧。中身は作品の文書に持つ。資料を変える口も、ここにまとめる。見た目と操作は [`tree`] が決める。

use egpui::{Icon, IconButton, IconName, PopupMenu, PopupMenuItem, ruby};
use fuminel_core::{Field, Id, Mirror, Parent, Spot, Value};
use gpui::{
    App, ClickEvent, Context, Entity, EventEmitter, Pixels, Point, SharedString, Subscription,
    Window, prelude::*,
};

use crate::{
    activity::added,
    contents::{Contents, Entry},
    display::Display,
    document::Document,
    frame::is_compact,
    tree::{self, Item, List, Menu, Tree, TreeView},
};

/// 章と話に付ける印。
#[derive(Clone, Copy)]
pub(crate) enum Mark {
    Pinned,
    Locked,
}

impl Mark {
    pub fn of(self, entry: &Entry) -> bool {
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

/// 利用者が一覧で話か資料を選んだか、足した。
pub(crate) struct Selected {
    pub id: Id,
    /// 開いて、すぐ書けるようにする。
    pub write: bool,
}

/// 選んでいる話か資料を、合わせ直した。
pub(crate) struct Shown;

/// 利用者が話か資料のメニューで、左か右の面へ移すことを選んだ。
pub(crate) struct Sent {
    pub id: Id,
    pub left: bool,
}

/// 利用者が一覧の行をつかんだ。執筆面に開くのは執筆面の側で、並べ替えるのは一覧の側で行う。
pub(crate) struct Grabbed {
    pub id: Id,
    pub position: Point<Pixels>,
    /// 長押しでつかんだので、動かす前から引いているとみなす。
    pub moved: bool,
}

/// つかんだ行を、執筆面の外で動かしているか、離した。`at` が無ければ、動かすのをやめた。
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
    /// 執筆面にタブが無いときは `None`。
    selected: Option<Id>,
    /// 開いている間に、ほかの端末でロックされた話か資料。
    locked_elsewhere: Option<Id>,
    tree: Tree,
    /// 最後に消したものの写し。消した直後の「元に戻す」に使う。
    deleted: Option<(Entity<Document>, fuminel_core::Deleted)>,
    /// 画像を足せなかったわけ。次に足すまで持つ。
    refused: Option<SharedString>,
    _events: [Subscription; 3],
}

impl EventEmitter<Selected> for Outline {}
impl EventEmitter<Shown> for Outline {}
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
        let changed = cx.observe(&document, |outline, _, cx| {
            // 自分で変えたときは、もう合わせてある。ここで変わるのは、ほかの端末が変えたとき。
            let open = outline.selected.filter(|id| !outline.locked(*id));
            outline.follow(cx);
            if let Some(id) = open.filter(|id| outline.locked(*id)) {
                outline.locked_elsewhere = Some(id);
            }
        });
        let changed_shelf = cx.observe(&shelf, |outline, _, cx| outline.follow(cx));
        let carried = cx.subscribe_self(tree::carry);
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
            selected,
            locked_elsewhere: None,
            tree: Tree::new(window, cx),
            deleted: None,
            refused: None,
            _events: [changed, changed_shelf, carried],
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
                let contents = &self.contents;
                self.tree.close_gone(|id| contents.entry(id).is_some());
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
    fn change_document<R>(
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
        self.tree.forget_pressed();
        cx.emit(Shown);
        // 本棚の「続きから」には、話だけを出す。
        let here = id.filter(|id| self.contents.has_episode(*id));
        self.document
            .update(cx, |document, cx| document.set_here(here, cx));
        cx.notify();
    }

    /// 話の入っている章か、何か入っているフォルダ。
    pub fn has_inside(&self, id: Id) -> bool {
        let mut materials = self.contents.materials.iter();
        self.contents.lines().any(|line| line.within == Some(id))
            || materials.any(|material| material.within == Some(id))
    }

    /// 一覧に出す名前。
    pub fn name(&self, id: Id) -> SharedString {
        self.contents.name(id)
    }

    /// 話か資料かフォルダが一覧にある。どれも、執筆面に開ける。
    pub fn has(&self, id: Id) -> bool {
        self.contents.has(id)
    }

    /// 章か話か資料が一覧にある。
    pub fn shows(&self, id: Id) -> bool {
        self.contents.entry(id).is_some()
    }

    /// 話か資料の本文を書き換えられない。
    pub fn locked(&self, id: Id) -> bool {
        self.contents.locked(id)
    }

    /// 開いている間に、ほかの端末でロックされた話か資料の名前。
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
            let count = added(&ruby::plain(&before), &ruby::plain(text));
            if count > 0 {
                cx.emit(Wrote(count));
            }
        }
    }

    /// 章を足して、名前を書けるようにする。
    pub fn add_chapter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.change_document(cx, |document, cx| document.add(Parent::Root, cx));
        tree::name_added(self, id, window, cx);
    }

    /// 章の終わりに話を足す。`chapter` が無ければ、章の外に置く。執筆面に開くのは、呼んだ側で行う。
    pub fn add_episode(&mut self, chapter: Option<Id>, cx: &mut Context<Self>) -> Id {
        let parent = chapter.map_or(Parent::Root, Parent::Node);
        self.change_document(cx, |document, cx| {
            let id = document.add(parent, cx);
            if chapter.is_none() {
                document.set(id, Field::Episode, Some(Value::Flag(true)), cx);
            }
            id
        })
    }

    /// 資料を足す。`folder` なら、代わりにフォルダを足す。`within` が無ければ、いちばん上に置く。
    pub fn add_material(&mut self, within: Option<Id>, folder: bool, cx: &mut Context<Self>) -> Id {
        let parent = within.map_or(Parent::Materials, Parent::Folder);
        self.change_document(cx, |document, cx| {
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
            self.copy_text(from, id, cx);
        }
        id
    }

    /// 資料かテンプレートの文を写す。写したあとは、別々に書ける。
    pub fn copy_text(&mut self, from: Id, to: Id, cx: &mut Context<Self>) {
        let text = self.document_of(from).read(cx).replica().text(from);
        let document = self.document_of(to).clone();
        self.change_in(document, cx, |document, cx| {
            let mut mirror = Mirror::new(to, document.replica());
            document.write(&mut mirror, &text, cx);
        });
    }

    /// `to` に入れてよいか。章はいちばん上だけに、話は章の中かいちばん上に置ける。フォルダは、自分の中には入れられない。
    pub fn may_move(&self, id: Id, to: Option<Id>) -> bool {
        let contents = &self.contents;
        if contents.is_chapter(id) {
            return to.is_none();
        }
        if contents.has_episode(id) {
            return to.is_none_or(|to| contents.is_chapter(to));
        }
        to.is_none_or(|to| contents.is_folder(to) && !contents.is_under(to, id))
    }

    /// 章かフォルダの中へ移す。`to` が無ければ、いちばん上へ。
    pub fn move_to(&mut self, id: Id, to: Option<Id>, spot: Spot, cx: &mut Context<Self>) {
        if !self.may_move(id, to) {
            return;
        }
        let parent = match to {
            Some(to) if self.contents.is_chapter(to) => Parent::Node(to),
            Some(to) => Parent::Folder(to),
            None if self.contents.material(id).is_some() => Parent::Materials,
            None => Parent::Root,
        };
        let loose = to.is_none() && self.contents.has_episode(id);
        self.change_document(cx, |document, cx| {
            document.change(cx, |replica| {
                if loose {
                    replica.set(id, Field::Episode, Some(Value::Flag(true)));
                }
                replica.put(id, parent, spot)
            })
        });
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
        self.tree.forget_pressed();
        cx.emit(Shown);
        cx.emit(Selected { id, write });
        cx.notify();
    }

    /// 印を付ける。付いていれば外す。
    pub fn toggle(&mut self, id: Id, mark: Mark, cx: &mut Context<Self>) {
        if let Some(entry) = self.contents.entry(id) {
            let value = (!mark.of(entry)).then_some(Value::Flag(true));
            self.change_document(cx, |document, cx| document.set(id, mark.field(), value, cx));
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
        self.change_document(cx, |document, cx| {
            document.change(cx, |replica| replica.keep())
        });
    }

    /// 作品を、バージョンの中身に戻す。`only` があれば、その話か資料だけ。
    pub fn restore_version(&mut self, version: Id, only: Option<Id>, cx: &mut Context<Self>) {
        self.change_document(cx, |document, cx| {
            document.change(cx, |replica| replica.restore_version(version, only))
        });
    }

    /// バージョンを消す。元に戻せない。
    pub fn forget_version(&mut self, version: Id, cx: &mut Context<Self>) {
        self.change_document(cx, |document, cx| {
            document.change(cx, |replica| replica.forget(version))
        });
    }

    /// いまの章に話を足して、すぐ書けるようにする。
    pub fn add_here(&mut self, cx: &mut Context<Self>) {
        let id = self.new_episode(cx);
        tree::show_added(self, id, cx);
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        self.tree.focus_search(window, cx);
    }

    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.tree.close_menu();
        cx.notify();
    }

    /// 最後に押した章か、選んでいる話の章に、話を足す。無ければ、章の外に足す。
    fn new_episode(&mut self, cx: &mut Context<Self>) -> Id {
        let holder = self.tree.holder(self);
        let chapter = holder.filter(|id| self.contents.is_chapter(*id));
        self.add_episode(chapter, cx)
    }

    /// 章と話。
    fn items(&self) -> Vec<Item> {
        let items = self.contents.lines().map(|line| Item {
            entry: line.entry.clone(),
            name: line.name,
            within: line.within,
            depth: usize::from(line.within.is_some()),
            icon: (!line.chapter).then(|| Icon::new(IconName::FileText)),
        });
        items.collect()
    }

    fn menu(&self, compact: bool, cx: &mut Context<Self>) -> Option<PopupMenu> {
        let (Menu::Item(id, place), at) = self.tree.menu()? else {
            return None;
        };
        let outline = cx.entity();
        let add = self.contents.is_chapter(id).then(|| {
            let outline = outline.clone();
            vec![
                PopupMenuItem::new("話を追加")
                    .icon(Icon::new(IconName::FilePlus))
                    .on_select(move |window, cx| {
                        outline.update(cx, |outline, cx| {
                            let id = outline.add_episode(Some(id), cx);
                            tree::name_added(outline, id, window, cx);
                        })
                    }),
            ]
        });
        let own = (add.into_iter().collect(), Vec::new());
        Some(tree::item_menu(self, (id, place), at, own, compact, cx))
    }
}

impl TreeView for Outline {
    fn tree(&self) -> &Tree {
        &self.tree
    }

    fn tree_mut(&mut self) -> &mut Tree {
        &mut self.tree
    }

    fn outline<'a>(&'a self, _: &'a App) -> &'a Outline {
        self
    }

    fn change<R>(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Outline, &mut Context<Outline>) -> R,
    ) -> R {
        change(self, cx)
    }

    fn lists(&self, id: Id, _: &App) -> bool {
        self.contents.is_chapter(id) || self.contents.has_episode(id)
    }
}

impl Render for Outline {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chapter = IconButton::new("add-chapter", Icon::new(IconName::FolderPlus), "章を追加")
            .on_click(
                cx.listener(|outline, _: &ClickEvent, window, cx| outline.add_chapter(window, cx)),
            );
        let episode = IconButton::new("add-episode", Icon::new(IconName::FilePlus), "話を追加")
            .on_click(cx.listener(|outline, _: &ClickEvent, window, cx| {
                let id = outline.new_episode(cx);
                tree::name_added(outline, id, window, cx);
            }));
        let list = List {
            title: "目次",
            add: [chapter, episode],
            items: self.items(),
            templates: None,
            none: "章も話もありません。上のボタンで追加できます。",
            kind: "章と話",
            menu: self.menu(is_compact(window), cx),
        };
        tree::render(self, list, window, cx)
    }
}
