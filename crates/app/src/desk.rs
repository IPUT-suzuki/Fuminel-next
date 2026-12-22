//! 執筆面。1つの面か、左右に分けた2つの面を並べる。
//!
//! 面ごとにタブの段を持ち、選んだタブの中身を出す。どちらの面にも、同じ種類の中身を開ける。
//! タブを執筆面の左右の端へ引くと、そこに面を作って左右に分ける。タブが無くなった面は閉じる。
//! 目次の話も、同じように引いて置ける。

use egpui::{
    ActiveTheme, Icon, IconButton, IconName, TabStrip, TabStripHandle, TabStripItem, Theme,
    TooltipSide,
};
use gpui::{
    AnyElement, AnyView, App, Bounds, Context, Entity, EventEmitter, LongPressEvent, MouseButton,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Subscription, TouchDragEvent,
    TouchPhase, Window, canvas, div, prelude::*, px, relative,
};

use crate::{
    assets::{PANEL_RIGHT, TEXT_HORIZONTAL, TEXT_VERTICAL},
    editor::{Editor, Focused},
    look::tab_strip,
    outline::{Grabbed, Id, Outline, Selected},
    shell::{TOP_HEIGHT, is_compact},
    typeset,
};

/// 境目を動かして狭くできる幅。
const MIN_WIDTH: Pixels = px(200.);
/// 境目をつかめる幅の半分。
const GRIP: Pixels = px(4.);
const TOUCH_GRIP: Pixels = px(14.);
/// これより動いたら、タブを押しただけではなく引いた。
const THRESHOLD: f64 = 6.;

/// 面に開くもの。資料は、作るときにここへ足す。
#[derive(Clone)]
enum Page {
    Episode(Entity<Editor>),
}

impl Page {
    fn icon(&self) -> IconName {
        match self {
            Page::Episode(_) => IconName::FileText,
        }
    }

    fn name(&self, outline: &Outline, cx: &App) -> SharedString {
        match self {
            Page::Episode(editor) => outline.name(editor.read(cx).episode()),
        }
    }

    fn view(&self) -> AnyView {
        match self {
            Page::Episode(editor) => editor.clone().into(),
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
        self.tabs.iter().position(|tab| {
            let Page::Episode(editor) = &tab.page;
            editor.read(cx).episode() == id
        })
    }
}

#[derive(Clone, Copy)]
enum Held {
    Tab {
        pane: usize,
        tab: usize,
    },
    /// 目次の話。
    Episode(Id),
}

/// つかんでいるもの。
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

/// 右のサイドバーを開くボタンを押した。
pub(crate) struct OpenRight;

pub(crate) struct Desk {
    outline: Entity<Outline>,
    /// 左から並べる。1つか2つ。
    panes: Vec<Pane>,
    /// 最後に触った面。目次で選んだ話はここに開く。
    active: usize,
    drag: Option<Drag>,
    /// 左の面の幅の割合。
    ratio: f32,
    resizing: bool,
    area: Bounds<Pixels>,
    /// 右のサイドバーが開いていれば、開くボタンを出さない。
    right_open: bool,
    _outline: [Subscription; 3],
}

impl EventEmitter<OpenRight> for Desk {}

impl Desk {
    pub fn new(outline: Entity<Outline>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let events = [
            // タブに出す話の名前を合わせる。
            cx.observe(&outline, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &outline,
                window,
                |desk, _, selected: &Selected, window, cx| {
                    desk.open(selected.0, window, cx);
                },
            ),
            cx.subscribe(&outline, |desk, _, grabbed: &Grabbed, cx| {
                let held = Held::Episode(grabbed.id);
                desk.grab(held, grabbed.position, grabbed.moved, cx);
            }),
        ];
        let first = outline.read(cx).selected();
        let mut desk = Self {
            outline,
            panes: Vec::new(),
            active: 0,
            drag: None,
            ratio: 0.5,
            resizing: false,
            area: Bounds::default(),
            right_open: false,
            _outline: events,
        };
        desk.panes.push(match first {
            Some(id) => Pane::new(desk.new_tab(id, false, window, cx), false),
            None => Pane::default(),
        });
        desk
    }

    pub fn set_right_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.right_open = open;
        cx.notify();
    }

