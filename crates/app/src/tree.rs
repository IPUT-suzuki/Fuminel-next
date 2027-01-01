//! 目次と資料で使う、入れ子の一覧。見た目と操作は、すべてここで決める。
//!
//! 使う側は、並べるもの（[`List`]）と、その一覧だけにあるメニューの項目を渡す。片方だけで動きを変えない。

use std::{cell::RefCell, collections::BTreeSet, ops::Range, rc::Rc};

use egpui::{
    ActiveTheme, DropHighlight, Icon, IconButton, IconButtonSize, IconName, ListRow, PanelHeading,
    PanelNote, PopupMenu, PopupMenuItem, SearchField, TextInput, TextInputEvent,
};
use fuminel_core::{Id, Spot};
use fuminel_plugin::fold;
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Div, ElementId, Entity, Focusable,
    HitboxBehavior, LongPressEvent, MouseDownEvent, Pixels, Point, ScrollHandle, SharedString,
    Subscription, TouchPhase, Window, canvas, div, fill, point, prelude::*, px, size,
};

use crate::{
    assets::{FOLDER_OPEN, PENCIL},
    contents::Entry,
    frame::is_compact,
    outline::{Carried, Grabbed, Mark, Outline, Sent},
    rename::Rename,
    scroll::stop_at_ends,
};

/// 1つ中に入るごとの字下げと、字下げを増やすのをやめる深さ。
const STEP: f32 = 12.;
const DEEPEST: usize = 6;
/// 行を包む枠の名前。中の「…」を、カーソルを乗せている間だけ見せるのに使う。
pub(crate) const ROW: &str = "tree-row";

/// 一覧の中で、行を出している所。同じ章や話を2か所に出すことがある。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Place {
    /// 引いて並べ替えられる、もとの一覧。
    List,
    /// 「ピン留め済み」。入れ物は、初めは畳んでおく。
    Pinned,
    /// 資料の「テンプレート」。
    Templates,
}

/// 一覧に並べるもの。入れ物（章かフォルダ）のすぐ後ろに、その中のものを並べる。
#[derive(Clone)]
pub(crate) struct Item {
    pub entry: Entry,
    pub name: SharedString,
    /// 入っている入れ物。いちばん上にあれば `None`。
    pub within: Option<Id>,
    pub depth: usize,
    /// 話や資料の印。入れ物は、矢印とフォルダの印を出すので `None`。
    pub icon: Option<Icon>,
}

/// 一覧の下に付ける、別の見出しの並び。
pub(crate) struct Section {
    pub title: &'static str,
    pub add: Option<IconButton>,
    pub items: Vec<Item>,
}

/// 一覧に出すもの。
pub(crate) struct List {
    pub title: &'static str,
    /// 見出しの右に並べる、足すボタン。
    pub add: [IconButton; 2],
    pub items: Vec<Item>,
    pub templates: Option<Section>,
    /// 何も無いときの文。
    pub none: &'static str,
    /// 検索に当たらなかったときに呼ぶ名前。
    pub kind: &'static str,
    pub menu: Option<PopupMenu>,
}

/// 開いているメニュー。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Menu {
    Item(Id, Place),
    /// 足すボタンのメニュー。何から始めるかを選ぶ。
    New,
}

/// 一覧の、いまの様子。
pub(crate) struct Tree {
    search: Entity<TextInput>,
    /// 畳んでいる入れ物と、「ピン留め済み」で開いている入れ物。
    folded: BTreeSet<Id>,
    pins_open: BTreeSet<Id>,
    /// 最後に押した入れ物。新しいものはここに足す。空いた所を押したら `Some(None)`。話か資料を選ぶと外れる。
    pressed: Option<Option<Id>>,
    /// 名前を変えている欄。
    rename: Option<Rename<(Id, Place)>>,
    /// 開く場所は、窓の左上から測る。
    menu: Option<(Menu, Point<Pixels>)>,
    scroll: ScrollHandle,
    /// 次に描くとき、足した行が見える所まで送る。
    reveal: Option<Id>,
    sorting: Sorting,
    _search: Subscription,
}

/// [`Tree`] を出す画面。
pub(crate) trait TreeView: Render + Sized {
    fn tree(&self) -> &Tree;
    fn tree_mut(&mut self) -> &mut Tree;
    /// 一覧のもとになる、作品の中身。
    fn outline<'a>(&'a self, cx: &'a App) -> &'a Outline;
    fn change<R>(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Outline, &mut Context<Outline>) -> R,
    ) -> R;
    /// この一覧に並ぶもの。
    fn lists(&self, id: Id, cx: &App) -> bool;
}

