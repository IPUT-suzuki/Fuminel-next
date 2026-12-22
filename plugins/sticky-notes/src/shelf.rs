//! いまある付箋の一覧。

use egpui::{
    ActiveTheme, Icon, IconButton, IconName, PanelNote, SearchField, StickyNote, StickyNotePile,
    StickyNotePileEdge, StickyNotePileReach, StickyNoteTone, TextInput, TextInputEvent,
};
use fuminel_plugin::{ShowDesk, fold};
use gpui::{
    Bounds, Context, Entity, Pixels, Point, Size, Subscription, Window, canvas, div, point,
    prelude::*, px, size,
};

use crate::{
    board::{Board, follow, title},
    fit::fit,
    place::NOTE,
};

/// グリッドの1枚の幅。ふだんのサイドバーに2枚並ぶ。高さは、貼った付箋と同じ比率にする。
const TILE: Pixels = px(96.);
/// 束を置く所の高さと、紙の幅。
const TRAY_HEIGHT: Pixels = px(44.);
const LEAF_WIDTH: Pixels = px(36.);
/// 束が、ふだん・近づけたとき・指したときに、顔を出す高さ。
const LEAF_REACH: StickyNotePileReach = StickyNotePileReach {
    rest: px(16.),
    near: px(26.),
    full: px(38.),
};
/// 一覧の1枚の左右と上下の、縁の 1px ずつと余白。
const INSET: Size<Pixels> = size(px(26.), px(22.));

pub struct Shelf {
    board: Entity<Board>,
    search: Entity<TextInput>,
    grid: bool,
    /// サイドバーの幅で変わるので、出すたびに測る。
    area: Bounds<Pixels>,
    tray: Bounds<Pixels>,
    _board: Subscription,
    _search: Subscription,
}

impl Shelf {
    pub fn new(board: Entity<Board>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("検索")
                .text_size(px(13.))
        });
        let typed = cx.subscribe(&search, |_, search, event, cx| match event {
            TextInputEvent::Change => cx.notify(),
            TextInputEvent::Escape => {
                search.update(cx, |search, cx| search.clear(cx));
                cx.notify();
            }
            _ => {}
        });
        Self {
            _board: cx.observe(&board, |_, _, cx| cx.notify()),
            _search: typed,
            board,
            search,
            grid: false,
            area: Bounds::default(),
            tray: Bounds::default(),
        }
    }

    /// 束の1枚をつかむ。右下の束と同じように、引っ張れば好きな所に、離せば隣に付箋を置く。
    fn grab(
        &mut self,
        tone: StickyNoteTone,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 探している言葉に当たらない付箋も、一覧に出す。
        self.search.update(cx, |search, cx| search.clear(cx));
        let beside = point(self.area.right(), self.tray.top());
        self.board.update(cx, |board, cx| {
            board.grab_beside(tone, position, beside, cx)
        });
        window.dispatch_action(Box::new(ShowDesk), cx);
        cx.notify();
    }

    /// 検索欄の下から顔を出す、色ごとの束。
    fn pile(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // サイドバーが狭ければ、深く重ねる。
        let gaps = (StickyNoteTone::ALL.len() - 1) as f32;
        let step = ((self.tray.size.width - LEAF_WIDTH) / gaps).clamp(px(8.), px(30.));
        let shelf = cx.entity();
        let pressed = shelf.clone();
        let watch = canvas(
            {
                let shelf = shelf.clone();
                move |bounds, _, cx| shelf.update(cx, |shelf, _| shelf.tray = bounds)
            },
            // 狭い窓では、付箋の層が出るまでの動きをここで受ける。
            move |_, _, window, cx| follow(shelf.read(cx).board.clone(), window),
        )
        .absolute()
        .size_full();
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .child(watch)
            .child(
                StickyNotePile::new("shelf-pile", StickyNotePileEdge::Bottom)
                    .reach(LEAF_REACH)
                    .spacing(LEAF_WIDTH, step)
                    .margin(TRAY_HEIGHT - LEAF_REACH.full)
                    .still(self.board.read(cx).carrying())
                    .on_press(move |&leaf, position, window, cx| {
                        pressed.update(cx, |shelf, cx| {
                            shelf.grab(StickyNoteTone::ALL[leaf], position, window, cx)
                        })
                    })
                    .absolute()
                    .left_0()
                    .bottom_0(),
            )
    }

    fn layout_button(&self, grid: bool, cx: &mut Context<Self>) -> IconButton {
        let (id, icon, label) = if grid {
            ("grid", IconName::LayoutGrid, "グリッドで表示")
        } else {
            ("list", IconName::List, "一覧で表示")
        };
        IconButton::new(id, Icon::new(icon), label)
            .selected(self.grid == grid)
            .on_click(cx.listener(move |shelf, _, _, cx| {
                shelf.grid = grid;
                cx.notify();
            }))
    }
}

