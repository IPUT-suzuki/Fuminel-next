//! 「/」を知らなくても、書いている所にパーツを足して横に並べられる。

use egpui::{
    Block, BlockKind, Button, ButtonSize, ButtonVariant, Icon, IconName, PopupMenu, PopupMenuItem,
};
use gpui::{ClickEvent, Context, div, prelude::*, px};

use super::{Paper, WIDTH};

#[derive(Clone, Copy)]
pub(super) enum Menu {
    Add,
    Width,
}

impl Paper {
    pub(super) fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str, label: &'static str, icon, menu| {
            Button::new(id)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Sm)
                .label(label)
                .left_icon(Icon::new(icon).size(px(15.)))
                .right_icon(Icon::new(IconName::ChevronDown).size(px(12.)))
                .on_click(cx.listener(move |paper, event: &ClickEvent, window, cx| {
                    if !paper.is_composing(cx) {
                        paper
                            .editor
                            .update(cx, |editor, cx| editor.focus(window, cx));
                        paper.parts = Some((menu, event.position()));
                        cx.notify();
                    }
                }))
        };
        div()
            .flex_none()
            .h(px(40.))
            .w_full()
            .flex()
            .justify_center()
            .px(px(12.))
            .overflow_hidden()
            .child(
                div()
                    .w_full()
                    .max_w(px(WIDTH + 24.))
                    .flex()
                    .items_center()
                    .child(button(
                        "part-add",
                        "パーツを追加",
                        IconName::Plus,
                        Menu::Add,
                    ))
                    .child(button("part-width", "幅", IconName::Columns2, Menu::Width)),
            )
    }

    pub(super) fn parts_menu(&self, cx: &mut Context<Self>) -> Option<PopupMenu> {
        let (menu, at) = self.parts?;
        let paper = cx.weak_entity();
        let popup = PopupMenu::new("parts", at).on_close(move |_, cx| {
            paper
                .update(cx, |paper, cx| {
                    paper.parts = None;
                    cx.notify();
                })
                .ok();
        });
        Some(match menu {
            Menu::Add => {
                let kinds = [
                    (
                        "項目",
                        IconName::Tag,
                        BlockKind::Property {
                            name: String::new(),
                        },
                        2,
                    ),
                    ("文章", IconName::Type, BlockKind::Text, 2),
                    (
                        "画像",
                        IconName::Image,
                        BlockKind::Image { key: String::new() },
                        2,
                    ),
                    ("チェック", IconName::ListTodo, BlockKind::Todo(false), 2),
                    ("見出し", IconName::Heading2, BlockKind::Heading(2), 0),
                    ("引用", IconName::TextQuote, BlockKind::Quote, 0),
                    ("区切り線", IconName::Minus, BlockKind::Divider, 0),
                ];
                popup.items(kinds.map(|(label, icon, kind, span)| {
                    let paper = cx.weak_entity();
                    PopupMenuItem::new(label)
                        .icon(Icon::new(icon))
                        .on_select(move |window, cx| {
                            paper
                                .update(cx, |paper, cx| {
                                    if matches!(kind, BlockKind::Image { .. }) {
                                        paper.pick_image(true, window, cx);
                                    } else {
                                        let part = Block {
                                            span,
                                            ..Block::new(kind.clone(), "")
                                        };
                                        paper
                                            .editor
                                            .update(cx, |editor, cx| editor.insert_part(part, cx));
                                    }
                                })
                                .ok();
                        })
                }))
            }
            Menu::Width => {
                let current = self.editor.read(cx).part_width();
                popup.heading("選んだパーツの幅").items(
                    [
                        (1, "4分の1"),
                        (2, "半分"),
                        (3, "4分の3"),
                        (4, "全幅"),
                        (0, "通常の行に戻す"),
                    ]
                    .map(|(span, label)| {
                        let editor = self.editor.clone();
                        PopupMenuItem::new(label)
                            .checked(current == Some(span))
                            .disabled(current.is_none())
                            .on_select(move |_, cx| {
                                editor.update(cx, |editor, cx| editor.set_part_width(span, cx))
                            })
                    }),
                )
            }
        })
    }
}