    fn new_tab(&self, id: Id, vertical: bool, window: &mut Window, cx: &mut Context<Self>) -> Tab {
        let outline = self.outline.clone();
        let editor = cx.new(|cx| Editor::new(id, outline, vertical, window, cx));
        let focused = cx.subscribe(&editor, |desk, editor, _: &Focused, cx| {
            let pane = desk.panes.iter().position(
                |pane| matches!(pane.page(), Some(Page::Episode(shown)) if *shown == editor),
            );
            if let Some(pane) = pane {
                desk.activate(pane, cx);
            }
        });
        Tab {
            page: Page::Episode(editor),
            _focused: focused,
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
        let id = self.panes[pane].page().map(|page| {
            let Page::Episode(editor) = page;
            editor.read(cx).episode()
        });
        self.outline.update(cx, |outline, cx| outline.show(id, cx));
        cx.notify();
    }

    fn show_tab(&mut self, pane: usize, tab: usize, cx: &mut Context<Self>) {
        self.panes[pane].show(tab);
        self.activate(pane, cx);
    }

    fn close_tab(&mut self, pane: usize, tab: usize, cx: &mut Context<Self>) {
        self.panes[pane].take(tab);
        if self.panes[pane].tabs.is_empty() && self.panes.len() > 1 {
            self.panes.remove(pane);
            self.activate(0, cx);
        } else {
            self.activate(self.active, cx);
        }
    }

    /// 面の本文を、縦書きか横書きに替える。
    fn turn(&mut self, pane: usize, window: &mut Window, cx: &mut Context<Self>) {
        let vertical = !self.panes[pane].vertical;
        self.panes[pane].vertical = vertical;
        for tab in &self.panes[pane].tabs {
            let Page::Episode(editor) = &tab.page;
            editor.update(cx, |editor, cx| editor.set_vertical(vertical, window, cx));
        }
        // 指では、書き始めるまでキーボードを出さない。
        if !window.last_input_was_touch()
            && let Some(Page::Episode(editor)) = self.panes[pane].page()
        {
            editor
                .clone()
                .update(cx, |editor, cx| editor.focus(window, cx));
        }
        self.activate(pane, cx);
    }

    /// つかめるタブ。狭い窓で隠れている面のタブは数えない。
    fn tab_at(&self, position: Point<Pixels>, compact: bool) -> Option<(usize, usize)> {
        self.shown_panes(compact).find_map(|pane| {
            let tab = self.panes[pane].strip.tab_at(position)?;
            (tab < self.panes[pane].tabs.len()).then_some((pane, tab))
        })
    }

    fn drop_at(&self, drag: &Drag, compact: bool) -> Option<Drop> {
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
    }

    fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        cx.notify();
        let drop = drag
            .moved
            .then(|| self.drop_at(&drag, is_compact(window)))
            .flatten();
        match (drop, drag.held) {
            (Some(Drop::Tab { pane, before }), Held::Tab { pane: from, tab }) => {
                self.move_tab((from, tab), pane, before, window, cx);
            }
            (Some(Drop::Tab { pane, before }), Held::Episode(id)) => {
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
        let Page::Episode(editor) = &tab.page;
        let pane = &mut self.panes[pane];
        let at = pane.find(editor.read(cx).episode(), cx).unwrap_or_else(|| {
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
        let Page::Episode(editor) = &taken.page;
        let vertical = self.panes[to].vertical;
        editor.update(cx, |editor, cx| editor.set_vertical(vertical, window, cx));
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
                let Page::Episode(editor) = &self.panes[pane].tabs[tab].page;
                let id = editor.read(cx).episode();
                self.new_tab(id, vertical, window, cx)
            }
            Held::Episode(id) => self.new_tab(id, vertical, window, cx),
        };
        let at = usize::from(!left);
        self.panes.insert(at, Pane::new(tab, vertical));
        self.ratio = 0.5;
        self.activate(at, cx);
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

    fn end_resize(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.resizing) {
            cx.notify();
        }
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
                .icon(Icon::new(tab.page.icon()))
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
            .on_select(cx.listener(move |desk, tab: &usize, _, cx| desk.show_tab(index, *tab, cx)))
            .on_close(cx.listener(move |desk, tab: &usize, _, cx| desk.close_tab(index, *tab, cx)))
            .when(!pane.tabs.is_empty() && typeset::available(cx), |strip| {
                let (label, icon) = if pane.vertical {
                    ("横書きにする", TEXT_HORIZONTAL)
                } else {
                    ("縦書きにする", TEXT_VERTICAL)
                };
                strip.trailing(
                    IconButton::new(("turn", index), Icon::path(icon), label)
                        .tooltip_side(TooltipSide::Left)
                        .on_click(
                            cx.listener(move |desk, _, window, cx| desk.turn(index, window, cx)),
                        ),
                )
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
        let theme = cx.theme().clone();
        let outline = self.outline.read(cx);
        let (icon, name) = match drag.held {
            Held::Tab { pane, tab } => {
                let page = &self.panes[pane].tabs[tab].page;
                (page.icon(), page.name(outline, cx))
            }
            Held::Episode(id) => (IconName::FileText, outline.name(id)),
        };
        let at = drag.pointer - self.area.origin;
        div()
            .absolute()
            .left(at.x + px(10.))
            .top(at.y + px(TOP_HEIGHT) + px(10.))
            .max_w(px(200.))
            .h(px(30.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.bg)
            .shadow_md()
            .text_size(px(13.))
            .child(Icon::new(icon).size(px(14.)).color(theme.text_secondary))
            .child(div().min_w_0().truncate().child(name))
            .into_any_element()
    }

    /// 離すとタブが入る面を、タブの段も含めて薄く塗って示す。
    fn landing(&self, drop: Drop, split: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let color = cx.theme().indicator_active;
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
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(left))
                .w(relative(width))
                .rounded(px(8.))
                .border_2()
                .border_color(color.opacity(0.6))
                .bg(color.opacity(0.1))
                .into_any_element(),
        )
    }

    /// 左右の面の境目。つかんでいる間は、速く動かしても外れないように全体で受ける。
    fn grip(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("grip")
            .absolute()
            .top_0()
            .bottom_0()
            .map(|grip| {
                if self.resizing {
                    grip.left_0().right_0()
                } else {
                    grip.left(relative(self.ratio)).ml(-GRIP).w(GRIP * 2.)
                }
            })
            .occlude()
            .cursor_col_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|desk, _, _, cx| {
                    desk.resizing = true;
                    cx.notify();
                }),
            )
    }

    /// 執筆面の大きさを測り、タブと境目を動かす知らせを受け取る。
    fn watch(
        &self,
        split: bool,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let desk = cx.entity();
        canvas(
            {
                let desk = desk.clone();
                move |bounds, _, cx| desk.update(cx, |desk, _| desk.area = bounds)
            },
            move |_, _, window, _| {
                // 指では、長押ししてからタブをつかむ。すぐ動かすと、タブの段を送る。
                let pressed = desk.clone();
                window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
                    if !phase.bubble() {
                        return;
                    }
                    pressed.update(cx, |desk, cx| match event.phase {
                        TouchPhase::Started => {
                            if let Some((pane, tab)) = desk.tab_at(event.start_position, compact) {
                                desk.grab(Held::Tab { pane, tab }, event.position, true, cx);
                                window.prevent_default();
                            }
                        }
                        TouchPhase::Moved => desk.drag_to(event.position, cx),
                        TouchPhase::Ended => desk.release(window, cx),
                        TouchPhase::Cancelled => {
                            desk.drag = None;
                            cx.notify();
                        }
                    });
                });
                let touched = desk.clone();
                window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                    // 上に重ねたプラグインの層が、先に受け取る。
                    if !phase.bubble() {
                        return;
                    }
                    touched.update(cx, |desk, cx| match event.phase {
                        TouchPhase::Started => {
                            let line = desk.area.left() + desk.area.size.width * desk.ratio;
                            if split
                                && !window.default_prevented()
                                && desk.area.contains(&event.position)
                                && (event.position.x - line).abs() < TOUCH_GRIP
                            {
                                desk.resizing = true;
                                window.prevent_default();
                            }
                        }
                        TouchPhase::Moved if desk.resizing => desk.resize_to(event.position.x, cx),
                        TouchPhase::Moved => {}
                        TouchPhase::Ended | TouchPhase::Cancelled => desk.end_resize(cx),
                    });
                });
                let moved = desk.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    let holding = moved.read(cx).resizing || moved.read(cx).drag.is_some();
                    if !phase.capture() || !holding {
                        return;
                    }
                    moved.update(cx, |desk, cx| {
                        // 窓の外で離すと、離した知らせが届かないことがある。
                        if event.pressed_button != Some(MouseButton::Left) {
                            desk.drag = None;
                            desk.resizing = false;
                            cx.notify();
                        } else if desk.resizing {
                            desk.resize_to(event.position.x, cx);
                        } else {
                            desk.drag_to(event.position, cx);
                        }
                    });
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                    if phase.capture() {
                        desk.update(cx, |desk, cx| {
                            desk.end_resize(cx);
                            desk.release(window, cx);
                        });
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
        let drop = drag.and_then(|drag| self.drop_at(drag, compact));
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
                    None => empty(&theme),
                };
                column(index, page)
            })
            .collect();
        div()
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
                    .bg(tab_strip(&theme))
                    .children(tabs),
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
                    .when(split, |body| body.child(self.grip(cx)))
                    .child(self.watch(split, compact, cx)),
            )
            .children(drop.and_then(|drop| self.landing(drop, split, cx)))
            .children(drag.map(|drag| self.lifted(drag, cx)))
    }
}

/// タブが1枚も無いとき。
fn empty(theme: &Theme) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .px(px(20.))
        .text_size(px(13.))
        .text_color(theme.text_secondary)
        .child("目次で話を選ぶと、ここに開きます。")
        .into_any_element()
}