impl Tree {
    pub fn new<V: TreeView>(window: &mut Window, cx: &mut Context<V>) -> Self {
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
            search,
            folded: BTreeSet::new(),
            pins_open: BTreeSet::new(),
            pressed: None,
            rename: None,
            menu: None,
            scroll: ScrollHandle::new(),
            reveal: None,
            sorting: Sorting::default(),
            _search: events,
        }
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.search.focus_handle(cx), cx);
    }

    /// 話か資料が選ばれたので、入れ物を押していたことを忘れる。
    pub fn forget_pressed(&mut self) {
        self.pressed = None;
    }

    /// 新しいものを足す入れ物。最後に押した入れ物か、選んでいる話や資料の入れ物。
    pub fn holder(&self, outline: &Outline) -> Option<Id> {
        outline.contents().holder(self.lit(outline)?)
    }

    /// 目立たせる行。
    fn lit(&self, outline: &Outline) -> Option<Id> {
        self.pressed.unwrap_or(outline.selected())
    }

    /// 入れ物を開いて、中を見せているか。
    pub fn is_open(&self, id: Id, place: Place) -> bool {
        match place {
            Place::Pinned => self.pins_open.contains(&id),
            _ => !self.folded.contains(&id),
        }
    }

    pub fn menu(&self) -> Option<(Menu, Point<Pixels>)> {
        self.menu
    }

    pub fn open_menu(&mut self, menu: Menu, at: Point<Pixels>) {
        self.menu = Some((menu, at));
    }

    pub fn close_menu(&mut self) {
        self.menu = None;
    }

    /// ほかの画面で消されたものなら、メニューを閉じる。
    pub fn close_gone(&mut self, shows: impl Fn(Id) -> bool) {
        self.menu
            .take_if(|(menu, _)| matches!(menu, Menu::Item(id, _) if !shows(*id)));
    }

    /// 「ピン留め済み」に並べるもの。元の場所にも、そのまま残す。
    fn pinned(&self, items: &[Item]) -> Vec<Item> {
        let mut found = Vec::new();
        // 開いた入れ物の中に出したものは、二重に出さない。
        let mut shown = BTreeSet::new();
        for (at, top) in items.iter().enumerate() {
            if !top.entry.pinned || shown.contains(&top.entry.id) {
                continue;
            }
            let closes =
                |item: &Item| item.icon.is_none() && !self.is_open(item.entry.id, Place::Pinned);
            found.push(Item {
                depth: 0,
                ..top.clone()
            });
            let mut closed = closes(top).then_some(top.depth);
            let inside = items[at + 1..].iter();
            for item in inside.take_while(|item| item.depth > top.depth) {
                closed = closed.filter(|depth| item.depth > *depth);
                if closed.is_none() {
                    shown.insert(item.entry.id);
                    found.push(Item {
                        depth: item.depth - top.depth,
                        ..item.clone()
                    });
                    closed = closes(item).then_some(item.depth);
                }
            }
        }
        found
    }

    fn query(&self, cx: &App) -> String {
        fold(self.search.read(cx).value().trim())
    }

    /// 検索に当たる行と、その入れ物だけを残す。入れ物が当たれば、中もすべて残す。検索していなければ、畳んだ中を除く。
    fn shown(&self, items: Vec<Item>, query: &str) -> Vec<Item> {
        // 残す入れ物の中にいる間の、その入れ物の深さ。
        let mut inside: Option<usize> = None;
        let mut keep: Vec<bool> = Vec::with_capacity(items.len());
        if query.is_empty() {
            for item in &items {
                inside = inside.filter(|depth| item.depth > *depth);
                keep.push(inside.is_none());
                if inside.is_none() && self.folded.contains(&item.entry.id) {
                    inside = Some(item.depth);
                }
            }
        } else {
            for (at, item) in items.iter().enumerate() {
                inside = inside.filter(|depth| item.depth > *depth);
                let hit = fold(&item.name).contains(query);
                keep.push(hit || inside.is_some());
                if hit {
                    inside = inside.or(Some(item.depth));
                    // 外側の入れ物も出す。
                    let mut depth = item.depth;
                    for before in (0..at).rev() {
                        if items[before].depth < depth {
                            depth = items[before].depth;
                            keep[before] = true;
                        }
                    }
                }
            }
        }
        let mut keep = keep.into_iter();
        items
            .into_iter()
            .filter(|_| keep.next() == Some(true))
            .collect()
    }
}

/// 足したものを見せて選ぶ。入れ物なら押したことにし、話か資料なら開いて書けるようにする。
pub(crate) fn show_added<V: TreeView>(view: &mut V, id: Id, cx: &mut Context<V>) {
    let search = view.tree().search.clone();
    search.update(cx, |search, cx| search.clear(cx));
    let contents = view.outline(cx).contents();
    let holds = contents.holder(id) == Some(id);
    let up = std::iter::successors(contents.parent(id), |id| contents.parent(*id));
    let up: Vec<Id> = up.collect();
    let tree = view.tree_mut();
    tree.folded.retain(|id| !up.contains(id));
    tree.reveal = Some(id);
    if holds {
        tree.pressed = Some(Some(id));
    } else {
        view.change(cx, |outline, cx| outline.select(id, true, cx));
    }
    cx.notify();
}

/// 一覧から足したものを見せて、名前を書けるようにする。話と資料は、名前を決めると本文を書き始められる。
pub(crate) fn name_added<V: TreeView>(
    view: &mut V,
    id: Id,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    show_added(view, id, cx);
    let contents = view.outline(cx).contents();
    let holds = contents.holder(id) == Some(id);
    let place = match contents.is_template(id) {
        true => Place::Templates,
        false => Place::List,
    };
    // 狭い窓では、開いた話や資料が一覧を隠す。
    if holds || !is_compact(window) {
        cx.on_next_frame(window, move |view, window, cx| {
            start_rename(view, id, place, window, cx);
            if let Some(rename) = view.tree_mut().rename.as_mut().filter(|_| holds) {
                // 名前を決めたあと、押したボタンに焦点が戻ると、その吹き出しが出たままになる。
                rename.forget_before();
            }
        });
    }
}

