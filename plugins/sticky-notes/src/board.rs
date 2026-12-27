//! 付箋を並べる層。

use std::{
    cell::{Ref, RefCell},
    collections::HashMap,
    rc::Rc,
};

use egpui::{
    Icon, IconButton, IconName, InputFrame, StickyNote, StickyNotePile, StickyNotePileEdge,
    StickyNoteSide as Side, StickyNoteTab, StickyNoteTone, TextInput, TextInputEvent,
};
use fuminel_plugin::{Frame, ItemText, Items};
use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, Entity, HitboxBehavior, MouseButton,
    MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString,
    Size, Subscription, TouchDragEvent, TouchPhase, Window, canvas, div, point, prelude::*, px,
    size,
};

use crate::{
    fit::fit,
    note::Note,
    place::{self, EAR, NOTE, Stowed, inside, near_side, pushed_out},
};

const HEADER: Pixels = px(32.);
/// 紙の中の、文を書く所。縁の 1px ずつと余白を除く。
const BODY: Size<Pixels> = size(px(182.), px(132.));
const MARGIN: Pixels = px(24.);
/// これより動いたら、押しただけではなく引っ張った。
const THRESHOLD: f64 = 4.;

struct Field {
    input: Entity<TextInput>,
    text: Box<dyn ItemText>,
    _changes: [Subscription; 2],
}

/// つかんでいるもの。
#[derive(Clone, Copy)]
enum Held {
    /// 貼ってある付箋の上の帯。
    Note(u64),
    /// しまった付箋の耳。
    Ear(u64),
    /// 束の1枚と、引っ張らずに離したときに置く場所。離すまでは、まだ付箋ではない。
    Leaf(StickyNoteTone, Point<Pixels>),
}

struct Drag {
    held: Held,
    start: Point<Pixels>,
    pointer: Point<Pixels>,
    /// 付箋の左上から見た、つかんだ所。
    grip: Point<Pixels>,
    moved: bool,
}

pub struct Board {
    items: Rc<dyn Items>,
    /// `items` から作った付箋。後ろのものほど手前に出す。
    notes: RefCell<Vec<Note>>,
    editable: bool,
    fields: HashMap<u64, Field>,
    area: Bounds<Pixels>,
    drag: Option<Drag>,
    /// マウスが近づいている耳。
    hover: Option<u64>,
    _items: Subscription,
    _frame: Subscription,
}

impl Board {
    pub fn new(
        items: Rc<dyn Items>,
        editable: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let board = cx.weak_entity();
        let handle = window.window_handle();
        let changed = Rc::new(move |cx: &mut App| {
            let _ = handle.update(cx, |_, window, cx| {
                board.update(cx, |board, cx| board.follow(window, cx))
            });
        });
        let watch = items.watch(changed, cx);
        let mut board = Self {
            items,
            notes: RefCell::default(),
            editable,
            fields: HashMap::new(),
            area: Bounds::default(),
            drag: None,
            hover: None,
            _items: watch,
            _frame: cx.observe_global::<Frame>(|_, cx| cx.notify()),
        };
        board.follow(window, cx);
        board
    }

