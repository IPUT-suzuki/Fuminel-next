//! 話の本文を横書きか縦書きで、資料をページとして書く欄。

use std::{ops::Range, rc::Rc};

use egpui::{
    ActiveTheme, Icon, PopupMenuItem, TextHistory, TextInput, TextInputEvent,
    ruby::Shown,
    scrollbar::{self, Scrollbar},
};
use fuminel_core::{Id, Mirror};
use gpui::{
    AnyElement, App, Bounds, Context, Entity, EventEmitter, Focusable, MouseButton, MouseDownEvent,
    Pixels, ScrollHandle, Size, Subscription, Window, canvas, div, point, prelude::*, px,
};

use crate::{
    assets::MATERIAL,
    contents::Material,
    display::Display,
    frame::is_compact,
    outline::{Outline, Revised},
    paper::Paper,
    rare,
    scroll::stop_at_ends,
    title::{Entered, Title},
    vertical::{Focused, VerticalText},
};

mod marking;

/// 右クリックのメニューに並べる資料の数。
const MENTIONED: usize = 5;

pub(crate) struct Editor {
    id: Id,
    outline: Entity<Outline>,
    /// 欄が見せている文。
    mirror: Mirror,
    body: Body,
    /// 話の名前。資料では、ページの欄が持つ。
    title: Option<(Entity<Title>, [Subscription; 2])>,
    /// 変換の途中の間だけ持つ印。
    composing: Option<Rc<()>>,
    /// ルビを書いている小さな窓。
    reading: Option<marking::Reading>,
    /// 選んだ字の場所。選び終えて、見えている間だけ。
    selected: Option<Bounds<Pixels>>,
    _outline: Subscription,
    _display: Subscription,
}

