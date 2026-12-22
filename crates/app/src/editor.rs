//! 話の本文を横書きで書く欄。

use egpui::{
    ActiveTheme, TextInput, TextInputEvent,
    scrollbar::{self, Scrollbar},
};
use gpui::{
    Context, Entity, EntityInputHandler, EventEmitter, Focusable, MouseButton, MouseDownEvent,
    Pixels, ScrollHandle, Size, Subscription, Window, canvas, div, point, prelude::*, px,
};

use crate::{
    outline::{Id, Outline},
    shell::is_compact,
};

const TEXT_SIZE: Pixels = px(17.);
const LINE_HEIGHT: Pixels = px(32.);
/// 1行を40字までにする。
const TEXT_WIDTH: Pixels = px(17. * 40.);

/// この欄で書き始めた。
pub(crate) struct Focused;

pub(crate) struct Editor {
    episode: Id,
    input: Entity<TextInput>,
    scroll: ScrollHandle,
    /// 前に描いたときの、カーソルの場所と欄の大きさ。
    seen: (usize, Size<Pixels>),
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<Focused> for Editor {}

impl Editor {
    pub fn new(
        episode: Id,
        outline: Entity<Outline>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = outline.read(cx).text(episode);
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .multiline(true)
                .default_value(text)
                .placeholder("本文を書く")
                .text_size(TEXT_SIZE)
                .line_height(LINE_HEIGHT)
        });
        let subscriptions = [
            // 同じ話を左右に開いているときに、もう片方で書いた文を写す。
            cx.observe(&outline, |editor, outline, cx| {
                let text = outline.read(cx).text(editor.episode);
                if editor.input.read(cx).value() != text.as_ref() {
                    editor
                        .input
                        .update(cx, |input, cx| input.set_value(text, cx));
                }
            }),
            cx.subscribe(&input, move |editor, input, event, cx| match event {
                TextInputEvent::Change => {
                    let text = input.read(cx).value().to_owned().into();
                    outline.update(cx, |outline, cx| outline.write(editor.episode, text, cx));
                }
                TextInputEvent::Focus => cx.emit(Focused),
                _ => {}
            }),
        ];
        Self {
            episode,
            input,
            scroll: ScrollHandle::new(),
            seen: Default::default(),
            _subscriptions: subscriptions,
        }
    }

    pub fn episode(&self) -> Id {
        self.episode
    }

    /// 文の周りの余白を押したときも、書けるようにする。文の下なら、終わりから書く。
    fn press_margin(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.input.update(cx, |input, cx| {
            let end = input.value().encode_utf16().count();
            let last = input.bounds_for_range(end..end, Default::default(), window, cx);
            if last.is_some_and(|last| event.position.y > last.bottom()) {
                input.move_to_end(cx);
            }
            window.focus(&input.focus_handle(cx), cx);
        });
        // 押したときに焦点を取る外側の枠に、渡さない。
        window.prevent_default();
    }

    /// 書いている間にカーソルが動くか、欄の大きさが変わったら、カーソルの行が見える所まで送る。
    ///
    /// `TextInput` に任せると、写しただけの側も文の終わりへ動いてしまう。
    fn follow_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.scroll.bounds();
        let (cursor, line, focused) = self.input.update(cx, |input, cx| {
            let cursor = input
                .selected_text_range(true, window, cx)
                .map(|selected| {
                    if selected.reversed {
                        selected.range.start
                    } else {
                        selected.range.end
                    }
                })
                .unwrap_or_default();
            let line = input.bounds_for_range(cursor..cursor, view, window, cx);
            (cursor, line, input.is_focused(window))
        });
        let seen = (cursor, view.size);
        if std::mem::replace(&mut self.seen, seen) == seen || !focused {
            return;
        }
        let Some(line) = line else { return };
        let mut y = self.scroll.offset().y;
        let before = y;
        if line.bottom() > view.bottom() {
            y -= line.bottom() - view.bottom();
        } else if line.top() < view.top() {
            y += view.top() - line.top();
        }
        if y != before {
            self.scroll.set_offset(point(px(0.), y));
            window.on_next_frame(|window, _| window.refresh());
        }
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (side, top) = if is_compact(window) {
            (px(20.), px(20.))
        } else {
            (px(32.), px(40.))
        };
        let long = Scrollbar::shown(&self.scroll, true);
        let editor = cx.entity();
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("text")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .cursor_text()
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::press_margin))
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .flex_none()
                            .w_full()
                            .max_w(TEXT_WIDTH + side * 2.)
                            .px(side)
                            .pt(top)
                            .pb(px(80.))
                            .text_color(theme.text_primary)
                            .child(self.input.clone()),
                    ),
            )
            .when(long, |view| {
                view.child(Scrollbar::new("text-bar".into(), &self.scroll, true).min_thumb(32.))
            })
            .child(scrollbar::watch_overflow(
                "text-bar".into(),
                &self.scroll,
                true,
                long,
                window,
                cx,
            ))
            // 文を描いたあとに、カーソルの場所を見る。
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, cx| {
                        editor.update(cx, |editor, cx| editor.follow_cursor(window, cx));
                    },
                )
                .absolute()
                .size_0(),
            )
    }
}