fn start_rename<V: TreeView>(
    view: &mut V,
    id: Id,
    place: Place,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let outline = view.outline(cx);
    let Some(entry) = outline.contents().entry(id) else {
        return;
    };
    let (title, shown) = (entry.title.to_string(), outline.name(id));
    let rename = Rename::start((id, place), title, shown, end_rename, window, cx);
    view.tree_mut().rename = Some(rename);
    cx.notify();
}

/// 欄を閉じる。`keep` なら書いた名前にし、`back` なら焦点を元の所へ戻す。
fn end_rename<V: TreeView>(
    view: &mut V,
    keep: bool,
    back: bool,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    // 閉じて欄が消えるときにも Blur が届く。
    let Some(rename) = view.tree_mut().rename.take() else {
        return;
    };
    let title = rename.title(cx);
    if keep {
        view.change(cx, |outline, cx| {
            outline.set_title(rename.target.0, title, cx)
        });
    }
    if back {
        rename.give_back(window, cx);
    }
    cx.notify();
}

/// 引いているものを、離すと入る所を示す。離したら、そこへ移す。
pub(crate) fn carry<V: TreeView>(view: &mut V, carried: &Carried, cx: &mut Context<V>) {
    let id = carried.id;
    let at = carried
        .at
        .filter(|at| view.tree().scroll.bounds().contains(at) && view.lists(id, cx));
    let mut sorting = std::mem::take(&mut view.tree_mut().sorting);
    let outline = view.outline(cx);
    let accepts = |within| outline.may_move(id, within);
    let (landing, changed) = sorting.carry(id, at, carried.released, accepts);
    view.tree_mut().sorting = sorting;
    if let (true, Some(landing)) = (carried.released, landing) {
        put(view, id, landing.within, landing.spot, cx);
    }
    if changed {
        cx.notify();
    }
}

/// `to` の中へ移し、移した所を開いて見せる。`to` が無ければ、いちばん上へ。
fn put<V: TreeView>(view: &mut V, id: Id, to: Option<Id>, spot: Spot, cx: &mut Context<V>) {
    if let Some(holder) = to {
        view.tree_mut().folded.remove(&holder);
    }
    view.change(cx, |outline, cx| outline.move_to(id, to, spot, cx));
    cx.notify();
}

/// 「章へ移動」か「フォルダへ移動」。入れられる所が無ければ出さない。
fn move_item<V: TreeView>(view: &V, id: Id, cx: &mut Context<V>) -> Option<PopupMenuItem> {
    let outline = view.outline(cx);
    let contents = outline.contents();
    let (label, top, holders) = match contents.has_episode(id) {
        true => ("章へ移動", "章の外", contents.chapters()),
        false => ("フォルダへ移動", "フォルダの外", contents.folders()),
    };
    let holders = holders.into_iter();
    let holders: Vec<_> = holders
        .filter(|(to, ..)| outline.may_move(id, Some(*to)))
        .collect();
    if holders.is_empty() {
        return None;
    }
    let within = contents.parent(id);
    let tree = cx.entity();
    let item = |to: Option<Id>, label: SharedString| {
        let tree = tree.clone();
        PopupMenuItem::new(label)
            .checked(within == to)
            .on_select(move |_, cx| tree.update(cx, |view, cx| put(view, id, to, Spot::End, cx)))
    };
    let holders = holders.into_iter().map(|(to, depth, name)| {
        let name = format!("{}{name}", "　".repeat(depth));
        item(Some(to), name.into())
    });
    let places = std::iter::once(item(None, top.into())).chain(holders);
    Some(
        PopupMenuItem::new(label)
            .icon(Icon::new(IconName::FolderInput))
            .submenu(places),
    )
}

/// 行を押した。入れ物は開け閉めし、話と資料は開く。2度押すと、名前を変える。
fn click<V: TreeView>(
    view: &mut V,
    id: Id,
    place: Place,
    holds: bool,
    event: &ClickEvent,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    if holds {
        // 検索している間は、畳んだ中も開いて見せるので、見えない所で開け閉めを変えない。
        let searching = !view.tree().query(cx).is_empty();
        let tree = view.tree_mut();
        if !searching {
            let marked = match place {
                Place::Pinned => &mut tree.pins_open,
                _ => &mut tree.folded,
            };
            // ダブルクリックでは、1回目で変えた開け閉めを元に戻す。
            if !marked.remove(&id) {
                marked.insert(id);
            }
        }
        tree.pressed = Some(Some(id));
    }
    if event.click_count() == 2 {
        start_rename(view, id, place, window, cx);
    } else if !holds {
        view.change(cx, |outline, cx| outline.select(id, false, cx));
    }
    cx.notify();
}

fn grab<V: TreeView>(
    view: &mut V,
    id: Id,
    position: Point<Pixels>,
    moved: bool,
    cx: &mut Context<V>,
) {
    view.change(cx, |_, cx| {
        cx.emit(Grabbed {
            id,
            position,
            moved,
        })
    });
}