impl Render for Shelf {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let notes = self.board.read(cx).notes().clone();
        let notes = notes.borrow();
        let typed = self.search.read(cx).value().trim().to_owned();
        let query = fold(&typed);
        let mut notes: Vec<_> = notes
            .iter()
            .filter(|note| !note.trashed && fold(&note.text).contains(&query))
            .collect();
        // 手前に出しても並びが変わらないよう、足した順に並べる。
        notes.sort_by_key(|note| note.id);
        let empty = notes.is_empty();
        let grid = self.grid;
        let body = size(
            self.area.size.width.min(NOTE.width) - INSET.width,
            NOTE.height - INSET.height,
        );
        let cards: Vec<_> = notes
            .into_iter()
            .map(|note| {
                let id = note.id;
                let text = if note.text.trim().is_empty() {
                    title(&note.text)
                } else {
                    note.text.clone()
                };
                let (font_size, line_height, lines) = if grid {
                    (px(11.), px(16.), 4)
                } else {
                    let (font_size, line_height) = fit(&text, body, window);
                    (font_size, line_height, (body.height / line_height) as usize)
                };
                StickyNote::new(("card", id), note.tone)
                    .flex_none()
                    .overflow_hidden()
                    .map(|card| {
                        if grid {
                            card.w(TILE)
                                .h(TILE * (NOTE.height / NOTE.width))
                                .px(px(8.))
                                .py(px(6.))
                        } else {
                            card.w_full()
                                .max_w(NOTE.width)
                                .h(NOTE.height)
                                .px(px(12.))
                                .py(px(10.))
                        }
                    })
                    .text_size(font_size)
                    .line_height(line_height)
                    .cursor_pointer()
                    .on_click(cx.listener(move |shelf, _, window, cx| {
                        shelf.board.update(cx, |board, cx| board.unstow(id, cx));
                        window.dispatch_action(Box::new(ShowDesk), cx);
                    }))
                    .child(div().line_clamp(lines).text_ellipsis().child(text))
            })
            .collect();
        let shelf = cx.entity();
        let measure = canvas(
            move |bounds, window, cx| {
                if shelf.read(cx).area != bounds {
                    window.on_next_frame(move |_, cx| {
                        shelf.update(cx, |shelf, cx| {
                            shelf.area = bounds;
                            cx.notify();
                        });
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let pile = self.board.read(cx).editable().then(|| self.pile(cx));
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_size(px(13.))
            .child(measure)
            .child(SearchField::new(&self.search).clear_label("検索をやめる"))
            .child(
                div()
                    .flex_none()
                    .h(TRAY_HEIGHT + px(1.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .children(pile)
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .child(self.layout_button(false, cx))
                            .child(self.layout_button(true, cx)),
                    ),
            )
            .child(
                div()
                    .id("cards")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(div().flex().flex_wrap().gap(px(8.)).children(cards))
                    .when(empty, |list| {
                        list.child(PanelNote::new(if typed.is_empty() {
                            "まだありません。".to_owned()
                        } else {
                            format!("「{typed}」に当たる付箋はありません。")
                        }))
                    }),
            )
    }
}