enum Body {
    Horizontal(Horizontal),
    Vertical(Entity<VerticalText>, #[expect(dead_code)] [Subscription; 2]),
    /// 資料のページ。
    Page(Entity<Paper>, #[expect(dead_code)] [Subscription; 2]),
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
        id: Id,
        outline: Entity<Outline>,
        vertical: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let document = outline.read(cx).document_of(id).read(cx);
        let mirror = Mirror::new(id, document.replica());
        let text = mirror.text().to_owned();
        let material = outline.read(cx).contents().is_material(id);
        // 同じ話を左右に開いているときのもう片方や、ほかの端末で書いた文を写す。
        let changed = cx.subscribe(&outline, |editor, _, _: &Revised, cx| {
            editor.follow_lock(cx);
            editor.sync(cx);
        });
        let body = if material {
            let paper = cx.new(|cx| Paper::new(id, outline.clone(), &text, window, cx));
            let focused = cx.subscribe(&paper, |_, _, _: &Focused, cx| cx.emit(Focused));
            let changed = cx.observe(&paper, |editor, _, cx| editor.sync(cx));
            Body::Page(paper, [focused, changed])
        } else if vertical {
            Self::vertical(&outline, &text, text.len(), window, cx)
        } else {
            Self::horizontal(&outline, &text, text.len(), window, cx)
        };
        let mut editor = Self {
            id,
            outline,
            mirror,
            body,
            title: None,
            composing: None,
            reading: None,
            selected: None,
            _outline: changed,
            _display: cx.observe_global::<Display>(|editor, cx| editor.follow_display(cx)),
        };
        editor.follow_lock(cx);
        if !material {
            editor.add_title(vertical, window, cx);
        }
        editor
    }

    /// 話の名前の欄を、本文の向きに合わせて作る。
    fn add_title(&mut self, vertical: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (id, outline) = (self.id, self.outline.clone());
        let title = cx.new(|cx| Title::new(id, outline, vertical, window, cx));
        if let Body::Vertical(input, _) = &self.body {
            let heading = title.read(cx).vertical().cloned();
            input.update(cx, |input, _| input.set_heading(heading));
        }
        let focused = cx.subscribe(&title, |_, _, _: &Focused, cx| cx.emit(Focused));
        let entered = cx.subscribe_in(&title, window, |editor, _, _: &Entered, window, cx| {
            editor.focus(window, cx);
        });
        self.title = Some((title, [focused, entered]));
    }

    /// 一覧でロックを掛けた話と資料は、読むだけにする。
    fn follow_lock(&self, cx: &mut Context<Self>) {
        let locked = self.outline.read(cx).locked(self.id);
        match &self.body {
            Body::Horizontal(body) => {
                body.input
                    .update(cx, |input, cx| input.set_read_only(locked, cx));
            }
            Body::Vertical(input, _) => {
                input.update(cx, |input, cx| input.set_read_only(locked, cx));
            }
            Body::Page(paper, _) => {
                paper.update(cx, |paper, cx| paper.set_read_only(locked, cx));
            }
        }
    }

    /// 設定で替えた、字の大きさや書体に合わせる。
    fn follow_display(&self, cx: &mut Context<Self>) {
        let display = Display::get(cx);
        match &self.body {
            Body::Horizontal(body) => body.input.update(cx, |input, cx| {
                let (size, height) = (display.text_size(), display.line_height());
                input.set_text_style(size, height, None, cx);
            }),
            Body::Vertical(input, _) => {
                input.update(cx, |input, cx| input.set_display(display, cx));
            }
            // 資料の見た目は、設定に関わらない。
            Body::Page(..) => {}
        }
        if let Some((title, _)) = &self.title {
            title.update(cx, |title, cx| title.follow_display(cx));
        }
        cx.notify();
    }

    /// カーソルを `cursor` に置いた、横書きの欄。
    fn horizontal(
        outline: &Entity<Outline>,
        text: &str,
        cursor: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Body {
        let display = Display::get(cx);
        let outline = outline.clone();
        let input = cx.new(|cx| {
            let mut input = TextInput::new(window, cx)
                .multiline(true)
                .ruby(true)
                .default_value(text)
                .placeholder("本文を書く")
                .menu_items(move |input, cx| {
                    let selected = input.selected_range();
                    mentioned(&outline, input.value(), selected, cx)
                });
            let (size, height) = (display.text_size(), display.line_height());
            input.set_text_style(size, height, None, cx);
            input.move_to(cursor, cx);
            input
        });
        let subscription = cx.subscribe(&input, |editor, _, event, cx| match event {
            TextInputEvent::Focus => cx.emit(Focused),
            // 焦点が外れて確定した変換は、欄の知らせでは届かない。
            TextInputEvent::Blur => editor.sync(cx),
            _ => {}
        });
        let changed = cx.observe(&input, |editor, _, cx| editor.sync(cx));
        Body::Horizontal(Horizontal {
            input,
            scroll: ScrollHandle::new(),
            seen: Default::default(),
            reveal: false,
            _events: [subscription, changed],
        })
    }

    /// カーソルを `cursor` に置いた、縦書きの欄。
    fn vertical(
        outline: &Entity<Outline>,
        text: &str,
        cursor: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Body {
        let display = Display::get(cx);
        let outline = outline.clone();
        let input = cx.new(|cx| {
            VerticalText::new(text, cursor, display, window, cx)
                .placeholder("本文を書く")
                .menu_items(move |text, selected, cx| mentioned(&outline, text, selected, cx))
        });
        let subscription = cx.subscribe(&input, |_, _, _: &Focused, cx| cx.emit(Focused));
        let changed = cx.observe(&input, |editor, _, cx| editor.sync(cx));
        Body::Vertical(input, [subscription, changed])
    }

    /// 欄で書いた文を文書に写し、文書で変わった所を欄に写す。変換の途中では、終わるまで待つ。
    fn sync(&mut self, cx: &mut Context<Self>) {
        let composing = match &self.body {
            Body::Horizontal(body) => body.input.read(cx).is_composing(),
            Body::Vertical(input, _) => input.read(cx).is_composing(),
            Body::Page(paper, _) => paper.read(cx).is_composing(cx),
        };
        if composing {
            if self.composing.is_none() {
                let document = self.outline.read(cx).document_of(self.id).clone();
                self.composing = Some(document.update(cx, |document, _| document.compose()));
            }
            return;
        }
        self.composing = None;
        let written = match &self.body {
            Body::Page(paper, _) => paper.update(cx, |paper, cx| paper.written(cx)),
            _ => Some(self.value(cx).to_owned()).filter(|text| text != self.mirror.text()),
        };
        if let Some(text) = written {
            // 元に戻した文とやり直した文は、書いたときに数えてある。
            let typed = self
                .history(cx)
                .is_some_and(|history| !history.is_restored());
            let (id, mirror) = (self.id, &mut self.mirror);
            self.outline.update(cx, |outline, cx| {
                outline.write(id, mirror, &text, typed, cx)
            });
        }
        let document = self.outline.read(cx).document_of(self.id).read(cx);
        let edits = self.mirror.follow(document.replica());
        if let (Body::Page(paper, _), false) = (&self.body, edits.is_empty()) {
            let text = self.mirror.text();
            paper.update(cx, |paper, cx| paper.set_text(text, cx));
        }
        if !edits.is_empty() {
            self.reading = None;
        }
        for edit in edits {
            match &self.body {
                Body::Horizontal(body) => body.input.update(cx, |input, cx| {
                    input.replace_range(edit.range, &edit.new, cx)
                }),
                Body::Vertical(input, _) => input.update(cx, |input, cx| {
                    input.replace_range(edit.range, &edit.new, cx)
                }),
                Body::Page(..) => {}
            }
        }
    }

    /// 終わりの編集を元に戻す。`redo` なら、戻したものをやり直す。
    pub fn undo(&self, redo: bool, cx: &mut Context<Self>) {
        match &self.body {
            Body::Horizontal(body) => body.input.update(cx, |input, cx| match redo {
                true => input.redo(cx),
                false => input.undo(cx),
            }),
            Body::Vertical(input, _) => input.update(cx, |input, cx| input.undo(redo, cx)),
            Body::Page(paper, _) => paper.update(cx, |paper, cx| paper.undo(redo, cx)),
        }
    }

    /// 元に戻すものと、やり直すものがあるか。
    pub fn can_undo(&self, cx: &App) -> (bool, bool) {
        if self.outline.read(cx).locked(self.id) {
            return (false, false);
        }
        match (&self.body, self.history(cx)) {
            (Body::Page(paper, _), _) => paper.read(cx).can_undo(cx),
            (_, history) => history.map_or((false, false), |history| {
                (history.can_undo(), history.can_redo())
            }),
        }
    }

    /// 本文の欄の、元に戻すための記録。資料のページは、自分で持つ。
    fn history<'a>(&self, cx: &'a App) -> Option<&'a TextHistory> {
        match &self.body {
            Body::Horizontal(body) => Some(body.input.read(cx).history()),
            Body::Vertical(input, _) => Some(input.read(cx).history()),
            Body::Page(..) => None,
        }
    }

    fn value<'a>(&'a self, cx: &'a App) -> &'a str {
        match &self.body {
            Body::Horizontal(body) => body.input.read(cx).value(),
            Body::Vertical(input, _) => input.read(cx).value(),
            Body::Page(..) => self.mirror.text(),
        }
    }

    /// 縦書きと横書きを替える。カーソルの場所は引き継ぐ。
    pub fn set_vertical(&mut self, vertical: bool, window: &mut Window, cx: &mut Context<Self>) {
        let cursor = match &self.body {
            Body::Horizontal(body) if vertical => body.input.read(cx).cursor(),
            Body::Vertical(input, _) if !vertical => input.read(cx).cursor(),
            _ => return,
        };
        let text = self.value(cx).to_owned();
        let history = self.history(cx).cloned().unwrap_or_default();
        self.reading = None;
        self.body = if vertical {
            Self::vertical(&self.outline, &text, cursor, window, cx)
        } else {
            Self::horizontal(&self.outline, &text, cursor, window, cx)
        };
        self.follow_lock(cx);
        self.add_title(vertical, window, cx);
        match &mut self.body {
            Body::Horizontal(body) => {
                body.reveal = true;
                body.input.update(cx, |input, _| input.set_history(history));
            }
            Body::Vertical(input, _) => input.update(cx, |input, _| {
                input.reveal();
                input.set_history(history);
            }),
            Body::Page(..) => {}
        }
        cx.notify();
    }

    /// 書き始められるようにする。
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let focus = match &self.body {
            Body::Horizontal(body) => body.input.focus_handle(cx),
            Body::Vertical(input, _) => input.focus_handle(cx),
            Body::Page(paper, _) => paper.focus_handle(cx),
        };
        window.focus(&focus, cx);
    }

