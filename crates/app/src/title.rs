//! 執筆面の一番上（縦書きでは右端）に出す、話と資料の名前。その場で書き換えられる。
//!
//! 中身との境目に、薄い線を引く。横書きの話と資料はここで、縦書きは `vertical.rs` で引く。

use egpui::{ActiveTheme, InputFrame, TextInput, TextInputEvent};
use fuminel_core::Id;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, Subscription, Window, div, prelude::*, px,
    relative,
};

use crate::{
    display::Display,
    outline::Outline,
    vertical::{Finished, Focused, VerticalText},
};

/// 名前の字の大きさと行の高さ。本文の字の大きさと、名前の字の大きさに対する割合。
pub(crate) const SIZE: f32 = 1.8;
pub(crate) const LINE_HEIGHT: f32 = 1.4;
/// 名前から線までと、線から中身まで。
pub(crate) const GAPS: (f32, f32) = (12., 16.);
/// 資料の名前の字の大きさ。資料の見た目は、設定に関わらない。
const MATERIAL_SIZE: f32 = 30.;

/// 名前を書き終えて、中身へ移る。
pub(crate) struct Entered;

enum Field {
    Horizontal(Entity<TextInput>),
    Vertical(Entity<VerticalText>),
}

pub(crate) struct Title {
    id: Id,
    outline: Entity<Outline>,
    field: Field,
    /// 欄に出ている名前。
    named: String,
    _events: Vec<Subscription>,
}

impl EventEmitter<Focused> for Title {}
impl EventEmitter<Entered> for Title {}

impl Title {
    pub fn new(
        id: Id,
        outline: Entity<Outline>,
        vertical: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut events = vec![cx.observe(&outline, |title, _, cx| title.follow(cx))];
        let field = if vertical {
            let input = cx.new(|cx| VerticalText::title(Display::get(cx), window, cx));
            events.push(cx.observe(&input, |title, _, cx| title.rename(cx)));
            events.push(cx.subscribe(&input, |_, _, _: &Focused, cx| cx.emit(Focused)));
            events.push(cx.subscribe(&input, |_, _, _: &Finished, cx| cx.emit(Entered)));
            Field::Vertical(input)
        } else {
            let input = cx.new(|cx| {
                TextInput::new(window, cx)
                    .multiline(true)
                    .submit_on_enter(true)
            });
            // 字の変わらない確定では `Change` が届かないので、欄の変化を見る。
            events.push(cx.observe(&input, |title, _, cx| title.rename(cx)));
            events.push(cx.subscribe(&input, |title, _, event, cx| match event {
                // 焦点が外れて確定した変換は、欄の知らせでは届かない。
                TextInputEvent::Blur => title.rename(cx),
                TextInputEvent::Focus => cx.emit(Focused),
                TextInputEvent::Enter | TextInputEvent::Down => cx.emit(Entered),
                _ => {}
            }));
            Field::Horizontal(input)
        };
        let mut title = Self {
            id,
            outline,
            field,
            named: String::new(),
            _events: events,
        };
        title.follow_display(cx);
        title.follow(cx);
        title
    }

    /// 縦書きの欄。本文の欄が、自分の右端に並べる。
    pub fn vertical(&self) -> Option<&Entity<VerticalText>> {
        match &self.field {
            Field::Vertical(input) => Some(input),
            Field::Horizontal(_) => None,
        }
    }

    /// 設定で替えた、字の大きさや書体に合わせる。
    pub fn follow_display(&self, cx: &mut Context<Self>) {
        let display = Display::get(cx);
        match &self.field {
            Field::Horizontal(input) => {
                let material = self.outline.read(cx).contents().is_material(self.id);
                let size = match material {
                    true => px(MATERIAL_SIZE),
                    false => display.text_size() * SIZE,
                };
                input.update(cx, |input, cx| {
                    input.set_text_style(size, relative(LINE_HEIGHT), None, cx)
                });
            }
            Field::Vertical(input) => input.update(cx, |input, cx| input.set_display(display, cx)),
        }
    }

    /// 欄に書いた名前と、変換の途中か。
    fn written(&self, cx: &App) -> (String, bool) {
        let (text, composing) = match &self.field {
            Field::Horizontal(input) => {
                let input = input.read(cx);
                (input.value(), input.is_composing())
            }
            Field::Vertical(input) => {
                let input = input.read(cx);
                (input.value(), input.is_composing())
            }
        };
        (text.to_owned(), composing)
    }

    /// 欄に書いた名前を、話や資料の名前にする。変換の途中では、終わるまで待つ。
    fn rename(&mut self, cx: &mut Context<Self>) {
        let (text, composing) = self.written(cx);
        if composing {
            return;
        }
        // 貼り付けた文の改行は、名前に入れない。
        let name = text.replace('\n', " ");
        if name != text {
            self.put(&name, cx);
        }
        let name = name.trim();
        if name == self.named {
            return;
        }
        self.named = name.to_owned();
        let (id, name) = (self.id, self.named.clone());
        self.outline
            .update(cx, |outline, cx| outline.set_title(id, name, cx));
    }

    /// 一覧やほかの端末で変わった名前を、欄に写す。
    fn follow(&mut self, cx: &mut Context<Self>) {
        let outline = self.outline.read(cx);
        let Some(entry) = outline.contents().entry(self.id) else {
            return;
        };
        let (name, shown) = (entry.title.to_string(), outline.name(self.id));
        if name.is_empty() {
            match &self.field {
                Field::Horizontal(input) if *input.read(cx).placeholder_text() != shown => {
                    input.update(cx, |input, cx| input.set_placeholder(shown, cx));
                }
                Field::Vertical(input) => {
                    input.update(cx, |input, cx| input.set_placeholder(shown, cx));
                }
                _ => {}
            }
        }
        if name != self.named && !self.written(cx).1 {
            self.named = name.clone();
            self.put(&name, cx);
        }
    }

    fn put(&self, name: &str, cx: &mut Context<Self>) {
        match &self.field {
            Field::Horizontal(input) => input.update(cx, |input, cx| input.set_value(name, cx)),
            Field::Vertical(input) => input.update(cx, |input, cx| {
                let all = 0..input.value().len();
                input.replace_range(all, name, cx);
            }),
        }
    }
}

impl Render for Title {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (above, below) = GAPS;
        let content: AnyElement = match &self.field {
            Field::Horizontal(input) => div()
                // 中身へ移ったあとで、同じキーが中身にも届かないようにする。変換の途中のキーは、変換が使う。
                .on_key_down({
                    let input = input.clone();
                    move |event, _, cx| {
                        let leaves = matches!(event.keystroke.key.as_str(), "enter" | "down");
                        if leaves && !input.read(cx).is_composing() {
                            cx.stop_propagation();
                        }
                    }
                })
                .mb(px(below))
                .pb(px(above))
                .border_b_1()
                .border_color(cx.theme().border)
                .input_frame(input, cx)
                .child(input.clone())
                .into_any_element(),
            Field::Vertical(input) => input.clone().into_any_element(),
        };
        content
    }
}
