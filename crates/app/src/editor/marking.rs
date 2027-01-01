//! 本文の字を選ぶと出る、ルビと傍点のボタン。ルビは、その場で小さな窓に書く。

use std::ops::Range;

use egpui::{
    ActiveTheme, Button, ButtonSize, ButtonVariant, TextInput, TextInputEvent,
    form::Input,
    ruby::{self, Edit},
};
use gpui::{
    Anchor, AnyElement, App, Bounds, Context, CursorStyle, Div, Entity, Focusable, KeyDownEvent,
    MouseButton, Pixels, Subscription, Window, anchored, canvas, deferred, div, point, prelude::*,
    px,
};

use super::{Body, Editor};

/// 選んだ字とボタンの間。
const APART: Pixels = px(6.);
/// ルビの窓を上に出すのに要る高さ。
const READING_HEIGHT: Pixels = px(144.);

/// ルビを書いている欄。
pub(super) struct Reading {
    input: Entity<TextInput>,
    /// ルビを付ける字と、その本文の中の範囲。
    word: String,
    range: Range<usize>,
    /// もうルビが付いている。
    given: bool,
    _events: Subscription,
}

impl Editor {
    /// 本文で選び終えた範囲。書けない間は `None`。
    fn marked_range(&self, cx: &App) -> Option<Range<usize>> {
        if self.outline.read(cx).locked(self.id) {
            return None;
        }
        let (range, settled) = match &self.body {
            Body::Horizontal(body) => {
                let input = body.input.read(cx);
                (input.selected_range(), input.has_settled_selection())
            }
            Body::Vertical(input, _) => {
                let input = input.read(cx);
                (input.selected_range(), input.has_settled_selection())
            }
            Body::Page(..) => return None,
        };
        settled.then_some(range)
    }

    /// ボタンかルビの窓を出しておくか。ボタンを押すと、押した知らせより先に本文の焦点が外れるので、押した側では見ない。
    fn is_marking(&self, window: &Window, cx: &App) -> bool {
        self.reading.is_some()
            || match &self.body {
                Body::Horizontal(body) => body.input.read(cx).is_focused(window),
                Body::Vertical(input, _) => input.focus_handle(cx).is_focused(window),
                Body::Page(..) => false,
            }
    }