    /// 開いている資料のページ。話なら `None`。
    pub fn paper(&self) -> Option<&Entity<Paper>> {
        match &self.body {
            Body::Page(paper, _) => Some(paper),
            _ => None,
        }
    }

    /// 開いている話か資料。
    pub fn id(&self) -> Id {
        self.id
    }
}

impl Horizontal {
    /// 文の周りの余白を押したときも、書けるようにする。文の下なら、終わりから書く。
    fn press_margin(&self, event: &MouseDownEvent, window: &mut Window, cx: &mut App) {
        // 名前の欄か、本文の字が押された。
        if window.default_prevented() {
            return;
        }
        self.input.update(cx, |input, cx| {
            let end = input.value().len();
            let last = input.bounds_of(end..end, window);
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
        let (cursor, line, focused) = self.input.update(cx, |input, _| {
            let cursor = input.cursor();
            let line = input.bounds_of(cursor..cursor, window);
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
            window.request_animation_frame();
        }
    }

    fn render(
        &self,
        title: Option<Entity<Title>>,
        window: &mut Window,
        cx: &mut Context<Editor>,
    ) -> AnyElement {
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
        let input = self.input.clone();
        let menu = move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
            input.update(cx, |input, cx| input.open_menu(event, window, cx));
        };
        div()
            .relative()
            .size_full()
            .font(rare::full_font(display.face(), cx))
            .child(
                div()
                    .id("text")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .cursor_text()
                    .on_mouse_down(MouseButton::Left, press)
                    .on_mouse_down(MouseButton::Right, menu)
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
                            .children(title)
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

/// 本文の、右クリックした所に名前のある資料。選んでいる字があれば、その中にあるもの。
fn mentioned(
    outline: &Entity<Outline>,
    text: &str,
    selected: Range<usize>,
    cx: &App,
) -> Vec<PopupMenuItem> {
    let contents = outline.read(cx).contents();
    // ルビの記号をはさんだ名前も見つける。
    let shown = Shown::new(text, None);
    let selected = shown.to_shown(selected.start)..shown.to_shown(selected.end);
    let text = shown.text();
    let mut found: Vec<&Material> = contents.materials.iter().collect();
    found.retain(|material| {
        let name = &*material.entry.title;
        // 名前の長さだけ前後を見れば足りる。
        let start = text.floor_char_boundary(selected.start.saturating_sub(name.len()));
        let end = text.ceil_char_boundary(selected.end + name.len());
        let mut found = text[start..end].match_indices(name);
        !material.folder
            && !name.is_empty()
            && found.any(|(at, _)| {
                let at = start + at;
                match selected.is_empty() {
                    true => (at..=at + name.len()).contains(&selected.start),
                    false => at < selected.end && selected.start < at + name.len(),
                }
            })
    });
    // 「ハル」と「ハルカ」なら、長いほうを先に出す。
    found.sort_by_key(|material| std::cmp::Reverse(material.entry.title.len()));
    let items = found.iter().take(MENTIONED).map(|material| {
        let (id, outline) = (material.entry.id, outline.clone());
        PopupMenuItem::new(format!("資料「{}」を開く", material.name()))
            .icon(Icon::path(MATERIAL))
            .on_select(move |_, cx| outline.update(cx, |outline, cx| outline.select(id, false, cx)))
    });
    items.collect()
}

/// 文の左右と上の余白。縦書きでは、上の余白をはじめの行の前に使う。
fn margins(window: &Window) -> (Pixels, Pixels) {
    if is_compact(window) {
        (px(20.), px(20.))
    } else {
        (px(32.), px(40.))
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.body {
            Body::Horizontal(body) => {
                let title = self.title.as_ref().map(|(title, _)| title.clone());
                body.render(title, window, cx)
            }
            Body::Vertical(input, _) => {
                let before = margins(window).1;
                input.update(cx, |input, _| input.set_margin(before));
                input.clone().into_any_element()
            }
            Body::Page(paper, _) => return paper.clone().into_any_element(),
        };
        div()
            .relative()
            .size_full()
            .child(body)
            .child(self.watch_selected(cx))
            .children(self.render_marking(window, cx))
            .into_any_element()
    }
}
