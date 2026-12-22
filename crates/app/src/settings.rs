//! 設定のページ。左の面で分類を選び、右の面に中身を出す。

use egpui::{
    ActiveTheme, Badge, Button, ButtonSize, ButtonVariant, Icon, IconName, ListRow, NumberField,
    PanelHeading, PanelNote, PluginCard, SearchField, SettingGroup, SettingRow, StretchSwitch,
    WaveSlider,
    chart::SegmentedControl,
    form::{Select, SelectOption},
    number_field::NumberChanged,
    scrollbar::{self, Scrollbar},
};
use fuminel_plugin::{Access, Tier, fold};
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, Subscription, Window, div, prelude::*, px,
};

use crate::{
    assets::{KEYBOARD, PUZZLE},
    display::{self, Brightness, Display, Face, LEADINGS, Loading, MEASURES, SIZES},
    scroll::stop_at_ends,
    shell::{Entry, Shell, page_frame, side_panel},
    shortcuts::{self, Command, Keys, Shortcuts},
};

/// 中身の幅の上限。どの分類でも揃える。広すぎると、項目の名前と右端のボタンが離れて見にくい。
const WIDTH: f32 = 760.;
/// これより広ければ、プラグインのカードとショートカットを2列に並べる。
const TWO_COLUMNS: f32 = 720.;

/// アカウントの項目のうち、検索で当てる言葉。
const ACCOUNT_ITEMS: [&str; 7] = [
    "プロフィール",
    "名前",
    "メールアドレス",
    "プラン 無料 Plus",
    "ログイン中の端末",
    "ログアウト",
    "アカウントを削除",
];

/// 「表示」の項目のうち、検索で当てる言葉。
const DISPLAY_ITEMS: [&str; 6] = [
    "明るさ ダークモード 暗い 明るい",
    "文字の大きさ 文字サイズ",
    "書体 フォント ゴシック 明朝",
    "行間",
    "1行の最大字数",
    "はじめの向き 縦書き 横書き",
];

/// 設定の分類。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Section {
    Account,
    Display,
    Shortcuts,
    Plugins,
}

impl Section {
    const ALL: [Self; 4] = [Self::Account, Self::Plugins, Self::Display, Self::Shortcuts];
    /// 左の面での、見出しごとのまとまり。
    const GROUPS: [(&str, [Self; 2]); 2] = [
        ("基本", [Self::Account, Self::Plugins]),
        ("アプリ", [Self::Display, Self::Shortcuts]),
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Account => "アカウント",
            Self::Display => "表示",
            Self::Shortcuts => "ショートカット",
            Self::Plugins => "プラグイン",
        }
    }

    /// 題の下に出す説明。
    fn note(self) -> Option<&'static str> {
        match self {
            Self::Account => Some("仮の画面です。中身は見本で、ボタンはまだ動きません。"),
            Self::Display => None,
            Self::Shortcuts if cfg!(target_family = "wasm") => Some(
                "キーを押すと変えられます。Ctrl + W・T・N など、ブラウザが先に使うキーは選べません。",
            ),
            Self::Shortcuts => Some("キーを押すと変えられます。"),
            Self::Plugins => Some("使う機能を選んで、足します。オンとオフは、端末ごとに覚えます。"),
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Account => Icon::new(IconName::UserRound),
            Self::Display => Icon::new(IconName::Sun),
            Self::Shortcuts => Icon::path(KEYBOARD),
            Self::Plugins => Icon::path(PUZZLE),
        }
    }
}

/// キーの入力を待っている操作。押したキーが使えなければ、その理由も持つ。
pub(crate) struct Recording {
    command: Command,
    refused: Option<&'static str>,
}

impl Shell {
    /// 検索の言葉が、分類の名前か、その中の項目に当たるか。
    fn finds(&self, section: Section, word: &str) -> bool {
        let hit = |text: &str| fold(text).contains(word);
        hit(section.name())
            || match section {
                Section::Account => ACCOUNT_ITEMS.iter().any(|item| hit(item)),
                Section::Display => DISPLAY_ITEMS.iter().any(|item| hit(item)),
                Section::Shortcuts => Command::all().any(|command| hit(command.name())),
                Section::Plugins => self.entries.iter().any(|entry| {
                    let manifest = entry.plugin.manifest();
                    hit(manifest.name) || hit(manifest.description)
                }),
            }
    }