/// ロックとピン留めを、付けるか外す。
fn mark_items<V: TreeView>(view: &V, id: Id, cx: &mut Context<V>) -> Vec<PopupMenuItem> {
    let Some(entry) = view.outline(cx).contents().entry(id) else {
        return Vec::new();
    };
    let tree = cx.entity();
    let item = |mark: Mark, set: (&str, IconName), unset: (&str, IconName)| {
        let tree = tree.clone();
        let (label, icon) = if mark.of(entry) { unset } else { set };
        PopupMenuItem::new(label.to_owned())
            .icon(Icon::new(icon))
            .on_select(move |_, cx| {
                tree.update(cx, |view, cx| {
                    view.change(cx, |outline, cx| outline.toggle(id, mark, cx))
                })
            })
    };
    vec![
        item(
            Mark::Locked,
            ("ロック", IconName::Lock),
            ("ロックを外す", IconName::LockOpen),
        ),
        item(
            Mark::Pinned,
            ("ピン留め", IconName::Pin),
            ("ピン留めを外す", IconName::PinOff),
        ),
    ]
}

/// 行のメニュー。`own` は、その一覧だけにある項目で、名前を変える前と後に並べる。
///
/// 前に並べるものが無ければ、分割して移動を出す。
pub(crate) fn item_menu<V: TreeView>(
    view: &V,
    (id, place): (Id, Place),
    at: Point<Pixels>,
    own: (Vec<Vec<PopupMenuItem>>, Vec<PopupMenuItem>),
    compact: bool,
    cx: &mut Context<V>,
) -> PopupMenu {
    let (mut before, mut after) = own;
    if place != Place::Templates {
        let marks = mark_items(view, id, cx);
        after.splice(..0, move_item(view, id, cx).into_iter().chain(marks));
    }
    let view = cx.entity();
    // 狭い窓には、面を1つしか出せない。
    if before.is_empty() && !compact {
        let send = |label: &str, icon: IconName, left: bool| {
            let view = view.clone();
            PopupMenuItem::new(label.to_owned())
                .icon(Icon::new(icon))
                .on_select(move |_, cx| {
                    view.update(cx, |view, cx| {
                        view.change(cx, |_, cx| cx.emit(Sent { id, left }))
                    })
                })
        };
        before.push(vec![
            PopupMenuItem::new("分割して移動")
                .icon(Icon::new(IconName::Columns2))
                .submenu([
                    send("左", IconName::ArrowLeft, true),
                    send("右", IconName::ArrowRight, false),
                ]),
        ]);
    }
    let menu = PopupMenu::new("tree-menu", at);
    let menu = before
        .into_iter()
        .fold(menu, |menu, group| menu.items(group).separator());
    let (rename, trash) = (view.clone(), view);
    // テンプレートは、ゴミ箱に入れずに消す。
    let away = match place {
        Place::Templates => "削除",
        _ => "ゴミ箱に移動",
    };
    let menu = menu
        .item(
            PopupMenuItem::new("名前を変更")
                .icon(Icon::path(PENCIL))
                .on_select(move |window, cx| {
                    rename.update(cx, |view, cx| start_rename(view, id, place, window, cx))
                }),
        )
        .items(after)
        .separator()
        .item(
            PopupMenuItem::new(away)
                .icon(Icon::new(IconName::Trash2))
                .on_select(move |_, cx| {
                    trash.update(cx, |view, cx| {
                        view.change(cx, |outline, cx| outline.ask_trash(id, cx))
                    })
                }),
        );
    closing(menu, cx)
}

/// 閉じたら、開いていたことを忘れるメニュー。
pub(crate) fn closing<V: TreeView>(menu: PopupMenu, cx: &mut Context<V>) -> PopupMenu {
    let view = cx.entity();
    menu.on_close(move |_, cx| {
        view.update(cx, |view, cx| {
            view.tree_mut().close_menu();
            cx.notify();
        })
    })
}

