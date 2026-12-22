//! ゴミ箱に入れた付箋の一覧。

use egpui::{Icon, IconButton, IconName, ListRow, PanelNote, StickyNoteSwatch};
use gpui::{Context, Entity, Subscription, Window, div, prelude::*, px};

use crate::board::{Board, title};

pub struct Bin {
    board: Entity<Board>,
    _board: Subscription,
}

impl Bin {
    pub fn new(board: Entity<Board>, cx: &mut Context<Self>) -> Self {
        Self {
            _board: cx.observe(&board, |_, _, cx| cx.notify()),
            board,
        }
    }
}

impl Render for Bin {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let board = self.board.read(cx);
        let notes = board.notes().borrow();
        // あとから入れたものを上に出す。
        let rows: Vec<_> = notes
            .iter()
            .rev()
            .filter(|note| note.trashed)
            .map(|note| {
                let id = note.id;
                ListRow::new(("trashed", id))
                    .child(StickyNoteSwatch::new(note.tone))
                    .child(div().flex_1().min_w_0().truncate().child(title(&note.text)))
                    .when(board.editable(), |row| {
                        let board = self.board.clone();
                        row.trailing(
                            IconButton::new(("restore", id), Icon::new(IconName::Undo2), "戻す")
                                .on_click(move |_, _, cx| {
                                    board.update(cx, |board, cx| board.restore(id, cx))
                                }),
                        )
                    })
            })
            .collect();
        let empty = rows.is_empty();
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .text_size(px(13.))
            .children(rows)
            .when(empty, |list| {
                list.child(PanelNote::new("何も入っていません。"))
            })
    }
}