    /// 左の面。検索欄の下に、分類を並べる。
    pub(crate) fn settings_side(
        &self,
        section: Section,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let muted = cx.theme().text_secondary;
        let typed = self.settings_search.read(cx).value().trim().to_owned();
        let word = fold(&typed);
        let ink = cx.theme().text_primary;
        let mut groups = Vec::new();
        for (name, sections) in Section::GROUPS {
            let rows: Vec<_> = sections
                .into_iter()
                .filter(|each| self.finds(*each, &word))
                .map(|each| {
                    ListRow::new(each.name())
                        .selected(each == section)
                        .text_color(ink)
                        .gap(px(8.))
                        .on_click(cx.listener(move |shell, _, window, cx| {
                            shell.show_settings(each, window, cx)
                        }))
                        .child(each.icon().size(px(16.)).color(muted))
                        .child(each.name())
                })
                .collect();
            // 検索で中身が無くなったまとまりは、見出しも出さない。
            if !rows.is_empty() {
                groups.push(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(PanelHeading::new(name))
                        .children(rows),
                );
            }
        }
        let nothing = groups
            .is_empty()
            .then(|| PanelNote::new(format!("「{typed}」に当たる設定はありません。")));
        side_panel("settings-side")
            .px(px(8.))
            .pt(px(6.))
            .pb(px(8.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .text_size(px(13.))
            .child(SearchField::new(&self.settings_search).clear_label("検索をやめる"))
            .children(groups)
            .children(nothing)
    }

    /// 右の面。左の面が閉じているときは、上で分類を選べるようにする。
    pub(crate) fn settings_page(
        &self,
        section: Section,
        side_open: bool,
        compact: bool,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let two_columns = width >= TWO_COLUMNS;
        let content = match section {
            Section::Account => account(),
            Section::Display => display_page(&self.fields, compact, cx),
            Section::Shortcuts => self.shortcuts_page(two_columns, cx),
            Section::Plugins => self.plugins(compact, two_columns, cx),
        };
        let picker = (!side_open).then(|| {
            let mut picker = SegmentedControl::new("sections", section);
            for each in Section::ALL {
                picker = picker.option(each, each.name());
            }
            picker.on_change(cx.listener(|shell, section: &Section, window, cx| {
                shell.show_settings(*section, window, cx)
            }))
        });
        let scroll = &self.settings_scroll;
        let long = Scrollbar::shown(scroll, true);
        let (side, top) = if compact { (14., 12.) } else { (32., 18.) };
        page_frame(compact, cx.theme())
            .child(
                div()
                    .id("settings-page")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .px(px(side))
                    .pt(px(top))
                    .pb(px(32.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .w_full()
                            .max_w(px(WIDTH))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(18.))
                            // 狭い窓に入りきらなければ、横に送る。
                            .children(picker.map(|picker| {
                                div()
                                    .id("sections-row")
                                    .w_full()
                                    .flex()
                                    .overflow_x_scroll()
                                    .child(div().flex_none().child(picker))
                            }))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .child(
                                        div()
                                            .text_size(px(18.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(section.name()),
                                    )
                                    .children(section.note().map(|note| {
                                        div()
                                            .text_size(px(13.))
                                            .text_color(cx.theme().text_secondary)
                                            .child(note)
                                    })),
                            )
                            .child(content),
                    ),
            )
            .when(long, |page| {
                page.child(Scrollbar::new("settings-bar".into(), scroll, true).min_thumb(32.))
            })
            .child(scrollbar::watch_overflow(
                "settings-bar".into(),
                scroll,
                true,
                long,
                window,
                cx,
            ))
            .child(stop_at_ends(scroll))
            .into_any_element()
    }

    fn shortcuts_page(&self, two_columns: bool, cx: &mut Context<Self>) -> AnyElement {
        let mut group = |name: &'static str, commands: &[Command]| {
            let rows: Vec<_> = commands
                .iter()
                .map(|command| self.shortcut_row(*command, cx))
                .collect();
            SettingGroup::new(name).rows(rows)
        };
        let (writing, screen) = (
            group("執筆", &shortcuts::WRITING),
            group("画面", &shortcuts::SCREEN),
        );
        let changed = self.shortcuts != Shortcuts::default();
        div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(
                div()
                    .grid()
                    .grid_cols(if two_columns { 2 } else { 1 })
                    .gap(px(18.))
                    .child(writing)
                    .child(screen),
            )
            .child(
                div().flex().child(
                    Button::new("reset-shortcuts")
                        .label("はじめのキーに戻す")
                        .size(ButtonSize::Sm)
                        .variant(ButtonVariant::Outline)
                        .disabled(!changed)
                        .on_click(cx.listener(|shell, _, _, cx| {
                            shell.recording = None;
                            shell.shortcuts = Shortcuts::default();
                            shell.shortcuts.save(cx);
                            cx.notify();
                        })),
                ),
            )
            .into_any_element()
    }

    fn shortcut_row(&self, command: Command, cx: &mut Context<Self>) -> SettingRow {
        let recording = self
            .recording
            .as_ref()
            .filter(|recording| recording.command == command);
        let mac = cx.platform_info().is_mac();
        let label = match (recording, self.shortcuts.of(command)) {
            (Some(_), _) => "キーを入力".to_owned(),
            (None, Some(keys)) => keys.label(mac),
            (None, None) => "なし".to_owned(),
        };
        let row = SettingRow::new(command.name()).control(
            Button::new(command.id())
                .label(label)
                .size(ButtonSize::Sm)
                .variant(match recording {
                    Some(_) => ButtonVariant::Primary,
                    None => ButtonVariant::Outline,
                })
                .on_click(cx.listener(move |shell, _, window, cx| {
                    let waiting = shell.recording.take();
                    if waiting.is_none_or(|recording| recording.command != command) {
                        shell.recording = Some(Recording {
                            command,
                            refused: None,
                        });
                    }
                    // Enter や Space が、このボタンを押すことにならないようにする。
                    shell.focus_frame(window, cx);
                    cx.notify();
                })),
        );
        match recording {
            Some(recording) => row.description(
                recording
                    .refused
                    .unwrap_or("Esc でやめます。Backspace でキーを外します。"),
            ),
            None => row,
        }
    }

    /// 待っている操作に、押したキーを割り当てる。
    pub(crate) fn record(&mut self, keys: Keys, cx: &mut Context<Self>) {
        let Some(recording) = &mut self.recording else {
            return;
        };
        let command = recording.command;
        cx.notify();
        let keys = match keys.plain() {
            Some("escape") => {
                self.recording = None;
                return;
            }
            Some("backspace" | "delete") => None,
            _ => {
                recording.refused = keys.refused();
                if recording.refused.is_some() {
                    return;
                }
                Some(keys)
            }
        };
        self.recording = None;
        self.shortcuts.set(command, keys);
        self.shortcuts.save(cx);
    }

    /// プラグインの一覧。オンかオフか、名前か説明の言葉で絞れる。
    fn plugins(&self, compact: bool, two_columns: bool, cx: &mut Context<Self>) -> AnyElement {
        let on = |entry: &Entry| entry.access != Access::Off;
        let all = self.entries.len();
        let used = self.entries.iter().filter(|entry| on(entry)).count();
        let filter = SegmentedControl::new("plugin-filter", self.plugin_filter)
            .option(None, format!("すべて {all}"))
            .option(Some(true), format!("オン {used}"))
            .option(Some(false), format!("オフ {}", all - used))
            .on_change(cx.listener(|shell, filter: &Option<bool>, _, cx| {
                shell.plugin_filter = *filter;
                cx.notify();
            }));
        let word = fold(self.plugin_search.read(cx).value());
        let cards: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| self.plugin_filter.is_none_or(|wanted| wanted == on(entry)))
            .filter(|entry| {
                let manifest = entry.plugin.manifest();
                [manifest.name, manifest.description]
                    .iter()
                    .any(|text| fold(text).contains(&word))
            })
            .map(|entry| self.plugin_card(entry, cx))
            .collect();
        let nothing = cards
            .is_empty()
            .then(|| PanelNote::new("当てはまるプラグインはありません。"));
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .map(|bar| {
                        if compact {
                            bar.flex_col().items_start()
                        } else {
                            bar.items_center()
                        }
                    })
                    .gap(px(8.))
                    .child(div().flex_none().child(filter))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .when(!compact, |search| search.flex_1())
                            .child(
                                SearchField::new(&self.plugin_search).clear_label("検索をやめる"),
                            ),
                    ),
            )
            .child(
                div()
                    .grid()
                    .grid_cols(if two_columns { 2 } else { 1 })
                    .gap(px(8.))
                    .children(cards),
            )
            .children(nothing)
            .into_any_element()
    }

    fn plugin_card(&self, entry: &Entry, cx: &mut Context<Self>) -> PluginCard {
        let manifest = entry.plugin.manifest();
        let id = manifest.id;
        let enabled = entry.access != Access::Off;
        // 契約していなければオンにできない。契約が切れたあとに、オフにすることはできる。
        let locked = !enabled && !self.plan.covers(manifest.tier);
        PluginCard::new(manifest.name)
            .cover((manifest.cover)())
            .description(manifest.description)
            .when(manifest.tier == Tier::Plus, |card| {
                card.badge(Badge::new((id, 0usize)).text("Plus"))
            })
            .when(entry.access == Access::ReadOnly, |card| {
                card.description("Plus の契約が切れているため、見るだけです。")
            })
            .control(
                StretchSwitch::new(id)
                    .checked(enabled)
                    .disabled(locked)
                    .on_change(cx.listener(move |shell, on: &bool, window, cx| {
                        shell.set_enabled(id, *on, window, cx);
                    })),
            )
    }
}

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
pub(crate) struct Fields {
    fields: [Entity<NumberField>; DETAILS.len()],
    open: [bool; DETAILS.len()],
    _events: [Subscription; DETAILS.len()],
}