/// 一覧の面。
pub(crate) fn render<V: TreeView>(
    view: &mut V,
    list: List,
    window: &mut Window,
    cx: &mut Context<V>,
) -> impl IntoElement + use<V> {
    let compact = is_compact(window);
    let tree = view.tree();
    let query = tree.query(cx);
    // 検索している間は、ピン留めしたものを分けて出さない。
    let pinned = match query.is_empty() {
        true => tree.pinned(&list.items),
        false => Vec::new(),
    };
    let items = tree.shown(list.items, &query);
    let hit = |item: &Item| fold(&item.name).contains(&query);
    // 検索している間は、当たったときだけ出す。
    let templates = list.templates.map(|mut section| {
        section.items.retain(hit);
        section
    });
    let templates = templates.filter(|section| query.is_empty() || !section.items.is_empty());
    let found = templates.is_some() && !query.is_empty();
    let empty = (items.is_empty() && !found).then(|| match query.is_empty() {
        true => list.none.to_owned(),
        false => {
            let typed = tree.search.read(cx).value().trim();
            format!("「{typed}」に当たる{}はありません。", list.kind)
        }
    });
    if let Some(at) = items
        .iter()
        .position(|item| Some(item.entry.id) == tree.reveal)
    {
        let before = usize::from(!pinned.is_empty());
        tree.scroll.scroll_to_item(before + at);
    }
    let sorted = items.iter().map(|item| Row {
        id: item.entry.id,
        within: item.within,
        depth: item.depth,
        open: item
            .icon
            .is_none()
            .then(|| !query.is_empty() || tree.is_open(item.entry.id, Place::List)),
    });
    let sorted = sorted.collect();
    let tree = view.tree_mut();
    tree.reveal = None;
    tree.sorting.begin(sorted);

    let searching = !query.is_empty();
    let pinned = (!pinned.is_empty()).then(|| {
        div()
            // 同じものを下にも出すので、行の id を分ける。
            .id("pinned")
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(PanelHeading::new("ピン留め済み"))
            .children(rows(view, pinned, Place::Pinned, searching, compact, cx))
            .child(divider(cx))
    });
    let rows_of_list = rows(view, items, Place::List, searching, compact, cx);
    let templates = templates.map(|section| {
        let heading = PanelHeading::new(section.title);
        let heading = match section.add {
            Some(add) => heading.trailing(add),
            None => heading,
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(divider(cx))
            .child(heading)
            .children(rows(
                view,
                section.items,
                Place::Templates,
                searching,
                compact,
                cx,
            ))
    });
    // 空いた所を押すと、何も押していないことにする。
    let blank = div()
        .id("blank")
        .flex_1()
        .min_h(px(24.))
        .on_click(cx.listener(|view, _, _, cx| {
            view.tree_mut().pressed = Some(None);
            cx.notify();
        }));
    let tree = view.tree();
    let heading = list
        .add
        .into_iter()
        .fold(PanelHeading::new(list.title), |heading, button| {
            heading.trailing(button)
        });
    div()
        .size_full()
        .px(px(8.))
        .pt(px(6.))
        .pb(px(8.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .text_size(px(13.))
        .child(SearchField::new(&tree.search).clear_label("検索をやめる"))
        .child(heading)
        .child(
            div()
                .id("tree")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&tree.scroll)
                // 焦点の枠は行の外側に出るので、端で切れないように広げる。
                .mx(px(-4.))
                .mt(px(-4.))
                .p(px(4.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(pinned)
                .children(rows_of_list)
                .children(empty.map(PanelNote::new))
                .children(templates)
                .child(blank),
        )
        .child(stop_at_ends(&tree.scroll))
        .children(list.menu)
}

fn rows<V: TreeView>(
    view: &V,
    items: Vec<Item>,
    place: Place,
    searching: bool,
    compact: bool,
    cx: &mut Context<V>,
) -> Vec<AnyElement> {
    let lit = view.tree().lit(view.outline(cx));
    let open = |item: &Item| searching || view.tree().is_open(item.entry.id, place);
    let lines = items
        .iter()
        .map(|item| (item.depth, item.icon.is_none() && open(item)));
    let at = items.iter().position(|item| lit == Some(item.entry.id));
    let guides = Guides::new(&lines.collect::<Vec<_>>(), at);
    let rows = items.into_iter().enumerate().map(|(at, item)| {
        let look = Look {
            open: open(&item),
            lit: lit == Some(item.entry.id),
            compact,
        };
        let guide = guides.of(at);
        item_row(view, item, place, guide, look, cx)
    });
    rows.collect()
}

struct Look {
    open: bool,
    lit: bool,
    compact: bool,
}

fn item_row<V: TreeView>(
    view: &V,
    item: Item,
    place: Place,
    guide: Option<usize>,
    look: Look,
    cx: &mut Context<V>,
) -> AnyElement {
    let tree = view.tree();
    let id = item.entry.id;
    let holds = item.icon.is_none();
    let finish = |row: ListRow, cx: &App| match place {
        Place::List => tree.sorting.wrap(id, row, cx).group(ROW).into_any_element(),
        _ => div().flex_none().group(ROW).child(row).into_any_element(),
    };
    let row = base_row(
        ("item", id),
        item.icon,
        look.open,
        look.lit,
        (item.depth, guide),
        cx,
    );
    let rename = tree.rename.as_ref();
    if let Some(rename) = rename.filter(|rename| rename.target == (id, place)) {
        return finish(row.child(rename.field()), cx);
    }
    let mut row = row
        .child(row_name(item.name))
        .on_click(cx.listener(move |view, event: &ClickEvent, window, cx| {
            click(view, id, place, holds, event, window, cx)
        }))
        .on_press(cx.listener(move |view, event: &MouseDownEvent, _, cx| {
            grab(view, id, event.position, false, cx)
        }))
        .on_menu(cx.listener(move |view, event: &MouseDownEvent, _, cx| {
            view.tree_mut()
                .open_menu(Menu::Item(id, place), event.position);
            cx.notify();
        }))
        .children((!holds).then(|| grab_by_touch(id, cx.entity())));
    for mark in marks(&item.entry, cx) {
        row = row.trailing(mark);
    }
    let button = IconButton::new(("menu", id), Icon::new(IconName::Ellipsis), "メニュー").on_click(
        cx.listener(move |view, event: &ClickEvent, _, cx| {
            view.tree_mut()
                .open_menu(Menu::Item(id, place), event.position());
            cx.notify();
        }),
    );
    // 指では重ねて出すことができないので、選んでいる行と狭い窓では、いつも出す。
    let menu = matches!(tree.menu, Some((Menu::Item(of, _), _)) if of == id);
    let shown = look.compact || look.lit || menu;
    finish(row.trailing(menu_button(button, shown)), cx)
}

/// 行の「…」。`shown` でなければ、`ROW` の枠にカーソルを乗せている間だけ見せる。
///
/// `ListRow::trailing_on_hover` は、見せない間は部品ごと消すので、乗せたままキーを押すと、
/// カーソルが離れたことが伝わらず、吹き出しが残る。ここでは透明にするだけにする。
pub(crate) fn menu_button(button: IconButton, shown: bool) -> Div {
    div().child(button).when(!shown, |button| {
        button
            .opacity(0.)
            .group_hover(ROW, |button| button.opacity(1.))
    })
}

/// 名前を入れる前の行。入れ物は `icon` を `None` にし、開いているかを、矢印とフォルダの印で示す。
///
/// 話と資料にも矢印の分の空きを取り、同じ深さの印と名前をそろえる。`guide` は、深さと、濃くする縦線の階層。
pub(crate) fn base_row(
    key: impl Into<ElementId>,
    icon: Option<Icon>,
    open: bool,
    lit: bool,
    guide: (usize, Option<usize>),
    cx: &App,
) -> ListRow {
    let theme = cx.theme();
    let (depth, active) = guide;
    let holds = icon.is_none();
    let (arrow, folder) = match open {
        true => (IconName::ChevronDown, Icon::path(FOLDER_OPEN)),
        false => (IconName::ChevronRight, Icon::new(IconName::Folder)),
    };
    let arrow = Icon::new(arrow).size(px(14.)).color(theme.text_muted);
    ListRow::new(key)
        .selected(lit)
        .pl(px(indent(depth)))
        .gap(px(4.))
        .when(holds, |row| row.text_color(theme.text_primary))
        .children((depth > 0).then(|| guide_lines(depth.min(DEEPEST), active)))
        .child(
            div()
                .flex_none()
                .size(px(14.))
                .children(holds.then_some(arrow)),
        )
        .child(icon.unwrap_or(folder).size(px(14.)).color(theme.text_muted))
}

/// 付いている印。押すと外す。
fn marks<V: TreeView>(entry: &Entry, cx: &mut Context<V>) -> Vec<IconButton> {
    let id = entry.id;
    let marks = [
        (Mark::Pinned, "pinned", IconName::Pin, "ピン留めを外す"),
        (Mark::Locked, "locked", IconName::Lock, "ロックを外す"),
    ];
    let marks = marks.into_iter().filter(|(mark, ..)| mark.of(entry));
    marks
        .map(|(mark, key, icon, label)| {
            IconButton::new((key, id), Icon::new(icon), label)
                .size(IconButtonSize::Sm)
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.change(cx, |outline, cx| outline.toggle(id, mark, cx))
                }))
        })
        .collect()
}

/// 行の名前。
pub(crate) fn row_name(name: SharedString) -> impl IntoElement {
    div().flex_1().min_w_0().truncate().child(name)
}

/// 指では、長押ししてからつかむ。すぐ動かすと、一覧を送る。
fn grab_by_touch<V: TreeView>(id: Id, view: Entity<V>) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
                if phase.bubble() && event.phase == TouchPhase::Started && hitbox.is_hovered(window)
                {
                    window.prevent_default();
                    view.update(cx, |view, cx| grab(view, id, event.position, true, cx));
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

fn indent(depth: usize) -> f32 {
    6. + STEP * depth.min(DEEPEST) as f32
}

/// 外側の入れ物の矢印の真下に通す、縦線。行の間の隙間もつなぐ。
fn guide_lines(depth: usize, active: Option<usize>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let theme = cx.theme();
            let (line, strong) = (theme.border, theme.text_muted.opacity(0.6));
            for level in 0..depth {
                let x = bounds.left() + px(indent(level) + 7.);
                let top = bounds.top() - px(2.);
                let color = if active == Some(level) { strong } else { line };
                let line = Bounds::new(point(x, top), size(px(1.), bounds.bottom() - top));
                window.paint_quad(fill(line, color));
            }
        },
    )
    .absolute()
    .inset_0()
}

