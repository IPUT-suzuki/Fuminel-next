//! 設定のページ。左の面で分類を選び、右の面に中身を出す。

mod account;
mod display;
mod plugins;
mod prove;
mod shortcuts;

use egpui::{
    ActiveTheme, Icon, IconName, ListRow, PanelHeading, PanelNote, SearchField, TextInput,
    TextInputEvent,
    chart::SegmentedControl,
    scrollbar::{self, Scrollbar},
};
use fuminel_plugin::fold;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    ScrollHandle, Subscription, Window, div, prelude::*, px,
};

use crate::{
    assets::{KEYBOARD, PUZZLE},
    cloud::{self, LogInAgain, Synced},
    display::Display,
    frame::{is_compact, page_frame, side_panel},
    plugins::Plugins,
    scroll::stop_at_ends,
    shortcuts::Command,
};
use account::Ask;
use display::Fields;
use shortcuts::Recording;

/// 中身の幅の上限。どの分類でも揃える。広すぎると、項目の名前と右端のボタンが離れて見にくい。
const WIDTH: f32 = 760.;
/// これより広ければ、プラグインのカードとショートカットを2列に並べる。
const TWO_COLUMNS: f32 = 720.;

/// アカウントの項目のうち、検索で当てる言葉。
const ACCOUNT_ITEMS: [&str; 8] = [
    "プロフィール",
    "メールアドレス",
    "プラン 無料",
    "同期 クラウドの容量",
    "ログイン中の端末 外す",
    "復元コード 24語 控えを確かめる 作り直す",
    "ログアウト 作品を消す",
    "アカウントを削除",
];

/// 「表示」の項目のうち、検索で当てる言葉。
const DISPLAY_ITEMS: [&str; 8] = [
    "明るさ ダークモード 暗い 明るい",
    "左の帯を広げる ボタンの名前",
    "ゴミ箱に移す前に確かめる 削除 二度と表示しない",
    "文字の大きさ 文字サイズ",
    "書体 フォント ゴシック 明朝",
    "行間",
    "1行の最大字数",
    "はじめの向き 縦書き 横書き",
];

/// 設定の分類。
#[derive(Clone, Copy, PartialEq)]
enum Section {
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
    fn note(self, mac: bool) -> Option<&'static str> {
        match self {
            Self::Account | Self::Display => None,
            Self::Shortcuts if cfg!(target_family = "wasm") => Some(if mac {
                "キーを押すと変えられます。⌘ + W・T・N など、ブラウザが先に使うキーは選べません。"
            } else {
                "キーを押すと変えられます。Ctrl + W・T・N など、ブラウザが先に使うキーは選べません。"
            }),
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

/// 利用者が分類を選んだ。
pub(crate) struct Chosen;

pub(crate) struct Settings {
    section: Section,
    plugins: Entity<Plugins>,
    /// キーの入力を待っている操作。
    recording: Option<Recording>,
    fields: Fields,
    /// 「アカウント」で開いている窓。
    ask: Option<Ask>,
    /// ログアウトするときに、この端末の作品も消す。
    erase: bool,
    _cloud: Option<Subscription>,
    _synced: Subscription,
    /// プラグインの一覧の絞り込み。`None` なら全部、`Some` ならオンかオフのもの。
    plugin_filter: Option<bool>,
    plugin_search: Entity<TextInput>,
    search: Entity<TextInput>,
    scroll: ScrollHandle,
    /// 画面の枠の焦点。キーの入力を待つ間は、ここで受ける。
    frame: FocusHandle,
    /// 右の面の幅と、左の面が開いているか。画面の枠が、描く前に決める。
    pub width: f32,
    pub side_open: bool,
    _searches: [Subscription; 2],
    _display: Subscription,
    _plugins: Subscription,
}

impl EventEmitter<Chosen> for Settings {}
impl EventEmitter<LogInAgain> for Settings {}

impl Settings {
    pub fn new(
        plugins: Entity<Plugins>,
        frame: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let [search, plugin_search] = ["検索", "プラグインを検索"].map(|placeholder| {
            cx.new(|cx| {
                TextInput::new(window, cx)
                    .placeholder(placeholder)
                    .text_size(px(13.))
            })
        });
        let searches = [&search, &plugin_search].map(|search| {
            cx.subscribe(search, |settings, search, event, cx| match event {
                TextInputEvent::Change => cx.notify(),
                // 欄に打つ字を、待っている操作に割り当てない。
                TextInputEvent::Focus => {
                    settings.recording = None;
                    cx.notify();
                }
                TextInputEvent::Escape => {
                    search.update(cx, |search, cx| search.clear(cx));
                    cx.notify();
                }
                _ => {}
            })
        });
        Self {
            section: Section::Account,
            recording: None,
            fields: Fields::new(window, cx),
            ask: None,
            erase: false,
            _cloud: cloud::get(cx).map(|cloud| cx.observe(&cloud, |_, _, cx| cx.notify())),
            // 送り終えたことを端末に残したら、作品も消すことを選べるようにする。
            _synced: cx.observe_global::<Synced>(|settings, cx| {
                if let Some(Ask::SignOut | Ask::SignOutWords(..)) = settings.ask {
                    cx.notify();
                }
            }),
            plugin_filter: None,
            plugin_search,
            search,
            scroll: ScrollHandle::new(),
            frame,
            width: 0.,
            side_open: true,
            _searches: searches,
            _display: cx.observe_global::<Display>(|settings, cx| settings.fields.follow(cx)),
            _plugins: cx.observe(&plugins, |_, _, cx| cx.notify()),
            plugins,
        }
    }

    /// 開き直したときのために、はじめの分類に戻す。
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.section = Section::Account;
        self.ask = None;
        self.recording = None;
        self.scroll = ScrollHandle::new();
        self.plugin_filter = None;
        for search in [&self.search, &self.plugin_search] {
            search.update(cx, |search, cx| search.clear(cx));
        }
        cx.notify();
    }

    /// 「アカウント」で窓を開いている。
    pub fn is_asking(&self) -> bool {
        self.section == Section::Account && self.ask.is_some()
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.search.focus_handle(cx), cx);
    }