    /// 描いたあとに、選んだ字の場所を覚える。動いていたら、ボタンを置き直す。
    pub(super) fn watch_selected(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let editor = cx.entity();
        canvas(
            |_, _, _| (),
            move |_, _, window, cx| {
                editor.update(cx, |editor, cx| {
                    let selected = editor.find_selected(window, cx);
                    if editor.selected != selected {
                        editor.selected = selected;
                        cx.on_next_frame(window, |_, _, cx| cx.notify());
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// 選んだ字の始まりか、それが見えていなければ終わりの場所。
    fn find_selected(&self, window: &mut Window, cx: &mut App) -> Option<Bounds<Pixels>> {
        if !self.is_marking(window, cx) {
            return None;
        }
        let range = self.marked_range(cx)?;
        let ends = [range.start, range.end];
        let (view, ends) = match &self.body {
            Body::Horizontal(body) => {
                let find = |at| {
                    let input = &body.input;
                    input.update(cx, |input, _| input.bounds_of(at..at, window))
                };
                (body.scroll.bounds(), ends.map(find))
            }
            Body::Vertical(input, _) => {
                let find = |at| input.update(cx, |input, cx| Some(input.bounds_of(at..at, cx)));
                let ends = ends.map(find);
                (input.read(cx).view(), ends)
            }
            Body::Page(..) => return None,
        };
        let mut ends = ends.into_iter().flatten();
        ends.find(|at| view.contains(&at.center()))
    }

    fn apply(&mut self, edit: Edit, select: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.reading = None;
        match &self.body {
            Body::Horizontal(body) => body.input.update(cx, |input, cx| {
                input.edit(edit.range, &edit.new, select, cx)
            }),
            Body::Vertical(input, _) => input.update(cx, |input, cx| {
                input.edit(edit.range, &edit.new, select, cx)
            }),
            Body::Page(..) => {}
        }
        self.focus(window, cx);
        cx.notify();
    }

    fn dot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.marked_range(cx);
        let edit = range.and_then(|range| ruby::toggle_dots(self.value(cx), range));
        match edit {
            Some(edit) => self.apply(edit, true, window, cx),
            None => self.focus(window, cx),
        }
    }

    /// 選んだ字のルビを書けるようにする。
    fn read_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(range) = self.marked_range(cx) else {
            return;
        };
        let Some((word, reading)) = ruby::word(self.value(cx), range.clone()) else {
            return self.focus(window, cx);
        };
        let input = cx.new(|cx| {
            let mut input = TextInput::new(window, cx)
                .placeholder("ルビを書く")
                .default_value(&reading)
                .keep_focus(true);
            input.select_all(cx);
            input
        });
        let events = cx.subscribe_in(&input, window, |editor, _, event, window, cx| match event {
            TextInputEvent::Enter => editor.put_reading(window, cx),
            TextInputEvent::Escape => editor.stop_reading(window, cx),
            _ => {}
        });
        window.focus(&input.read(cx).focus_handle(cx), cx);
        window.request_virtual_keyboard();
        self.reading = Some(Reading {
            input,
            word,
            range,
            given: !reading.is_empty(),
            _events: events,
        });
        cx.notify();
    }

    fn stop_reading(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reading = None;
        self.focus(window, cx);
        cx.notify();
    }

    fn put_reading(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reading) = &self.reading else { return };
        let (range, written) = (reading.range.clone(), reading.input.read(cx).value());
        match ruby::set_reading(self.value(cx), range, written) {
            Some(edit) => self.apply(edit, false, window, cx),
            None => self.stop_reading(window, cx),
        }
    }

    fn remove_reading(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reading) = &self.reading else { return };
        if let Some(edit) = ruby::set_reading(self.value(cx), reading.range.clone(), "") {
            self.apply(edit, false, window, cx);
        }
    }

    pub(super) fn render_marking(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.is_marking(window, cx) {
            return None;
        }
        let range = self.marked_range(cx)?;
        let selected = self.selected?;
        let inside = match &self.reading {
            Some(reading) => self.render_reading(reading, cx),
            None => self.render_buttons(range, cx),
        };
        let theme = cx.theme();
        let card = inside
            .occlude()
            .cursor(CursorStyle::Arrow)
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.bg)
            .shadow_lg()
            .text_size(px(13.))
            .text_color(theme.text_primary)
            // 本文や、焦点を取る外側の枠に渡さない。
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            });
        // 横書きは選んだ字の上、縦書きは左に出す。ルビは、どちらも反対側か、行の間にある。
        let (at, anchor) = match &self.body {
            Body::Vertical(..) => (
                point(selected.left() - APART, selected.top()),
                Anchor::TopRight,
            ),
            // ルビの窓は高いので、上に空きが無ければ、選んだ字を隠さないように下に出す。
            _ if self.reading.is_some() && selected.top() < READING_HEIGHT => (
                point(selected.left(), selected.bottom() + APART),
                Anchor::TopLeft,
            ),
            _ => (
                point(selected.left(), selected.top() - APART),
                Anchor::BottomLeft,
            ),
        };
        let place = anchored()
            .position(at)
            .anchor(anchor)
            .snap_to_window_with_margin(px(8.));
        Some(
            deferred(place.child(card))
                .with_priority(1)
                .into_any_element(),
        )
    }

    fn render_buttons(&self, range: Range<usize>, cx: &mut Context<Self>) -> Div {
        let text = self.value(cx);
        let word = ruby::word(text, range.clone());
        let dotted = ruby::has_dots(text, range.clone());
        let dots = ruby::toggle_dots(text, range).is_some();
        let theme = cx.theme().clone();
        let button = |id: &'static str, label: &'static str, on: bool, enabled: bool| {
            div()
                .id(id)
                .h(px(32.))
                .px(px(12.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .child(label)
                .when(on, |button| button.bg(theme.surface_hover))
                .map(|button| match enabled {
                    true => button
                        .cursor_pointer()
                        .hover(|button| button.bg(theme.surface_hover)),
                    false => button.text_color(theme.text_muted),
                })
        };
        let given = word
            .as_ref()
            .is_some_and(|(_, reading)| !reading.is_empty());
        // 押し終えるまで待つと、本文から焦点が外れて、ボタンが先に消える。
        let ruby = button("ruby", "ルビ", given, word.is_some()).on_mouse_down(
            MouseButton::Left,
            cx.listener(|editor, _, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                editor.read_out(window, cx);
            }),
        );
        let dots = button("dots", "傍点", dotted, dots).on_mouse_down(
            MouseButton::Left,
            cx.listener(|editor, _, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                editor.dot(window, cx);
            }),
        );
        div().p(px(4.)).flex().gap(px(2.)).child(ruby).child(dots)
    }

    fn render_reading(&self, reading: &Reading, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().text_muted;
        let remove = Button::new("remove-ruby")
            .label("外す")
            .size(ButtonSize::Sm)
            .variant(ButtonVariant::Outline)
            .on_click(cx.listener(|editor, _, window, cx| editor.remove_reading(window, cx)));
        let put = Button::new("put-ruby")
            .label("付ける")
            .size(ButtonSize::Sm)
            .on_click(cx.listener(|editor, _, window, cx| editor.put_reading(window, cx)));
        // 確定すると焦点が本文に移るので、同じ Enter が本文の改行にならないようにする。変換の途中の Enter は、変換が使う。
        let input = reading.input.clone();
        let keep_enter = move |event: &KeyDownEvent, _: &mut Window, cx: &mut App| {
            if event.keystroke.key == "enter" && !input.read(cx).is_composing() {
                cx.stop_propagation();
            }
        };
        div()
            .on_key_down(keep_enter)
            .w(px(240.))
            .p(px(10.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .on_mouse_down_out(cx.listener(|editor, _, _, cx| {
                editor.reading = None;
                cx.notify();
            }))
            .child(
                div()
                    .truncate()
                    .text_color(muted)
                    .child(format!("「{}」のルビ", reading.word)),
            )
            .child(Input::new(&reading.input))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .when(reading.given, |row| row.child(remove))
                    .child(put),
            )
    }
}
