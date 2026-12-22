//! 付箋を並べる層。

use std::collections::HashMap;

use egpui::{
    Icon, IconName, TextInput, TextInputEvent,
    motion::{Spring, Transition, animate, animate_from},
};
use gpui::{
    AnyElement, Bounds, Context, CursorStyle, Div, Entity, Hsla, MouseButton, MouseDownEvent,
    MouseExitEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Size, Subscription,
    TouchDragEvent, TouchPhase, Window, canvas, div, point, prelude::*, px, rgb, size,
};

use crate::{
    Note, Notes, PAPERS, Paper,
    place::{
        self, EAR, EAR_OPEN, LEAF, LEAF_STEP, NOTE, PILE_BOTTOM, Side, Stowed, inside, near_side,
        pushed_out,
    },
};

const HEADER: Pixels = px(32.);
const MARGIN: Pixels = px(24.);
/// これより動いたら、押しただけではなく引っ張った。
const THRESHOLD: f64 = 4.;

/// 束と耳が飛び出す動き。少し行き過ぎてから戻る。
const POP: Spring = Spring::new(420., 20., 0.7);
/// 束が、ふだん・近づけたとき・指したときに、端から出ている幅。
const LEAF_PEEK: Pixels = px(10.);
const LEAF_OUT: Pixels = px(40.);

struct Field {
    input: Entity<TextInput>,
    _change: Subscription,
}

/// つかんでいるもの。
#[derive(Clone, Copy)]
enum Held {
    /// 貼ってある付箋の上の帯。
    Note(usize),
    /// しまった付箋の耳。
    Ear(usize),
    /// 束の1枚。離すまでは、まだ付箋ではない。
    Leaf(&'static Paper),
}

struct Drag {
    held: Held,
    start: Point<Pixels>,
    pointer: Point<Pixels>,
    /// 付箋の左上から見た、つかんだ所。
    grip: Point<Pixels>,
    moved: bool,
}

/// マウスが近づいているもの。
#[derive(Clone, Copy, Default, PartialEq)]
struct Hover {
    pile: bool,
    leaf: Option<usize>,
    ear: Option<usize>,
}

pub struct Board {
    notes: Notes,
    editable: bool,
    fields: HashMap<usize, Field>,
    area: Bounds<Pixels>,
    drag: Option<Drag>,
    hover: Hover,
}

impl Board {
    pub fn new(notes: Notes, editable: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut board = Self {
            notes,
            editable,
            fields: HashMap::new(),
            area: Bounds::default(),
            drag: None,
            hover: Hover::default(),
        };
        if editable {
            let ids: Vec<usize> = board.notes.borrow().iter().map(|note| note.id).collect();
            for id in ids {
                board.add_field(id, window, cx);
            }
        }
        board
    }

    /// 左の帯のボタンから足す。
    pub fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let step = self.step();
        let position = point(MARGIN + step, MARGIN + step);
        self.insert(&PAPERS[0], position, None, window, cx);
    }

    /// 前の付箋に重なりきらないよう、少しずつずらす幅。
    fn step(&self) -> Pixels {
        MARGIN * (self.notes.borrow().len() % 8) as f32
    }

    /// 1枚足して、しまっていなければすぐ書けるようにする。
    fn insert(
        &mut self,
        paper: &'static Paper,
        position: Point<Pixels>,
        stowed: Option<Stowed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = {
            let mut notes = self.notes.borrow_mut();
            let id = notes.iter().map(|note| note.id + 1).max().unwrap_or(0);
            notes.push(Note {
                id,
                paper,
                text: "".into(),
                position,
                stowed,
            });
            id
        };
        self.add_field(id, window, cx);
        if stowed.is_none() {
            let input = self.fields[&id].input.clone();
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    fn add_field(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let text = self
            .notes
            .borrow()
            .iter()
            .find(|note| note.id == id)
            .map(|note| note.text.clone())
            .unwrap_or_default();
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .multiline(true)
                .default_value(text)
                .placeholder("覚え書き")
                .text_size(px(14.))
                .line_height(px(22.))
                .max_height(NOTE.height - HEADER - px(12.))
                .text_color(ink())
                .cursor_color(ink())
                .placeholder_color(ink().opacity(0.6))
                .selection_color(ink().opacity(0.2))
        });
        let change = cx.subscribe(&input, move |board, input, event, cx| {
            if matches!(event, TextInputEvent::Change) {
                let text = input.read(cx).value().to_owned();
                if let Some(note) = board.notes.borrow_mut().iter_mut().find(|n| n.id == id) {
                    note.text = text.into();
                }
            }
        });
        self.fields.insert(
            id,
            Field {
                input,
                _change: change,
            },
        );
    }

