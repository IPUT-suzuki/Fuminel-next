//! 資料とテンプレートのタブ。編集面は空にして、保存済みの文書を読み書きしない。

use egpui::PageEditor;
use fuminel_core::Id;
use gpui::{
    App, Context, EventEmitter, FocusHandle, MouseButton, Window, div, prelude::*, px, relative,
};

use crate::{frame::is_compact, images, vertical::Focused};

pub(crate) struct Paper {
    focus: FocusHandle,
}

impl EventEmitter<Focused> for Paper {}

impl Paper {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }
}

impl Render for Paper {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 左右に分けたとき、隣の話に入力が流れないように焦点だけ受け取る。
        div().size_full().track_focus(&self.focus).on_mouse_down(
            MouseButton::Left,
            cx.listener(|paper, _, window, cx| {
                paper.focus(window, cx);
                cx.emit(Focused);
            }),
        )
    }
}

/// 保存済みのバージョンの資料を読むときだけ使う。
pub(crate) fn reader(
    document: Id,
    window: &mut Window,
    cx: &mut Context<PageEditor>,
) -> PageEditor {
    let top = if is_compact(window) { 20. } else { 40. };
    let mut page = PageEditor::new(window, cx)
        .text_size(px(15.))
        .line_height(relative(1.7))
        .max_width(px(720.))
        .padding(px(top), px(120.))
        .image(move |key, window, cx| images::draw(document, key, window, cx));
    page.set_read_only(true, cx);
    page
}
