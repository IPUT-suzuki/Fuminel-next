//! 「表示」の中身。

use egpui::{
    ActiveTheme, Button, ButtonSize, ButtonVariant, Icon, IconName, NumberField, SettingGroup,
    SettingRow, StretchSwitch, WaveSlider,
    chart::SegmentedControl,
    form::{Select, SelectOption},
    number_field::NumberChanged,
};
use gpui::{AnyElement, App, Context, Entity, Subscription, Window, div, prelude::*, px};

use super::Settings;
use crate::{
    display::{self, Brightness, Display, Face, LEADINGS, Loading, MEASURES, SIZES},
    rare,
};

/// 選べる値を並べた切り替え。
fn choice<T: Copy + PartialEq + 'static>(
    id: &'static str,
    value: T,
    options: impl IntoIterator<Item = (T, &'static str)>,
    set: fn(&mut Display, T),
) -> SegmentedControl<T> {
    let mut control = SegmentedControl::new(id, value);
    for (value, label) in options {
        control = control.option(value, label);
    }
    control.on_change(move |value, _, cx| {
        display::change(cx, |display| set(display, *value));
    })
}

/// よく使う値から選ぶほか、「詳細」を開くと数でも決められる項目。
struct Detail {
    id: &'static str,
    name: &'static str,
    note: Option<&'static str>,
    choices: &'static [(f32, &'static str)],
    unit: &'static str,
    range: (f32, f32),
    /// スライダーが止まる間隔。欄には、もっと細かい数も入る。
    step: f32,
    decimals: usize,
    get: fn(&Display) -> f32,
    set: fn(&mut Display, f32),
}

const DETAILS: [Detail; 3] = [
    Detail {
        id: "size",
        name: "文字の大きさ",
        note: None,
        choices: &SIZES,
        unit: "px",
        range: display::SIZE,
        step: 0.5,
        decimals: 1,
        get: |display| display.size,
        set: |display, size| display.size = size,
    },
    Detail {
        id: "leading",
        name: "行間",
        note: None,
        choices: &LEADINGS,
        unit: "%",
        range: display::LEADING,
        step: 5.,
        decimals: 0,
        get: |display| display.leading,
        set: |display, leading| display.leading = leading,
    },
    Detail {
        id: "measure",
        name: "1行の最大字数",
        note: Some("画面が狭いときは、画面の幅で折り返します。"),
        choices: &MEASURES,
        unit: "字",
        range: display::MEASURE,
        step: 1.,
        decimals: 0,
        get: |display| display.measure,
        set: |display, measure| display.measure = measure,
    },
];

/// [`DETAILS`] の数字の欄と、「詳細」を開いているか。
pub(super) struct Fields {
    fields: [Entity<NumberField>; DETAILS.len()],
    open: [bool; DETAILS.len()],
    _events: [Subscription; DETAILS.len()],
}

impl Fields {
    pub fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let display = Display::get(cx);
        let fields = DETAILS.map(|detail| {
            let value = (detail.get)(&display);
            cx.new(|cx| {
                NumberField::new(value, detail.range, window, cx)
                    .decimals(detail.decimals, cx)
                    .unit(detail.unit)
            })
        });
        let events = std::array::from_fn(|index| {
            let set = DETAILS[index].set;
            cx.subscribe(&fields[index], move |_, _, number: &NumberChanged, cx| {
                display::change(cx, |display| set(display, number.0));
            })
        });
        Self {
            fields,
            open: [false; DETAILS.len()],
            _events: events,
        }
    }

    /// ほかの所で変えた値を、欄に写す。
    pub fn follow(&self, cx: &mut App) {
        let display = Display::get(cx);
        for (field, detail) in self.fields.iter().zip(&DETAILS) {
            field.update(cx, |field, cx| field.set_value((detail.get)(&display), cx));
        }
    }

    /// 狭い面では、名前の下に切り替えと「詳細」を置く。
    fn rows(&self, compact: bool, cx: &Context<Settings>) -> Vec<SettingRow> {
        let display = Display::get(cx);
        let row = |(index, detail): (usize, &Detail)| {
            let (open, set, value) = (self.open[index], detail.set, (detail.get)(&display));
            let toggle = Button::new((detail.id, 1_usize))
                .label("詳細")
                .size(ButtonSize::Sm)
                .variant(ButtonVariant::Ghost)
                .right_icon(Icon::new(if open {
                    IconName::ChevronUp
                } else {
                    IconName::ChevronDown
                }))
                .on_click(cx.listener(move |settings, _, _, cx| {
                    settings.fields.open[index] ^= true;
                    cx.notify();
                }));
            let choices = div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(choice(
                    detail.id,
                    value,
                    detail.choices.iter().copied(),
                    set,
                ))
                .child(toggle);
            let numbers = open.then(|| {
                let slider = WaveSlider::new((detail.id, 2_usize))
                    .label(detail.name)
                    .bars(if compact { 24 } else { 36 })
                    .min(detail.range.0)
                    .max(detail.range.1)
                    .step(detail.step)
                    .show_value(false)
                    .value(value)
                    .on_change(move |value, _, cx| {
                        display::change(cx, |display| set(display, *value));
                    });
                // スライダーの周りの余白を除いて、行の高さを保つ。
                let slider = div()
                    .h(px(36.))
                    .mx(px(-16.))
                    .flex()
                    .items_center()
                    .child(slider);
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .map(|line| {
                        if compact {
                            line.justify_between()
                        } else {
                            line.justify_end()
                        }
                    })
                    .child(slider)
                    .child(self.fields[index].clone())
            });
            let mut row = SettingRow::new(detail.name);
            if let Some(note) = detail.note {
                row = row.description(note);
            }
            if compact {
                row.below(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(choices.justify_between())
                        .children(numbers),
                )
            } else {
                let row = row.control(choices);
                match numbers {
                    Some(numbers) => row.below(numbers),
                    None => row,
                }
            }
        };
        DETAILS.iter().enumerate().map(row).collect()
    }
}