    fn choose(&mut self, section: Section, cx: &mut Context<Self>) {
        self.section = section;
        self.ask = None;
        self.recording = None;
        self.scroll = ScrollHandle::new();
        cx.emit(Chosen);
        cx.notify();
    }

    /// 検索の言葉が、分類の名前か、その中の項目に当たるか。
    fn finds(&self, section: Section, word: &str, cx: &App) -> bool {
        let hit = |text: &str| fold(text).contains(word);
        hit(section.name())
            || match section {
                Section::Account => ACCOUNT_ITEMS.iter().any(|item| hit(item)),
                Section::Display => DISPLAY_ITEMS.iter().any(|item| hit(item)),
                Section::Shortcuts => Command::all().any(|command| hit(command.name())),
                Section::Plugins => self.plugins.read(cx).entries().iter().any(|entry| {
                    let manifest = entry.manifest();
                    hit(manifest.name) || hit(manifest.description)
                }),
            }
    }

    /// 左の面。検索欄の下に、分類を並べる。
    fn side(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().text_secondary;
        let typed = self.search.read(cx).value().trim().to_owned();
        let word = fold(&typed);
        let ink = cx.theme().text_primary;
        let mut groups = Vec::new();
        for (name, sections) in Section::GROUPS {
            let rows: Vec<_> = sections
                .into_iter()
                .filter(|each| self.finds(*each, &word, cx))
                .map(|each| {
                    ListRow::new(each.name())
                        .selected(each == self.section)
                        .text_color(ink)
                        .gap(px(8.))
                        .on_click(cx.listener(move |settings, _, _, cx| settings.choose(each, cx)))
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
            .child(SearchField::new(&self.search).clear_label("検索をやめる"))
            .children(groups)
            .children(nothing)
            .into_any_element()
    }
}

/// 左の面。
pub(crate) fn side(settings: &Entity<Settings>, cx: &mut App) -> AnyElement {
    settings.update(cx, |settings, cx| settings.side(cx))
}

impl Render for Settings {
    /// 右の面。左の面が閉じているときは、上で分類を選べるようにする。
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (section, compact) = (self.section, is_compact(window));
        let two_columns = self.width >= TWO_COLUMNS;
        let content = match section {
            Section::Account => self.account_page(cx),
            Section::Display => display::page(&self.fields, compact, cx),
            Section::Shortcuts => self.shortcuts_page(two_columns, cx),
            Section::Plugins => self.plugins_page(compact, two_columns, cx),
        };
        let picker = (!self.side_open).then(|| {
            let mut picker = SegmentedControl::new("sections", section);
            for each in Section::ALL {
                picker = picker.option(each, each.name());
            }
            picker.on_change(
                cx.listener(|settings, section: &Section, _, cx| settings.choose(*section, cx)),
            )
        });
        let scroll = &self.scroll;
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
                                    .children(section.note(cx.platform_info().is_mac()).map(
                                        |note| {
                                            div()
                                                .text_size(px(13.))
                                                .text_color(cx.theme().text_secondary)
                                                .child(note)
                                        },
                                    )),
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
    }
}
