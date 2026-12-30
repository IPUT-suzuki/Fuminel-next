//! 執筆面。1つの面か、左右に分けた2つの面を並べる。
//!
//! 面ごとにタブの段を持ち、選んだタブの中身を出す。どちらの面にも、同じ種類の中身を開ける。
//! タブを執筆面の左右の端へ引くと、そこに面を作って左右に分ける。タブが無くなった面は閉じる。
//! 目次の話と、一覧の資料も、同じように引いて置ける。

use egpui::{
    ActiveTheme, DragChip, DropHighlight, Icon, IconButton, IconName, PanelEmpty, PopupMenu,
    PopupMenuItem, ResizeHandle, TabStrip, TabStripHandle, TabStripItem, TooltipSide,
};
use fuminel_core::Id;
use gpui::{
    AnyElement, AnyView, App, Bounds, Context, Entity, EntityId, EventEmitter, HitboxBehavior,
    LongPressEvent, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString,
    Subscription, TouchPhase, Window, canvas, div, prelude::*, px, relative,
};

use crate::{
    assets::{NOTEBOOK, PANEL_RIGHT, REDO, TEMPLATE, TEXT_HORIZONTAL, TEXT_VERTICAL},
    display::Display,
    editor::Editor,
    frame::{TOP_HEIGHT, is_compact},
    look::tab_strip,
    outline::{Carried, Grabbed, Outline, Selected, Sent},
    paper::Paper,
    table::Table,
    vertical::Focused,
};

/// 境目を動かして狭くできる幅。
const MIN_WIDTH: Pixels = px(200.);
/// これより動いたら、タブを押しただけではなく引いた。
const THRESHOLD: f64 = 6.;

/// 面に開くもの。
#[derive(Clone)]
enum Page {
    Text(Entity<Editor>),
    Paper(Id, Entity<Paper>),
    /// フォルダの中の資料の、一覧表。
    Table(Entity<Table>),
}

/// 話か資料かフォルダかテンプレートの印。
pub(crate) fn icon(id: Id, outline: &Outline) -> Icon {
    let contents = outline.contents();
    if contents.is_template(id) {
        return Icon::path(TEMPLATE);
    }
    match (contents.is_material(id), contents.is_folder(id)) {
        (true, _) => Icon::path(NOTEBOOK),
        (_, true) => Icon::new(IconName::Folder),
        _ => Icon::new(IconName::FileText),
    }
}

impl Page {
    /// 開いている話か資料かフォルダ。
    fn id(&self, cx: &App) -> Id {
        match self {
            Page::Text(editor) => editor.read(cx).id(),
            Page::Paper(id, _) => *id,
            Page::Table(table) => table.read(cx).folder(),
        }
    }

    fn icon(&self, outline: &Outline, cx: &App) -> Icon {
        match self {
            Page::Text(_) | Page::Paper(..) => icon(self.id(cx), outline),
            Page::Table(_) => Icon::new(IconName::Table),
        }
    }

    fn name(&self, outline: &Outline, cx: &App) -> SharedString {
        outline.name(self.id(cx))
    }

    /// 縦書きか横書きに替える。一覧表は、いつも同じ。
    fn turn(&self, vertical: bool, window: &mut Window, cx: &mut App) {
        if let Page::Text(editor) = self {
            editor.update(cx, |editor, cx| editor.set_vertical(vertical, window, cx));
        }
    }

    fn view(&self) -> AnyView {
        match self {
            Page::Text(editor) => editor.clone().into(),
            Page::Paper(_, paper) => paper.clone().into(),
            Page::Table(table) => table.clone().into(),
        }
    }
}

struct Tab {
    page: Page,
    _focused: Subscription,
}

/// 1つだけの面は、タブが無いこともある。
#[derive(Default)]
struct Pane {
    tabs: Vec<Tab>,
    shown: usize,
    strip: TabStripHandle,
    /// 本文を縦書きで出す。
    vertical: bool,
}

impl Pane {
    fn new(tab: Tab, vertical: bool) -> Self {
        Self {
            tabs: vec![tab],
            vertical,
            ..Self::default()
        }
    }

    fn page(&self) -> Option<&Page> {
        self.tabs.get(self.shown).map(|tab| &tab.page)
    }

    fn show(&mut self, tab: usize) {
        self.shown = tab;
        self.strip.reveal(tab);
    }

    /// 出しているタブを外したら、その右のタブを出す。無ければ左を出す。
    fn take(&mut self, tab: usize) -> Tab {
        let taken = self.tabs.remove(tab);
        if tab < self.shown || self.shown == self.tabs.len() {
            self.shown = self.shown.saturating_sub(1);
        }
        taken
    }

    fn find(&self, id: Id, cx: &App) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.page.id(cx) == id)
    }
}

#[derive(Clone, Copy)]
enum Held {
    Tab {
        pane: usize,
        tab: usize,
    },
    /// 目次の話か、一覧の資料。
    Listed(Id),
}