/// 選んでいる行のある入れ物の縦線を、濃くする。選んでいるのが開いた入れ物なら、その中の線。
pub(crate) struct Guides {
    rows: Range<usize>,
    level: usize,
}

impl Guides {
    /// `rows` は、見せている行の深さと、開いた入れ物か。`lit` は、選んでいる行。
    pub fn new(rows: &[(usize, bool)], lit: Option<usize>) -> Self {
        let depth = |at: usize| rows[at].0;
        let inside = |at: usize| {
            let under = rows[at + 1..].iter();
            at + 1..at + 1 + under.take_while(|row| row.0 > depth(at)).count()
        };
        let holder = lit.and_then(|lit| match rows[lit].1 && !inside(lit).is_empty() {
            true => Some(lit),
            false => (0..lit).rev().find(|at| depth(*at) < depth(lit)),
        });
        Self {
            rows: holder.map_or(0..0, inside),
            level: holder.map_or(0, depth),
        }
    }

    /// `at` 番目の行で、濃くする線の階層。
    pub fn of(&self, at: usize) -> Option<usize> {
        self.rows.contains(&at).then_some(self.level)
    }
}

/// 一覧を区切る、薄い線。
pub(crate) fn divider(cx: &App) -> Div {
    div().flex_none().h(px(1.)).my(px(6.)).bg(cx.theme().border)
}

/// 引いて並べ替えるときに見る、一覧に出している行。
#[derive(Clone, Copy)]
struct Row {
    id: Id,
    /// 入っている章かフォルダ。いちばん上にあれば `None`。
    within: Option<Id>,
    depth: usize,
    /// 章とフォルダなら、開いて中を見せているか。話と資料なら `None`。
    open: Option<bool>,
}