    fn remove(&mut self, id: usize, cx: &mut Context<Self>) {
        self.notes.borrow_mut().retain(|note| note.id != id);
        self.fields.remove(&id);
        cx.notify();
    }

    /// 押した付箋を手前に出す。
    fn raise(&mut self, id: usize, cx: &mut Context<Self>) {
        self.notes.borrow_mut().sort_by_key(|note| note.id == id);
        cx.notify();
    }

    fn edit(&self, id: usize, change: impl FnOnce(&mut Note)) {
        if let Some(note) = self.notes.borrow_mut().iter_mut().find(|n| n.id == id) {
            change(note);
        }
    }

    /// しまった付箋を、しまう前の場所に戻す。
    fn unstow(&mut self, id: usize, cx: &mut Context<Self>) {
        self.edit(id, |note| note.stowed = None);
        self.raise(id, cx);
    }

    fn stow(&mut self, id: usize, stowed: Stowed, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(id, |note| note.stowed = Some(stowed));
        // 欄が画面から消えるので、焦点を残さない。
        if let Some(field) = self.fields.get(&id)
            && field.input.read(cx).is_focused(window)
        {
            egpui::focus::leave(window, cx);
        }
        cx.notify();
    }

    fn leaves(&self) -> usize {
        if self.editable { PAPERS.len() } else { 0 }
    }

    fn ears(&self) -> Vec<(usize, Stowed)> {
        place::ears(&self.notes.borrow(), self.leaves(), self.area.size)
    }

    /// `position` は窓の左上から、`grip` は付箋の左上から。
    fn grab(
        &mut self,
        held: Held,
        position: Point<Pixels>,
        grip: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let start = position - self.area.origin;
        self.drag = Some(Drag {
            held,
            start,
            pointer: start,
            grip,
            moved: false,
        });
        if let Held::Note(id) = held {
            self.raise(id, cx);
        }
        cx.notify();
    }

    /// 束から引き出す付箋は、帯の左寄りをつかむ。
    fn grab_leaf(&mut self, leaf: usize, position: Point<Pixels>, cx: &mut Context<Self>) {
        let grip = point(px(40.), HEADER / 2.);
        self.grab(Held::Leaf(&PAPERS[leaf]), position, grip, cx);
    }

    fn grab_ear(&mut self, id: usize, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.editable {
            self.grab(Held::Ear(id), position, point(px(40.), HEADER / 2.), cx);
        } else {
            // 動かせないときも、読むために出すことはできる。
            self.unstow(id, cx);
        }
    }

    /// 引き出している間は、引くほど元の大きさに近づける。
    fn scale(drag: &Drag) -> f32 {
        match drag.held {
            Held::Note(_) => 1.,
            Held::Ear(_) | Held::Leaf(_) => {
                (0.5 + (drag.pointer.x - drag.start.x).abs() / px(240.)).min(1.)
            }
        }
    }

    /// つかんでいる付箋の左上。左右は、端にしまえるよう画面の外にも出す。
    fn held_corner(&self, drag: &Drag, scale: f32) -> Point<Pixels> {
        let corner = drag.pointer - drag.grip * scale;
        let size = size(NOTE.width * scale, NOTE.height * scale);
        point(corner.x, inside(corner, size, self.area.size).y)
    }