impl Fields {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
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
    fn rows(&self, compact: bool, cx: &Context<Shell>) -> Vec<SettingRow> {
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
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.fields.open[index] ^= true;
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

fn display_page(fields: &Fields, compact: bool, cx: &Context<Shell>) -> AnyElement {
    let theme = cx.theme();
    let display = Display::get(cx);
    let font = SettingRow::new("書体").control(
        div().w(px(160.)).child(
            Select::new("font")
                .options(Face::ALL.map(|face| SelectOption::new(face.id(), face.name())))
                .value(display.chosen.id())
                .on_change(|id, _, cx| {
                    if let Some(face) = Face::ALL.into_iter().find(|face| face.id() == id.as_ref())
                    {
                        display::change(cx, |display| display.chosen = face);
                    }
                }),
        ),
    );
    let font = match display.mincho {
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
        .when_some(display.family(), |sample, family| sample.font_family(family))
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
            SettingGroup::new("画面").row(SettingRow::new("明るさ").control(choice(
                "brightness",
                display.brightness,
                [
                    (Brightness::System, "端末に合わせる"),
                    (Brightness::Light, "明るい"),
                    (Brightness::Dark, "暗い"),
                ],
                |display, brightness| display.brightness = brightness,
            ))),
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

/// アカウントの仮の画面。中身は見本で、ボタンは何もしない。
fn account() -> AnyElement {
    let button = |id: &'static str, label: &'static str, variant: ButtonVariant| {
        Button::new(id)
            .label(label)
            .size(ButtonSize::Sm)
            .variant(variant)
    };
    div()
        .flex()
        .flex_col()
        .gap(px(18.))
        .child(
            SettingGroup::new("プロフィール").row(
                SettingRow::new("見本の名前")
                    .icon(Icon::new(IconName::CircleUserRound))
                    .description("mihon@example.com")
                    .control(button("edit-name", "変更", ButtonVariant::Outline)),
            ),
        )
        .child(
            SettingGroup::new("プラン").row(
                SettingRow::new("無料")
                    .icon(Icon::new(IconName::CreditCard))
                    .description("100MB のうち 12MB を使用中")
                    .control(button("plus", "Plus にする", ButtonVariant::Primary)),
            ),
        )
        .child(
            SettingGroup::new("ログイン中の端末")
                .row(SettingRow::new("Windows の Chrome").description("この端末"))
                .row(
                    SettingRow::new("iPhone の Safari")
                        .description("最後に使った日：昨日")
                        .control(button(
                            "sign-out-device",
                            "ログアウト",
                            ButtonVariant::Outline,
                        )),
                ),
        )
        .child(
            SettingGroup::new("アカウントの操作")
                .row(
                    SettingRow::new("ログアウト")
                        .description("この端末では、作品を開けなくなります。")
                        .control(button("sign-out", "ログアウト", ButtonVariant::Outline)),
                )
                .row(
                    SettingRow::new("アカウントを削除")
                        .description("すべての作品が消えます。元に戻せません。")
                        .control(button("delete-account", "削除", ButtonVariant::Destructive)),
                ),
        )
        .into_any_element()
}