/// 引いているものを離すと入る所。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Landing {
    within: Option<Id>,
    spot: Spot,
    mark: Sign,
}

/// 入る所の示し方。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sign {
    /// 章かフォルダの中に入るので、その行を囲む。
    Inside(Id),
    /// 行と行の間に入るので、`row` の上か下に線を引く。
    Line { row: Id, below: bool, depth: usize },
}

type Places = Rc<RefCell<Vec<(Id, Bounds<Pixels>)>>>;

/// 一覧の行を、引いて並べ替える。
#[derive(Default)]
struct Sorting {
    /// 上から順に並べた、出している行。
    rows: Vec<Row>,
    /// 描いた行の場所。
    places: Places,
    landing: Option<Landing>,
}

impl Sorting {
    /// 描き始めるときに、出す行を覚え直す。
    fn begin(&mut self, rows: Vec<Row>) {
        self.rows = rows;
        self.places.borrow_mut().clear();
    }

    /// `held` を `at` まで引いた。`accepts` は、章かフォルダの中（`None` はいちばん上）に入れてよいか。
    /// 入る所を返し、示し方が変わったら `true`。
    fn carry(
        &mut self,
        held: Id,
        at: Option<Point<Pixels>>,
        released: bool,
        accepts: impl Fn(Option<Id>) -> bool,
    ) -> (Option<Landing>, bool) {
        let found = at.and_then(|at| {
            let places = self.places.borrow();
            // 行の間の隙間も、どちらかの行に入れる。
            let hit = places.iter().find(|(_, bounds)| {
                (bounds.top() - px(1.)..bounds.bottom() + px(1.)).contains(&at.y)
            });
            let hit = hit.map(|(id, bounds)| {
                let down = (at.y - bounds.top()) / bounds.size.height;
                (*id, down)
            });
            let below = places.iter().all(|(_, bounds)| bounds.bottom() <= at.y);
            if hit.is_none() && !below {
                return None;
            }
            landing(&self.rows, held, hit, accepts)
        });
        let shown = found.filter(|_| !released);
        let before = std::mem::replace(&mut self.landing, shown);
        (found, before != shown)
    }