    /// いま離すとしまう側。
    fn stow_side(&self, drag: &Drag) -> Option<Side> {
        near_side(drag.pointer.x, self.area.size).or_else(|| match drag.held {
            Held::Note(_) => pushed_out(drag.pointer.x - drag.grip.x, self.area.size),
            // 端から引き出す途中では、まだ端の外に出ている。
            Held::Ear(_) | Held::Leaf(_) => None,
        })
    }

    fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let pointer = position - self.area.origin;
        let Some(drag) = &mut self.drag else { return };
        drag.pointer = pointer;
        drag.moved |= (pointer - drag.start).magnitude() > THRESHOLD;
        cx.notify();
    }

    /// 離した所に貼る。端の近くなら、しまう。
    fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        cx.notify();
        if !drag.moved {
            match drag.held {
                Held::Note(_) => {}
                Held::Ear(id) => self.unstow(id, cx),
                Held::Leaf(paper) => {
                    // 束の左上に置く。
                    let gap = LEAF.width + MARGIN + self.step();
                    let corner = point(
                        self.area.size.width - NOTE.width - gap,
                        self.area.size.height - NOTE.height - gap,
                    );
                    let position = inside(corner, NOTE, self.area.size);
                    self.insert(paper, position, None, window, cx);
                }
            }
            return;
        }
        let position = inside(drag.pointer - drag.grip, NOTE, self.area.size);
        let order = self
            .ears()
            .iter()
            .map(|(_, ear)| ear.order + 1)
            .max()
            .unwrap_or(0);
        let stowed = self.stow_side(&drag).map(|side| Stowed {
            side,
            y: drag.pointer.y - EAR.height / 2.,
            order,
        });
        match (drag.held, stowed) {
            // 右の端は束のある所なので、戻したとみなして貼らない。
            (
                Held::Leaf(_),
                Some(Stowed {
                    side: Side::Right, ..
                }),
            ) => {}
            (Held::Leaf(paper), stowed) => self.insert(paper, position, stowed, window, cx),
            (Held::Note(id) | Held::Ear(id), Some(stowed)) => self.stow(id, stowed, window, cx),
            (Held::Note(id) | Held::Ear(id), None) => {
                self.edit(id, |note| {
                    note.position = position;
                    note.stowed = None;
                });
                self.raise(id, cx);
            }
        }
    }

    /// つかんだ所に戻す。
    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        cx.notify();
    }

    /// 指で押した所が束・耳・付箋の上の帯なら、つかむ。gpui は指の動きをマウスの動きとして送らない。
    /// つかんだときだけ `true` を返す。それ以外は、押す・送る操作のままにする。
    fn grab_by_touch(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        /// 束と耳は細いので、指では端からこの幅までで受ける。
        const REACH: Pixels = px(28.);
        if !self.editable {
            return false;
        }
        let at = position - self.area.origin;
        if !Bounds::new(Point::default(), self.area.size).contains(&at) {
            return false;
        }
        if at.x >= self.area.size.width - REACH
            && let Some(leaf) = self.leaf_at(at.y)
        {
            self.grab_leaf(leaf, position, cx);
            return true;
        }
        if let Some(id) = self.ear_at(at, |_| REACH) {
            self.grab_ear(id, position, cx);
            return true;
        }
        let touched = self.notes.borrow().iter().rev().find_map(|note| {
            let corner = inside(note.position, NOTE, self.area.size);
            (note.stowed.is_none() && Bounds::new(corner, NOTE).contains(&at))
                .then_some((note.id, at - corner))
        });
        let Some((id, grip)) = touched else {
            return false;
        };
        // 右端は、閉じるボタン。
        if grip.y >= HEADER || grip.x >= NOTE.width - HEADER {
            return false;
        }
        self.grab(Held::Note(id), position, grip, cx);
        true
    }

    /// その高さにある、束の1枚。
    fn leaf_at(&self, y: Pixels) -> Option<usize> {
        let leaves = self.leaves();
        let (top, height) = place::pile(leaves, self.area.size);
        (leaves > 0 && y >= top && y < top + height)
            .then(|| (((y - top) / LEAF_STEP) as usize).min(leaves - 1))
    }

    /// その位置にある耳。`width` は、付箋の id から耳の幅を返す。
    fn ear_at(&self, at: Point<Pixels>, width: impl Fn(usize) -> Pixels) -> Option<usize> {
        self.ears().into_iter().find_map(|(id, ear)| {
            let from_edge = match ear.side {
                Side::Left => at.x,
                Side::Right => self.area.size.width - at.x,
            };
            (from_edge >= px(0.)
                && from_edge < width(id)
                && at.y >= ear.y
                && at.y < ear.y + EAR.height)
                .then_some(id)
        })
    }

    /// マウスが動いた。窓の外に出たら `None`。
    fn hover_to(&mut self, position: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        // 貼ってある付箋を動かしている間は、束と耳を動かさない。
        let busy = self
            .drag
            .as_ref()
            .is_some_and(|drag| !matches!(drag.held, Held::Leaf(_)));
        let next = match position {
            Some(position) if !busy => self.hover_at(position - self.area.origin),
            _ => Hover::default(),
        };
        if next != self.hover {
            self.hover = next;
            cx.notify();
        }
    }

    fn hover_at(&self, at: Point<Pixels>) -> Hover {
        let from_right = self.area.size.width - at.x;
        let (top, height) = place::pile(self.leaves(), self.area.size);
        // 出たあとは広めに取り、境目で出たり入ったりしないようにする。
        let (reach, margin) = if self.hover.pile {
            (px(96.), px(32.))
        } else {
            (px(64.), px(16.))
        };
        let pile = self.leaves() > 0
            && from_right >= px(0.)
            && from_right < reach
            && at.y >= top - margin
            && at.y < top + height + margin;
        Hover {
            pile,
            leaf: (pile && from_right < LEAF.width)
                .then(|| self.leaf_at(at.y))
                .flatten(),
            ear: self.ear_at(at, |id| {
                if self.hover.ear == Some(id) {
                    EAR_OPEN
                } else {
                    EAR.width
                }
            }),
        }
    }

    /// 右の端の下から顔を出す、色ごとの束。
    fn pile(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        /// 行き過ぎて戻る動きでも端とのすき間が見えないように、画面の外に足す幅。
        const HIDDEN: Pixels = px(16.);
        (0..self.leaves())
            .map(|leaf| {
                let paper = &PAPERS[leaf];
                let hovered = self.hover.leaf == Some(leaf);
                let out = if hovered {
                    LEAF.width
                } else if self.hover.pile {
                    LEAF_OUT
                } else {
                    LEAF_PEEK
                };
                // 上から順に飛び出す。
                let delay = if hovered { 0. } else { leaf as f32 * 0.025 };
                let out = animate(
                    window,
                    cx,
                    ("leaf-out", leaf),
                    out.into(),
                    Transition::from(POP).delay(delay),
                );
                let above = (self.leaves() - 1 - leaf) as f32;
                div()
                    .id(("leaf", leaf))
                    .absolute()
                    .right(px(out) - LEAF.width - HIDDEN)
                    .bottom(PILE_BOTTOM + LEAF_STEP * above)
                    .w(LEAF.width + HIDDEN)
                    .h(LEAF.height)
                    .occlude()
                    .rounded(px(6.))
                    .bg(rgb(paper.face))
                    .border_1()
                    .border_color(rgb(paper.line))
                    .shadow_sm()
                    .cursor_grab()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |board, event: &MouseDownEvent, _, cx| {
                            board.grab_leaf(leaf, event.position, cx);
                        }),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// しまった付箋の耳。近づけると伸びて、1行目が見える。
    fn ear(
        &self,
        note: &Note,
        ear: Stowed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = note.id;
        let open = self.hover.ear == Some(id);
        // しまった直後は、伸びた形から縮んで端に収まる。
        let width = animate_from(
            window,
            cx,
            ("ear-width", id),
            EAR_OPEN.into(),
            if open { EAR_OPEN } else { EAR.width }.into(),
            POP,
        );
        let shown = (px(width) - EAR.width) / (EAR_OPEN - EAR.width);
        div()
            .id(("ear", id))
            .absolute()
            .top(ear.y)
            .map(|tab| match ear.side {
                Side::Left => tab.left_0().rounded_r(px(6.)).border_l_0(),
                Side::Right => tab.right_0().rounded_l(px(6.)).border_r_0(),
            })
            .w(px(width))
            .h(EAR.height)
            .occlude()
            .overflow_hidden()
            .flex()
            .items_center()
            .px(px(10.))
            .bg(rgb(note.paper.face))
            .border_1()
            .border_color(rgb(note.paper.line))
            .shadow_sm()
            .text_color(ink())
            .text_size(px(12.))
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |board, event: &MouseDownEvent, _, cx| {
                    board.grab_ear(id, event.position, cx);
                }),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .opacity(shown.clamp(0., 1.))
                    .child(title(&note.text)),
            )
            .into_any_element()
    }

    /// つかんでいる付箋は影を濃くする。離すとしまう所では、薄くして知らせる。
    fn lift<E: Styled>(&self, sheet: E, drag: &Drag) -> E {
        match self.stow_side(drag) {
            // 影は薄い紙に透けるので付けない。
            Some(_) => sheet.opacity(0.65),
            None => sheet.shadow_lg(),
        }
    }

    /// 束や耳から引き出している途中の付箋。
    fn pulled(&self, drag: &Drag, paper: &Paper, title: SharedString) -> AnyElement {
        let scale = Self::scale(drag);
        let corner = self.held_corner(drag, scale);
        sheet(paper, corner, size(NOTE.width * scale, NOTE.height * scale))
            .cursor(CursorStyle::ClosedHand)
            .map(|sheet| self.lift(sheet, drag))
            .child(
                div()
                    .h(HEADER * scale)
                    .flex_none()
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .child(div().min_w_0().truncate().child(title)),
            )
            .into_any_element()
    }

    fn note(&self, note: &Note, drag: Option<&Drag>, cx: &mut Context<Self>) -> AnyElement {
        let id = note.id;
        let position = match drag {
            Some(drag) => self.held_corner(drag, 1.),
            None => inside(note.position, NOTE, self.area.size),
        };
        let header = div()
            .id("header")
            .h(HEADER)
            .flex_none()
            .flex()
            .items_center()
            .justify_end()
            .px(px(4.))
            .when(self.editable, |header| {
                header
                    .cursor_grab()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |board, event: &MouseDownEvent, _, cx| {
                            let grip = event.position - board.area.origin - position;
                            board.grab(Held::Note(id), event.position, grip, cx);
                        }),
                    )
                    .child(
                        div()
                            .id("remove")
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|close| close.bg(ink().opacity(0.1)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |board, _, _, cx| board.remove(id, cx)))
                            .child(Icon::new(IconName::X).size(px(14.)).color(ink())),
                    )
            });
        let body = match self.fields.get(&id) {
            Some(field) => field.input.clone().into_any_element(),
            None => note.text.clone().into_any_element(),
        };
        sheet(note.paper, position, NOTE)
            .id(("note", id))
            .map(|sheet| match drag {
                Some(drag) => self.lift(sheet, drag),
                None => sheet.shadow_md(),
            })
            .capture_any_mouse_down(cx.listener(move |board, _, _, cx| board.raise(id, cx)))
            .child(header)
            .child(
                div()
                    .id("body")
                    .flex_1()
                    .min_h_0()
                    .px(px(12.))
                    .pb(px(12.))
                    .overflow_y_scroll()
                    .child(body),
            )
            .into_any_element()
    }
}