    /// 残してあるものに合わせる。ほかの端末で変わったときにも呼ばれる。
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let notes: Vec<_> = self.items.list(cx).into_iter().map(Note::read).collect();
        let ids: Vec<u64> = notes.iter().map(|note| note.id).collect();
        self.notes.replace(notes);
        self.fields.retain(|id, _| ids.contains(id));
        if self.editable {
            for id in ids {
                if !self.fields.contains_key(&id) {
                    self.add_field(id, window, cx);
                }
                self.sync(id, cx);
            }
        }
        cx.notify();
    }

    /// 欄で書いた文を残し、ほかで変わった所を欄に写す。変換の途中では、終わるまで待つ。
    fn sync(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(field) = self.fields.get_mut(&id) else {
            return;
        };
        let composing = field.input.read(cx).is_composing();
        field.text.compose(composing, cx);
        if composing {
            return;
        }
        let input = field.input.read(cx);
        let text = input.value().to_owned();
        field.text.write(&text, cx);
        for (range, new) in field.text.follow(cx) {
            field
                .input
                .update(cx, |input, cx| input.replace_range(range, &new, cx));
        }
    }

    /// 前の付箋に重なりきらないよう、少しずつずらす幅。
    fn step(&self) -> Pixels {
        MARGIN * (self.notes.borrow().len() % 8) as f32
    }

    /// 1枚足して、しまっていなければすぐ書けるようにする。
    fn insert(
        &mut self,
        tone: StickyNoteTone,
        position: Point<Pixels>,
        stowed: Option<Stowed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let numbers = self.notes.borrow();
        let number = numbers.iter().map(|note| note.number + 1).max();
        drop(numbers);
        let note = Note {
            id: 0,
            number: number.unwrap_or_default(),
            tone,
            text: "".into(),
            position,
            stowed,
            trashed: false,
        };
        let Some(id) = self.items.add(&note.data(), cx) else {
            return;
        };
        self.follow(window, cx);
        if stowed.is_none() {
            let input = self.fields[&id].input.clone();
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    fn add_field(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let note = self.notes.borrow().iter().find(|n| n.id == id).cloned();
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .multiline(true)
                .default_value(note.map(|note| note.text).unwrap_or_default())
                .placeholder("覚え書き")
                .max_height(BODY.height)
                .text_color(StickyNoteTone::ink())
                .cursor_color(StickyNoteTone::ink())
                .placeholder_color(StickyNoteTone::ink().opacity(0.6))
                .selection_color(StickyNoteTone::ink().opacity(0.2))
        });
        let changes = [
            cx.observe(&input, move |board, _, cx| board.sync(id, cx)),
            // 焦点が外れて確定した変換は、欄の知らせでは届かない。
            cx.subscribe(&input, move |board, _, event, cx| {
                if let TextInputEvent::Blur = event {
                    board.sync(id, cx);
                }
            }),
        ];
        let text = self.items.text(id, cx);
        self.fields.insert(
            id,
            Field {
                input,
                text,
                _changes: changes,
            },
        );
    }

    pub fn notes(&self) -> Ref<'_, Vec<Note>> {
        self.notes.borrow()
    }

    pub fn editable(&self) -> bool {
        self.editable
    }

    /// 消す。元に戻せるように、中身は残す。
    fn throw(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(id, |note| note.trashed = true, cx);
        self.items.set_trashed(id, true, cx);
        self.leave_field(id, window, cx);
        self.raise(id, cx);
    }

    /// 消した付箋を、消す前の場所に戻す。
    pub fn restore(&mut self, id: u64, cx: &mut Context<Self>) {
        self.edit(id, |note| note.trashed = false, cx);
        self.items.set_trashed(id, false, cx);
        self.raise(id, cx);
    }

    /// 欄が画面から消えるので、焦点を残さない。
    fn leave_field(&self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(field) = self.fields.get(&id)
            && field.input.read(cx).is_focused(window)
        {
            egpui::focus::leave(window, cx);
        }
    }

    /// 押した付箋を手前に出す。
    fn raise(&mut self, id: u64, cx: &mut Context<Self>) {
        self.notes.borrow_mut().sort_by_key(|note| note.id == id);
        self.items.raise(id, cx);
        cx.notify();
    }

    fn edit(&self, id: u64, change: impl FnOnce(&mut Note), cx: &mut App) {
        let mut notes = self.notes.borrow_mut();
        let Some(note) = notes.iter_mut().find(|note| note.id == id) else {
            return;
        };
        change(note);
        let data = note.data();
        drop(notes);
        self.items.set_data(id, &data, cx);
    }

    /// 手前に出す。しまってあれば、しまう前の場所に戻す。
    pub fn unstow(&mut self, id: u64, cx: &mut Context<Self>) {
        self.edit(id, |note| note.stowed = None, cx);
        self.raise(id, cx);
    }

    fn stow(&mut self, id: u64, stowed: Stowed, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(id, |note| note.stowed = Some(stowed), cx);
        self.leave_field(id, window, cx);
        cx.notify();
    }

    /// 貼ってある付箋か、しまった付箋を動かしているか。その間は、束と耳を動かさない。
    pub fn carrying(&self) -> bool {
        self.drag
            .as_ref()
            .is_some_and(|drag| !matches!(drag.held, Held::Leaf(..)))
    }

    fn ears(&self, cx: &App) -> Vec<(u64, Stowed)> {
        let frame = cx.global::<Frame>();
        place::ears(
            &self.notes.borrow(),
            self.editable,
            &frame.left_edge,
            &frame.right_edge,
        )
    }

    /// 付箋を貼れる所。左の帯のほかは、どこにでも貼れる。
    fn room(&self, cx: &App) -> Bounds<Pixels> {
        let left = cx.global::<Frame>().rail_width;
        Bounds::from_corners(point(left, px(0.)), self.area.bottom_right())
    }

    /// `position` は窓の左上から、`grip` は付箋の左上から。
    fn grab(
        &mut self,
        held: Held,
        position: Point<Pixels>,
        grip: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.drag = Some(Drag {
            held,
            start: position,
            pointer: position,
            grip,
            moved: false,
        });
        if let Held::Note(id) = held {
            self.raise(id, cx);
        }
        cx.notify();
    }

    fn grab_leaf(&mut self, tone: StickyNoteTone, position: Point<Pixels>, cx: &mut Context<Self>) {
        // 引っ張らなければ、束の左上に置く。
        let gap = StickyNotePile::REACH.full + MARGIN + self.step();
        let room = self.room(cx);
        let corner = point(
            room.right() - NOTE.width - gap,
            cx.global::<Frame>().right_edge.end - NOTE.height - gap,
        );
        self.grab_paper(tone, position, inside(corner, NOTE, room), cx);
    }

    /// 一覧の束の1枚をつかむ。引っ張らなければ、`beside` の隣に置く。
    pub fn grab_beside(
        &mut self,
        tone: StickyNoteTone,
        position: Point<Pixels>,
        beside: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let gap = MARGIN + self.step();
        self.grab_paper(tone, position, beside + point(gap, gap), cx);
    }

    /// 束から引き出す付箋は、帯の左寄りをつかむ。
    fn grab_paper(
        &mut self,
        tone: StickyNoteTone,
        position: Point<Pixels>,
        corner: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let grip = point(px(40.), HEADER / 2.);
        self.grab(Held::Leaf(tone, corner), position, grip, cx);
    }

    fn grab_ear(&mut self, id: u64, position: Point<Pixels>, cx: &mut Context<Self>) {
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
            Held::Ear(_) | Held::Leaf(..) => {
                (0.5 + (drag.pointer.x - drag.start.x).abs() / px(240.)).min(1.)
            }
        }
    }

    /// つかんでいる付箋の左上。左右は、端にしまえるよう画面の外にも出す。
    fn held_corner(&self, drag: &Drag, scale: f32) -> Point<Pixels> {
        let corner = drag.pointer - drag.grip * scale;
        let size = size(NOTE.width * scale, NOTE.height * scale);
        point(corner.x, inside(corner, size, self.area).y)
    }

    /// いま離すとしまう側。
    fn stow_side(&self, drag: &Drag) -> Option<Side> {
        near_side(drag.pointer.x, self.area.size).or_else(|| match drag.held {
            Held::Note(_) => pushed_out(drag.pointer.x - drag.grip.x, self.area.size),
            // 端から引き出す途中では、まだ端の外に出ている。
            Held::Ear(_) | Held::Leaf(..) => None,
        })
    }

    fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.drag else { return };
        drag.pointer = position;
        drag.moved |= (position - drag.start).magnitude() > THRESHOLD;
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
                Held::Leaf(tone, corner) => {
                    self.insert(tone, corner, None, window, cx);
                }
            }
            return;
        }
        let position = inside(drag.pointer - drag.grip, NOTE, self.room(cx));
        let order = self
            .ears(cx)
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
                Held::Leaf(..),
                Some(Stowed {
                    side: Side::Right, ..
                }),
            ) => {}
            (Held::Leaf(tone, _), stowed) => self.insert(tone, position, stowed, window, cx),
            (Held::Note(id) | Held::Ear(id), Some(stowed)) => self.stow(id, stowed, window, cx),
            (Held::Note(id) | Held::Ear(id), None) => {
                let place = |note: &mut Note| {
                    note.position = position;
                    note.stowed = None;
                };
                self.edit(id, place, cx);
                self.raise(id, cx);
            }
        }
    }

    /// つかんだ所に戻す。
    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        cx.notify();
    }

    /// 指で押した所が耳か付箋の上の帯なら、つかむ。gpui は指の動きをマウスの動きとして送らない。
    /// つかんだときだけ `true` を返す。それ以外は、押す・送る操作のままにする。
    fn grab_by_touch(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        /// 耳は細いので、指では端からこの幅までで受ける。
        const REACH: Pixels = px(28.);
        if !self.editable {
            return false;
        }
        if !self.area.contains(&position) {
            return false;
        }
        if let Some(id) = self.ear_at(position, |_| REACH, cx) {
            self.grab_ear(id, position, cx);
            return true;
        }
        let touched = self.notes.borrow().iter().rev().find_map(|note| {
            let corner = inside(note.position, NOTE, self.room(cx));
            (note.stowed.is_none()
                && !note.trashed
                && Bounds::new(corner, NOTE).contains(&position))
            .then_some((note.id, position - corner))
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

    /// その位置にある耳。`width` は、付箋の id から耳の幅を返す。
    fn ear_at(&self, at: Point<Pixels>, width: impl Fn(u64) -> Pixels, cx: &App) -> Option<u64> {
        self.ears(cx).into_iter().find_map(|(id, ear)| {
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
        let next = position.filter(|_| !self.carrying()).and_then(|at| {
            let width = |id| {
                if self.hover == Some(id) {
                    StickyNoteTab::OPEN_WIDTH
                } else {
                    EAR.width
                }
            };
            self.ear_at(at, width, cx)
        });
        if next != self.hover {
            self.hover = next;
            cx.notify();
        }
    }

    /// 右の端の下から顔を出す、色ごとの束。
    fn pile(&self, cx: &mut Context<Self>) -> AnyElement {
        let (top, _) = place::pile(cx.global::<Frame>().right_edge.end);
        let board = cx.entity();
        StickyNotePile::new("pile", StickyNotePileEdge::Right)
            .still(self.carrying())
            .on_press(move |&leaf, position, _, cx| {
                board.update(cx, |board, cx| {
                    board.grab_leaf(StickyNoteTone::ALL[leaf], position, cx)
                })
            })
            .absolute()
            .right_0()
            .top(top)
            .into_any_element()
    }

    /// しまった付箋の耳。近づけると伸びて、1行目が見える。
    fn ear(&self, note: &Note, ear: Stowed, cx: &mut Context<Self>) -> AnyElement {
        let id = note.id;
        let label = title(&note.text);
        StickyNoteTab::new(("ear", id), note.tone, ear.side, label)
            .open(self.hover == Some(id))
            .on_press(cx.listener(move |board, position: &Point<Pixels>, _, cx| {
                board.grab_ear(id, *position, cx);
            }))
            .absolute()
            .top(ear.y)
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
    fn pulled(&self, drag: &Drag, tone: StickyNoteTone, title: SharedString) -> AnyElement {
        let scale = Self::scale(drag);
        let corner = self.held_corner(drag, scale);
        let size = size(NOTE.width * scale, NOTE.height * scale);
        lay(StickyNote::new("pulled", tone), corner, size)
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

    fn note(
        &self,
        note: &Note,
        drag: Option<&Drag>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = note.id;
        let position = match drag {
            Some(drag) => self.held_corner(drag, 1.),
            None => inside(note.position, NOTE, self.room(cx)),
        };
        let header = div()
            .id("header")
            .h(HEADER)
            .flex_none()
            .flex()
            .items_center()
            .justify_end()
            .px(px(2.))
            .when(self.editable, |header| {
                header
                    .cursor_grab()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |board, event: &MouseDownEvent, _, cx| {
                            let grip = event.position - position;
                            board.grab(Held::Note(id), event.position, grip, cx);
                        }),
                    )
                    .child(
                        div()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                IconButton::new("remove", Icon::new(IconName::X), "消す")
                                    .color(StickyNoteTone::ink())
                                    .on_click(cx.listener(move |board, _, window, cx| {
                                        board.throw(id, window, cx)
                                    })),
                            ),
                    )
            });
        let body = match self.fields.get(&id) {
            Some(field) => field.input.clone().into_any_element(),
            None => note.text.clone().into_any_element(),
        };
        let (font_size, line_height) = fit(&note.text, BODY, window);
        lay(StickyNote::new(("note", id), note.tone), position, NOTE)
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
                    .pb(px(10.))
                    .text_size(font_size)
                    .line_height(line_height)
                    .overflow_y_scroll()
                    .when_some(self.fields.get(&id), |sheet, field| {
                        sheet.input_frame(&field.input, cx)
                    })
                    .child(body),
            )
            .into_any_element()
    }
}

impl Render for Board {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let notes = self.notes.borrow().clone();
        let drag = self.drag.as_ref().filter(|drag| drag.moved);
        let held = drag.and_then(|drag| match drag.held {
            Held::Note(id) | Held::Ear(id) => Some(id),
            Held::Leaf(..) => None,
        });
        let find = |id: u64| notes.iter().find(|note| note.id == id);
        // 奥から、付箋、耳、束、つかんでいる付箋の順に重ねる。
        let mut layers: Vec<AnyElement> = notes
            .iter()
            .filter(|note| note.stowed.is_none() && !note.trashed && held != Some(note.id))
            .map(|note| self.note(note, None, window, cx))
            .collect();
        for (id, ear) in self.ears(cx) {
            if let Some(note) = find(id).filter(|_| held != Some(id)) {
                layers.push(self.ear(note, ear, cx));
            }
        }
        if self.editable {
            layers.push(self.pile(cx));
        }
        if let Some(drag) = drag {
            layers.extend(match drag.held {
                Held::Note(id) => find(id).map(|note| self.note(note, Some(drag), window, cx)),
                Held::Ear(id) => {
                    find(id).map(|note| self.pulled(drag, note.tone, title(&note.text)))
                }
                Held::Leaf(tone, _) => Some(self.pulled(drag, tone, "".into())),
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
                    window.insert_hitbox(bounds, HitboxBehavior::Normal)
                }
            },
            move |_, layer, window, _| {
                let touched = board.clone();
                window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                    // 束が先に受け取っているか、手前にメニューや窓があれば、つかまない。
                    if phase.capture()
                        && event.phase == TouchPhase::Started
                        && !window.default_prevented()
                        && layer.is_hovered_at(event.position, window)
                        && touched.update(cx, |board, cx| board.grab_by_touch(event.position, cx))
                    {
                        window.prevent_default();
                    }
                });
                let left = board.clone();
                window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                    if phase.capture() {
                        left.update(cx, |board, cx| board.hover_to(None, cx));
                    }
                });
                let moved = board.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture() {
                        moved.update(cx, |board, cx| board.hover_to(Some(event.position), cx));
                    }
                });
                follow(board, window);
            },
        )
        .absolute()
        .size_full();
        div().relative().size_full().children(layers).child(watch)
    }
}

