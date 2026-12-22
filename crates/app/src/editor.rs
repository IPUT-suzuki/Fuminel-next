//! 話の本文を、横書きか縦書きで書く欄。

use egpui::{
    ActiveTheme, TextInput, TextInputEvent,
    scrollbar::{self, Scrollbar},
};
use gpui::{
    AnyElement, App, Context, Entity, EntityInputHandler, EventEmitter, Focusable, MouseButton,
    MouseDownEvent, Pixels, ScrollHandle, Size, Subscription, Window, canvas, div, point,
    prelude::*, px,
};

use crate::{
    display::Display,
    outline::{Id, Outline},
    scroll::stop_at_ends,
    shell::is_compact,
    vertical::{VerticalEvent, VerticalText},
};

/// この欄で書き始めた。
pub(crate) struct Focused;

pub(crate) struct Editor {
    episode: Id,
    outline: Entity<Outline>,
    body: Body,
    _outline: Subscription,
    _display: Subscription,
}

enum Body {
    Horizontal(Horizontal),
    Vertical(Entity<VerticalText>, #[expect(dead_code)] [Subscription; 2]),
}

struct Horizontal {
    input: Entity<TextInput>,
    scroll: ScrollHandle,
    /// 前に描いたときの、カーソルの場所と欄の大きさ。
    seen: (usize, Size<Pixels>),
    /// 書いていなくても、カーソルが見える所まで一度だけ送る。
    reveal: bool,
    _events: [Subscription; 2],
}

impl EventEmitter<Focused> for Editor {}

impl Editor {
    pub fn new(
        episode: Id,
        outline: Entity<Outline>,
        vertical: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = outline.read(cx).text(episode);
        // 同じ話を左右に開いているときに、もう片方で書いた文を写す。
        let copy = cx.observe(&outline, |editor, outline, cx| {
            editor.follow_lock(cx);
            let text = outline.read(cx).text(editor.episode);
            if editor.value(cx) == text.as_ref() {
                return;
            }
            match &editor.body {
                Body::Horizontal(body) => {
                    body.input.update(cx, |input, cx| input.set_value(text, cx));
                }
                Body::Vertical(input, _) => {
                    input.update(cx, |input, cx| input.set_value(&text, cx));
                }
            }
        });
        let editor = Self {
            episode,
            outline,
            body: if vertical {
                Self::vertical(&text, text.len(), window, cx)
            } else {
                Self::horizontal(&text, text.len(), window, cx)
            },
            _outline: copy,
            _display: cx.observe_global::<Display>(|editor, cx| editor.follow_display(cx)),
        };
        editor.follow_lock(cx);
        editor
    }

    /// 目次でロックを掛けた話は、読むだけにする。
    fn follow_lock(&self, cx: &mut Context<Self>) {
        let locked = self.outline.read(cx).locked(self.episode);
        match &self.body {
            Body::Horizontal(body) => {
                body.input
                    .update(cx, |input, cx| input.set_read_only(locked, cx));
            }
            Body::Vertical(input, _) => {
                input.update(cx, |input, cx| input.set_read_only(locked, cx));
            }
        }
    }

    /// 設定で替えた、字の大きさや書体に合わせる。
    fn follow_display(&self, cx: &mut Context<Self>) {
        let display = Display::get(cx);
        match &self.body {
            Body::Horizontal(body) => body.input.update(cx, |input, cx| {
                let (size, height) = (display.text_size(), display.line_height());
                input.set_text_style(size, height, display.family(), cx);
            }),
            Body::Vertical(input, _) => {
                input.update(cx, |input, cx| input.set_display(display, cx));
            }
        }
        cx.notify();
    }

    /// カーソルを `cursor` に置いた、横書きの欄。
    fn horizontal(text: &str, cursor: usize, window: &mut Window, cx: &mut Context<Self>) -> Body {
        let display = Display::get(cx);
        let input = cx.new(|cx| {
            let mut input = TextInput::new(window, cx)
                .multiline(true)
                .default_value(&text[cursor..])
                .placeholder("本文を書く");
            let (size, height) = (display.text_size(), display.line_height());
            input.set_text_style(size, height, display.family(), cx);
            // `TextInput` はカーソルの場所を直に決められないので、前の文を差し込んで、その後ろに置く。
            input.move_to_start(cx);
            input.insert(&text[..cursor], cx);
            input
        });
        let subscription = cx.subscribe(&input, |editor, input, event, cx| match event {
            TextInputEvent::Change => {
                let text = input.read(cx).value().to_owned();
                editor.write(text, cx);
            }
            TextInputEvent::Focus => cx.emit(Focused),
            _ => {}
        });
        let settled = cx.observe(&input, |editor, _, cx| editor.count(cx));
        Body::Horizontal(Horizontal {
            input,
            scroll: ScrollHandle::new(),
            seen: Default::default(),
            reveal: false,
            _events: [subscription, settled],
        })
    }

    /// カーソルを `cursor` に置いた、縦書きの欄。
    fn vertical(text: &str, cursor: usize, window: &mut Window, cx: &mut Context<Self>) -> Body {
        let display = Display::get(cx);
        let input = cx.new(|cx| {
            VerticalText::new(text, cursor, display, window, cx).placeholder("本文を書く")
        });
        let subscription = cx.subscribe(&input, |editor, input, event, cx| match event {
            VerticalEvent::Change => {
                let text = input.read(cx).value().to_owned();
                editor.write(text, cx);
            }
            VerticalEvent::Focus => cx.emit(Focused),
        });
        let settled = cx.observe(&input, |editor, _, cx| editor.count(cx));
        Body::Vertical(input, [subscription, settled])
    }