impl Render for Board {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let notes = self.notes.clone();
        let notes = notes.borrow();
        let drag = self.drag.as_ref().filter(|drag| drag.moved);
        let held = drag.and_then(|drag| match drag.held {
            Held::Note(id) | Held::Ear(id) => Some(id),
            Held::Leaf(_) => None,
        });
        let find = |id: usize| notes.iter().find(|note| note.id == id);
        // 奥から、付箋、耳、束、つかんでいる付箋の順に重ねる。
        let mut layers: Vec<AnyElement> = notes
            .iter()
            .filter(|note| note.stowed.is_none() && held != Some(note.id))
            .map(|note| self.note(note, None, cx))
            .collect();
        for (id, ear) in self.ears() {
            if let Some(note) = find(id).filter(|_| held != Some(id)) {
                layers.push(self.ear(note, ear, window, cx));
            }
        }
        layers.extend(self.pile(window, cx));
        if let Some(drag) = drag {
            layers.extend(match drag.held {
                Held::Note(id) => find(id).map(|note| self.note(note, Some(drag), cx)),
                Held::Ear(id) => {
                    find(id).map(|note| self.pulled(drag, note.paper, title(&note.text)))
                }
                Held::Leaf(paper) => Some(self.pulled(drag, paper, "".into())),
            });
        }
        let board = cx.entity();
        // 層の大きさを測る。つかんでいる間の、層の外に出た動きも受け取る。
        let watch = canvas(
            {
                let board = board.clone();
                move |bounds, window, cx| {
                    if board.read(cx).area != bounds {
                        window.on_next_frame(move |_, cx| {
                            board.update(cx, |board, cx| {
                                board.area = bounds;
                                cx.notify();
                            });
                        });
                    }
                }
            },
            move |_, _, window, _| {
                let touched = board.clone();
                window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                    if !phase.capture() {
                        return;
                    }
                    touched.update(cx, |board, cx| match event.phase {
                        TouchPhase::Started => {
                            if board.grab_by_touch(event.position, cx) {
                                window.prevent_default();
                            }
                        }
                        TouchPhase::Moved => board.drag_to(event.position, cx),
                        TouchPhase::Ended => board.release(window, cx),
                        TouchPhase::Cancelled => board.cancel(cx),
                    });
                });
                let left = board.clone();
                window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                    if phase.capture() {
                        left.update(cx, |board, cx| board.hover_to(None, cx));
                    }
                });
                let moved = board.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase.capture() {
                        moved.update(cx, |board, cx| {
                            board.hover_to(Some(event.position), cx);
                            // 窓の外で離すと、離した知らせが届かないことがある。
                            if event.pressed_button == Some(MouseButton::Left) {
                                board.drag_to(event.position, cx);
                            } else {
                                board.release(window, cx);
                            }
                        });
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                    if phase.capture() {
                        board.update(cx, |board, cx| board.release(window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_full();
        div().relative().size_full().child(watch).children(layers)
    }
}

/// 付箋の紙。
fn sheet(paper: &Paper, position: Point<Pixels>, size: Size<Pixels>) -> Div {
    div()
        .absolute()
        .left(position.x)
        .top(position.y)
        .w(size.width)
        .h(size.height)
        .occlude()
        .flex()
        .flex_col()
        .rounded(px(8.))
        .bg(rgb(paper.face))
        .border_1()
        .border_color(rgb(paper.line))
        .text_color(ink())
        .text_size(px(14.))
        .line_height(px(22.))
}

/// 耳に出す名前。1行目を使う。
fn title(text: &str) -> SharedString {
    match text.lines().next().map(str::trim) {
        Some(line) if !line.is_empty() => line.to_owned().into(),
        _ => "（空の付箋）".into(),
    }
}

/// 紙が明るい色なので、画面の明暗によらず濃い色で書く。
fn ink() -> Hsla {
    rgb(0x3b3212).into()
}