pub(super) fn page(fields: &Fields, compact: bool, cx: &Context<Settings>) -> AnyElement {
    let theme = cx.theme();
    let display = Display::get(cx);
    let font = SettingRow::new("書体").control(
        div().w(px(160.)).child(
            Select::new("font")
                .options(Face::ALL.map(|face| SelectOption::new(face.id(), face.name())))
                .value(display.chosen.id())
                // 読み込めなかった書体は、もう一度選ぶと読み直す。
                .pick_again(true)
                .on_change(|id, _, cx| {
                    if let Some(face) = Face::ALL.into_iter().find(|face| face.id() == id.as_ref())
                    {
                        display::change(cx, |display| display.chosen = face);
                        display::load_fonts(cx);
                    }
                }),
        ),
    );
    let font = match display.loading(Face::Mincho) {
        Loading::Now => font.description("明朝を読み込んでいます。"),
        Loading::Failed if display.chosen == Face::Mincho => {
            font.description("明朝を読み込めませんでした。もう一度選んでください。")
        }
        _ => font,
    };
    // 執筆面が隠れているので、ここで見え方を確かめられるようにする。
    let sample = div()
        .px(px(16.))
        .py(px(14.))
        .rounded(px(12.))
        .border_1()
        .border_color(theme.border)
        .text_size(display.text_size())
        .line_height(display.line_height())
        .font(rare::full_font(display.face(), cx))
        .child(
            div()
                .max_w(display.text_size() * display.measure + px(1.))
                .child("　吾輩は猫である。名前はまだ無い。")
                .child("　どこで生れたかとんと見当がつかぬ。何でも薄暗いじめじめした所でニャーニャー泣いていた事だけは記憶している。"),
        );
    div()
        .flex()
        .flex_col()
        .gap(px(18.))
        .child(
            SettingGroup::new("画面")
                .row(SettingRow::new("明るさ").control(choice(
                    "brightness",
                    display.brightness,
                    [
                        (Brightness::System, "端末に合わせる"),
                        (Brightness::Light, "明るい"),
                        (Brightness::Dark, "暗い"),
                    ],
                    |display, brightness| display.brightness = brightness,
                )))
                .row(
                    SettingRow::new("左の帯を広げる")
                        .description("カーソルを乗せると、ボタンの名前を出します。")
                        .control(
                            StretchSwitch::new("widens")
                                .checked(display.widens)
                                .on_change(|on: &bool, _, cx| {
                                    display::change(cx, |display| display.widens = *on);
                                }),
                        ),
                )
                .row(
                    SettingRow::new("消す前に確かめる")
                        .description("章・話・資料を消す前に、消してよいかを聞きます。")
                        .control(
                            StretchSwitch::new("confirms")
                                .checked(display.confirms)
                                .on_change(|on: &bool, _, cx| {
                                    display::change(cx, |display| display.confirms = *on);
                                }),
                        ),
                ),
        )
        .child(
            SettingGroup::new("本文")
                .row(font)
                .rows(fields.rows(compact, cx))
                .row(
                    SettingRow::new("はじめの向き")
                        .description("作品を初めて開いたときの向きです。")
                        .control(choice(
                            "direction",
                            display.vertical,
                            [(false, "横書き"), (true, "縦書き")],
                            |display, vertical| display.vertical = vertical,
                        )),
                ),
        )
        .child(sample)
        .into_any_element()
}