/// つかんでいるもの。
#[derive(Clone, Copy)]
struct Drag {
    held: Held,
    start: Point<Pixels>,
    pointer: Point<Pixels>,
    moved: bool,
}

/// つかんだものを、いま離すと置く所。
#[derive(Clone, Copy, PartialEq)]
enum Drop {
    /// 面の、この番号のタブの前。
    Tab { pane: usize, before: usize },
    /// 新しい面を作って、左か右に置く。
    Split { left: bool },
}

/// タブの段で開いているメニュー。開く場所は、窓の左上から測る。
#[derive(Clone, Copy)]
enum Menu {
    /// 右クリックしたタブ。
    Tab {
        pane: usize,
        tab: usize,
        at: Point<Pixels>,
    },
    /// 面の＋ボタン。
    Add { pane: usize, at: Point<Pixels> },
}

/// タブのメニューで選んだこと。面とタブの番号を受け取る。
type TabAction = fn(&mut Desk, (usize, usize), &mut Window, &mut Context<Desk>);

/// 開いているタブの並び。作品を手放している間も覚えておき、また開いたときに戻す。
pub(crate) struct Tabs {
    panes: Vec<PaneTabs>,
    active: usize,
    ratio: f32,
}

struct PaneTabs {
    episodes: Vec<Id>,
    shown: Option<Id>,
    vertical: bool,
}

/// 右のサイドバーを開くボタンを押した。
pub(crate) struct OpenRight;

pub(crate) struct Desk {
    outline: Entity<Outline>,
    /// 左から並べる。1つか2つ。
    panes: Vec<Pane>,
    /// 最後に触った面。目次で選んだ話はここに開く。
    active: usize,
    drag: Option<Drag>,
    menu: Option<Menu>,
    /// 左の面の幅の割合。
    ratio: f32,
    area: Bounds<Pixels>,
    /// 右のサイドバーが開いていれば、開くボタンを出さない。
    right_open: bool,
    _outline: [Subscription; 4],
}

impl EventEmitter<OpenRight> for Desk {}

impl Desk {
    pub fn new(outline: Entity<Outline>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let events = [
            // タブに出す話の名前を合わせ、消した話のタブを閉じる。
            cx.observe(&outline, |desk, _, cx| {
                desk.close_gone(cx);
                cx.notify();
            }),
            cx.subscribe_in(
                &outline,
                window,
                |desk, _, selected: &Selected, window, cx| {
                    desk.open(selected.id, window, cx);
                    desk.activate(desk.active, cx);
                    if selected.write {
                        desk.write_shown(desk.active, window, cx);
                    }
                },
            ),
            cx.subscribe_in(&outline, window, |desk, _, sent: &Sent, window, cx| {
                desk.send(sent.id, sent.left, window, cx);
            }),
            cx.subscribe(&outline, |desk, _, grabbed: &Grabbed, cx| {
                let held = Held::Listed(grabbed.id);
                desk.grab(held, grabbed.position, grabbed.moved, cx);
            }),
        ];
        let first = outline.read(cx).selected();
        let mut desk = Self {
            outline,
            panes: Vec::new(),
            active: 0,
            drag: None,
            menu: None,
            ratio: 0.5,
            area: Bounds::default(),
            right_open: false,
            _outline: events,
        };
        let vertical = Display::get(cx).vertical;
        desk.panes.push(match first {
            Some(id) => Pane::new(desk.new_tab(id, vertical, window, cx), vertical),
            None => Pane {
                vertical,
                ..Pane::default()
            },
        });
        desk
    }

    pub fn kept_tabs(&self, cx: &App) -> Tabs {
        let episode = |page: &Page| page.id(cx);
        let panes = self.panes.iter().map(|pane| PaneTabs {
            episodes: pane.tabs.iter().map(|tab| episode(&tab.page)).collect(),
            shown: pane.page().map(episode),
            vertical: pane.vertical,
        });
        Tabs {
            panes: panes.collect(),
            active: self.active,
            ratio: self.ratio,
        }
    }

    /// 覚えておいたタブを開く。もう無い話は開かない。
    pub fn restore(&mut self, tabs: &Tabs, window: &mut Window, cx: &mut Context<Self>) {
        let mut panes = Vec::new();
        let mut active = 0;
        for (at, kept) in tabs.panes.iter().enumerate() {
            let episodes = kept.episodes.iter().copied();
            let episodes = episodes.filter(|id| self.outline.read(cx).has(*id));
            let episodes: Vec<Id> = episodes.collect();
            if episodes.is_empty() {
                continue;
            }
            if at == tabs.active {
                active = panes.len();
            }
            let shown = episodes.iter().position(|id| Some(*id) == kept.shown);
            let tabs = episodes.into_iter();
            panes.push(Pane {
                tabs: tabs
                    .map(|id| self.new_tab(id, kept.vertical, window, cx))
                    .collect(),
                shown: shown.unwrap_or_default(),
                vertical: kept.vertical,
                ..Pane::default()
            });
        }
        if !panes.is_empty() {
            self.panes = panes;
            self.ratio = tabs.ratio;
            self.activate(active, cx);
        }
    }