    /// 行に、場所を覚える仕掛けと、入る所の印を重ねる。
    fn wrap(&self, id: Id, row: ListRow, cx: &App) -> Div {
        let places = self.places.clone();
        let mark = self.landing.and_then(|landing| match landing.mark {
            Sign::Inside(row) if row == id => {
                Some(DropHighlight::new().absolute().inset_0().into_any_element())
            }
            Sign::Line { row, below, depth } if row == id => {
                Some(line(below, depth, cx).into_any_element())
            }
            _ => None,
        });
        div()
            .relative()
            .flex_none()
            .child(row)
            .child(
                canvas(
                    move |bounds, _, _| places.borrow_mut().push((id, bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .children(mark)
    }
}

/// 行と行の間に引く線。
fn line(below: bool, depth: usize, cx: &App) -> AnyElement {
    div()
        .absolute()
        .left(px(indent(depth)))
        .right_0()
        .h(px(2.))
        .map(|line| match below {
            true => line.bottom(px(-2.)),
            false => line.top(px(-2.)),
        })
        .rounded(px(1.))
        .bg(cx.theme().indicator_active)
        .into_any_element()
}

/// `hit` は、カーソルのある行と、その行のどこまで下か（0〜1）。行の下の空いた所なら `None`。
fn landing(
    rows: &[Row],
    held: Id,
    hit: Option<(Id, f32)>,
    accepts: impl Fn(Option<Id>) -> bool,
) -> Option<Landing> {
    let at = |id: Id| rows.iter().position(|row| row.id == id);
    let Some((id, down)) = hit else {
        let last = rows.last()?;
        let mark = Sign::Line {
            row: last.id,
            below: true,
            depth: 0,
        };
        let end = Landing {
            within: None,
            spot: Spot::End,
            mark,
        };
        return (accepts(None) && !stays(rows, held, end)).then_some(end);
    };
    let mut target = at(id)?;
    let mut before = down < 0.5;
    let row = rows[target];
    if let Some(open) = row.open.filter(|_| accepts(Some(id))) {
        // 隣にも置けるなら、行の上下の端は隣、真ん中は中。開いていれば、すぐ下は中になる。
        let beside = accepts(row.within) && (down < 0.25 || down > 0.75 && !open);
        if !beside {
            let inside = Landing {
                within: Some(id),
                spot: Spot::End,
                mark: Sign::Inside(id),
            };
            return (!stays(rows, held, inside)).then_some(inside);
        }
    }
    // 章を、ほかの章の話の上へ引いたときのように、ここに置けないものは、外側の行の後ろに置く。
    while !accepts(rows[target].within) {
        target = at(rows[target].within?)?;
        before = false;
    }
    let Row {
        id, within, depth, ..
    } = rows[target];
    let (spot, last) = match before {
        true => (Spot::Before(id), target),
        false => {
            // 中に見せている行の下に、線を引く。
            let inside = rows[target + 1..].iter();
            let inside = inside.take_while(|row| row.depth > depth).count();
            (Spot::After(id), target + inside)
        }
    };
    let mark = Sign::Line {
        row: rows[last].id,
        below: !before,
        depth,
    };
    let landing = Landing { within, spot, mark };
    (!stays(rows, held, landing)).then_some(landing)
}

/// 離しても、いまの場所のまま変わらない。
fn stays(rows: &[Row], held: Id, landing: Landing) -> bool {
    let siblings = rows.iter().filter(|row| row.within == landing.within);
    let siblings: Vec<Id> = siblings.map(|row| row.id).collect();
    let find = |id: Id| siblings.iter().position(|other| *other == id);
    let to = match landing.spot {
        Spot::Before(id) => find(id),
        Spot::After(id) => find(id).map(|at| at + 1),
        Spot::End => Some(siblings.len()),
    };
    let from = find(held);
    from.is_some_and(|from| to.is_some_and(|to| to == from || to == from + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: Id, within: Option<Id>, depth: usize, open: Option<bool>) -> Row {
        Row {
            id,
            within,
            depth,
            open,
        }
    }

    fn look(
        rows: &[Row],
        held: Id,
        hit: Option<(Id, f32)>,
        accepts: impl Fn(Option<Id>) -> bool,
    ) -> Option<(Option<Id>, Spot)> {
        landing(rows, held, hit, accepts).map(|landing| (landing.within, landing.spot))
    }

    #[test]
    fn episodes_go_into_chapters_and_chapters_go_between_them() {
        // 章1（話11、話12）と、畳んだ章2。
        let rows = [
            row(1, None, 0, Some(true)),
            row(11, Some(1), 1, None),
            row(12, Some(1), 1, None),
            row(2, None, 0, Some(false)),
        ];
        let episode = |held, hit| look(&rows, held, hit, |_| true);
        assert_eq!(episode(11, Some((2, 0.5))), Some((Some(2), Spot::End)));
        // 章の端と、行の下の空いた所では、章の外。
        assert_eq!(episode(11, Some((2, 0.1))), Some((None, Spot::Before(2))));
        assert_eq!(episode(11, None), Some((None, Spot::End)));
        assert_eq!(
            episode(12, Some((11, 0.1))),
            Some((Some(1), Spot::Before(11)))
        );
        assert_eq!(
            episode(11, Some((12, 0.9))),
            Some((Some(1), Spot::After(12)))
        );
        // いまの場所の前後と、自分の上。
        assert_eq!(episode(11, Some((12, 0.1))), None);
        assert_eq!(episode(11, Some((11, 0.9))), None);
        assert_eq!(episode(12, Some((1, 0.5))), None);

        let chapter = |held, hit| look(&rows, held, hit, |within| within.is_none());
        assert_eq!(chapter(2, Some((1, 0.1))), Some((None, Spot::Before(1))));
        assert_eq!(chapter(1, Some((2, 0.9))), Some((None, Spot::After(2))));
        assert_eq!(chapter(1, None), Some((None, Spot::End)));
        // 話の上では、その章の後ろ。
        assert_eq!(chapter(2, Some((11, 0.1))), None);
        assert_eq!(chapter(1, Some((11, 0.1))), None);
    }

    #[test]
    fn folders_go_into_folders_but_not_into_themselves() {
        // フォルダ1（フォルダ2（資料21）、資料11）と、資料3。
        let rows = [
            row(1, None, 0, Some(true)),
            row(2, Some(1), 1, Some(true)),
            row(21, Some(2), 2, None),
            row(11, Some(1), 1, None),
            row(3, None, 0, None),
        ];
        let any = |held, hit| look(&rows, held, hit, |_| true);
        assert_eq!(any(3, Some((2, 0.5))), Some((Some(2), Spot::End)));
        assert_eq!(any(3, Some((2, 0.1))), Some((Some(1), Spot::Before(2))));
        // 開いているフォルダのすぐ下は、中。
        assert_eq!(any(3, Some((2, 0.9))), Some((Some(2), Spot::End)));
        assert_eq!(any(21, Some((3, 0.9))), Some((None, Spot::After(3))));
        assert_eq!(any(21, None), Some((None, Spot::End)));

        let under = |within| !matches!(within, Some(1 | 2));
        assert_eq!(look(&rows, 1, Some((21, 0.5)), under), None);
        assert_eq!(
            look(&rows, 1, Some((3, 0.9)), under),
            Some((None, Spot::After(3)))
        );
    }

    #[test]
    fn the_line_of_the_folder_in_use_stands_out() {
        // フォルダ（フォルダ（資料2つ）、資料）、閉じたフォルダ、資料。
        let rows = [
            (0, true),
            (1, true),
            (2, false),
            (2, false),
            (1, false),
            (0, false),
            (0, false),
        ];
        let look = |lit| {
            let guides = Guides::new(&rows, lit);
            (0..rows.len()).map(|at| guides.of(at)).collect::<Vec<_>>()
        };
        let (a, b) = (Some(0), Some(1));
        assert_eq!(look(Some(3)), [None, None, b, b, None, None, None]);
        assert_eq!(look(Some(1)), look(Some(3)));
        assert_eq!(look(Some(4)), [None, a, a, a, a, None, None]);
        assert_eq!(look(Some(0)), look(Some(4)));
        assert_eq!(look(Some(5)), [None; 7]);
        assert_eq!(look(None), [None; 7]);
    }
}