    fn write(&mut self, text: String, cx: &mut Context<Self>) {
        let episode = self.episode;
        self.outline
            .update(cx, |outline, cx| outline.write(episode, text.into(), cx));
        self.count(cx);
    }

    /// 変換の途中でなければ、書いた字数を数える。
    fn count(&self, cx: &mut Context<Self>) {
        let composing = match &self.body {
            Body::Horizontal(body) => body.input.read(cx).is_composing(),
            Body::Vertical(input, _) => input.read(cx).is_composing(),
        };
        if !composing {
            self.outline.update(cx, |outline, cx| outline.count(cx));
        }
    }

    fn value<'a>(&self, cx: &'a App) -> &'a str {
        match &self.body {
            Body::Horizontal(body) => body.input.read(cx).value(),
            Body::Vertical(input, _) => input.read(cx).value(),
        }
    }

    /// 縦書きと横書きを替える。カーソルの場所は引き継ぐ。
    pub fn set_vertical(&mut self, vertical: bool, window: &mut Window, cx: &mut Context<Self>) {
        let cursor = match &self.body {
            Body::Horizontal(body) if vertical => {
                body.input.update(cx, |input, cx| cursor(input, window, cx))
            }
            Body::Vertical(input, _) if !vertical => input.read(cx).cursor(),
            _ => return,
        };
        let text = self.value(cx).to_owned();
        self.body = if vertical {
            let cursor = utf8_offset(&text, cursor);
            Self::vertical(&text, cursor, window, cx)
        } else {
            Self::horizontal(&text, cursor, window, cx)
        };
        self.follow_lock(cx);
        match &mut self.body {
            Body::Horizontal(body) => body.reveal = true,
            Body::Vertical(input, _) => input.update(cx, |input, _| input.reveal()),
        }
        cx.notify();
    }

    /// 書き始められるようにする。
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let focus = match &self.body {
            Body::Horizontal(body) => body.input.focus_handle(cx),
            Body::Vertical(input, _) => input.focus_handle(cx),
        };
        window.focus(&focus, cx);
    }

    pub fn episode(&self) -> Id {
        self.episode
    }
}

impl Horizontal {
    /// 文の周りの余白を押したときも、書けるようにする。文の下なら、終わりから書く。
    fn press_margin(&self, event: &MouseDownEvent, window: &mut Window, cx: &mut App) {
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
    fn follow_cursor(&mut self, window: &mut Window, cx: &mut App) {
        let view = self.scroll.bounds();
        let (cursor, line, focused) = self.input.update(cx, |input, cx| {
            let cursor = cursor(input, window, cx);
            let line = input.bounds_for_range(cursor..cursor, view, window, cx);
            (cursor, line, input.is_focused(window))
        });
        let seen = (cursor, view.size);
        let moved = std::mem::replace(&mut self.seen, seen) != seen;
        if !(moved && focused || std::mem::take(&mut self.reveal)) {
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

    fn render(&self, window: &mut Window, cx: &mut Context<Editor>) -> AnyElement {
        let theme = cx.theme().clone();
        let (side, top) = margins(window);
        let display = Display::get(cx);
        // 端数のある大きさでも、最後の字が次の行へ落ちないように少し足す。
        let width = display.text_size() * display.measure + px(1.);
        let long = Scrollbar::shown(&self.scroll, true);
        let editor = cx.entity();
        let press = cx.listener(|editor, event, window, cx| {
            if let Body::Horizontal(body) = &editor.body {
                body.press_margin(event, window, cx);
            }
        });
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
                    .on_mouse_down(MouseButton::Left, press)
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .flex_none()
                            .w_full()
                            .max_w(width + side * 2.)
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
            .child(stop_at_ends(&self.scroll))
            // 文を描いたあとに、カーソルの場所を見る。
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, cx| {
                        editor.update(cx, |editor, cx| {
                            if let Body::Horizontal(body) = &mut editor.body {
                                body.follow_cursor(window, cx);
                            }
                        });
                    },
                )
                .absolute()
                .size_0(),
            )
            .into_any_element()
    }
}

/// 文の左右と上の余白。縦書きでは、上の余白をはじめの行の前に使う。
fn margins(window: &Window) -> (Pixels, Pixels) {
    if is_compact(window) {
        (px(20.), px(20.))
    } else {
        (px(32.), px(40.))
    }
}

/// カーソルの場所（UTF-16）。
fn cursor(input: &mut TextInput, window: &mut Window, cx: &mut Context<TextInput>) -> usize {
    input
        .selected_text_range(true, window, cx)
        .map(|selected| {
            if selected.reversed {
                selected.range.start
            } else {
                selected.range.end
            }
        })
        .unwrap_or_default()
}

fn utf8_offset(text: &str, utf16: usize) -> usize {
    let mut units = 0;
    text.char_indices()
        .find(|(_, c)| {
            units += c.len_utf16();
            units > utf16
        })
        .map_or(text.len(), |(at, _)| at)
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.body {
            Body::Horizontal(body) => body.render(window, cx),
            Body::Vertical(input, _) => {
                let before = margins(window).1;
                input.update(cx, |input, _| input.set_margin(before));
                input.clone().into_any_element()
            }
        }
    }
}