    pub fn set_right_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.right_open = open;
        cx.notify();
    }

    fn new_tab(&self, id: Id, vertical: bool, window: &mut Window, cx: &mut Context<Self>) -> Tab {
        let outline = self.outline.clone();
        if outline.read(cx).contents().is_folder(id) {
            let table = cx.new(|cx| Table::new(id, outline, window, cx));
            let focused = cx.subscribe(&table, |desk, table, _: &Focused, cx| {
                desk.touch(table.entity_id(), cx)
            });
            return Tab {
                page: Page::Table(table),
                _focused: focused,
            };
        }
        if outline.read(cx).contents().is_material(id) {
            let paper = cx.new(Paper::new);
            let focused = cx.subscribe(&paper, |desk, paper, _: &Focused, cx| {
                desk.touch(paper.entity_id(), cx)
            });
            return Tab {
                page: Page::Paper(id, paper),
                _focused: focused,
            };
        }
        let editor = cx.new(|cx| Editor::new(id, outline, vertical, window, cx));
        let focused = cx.subscribe(&editor, |desk, editor, _: &Focused, cx| {
            desk.touch(editor.entity_id(), cx)
        });
        Tab {
            page: Page::Text(editor),
            _focused: focused,
        }
    }

    /// 中身に触った面を、最後に触った面にする。
    fn touch(&mut self, view: EntityId, cx: &mut Context<Self>) {
        let mut panes = self.panes.iter();
        let shows = |pane: &Pane| pane.page().is_some_and(|p| p.view().entity_id() == view);
        if let Some(pane) = panes.position(shows) {
            self.activate(pane, cx);
        }
    }

    /// 最後に触った面に、話を開く。もうタブがあれば、それを出す。
    fn open(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let tab = match self.panes[self.active].find(id, cx) {
            Some(tab) => tab,
            None => {
                let vertical = self.panes[self.active].vertical;
                let tab = self.new_tab(id, vertical, window, cx);
                self.panes[self.active].tabs.push(tab);
                self.panes[self.active].tabs.len() - 1
            }
        };
        self.panes[self.active].show(tab);
        cx.notify();
    }

    fn activate(&mut self, pane: usize, cx: &mut Context<Self>) {
        self.active = pane;
        let id = self.panes[pane].page().map(|page| page.id(cx));
        self.outline.update(cx, |outline, cx| outline.show(id, cx));
        cx.notify();
    }

    /// タブがまだあるか。描き直す前に続けて押すと、もう閉じたタブの番号が届く。
    fn has_tab(&self, pane: usize, tab: usize) -> bool {
        self.panes
            .get(pane)
            .is_some_and(|pane| tab < pane.tabs.len())
    }

    fn show_tab(&mut self, pane: usize, tab: usize, cx: &mut Context<Self>) {
        if !self.has_tab(pane, tab) {
            return;
        }
        self.panes[pane].show(tab);
        self.activate(pane, cx);
    }

    fn close_tab(&mut self, pane: usize, tab: usize, cx: &mut Context<Self>) {
        if !self.has_tab(pane, tab) {
            return;
        }
        self.panes[pane].take(tab);
        if self.panes[pane].tabs.is_empty() && self.panes.len() > 1 {
            self.panes.remove(pane);
            self.activate(0, cx);
        } else {
            self.activate(self.active, cx);
        }
    }

    fn close_gone(&mut self, cx: &mut Context<Self>) {
        let outline = self.outline.read(cx);
        let found = self.panes.iter().enumerate().find_map(|(index, pane)| {
            let mut tabs = pane.tabs.iter();
            let tab = tabs.position(|tab| !outline.has(tab.page.id(cx)))?;
            Some((index, tab))
        });
        let gone = |held: Held| matches!(held, Held::Listed(id) if !outline.shows(id));
        if found.is_some() || self.drag.as_ref().is_some_and(|drag| gone(drag.held)) {
            self.let_go(cx);
        }
        // 1つ閉じるたびに目次から知らせが来るので、残りはそのときに閉じる。
        if let Some((pane, tab)) = found {
            self.close_tab(pane, tab, cx);
        }
    }

    /// 出しているタブが、縦書きにできるか。資料と一覧表は、いつも横書き。
    fn may_turn(&self, pane: usize, cx: &App) -> bool {
        self.panes[pane].page().is_some_and(|page| {
            let contents = self.outline.read(cx).contents();
            contents.has_episode(page.id(cx))
        })
    }

    /// 面の本文を、縦書きか横書きに替える。
    fn turn(&mut self, pane: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_tab(pane, 0) || !self.may_turn(pane, cx) {
            return;
        }
        let vertical = !self.panes[pane].vertical;
        self.panes[pane].vertical = vertical;
        for tab in &self.panes[pane].tabs {
            tab.page.turn(vertical, window, cx);
        }
        self.write_shown(pane, window, cx);
        self.activate(pane, cx);
    }

    /// 最後に触った面の、いま出しているタブ。
    fn shown_tab(&self) -> Option<(usize, usize)> {
        let pane = &self.panes[self.active];
        pane.page().map(|_| (self.active, pane.shown))
    }

    /// 目次の並びで、次か前の話を開く。
    pub fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<Id> = self
            .outline
            .read(cx)
            .episodes()
            .map(|episode| episode.0)
            .collect();
        let shown = self.panes[self.active].page().map(|page| page.id(cx));
        let at = ids.iter().position(|id| Some(*id) == shown);
        let next = match (at, forward) {
            (Some(at), true) => at + 1,
            (Some(at), false) => at.wrapping_sub(1),
            (None, _) => 0,
        };
        if let Some(id) = ids.get(next) {
            self.open(*id, window, cx);
            self.activate(self.active, cx);
            self.write_shown(self.active, window, cx);
        }
    }

    pub fn close_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((pane, tab)) = self.shown_tab() {
            self.close_tab(pane, tab, cx);
            self.write_shown(self.active, window, cx);
        }
    }

    /// 出している話を、左右に並べて開く。もう分けていれば、何もしない。
    pub fn split_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(shown) = self.shown_tab()
            && self.panes.len() == 1
            && !is_compact(window)
        {
            self.copy_tab(shown, window, cx);
            self.write_shown(self.active, window, cx);
        }
    }

    pub fn turn_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown_tab().is_some() {
            self.turn(self.active, window, cx);
        }
    }

    /// つかんでいるものを放し、メニューを閉じる。どちらもタブの番号で覚えているので、キーでタブを動かす前に呼ぶ。
    pub fn let_go(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.drag.take() {
            self.carry(&drag, None, false, cx);
        }
        self.menu = None;
        cx.notify();
    }

    /// つかめるタブ。狭い窓で隠れている面のタブは数えない。
    fn tab_at(&self, position: Point<Pixels>, compact: bool) -> Option<(usize, usize)> {
        self.shown_panes(compact).find_map(|pane| {
            let tab = self.panes[pane].strip.tab_at(position)?;
            (tab < self.panes[pane].tabs.len()).then_some((pane, tab))
        })
    }

    fn drop_at(&self, drag: &Drag, compact: bool, cx: &App) -> Option<Drop> {
        if let Held::Listed(id) = drag.held
            && !self.outline.read(cx).has(id)
        {
            // 章は、開けない。
            return None;
        }
        let at = drag.pointer - self.area.origin;
        let size = self.area.size;
        if at.x < px(0.) || at.x > size.width || at.y < -px(TOP_HEIGHT) || at.y > size.height {
            return None;
        }
        let split = self.shown_panes(compact).len() > 1;
        let pane = match split {
            true => usize::from(at.x > size.width * self.ratio),
            false => self.active,
        };
        if at.y < px(0.) {
            let tabs = &self.panes[pane];
            let before = tabs.strip.gap_at(drag.pointer.x).min(tabs.tabs.len());
            // 今の場所の前と後ろでは、何も変わらない。
            let stays = matches!(drag.held, Held::Tab { pane: from, tab }
                if from == pane && (tab..=tab + 1).contains(&before));
            return (!stays).then_some(Drop::Tab { pane, before });
        }
        let before = self.panes[pane].tabs.len();
        let left = at.x < size.width / 3.;
        let right = at.x > size.width * 2. / 3.;
        if !split && !compact && before > 0 && (left || right) {
            return Some(Drop::Split { left });
        }
        // その面にあるタブなら、面の真ん中で離しても何も変わらない。
        let stays = matches!(drag.held, Held::Tab { pane: from, .. } if from == pane);
        (!stays).then_some(Drop::Tab { pane, before })
    }

    fn grab(&mut self, held: Held, position: Point<Pixels>, moved: bool, cx: &mut Context<Self>) {
        self.drag = Some(Drag {
            held,
            start: position,
            pointer: position,
            moved,
        });
        cx.notify();
    }

    fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(drag) = &mut self.drag {
            drag.pointer = position;
            drag.moved |= (position - drag.start).magnitude() > THRESHOLD;
            cx.notify();
        }
        if let Some(drag) = self.drag.filter(|drag| drag.moved) {
            self.carry(&drag, Some(position), false, cx);
        }
    }

    /// 一覧からつかんだものを、いまどこで持っているかを、一覧に伝える。
    fn carry(
        &self,
        drag: &Drag,
        at: Option<Point<Pixels>>,
        released: bool,
        cx: &mut Context<Self>,
    ) {
        if let Held::Listed(id) = drag.held {
            self.outline
                .update(cx, |_, cx| cx.emit(Carried { id, at, released }));
        }
    }

    fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        cx.notify();
        let drop = drag
            .moved
            .then(|| self.drop_at(&drag, is_compact(window), cx))
            .flatten();
        let outside = drag.moved && drop.is_none();
        self.carry(&drag, outside.then_some(drag.pointer), outside, cx);
        match (drop, drag.held) {
            (Some(Drop::Tab { pane, before }), Held::Tab { pane: from, tab }) => {
                self.move_tab((from, tab), pane, before, window, cx);
            }
            (Some(Drop::Tab { pane, before }), Held::Listed(id)) => {
                let tab = self.new_tab(id, self.panes[pane].vertical, window, cx);
                self.place(tab, pane, before, cx);
                self.activate(pane, cx);
            }
            (Some(Drop::Split { left }), held) => self.split(held, left, window, cx),
            (None, _) => {}
        }
    }

    /// タブを面に入れて出す。同じ話のタブがあれば、1つにまとめる。
    fn place(&mut self, tab: Tab, pane: usize, before: usize, cx: &mut Context<Self>) {
        let pane = &mut self.panes[pane];
        let at = pane.find(tab.page.id(cx), cx).unwrap_or_else(|| {
            pane.tabs.insert(before, tab);
            before
        });
        pane.show(at);
    }

    fn move_tab(
        &mut self,
        (from, tab): (usize, usize),
        to: usize,
        before: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let taken = self.panes[from].take(tab);
        if to == from {
            let at = before - usize::from(tab < before);
            self.panes[to].tabs.insert(at, taken);
            return self.show_tab(to, at, cx);
        }
        taken.page.turn(self.panes[to].vertical, window, cx);
        self.place(taken, to, before, cx);
        if self.panes[from].tabs.is_empty() {
            self.panes.remove(from);
            self.activate(0, cx);
        } else {
            self.activate(to, cx);
        }
    }

    /// 1つの面を左右に分ける。タブが1つしか無ければ、同じ話を両方に開く。
    fn split(&mut self, held: Held, left: bool, window: &mut Window, cx: &mut Context<Self>) {
        let vertical = self.panes[self.active].vertical;
        let tab = match held {
            Held::Tab { pane, tab } if self.panes[pane].tabs.len() > 1 => {
                self.panes[pane].take(tab)
            }
            Held::Tab { pane, tab } => {
                let id = self.panes[pane].tabs[tab].page.id(cx);
                self.new_tab(id, vertical, window, cx)
            }
            Held::Listed(id) => self.new_tab(id, vertical, window, cx),
        };
        let at = usize::from(!left);
        self.panes.insert(at, Pane::new(tab, vertical));
        self.ratio = 0.5;
        self.activate(at, cx);
    }

    /// 話を左か右の面へ移して出す。面が1つなら、左右に分ける。
    fn send(&mut self, id: Id, left: bool, window: &mut Window, cx: &mut Context<Self>) {
        let to = usize::from(!left);
        let find = |pane: usize| self.panes.get(pane)?.find(id, cx);
        match (self.panes.len() > 1, find(to), find(1 - to)) {
            (false, ..) if self.panes[0].tabs.is_empty() => {
                self.open(id, window, cx);
                self.activate(0, cx);
            }
            (false, ..) => {
                let held = match self.panes[0].find(id, cx) {
                    Some(tab) => Held::Tab { pane: 0, tab },
                    None => Held::Listed(id),
                };
                self.split(held, left, window, cx);
            }
            (true, Some(tab), _) => self.show_tab(to, tab, cx),
            // その話だけの面は、空にして閉じずに、左右を入れ替える。
            (true, None, Some(_)) if self.panes[1 - to].tabs.len() == 1 => {
                self.panes.swap(0, 1);
                self.activate(to, cx);
            }
            (true, None, Some(tab)) => {
                let end = self.panes[to].tabs.len();
                self.move_tab((1 - to, tab), to, end, window, cx);
            }
            (true, None, None) => {
                let tab = self.new_tab(id, self.panes[to].vertical, window, cx);
                let end = self.panes[to].tabs.len();
                self.place(tab, to, end, cx);
                self.activate(to, cx);
            }
        }
        self.write_shown(self.active, window, cx);
    }

    /// タブを残したまま、同じ話をもう一方の面にも開く。面が1つなら、右に分ける。
    fn copy_tab(
        &mut self,
        (from, tab): (usize, usize),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.panes[from].tabs[tab].page.id(cx);
        if self.panes.len() == 1 {
            return self.split(Held::Listed(id), false, window, cx);
        }
        let to = 1 - from;
        let copy = self.new_tab(id, self.panes[to].vertical, window, cx);
        let end = self.panes[to].tabs.len();
        self.place(copy, to, end, cx);
        self.activate(to, cx);
    }

    /// 章に話を足して、この面に開く。
    fn add_episode(
        &mut self,
        pane: usize,
        chapter: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self
            .outline
            .update(cx, |outline, cx| outline.add_episode(chapter, cx));
        // メニューを開いている間に、面が閉じていることがある。
        let pane = pane.min(self.panes.len() - 1);
        self.active = pane;
        self.open(id, window, cx);
        self.activate(pane, cx);
        self.write_shown(pane, window, cx);
    }

    /// 最後に触った面の話を、すぐ書けるようにする。
    pub fn write(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.write_shown(self.active, window, cx);
    }

    /// 出している話を、すぐ書けるようにする。指では、書き始めるまでキーボードを出さない。
    fn write_shown(&self, pane: usize, window: &mut Window, cx: &mut Context<Self>) {
        match self.panes[pane].page() {
            Some(Page::Text(editor)) if !window.last_input_was_touch() => {
                editor.update(cx, |editor, cx| editor.focus(window, cx));
            }
            Some(Page::Paper(_, paper)) => paper.update(cx, |paper, cx| paper.focus(window, cx)),
            _ => {}
        }
    }

    /// 開いているメニュー。
    fn menu(&self, compact: bool, cx: &mut Context<Self>) -> Option<PopupMenu> {
        let menu = match self.menu? {
            Menu::Tab { pane, tab, at } => self.tab_menu((pane, tab), at, compact, cx),
            Menu::Add { pane, at } => self.add_menu(pane, at, cx),
        };
        let desk = cx.entity();
        Some(menu.on_close(move |_, cx| {
            desk.update(cx, |desk, cx| {
                desk.menu = None;
                cx.notify();
            })
        }))
    }

    /// タブを右クリックしたときのメニュー。
    fn tab_menu(
        &self,
        (pane, tab): (usize, usize),
        at: Point<Pixels>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> PopupMenu {
        let split = self.panes.len() > 1;
        let (move_label, copy_label, arrow) = match (split, pane) {
            (false, _) => (
                "右に分割して移動",
                "右に分割してコピー",
                IconName::ArrowRight,
            ),
            (true, 0) => ("右の面へ移動", "右の面へコピー", IconName::ArrowRight),
            (true, _) => ("左の面へ移動", "左の面へコピー", IconName::ArrowLeft),
        };
        let desk = cx.entity();
        let item = |label: &str, icon: IconName, act: TabAction| {
            let desk = desk.clone();
            PopupMenuItem::new(label.to_owned())
                .icon(Icon::new(icon))
                .on_select(move |window, cx| {
                    desk.update(cx, |desk, cx| {
                        if desk.has_tab(pane, tab) {
                            act(desk, (pane, tab), window, cx);
                            desk.write_shown(desk.active, window, cx);
                        }
                    })
                })
        };
        let menu = PopupMenu::new("tab-menu", at);
        // 狭い窓には、面を1つしか出せない。
        let menu = if compact {
            menu
        } else {
            menu.item(
                item(move_label, arrow, |desk, (from, tab), window, cx| {
                    if desk.panes.len() == 1 {
                        return desk.split(Held::Tab { pane: from, tab }, false, window, cx);
                    }
                    let to = 1 - from;
                    let end = desk.panes[to].tabs.len();
                    desk.move_tab((from, tab), to, end, window, cx);
                })
                // 1枚だけのタブを移すと、元の面が空になる。
                .disabled(!split && self.panes[pane].tabs.len() == 1),
            )
            .item(item(copy_label, IconName::Copy, Self::copy_tab))
            .separator()
        };
        menu.item(item(
            "閉じる",
            IconName::X,
            |desk, (pane, tab), _, cx| desk.close_tab(pane, tab, cx),
        ))
    }

    /// ＋ボタンのメニュー。話を入れる章を選ぶ。
    fn add_menu(&self, pane: usize, at: Point<Pixels>, cx: &mut Context<Self>) -> PopupMenu {
        let desk = cx.entity();
        let chapters = self.outline.read(cx).chapter_names();
        let items = chapters.into_iter().map(|(chapter, name)| {
            let desk = desk.clone();
            PopupMenuItem::new(name).on_select(move |window, cx| {
                desk.update(cx, |desk, cx| desk.add_episode(pane, chapter, window, cx))
            })
        });
        let menu = PopupMenu::new("add-menu", at)
            .heading("新しい話を入れる章")
            .items(items);
        if !self.outline.read(cx).chapter_names().is_empty() {
            return menu;
        }
        menu.item(PopupMenuItem::new("新しい章").on_select(move |window, cx| {
            desk.update(cx, |desk, cx| {
                let chapter = desk
                    .outline
                    .update(cx, |outline, cx| outline.add_chapter(cx));
                desk.add_episode(pane, chapter, window, cx);
            })
        }))
    }

    /// 画面に出す面。狭い窓では、最後に触った面だけを出す。
    fn shown_panes(&self, compact: bool) -> std::ops::Range<usize> {
        if compact {
            self.active..self.active + 1
        } else {
            0..self.panes.len()
        }
    }

    fn resize_to(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let width = self.area.size.width;
        let least = (MIN_WIDTH / width).min(0.5);
        self.ratio = ((x - self.area.left()) / width).clamp(least, 1. - least);
        cx.notify();
    }

    /// 面のタブの段。
    fn tabs(
        &self,
        index: usize,
        drop: Option<Drop>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane = &self.panes[index];
        let last = compact || index + 1 == self.panes.len();
        let outline = self.outline.read(cx);
        let tabs = pane.tabs.iter().map(|tab| {
            let id = tab.page.view().entity_id();
            TabStripItem::new(("tab", id), tab.page.name(outline, cx))
                .icon(tab.page.icon(outline, cx))
        });
        TabStrip::new(("tabs", index), &pane.strip)
            .tabs(tabs)
            .selected(pane.shown)
            .active(index == self.active)
            .close_label("閉じる")
            .drop_marker(match drop {
                Some(Drop::Tab { pane, before }) if pane == index => Some(before),
                _ => None,
            })
            .on_press({
                let desk = cx.entity();
                move |&tab, event, _, cx| {
                    let held = Held::Tab { pane: index, tab };
                    desk.update(cx, |desk, cx| desk.grab(held, event.position, false, cx));
                }
            })
            .on_menu({
                let desk = cx.entity();
                move |&tab, event, _, cx| {
                    let at = event.position;
                    desk.update(cx, |desk, cx| {
                        desk.menu = Some(Menu::Tab {
                            pane: index,
                            tab,
                            at,
                        });
                        cx.notify();
                    });
                }
            })
            .on_add(
                "話を追加",
                cx.listener(move |desk, at: &Point<Pixels>, _, cx| {
                    desk.menu = Some(Menu::Add {
                        pane: index,
                        at: *at,
                    });
                    cx.notify();
                }),
            )
            .on_select(cx.listener(move |desk, tab: &usize, _, cx| desk.show_tab(index, *tab, cx)))
            .on_close(cx.listener(move |desk, tab: &usize, _, cx| desk.close_tab(index, *tab, cx)))
            .when(!pane.tabs.is_empty(), |strip| {
                let (label, icon) = if pane.vertical {
                    ("横書きにする", TEXT_HORIZONTAL)
                } else {
                    ("縦書きにする", TEXT_VERTICAL)
                };
                let undo = |id: &'static str, icon, label, redo: bool, can: bool| {
                    IconButton::new((id, index), icon, label)
                        .tooltip_side(TooltipSide::Left)
                        .disabled(!can)
                        .keep_focus(true)
                        .on_click(cx.listener(move |desk, _, _, cx| {
                            let page = desk.panes.get(index).and_then(Pane::page).cloned();
                            if let Some(Page::Text(editor)) = page {
                                editor.update(cx, |editor, cx| editor.undo(redo, cx));
                            }
                        }))
                };
                let strip = match pane.page() {
                    None | Some(Page::Table(_) | Page::Paper(..)) => strip,
                    Some(Page::Text(editor)) => {
                        let (can_undo, can_redo) = editor.read(cx).can_undo(cx);
                        strip
                            .trailing(undo(
                                "undo",
                                Icon::new(IconName::Undo2),
                                "元に戻す",
                                false,
                                can_undo,
                            ))
                            .trailing(undo("redo", Icon::path(REDO), "やり直す", true, can_redo))
                    }
                };
                strip.when(self.may_turn(index, cx), |strip| {
                    strip.trailing(
                        IconButton::new(("turn", index), Icon::path(icon), label)
                            .tooltip_side(TooltipSide::Left)
                            .on_click(
                                cx.listener(move |desk, _, window, cx| {
                                    desk.turn(index, window, cx)
                                }),
                            ),
                    )
                })
            })
            .when(last && !self.right_open, |strip| {
                strip.trailing(
                    IconButton::new(
                        "open-right",
                        Icon::path(PANEL_RIGHT),
                        "右のサイドバーを開く",
                    )
                    // 窓の右端にあるので、左に出す。
                    .tooltip_side(TooltipSide::Left)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenRight))),
                )
            })
            .into_any_element()
    }

    /// つかんで動かしているもの。
    fn lifted(&self, drag: &Drag, cx: &mut Context<Self>) -> AnyElement {
        let outline = self.outline.read(cx);
        let (icon, name) = match drag.held {
            Held::Tab { pane, tab } => {
                let page = &self.panes[pane].tabs[tab].page;
                (page.icon(outline, cx), page.name(outline, cx))
            }
            Held::Listed(id) => (icon(id, outline), outline.name(id)),
        };
        let at = drag.pointer - self.area.origin;
        DragChip::new(name)
            .icon(icon)
            .absolute()
            .left(at.x + px(10.))
            .top(at.y + px(TOP_HEIGHT) + px(10.))
            .into_any_element()
    }

    /// 離すとタブが入る面を、タブの段も含めて薄く塗って示す。
    fn landing(&self, drop: Drop, split: bool) -> Option<AnyElement> {
        let (left, width) = match drop {
            Drop::Split { left: true } => (0., 0.5),
            Drop::Split { left: false } => (0.5, 0.5),
            // タブの段に置くときは、段の線で示す。
            Drop::Tab { .. } if self.drag.as_ref()?.pointer.y < self.area.top() => return None,
            Drop::Tab { .. } if !split => (0., 1.),
            Drop::Tab { pane: 0, .. } => (0., self.ratio),
            Drop::Tab { .. } => (self.ratio, 1. - self.ratio),
        };
        Some(
            DropHighlight::new()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(left))
                .w(relative(width))
                .into_any_element(),
        )
    }

    /// 左右の面の境目。
    fn handle(&self, cx: &mut Context<Self>) -> ResizeHandle {
        ResizeHandle::from_left("grip", relative(self.ratio))
            .on_drag(cx.listener(|desk, x: &Pixels, _, cx| desk.resize_to(*x, cx)))
    }

    /// 指では、長押ししてからタブをつかむ。すぐ動かすと、タブの段を送る。
    fn grab_tab_by_touch(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let desk = cx.entity();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
                    // タブの上に付箋が重なっていれば、つかまない。
                    if !phase.bubble()
                        || event.phase != TouchPhase::Started
                        || !hitbox.is_hovered(window)
                    {
                        return;
                    }
                    desk.update(cx, |desk, cx| {
                        if let Some((pane, tab)) = desk.tab_at(event.start_position, compact) {
                            desk.grab(Held::Tab { pane, tab }, event.position, true, cx);
                            window.prevent_default();
                        }
                    });
                });
            },
        )
        .absolute()
        .inset_0()
    }

    /// 執筆面の大きさを測り、タブを動かす知らせを受け取る。
    fn watch(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let desk = cx.entity();
        canvas(
            {
                let desk = desk.clone();
                move |bounds, _, cx| desk.update(cx, |desk, _| desk.area = bounds)
            },
            move |_, _, window, _| {
                let pressed = desk.clone();
                window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
                    if !phase.bubble() {
                        return;
                    }
                    pressed.update(cx, |desk, cx| match event.phase {
                        TouchPhase::Started => {}
                        TouchPhase::Moved => desk.drag_to(event.position, cx),
                        TouchPhase::Ended => desk.release(window, cx),
                        TouchPhase::Cancelled => {
                            desk.drag = None;
                            cx.notify();
                        }
                    });
                });
                let moved = desk.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if !phase.capture() || moved.read(cx).drag.is_none() {
                        return;
                    }
                    moved.update(cx, |desk, cx| {
                        // 窓の外で離すと、離した知らせが届かないことがある。
                        if event.pressed_button != Some(MouseButton::Left) {
                            desk.drag = None;
                            cx.notify();
                        } else {
                            desk.drag_to(event.position, cx);
                        }
                    });
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                    if phase.capture() {
                        desk.update(cx, |desk, cx| desk.release(window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }
}

impl Render for Desk {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let compact = is_compact(window);
        let shown = self.shown_panes(compact);
        let split = shown.len() > 1;
        // gpui は角の丸みで子を切らないので、上下の子にも同じ丸みを付ける。
        let radius = px(if compact { 0. } else { 8. });
        let inner = px(if compact { 0. } else { 7. });
        let drag = self.drag.as_ref().filter(|drag| drag.moved);
        let drop = drag.and_then(|drag| self.drop_at(drag, compact, cx));
        // タブの段と中身を、同じ割合で左右に分ける。
        let ratio = self.ratio;
        let border = theme.border;
        let column = move |index: usize, child: AnyElement| {
            div()
                .h_full()
                .min_w_0()
                .map(|column| match (split, index) {
                    (true, 0) => column.flex_none().w(relative(ratio)),
                    (true, _) => column.flex_1().border_l_1().border_color(border),
                    _ => column.flex_1(),
                })
                .child(child)
        };
        let tabs: Vec<_> = shown
            .clone()
            .map(|index| column(index, self.tabs(index, drop, compact, cx)))
            .collect();
        let pages: Vec<_> = shown
            .map(|index| {
                let pane = &self.panes[index];
                let page = match pane.page() {
                    Some(page) => page.view().into_any_element(),
                    None => {
                        PanelEmpty::new("目次で話を選ぶと、ここに開きます。").into_any_element()
                    }
                };
                column(index, page)
            })
            .collect();
        let desk = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(theme.border)
            .rounded(radius)
            .when(!compact, |desk| desk.mr(px(6.)).border_r_1().border_b_1())
            .child(
                div()
                    .flex_none()
                    .h(px(TOP_HEIGHT))
                    .flex()
                    .rounded_t(inner)
                    .relative()
                    .bg(tab_strip(&theme))
                    .children(tabs)
                    .child(self.grab_tab_by_touch(compact, cx)),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .overflow_hidden()
                    .rounded_b(inner)
                    .bg(theme.bg)
                    .children(pages)
                    .child(self.watch(cx))
                    .when(split, |body| body.child(self.handle(cx))),
            )
            .children(drop.and_then(|drop| self.landing(drop, split)))
            .children(drag.map(|drag| self.lifted(drag, cx)))
            .children(self.menu(compact, cx));
        div().size_full().flex().child(desk)
    }
}