/// つかんでいるものを、指とマウスの動きに合わせる。描くときに呼ぶ。
pub fn follow(board: Entity<Board>, window: &mut Window) {
    let touched = board.clone();
    window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
        if !phase.capture() {
            return;
        }
        touched.update(cx, |board, cx| match event.phase {
            TouchPhase::Started => {}
            TouchPhase::Moved => board.drag_to(event.position, cx),
            TouchPhase::Ended => board.release(window, cx),
            TouchPhase::Cancelled => board.cancel(cx),
        });
    });
    let moved = board.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if !phase.capture() {
            return;
        }
        moved.update(cx, |board, cx| {
            // 窓の外で離すと、離した知らせが届かないことがある。
            if event.pressed_button == Some(MouseButton::Left) {
                board.drag_to(event.position, cx);
            } else {
                board.release(window, cx);
            }
        });
    });
    window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
        if phase.capture() {
            board.update(cx, |board, cx| board.release(window, cx));
        }
    });
}

/// 紙を、この場所と大きさで置く。
fn lay(sheet: StickyNote, position: Point<Pixels>, size: Size<Pixels>) -> StickyNote {
    sheet
        .absolute()
        .left(position.x)
        .top(position.y)
        .w(size.width)
        .h(size.height)
        .occlude()
        .text_size(px(14.))
        .line_height(px(22.))
}

/// 耳に出す名前。1行目を使う。
pub fn title(text: &str) -> SharedString {
    match text.lines().next().map(str::trim) {
        Some(line) if !line.is_empty() => line.to_owned().into(),
        _ => "（空の付箋）".into(),
    }
}
