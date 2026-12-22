//! 画面の枠。本棚か、開いた作品の執筆画面か、設定を出す。
//!
//! 左の帯とサイドバーは同じ地に置き、本棚と執筆面と設定だけを縁の付いた1枚の面にする。
//! 窓の一番下には細い帯がある。

use std::collections::BTreeSet;

use egpui::{
    ActiveTheme, Icon, IconButton, IconButtonSize, IconName, PanelHeading, PanelNote, ResizeHandle,
    TextInput, TextInputEvent, Theme, TooltipSide,
};
use fuminel_plugin::{
    Access, Contributions, Frame, Manifest, Plan, Plugin, ShowDesk, WorkId, access,
};
use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, FocusHandle, Focusable, FontWeight,
    KeyDownEvent, Pixels, ScrollHandle, SharedString, Stateful, Subscription, Window, canvas, div,
    prelude::*, px, relative,
};

use crate::{
    assets::PANEL_RIGHT,
    desk::{Desk, OpenRight},
    display::Display,
    host,
    library::{self, Library, OpenWork},
    look::theme,
    outline::{self, Grabbed, Outline, Selected},
    settings::{Fields, Recording, Section},
    shortcuts::{Command, Keys, Shortcuts},
    status::{Online, Status},
};

const RAIL_WIDTH: f32 = 40.;
/// 左右のサイドバーの、境目を動かすまでの幅。
const PANEL_WIDTH: f32 = 220.;
const RIGHT_WIDTH: f32 = 260.;
/// 境目を動かして狭くできる幅。
const MIN_SIDE_WIDTH: f32 = 160.;
/// 執筆面がこれより狭くなるなら、右のサイドバーを執筆面の代わりに出す。
const DESK_WIDTH: f32 = 320.;
/// 左上の段と、執筆面のタブの段の高さ。
pub(crate) const TOP_HEIGHT: f32 = 36.;
const STATUS_HEIGHT: f32 = 24.;
/// オンにしているプラグインの id を残す名前。
const ENABLED: &str = "enabled-plugins";
/// これより狭い窓では、サイドバーを執筆面の代わりに出す。
const COMPACT_WIDTH: f32 = 640.;

pub(crate) struct Entry {
    pub plugin: Box<dyn Plugin>,
    pub access: Access,
}

impl Entry {
    /// 作品の執筆画面に差し込むもの。オフなら空。
    fn contribute(&self, work: WorkId, window: &mut Window, cx: &mut App) -> Contributions {
        match self.access {
            Access::Off => Contributions::default(),
            access => self.plugin.activate(work, access, window, cx),
        }
    }
}

/// サイドバーの代わりに出す面。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Panel {
    Trash,
    /// プラグインが帯に足したボタンの面。
    Plugin {
        plugin: &'static str,
        item: &'static str,
    },
}

/// 幅を変えられるサイドバー。
#[derive(Clone, Copy, PartialEq)]
enum Side {
    Left,
    Right,
}

/// 執筆面と並べて出しているサイドバーの幅。並んでいなければ `None`。
#[derive(Clone, Copy)]
struct Widths {
    left: Option<f32>,
    right: Option<f32>,
}

/// 一度開いた作品の執筆面。本棚に戻っても、開いていたタブを残す。
struct Writing {
    work: WorkId,
    outline: Entity<Outline>,
    desk: Entity<Desk>,
    /// プラグインが差し込むもの。`Shell::entries` と同じ順に並べる。
    contributions: Vec<Contributions>,
    _events: [Subscription; 4],
}

pub(crate) struct Shell {
    pub entries: Vec<Entry>,
    /// 知らない id も残す。新しい版で足したプラグインの設定を、古い版で消さないため。
    enabled: BTreeSet<String>,
    pub plan: Plan,
    pub shortcuts: Shortcuts,
    /// 設定でキーの入力を待っている操作。
    pub recording: Option<Recording>,
    /// 利用者が開閉するまでは `None`。広い窓では開き、執筆面を隠す狭い窓では閉じておく。
    sidebar_open: Option<bool>,
    /// サイドバーと同じ場所に出し、閉じるとサイドバーに戻す。
    panel: Option<Panel>,
    right_open: bool,
    /// 利用者が決めた幅。窓が狭ければ、これより狭く出す。
    left_width: f32,
    right_width: f32,
    library: Entity<Library>,
    _library: [Subscription; 2],
    writings: Vec<Writing>,
    /// 開いている作品。`None` なら本棚を出す。
    open: Option<WorkId>,
    /// 開いている設定の分類。`None` でなければ、本棚や執筆画面の代わりに設定を出す。
    settings: Option<Section>,
    pub settings_scroll: ScrollHandle,
    pub settings_search: Entity<TextInput>,
    pub fields: Fields,
    /// プラグインの一覧の絞り込み。`None` なら全部、`Some` ならオンかオフのもの。
    pub plugin_filter: Option<bool>,
    pub plugin_search: Entity<TextInput>,
    _searches: [Subscription; 2],
    focus: FocusHandle,
    _appearance: [Subscription; 2],
    _online: Subscription,
    _focus_lost: Subscription,
}

impl Shell {
    pub fn new(plugins: Vec<Box<dyn Plugin>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_global(Frame::default());
        paint(window, cx);
        let appearance = [
            cx.observe_window_appearance(window, |_, window, cx| paint(window, cx)),
            cx.observe_global_in::<Display>(window, |shell, window, cx| {
                shell.fields.follow(cx);
                paint(window, cx);
            }),
        ];
        // id をコンマで並べて残す。
        let enabled = host::get(cx).load(ENABLED).unwrap_or_default();
        let enabled = enabled
            .split(',')
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .collect();
        let library = cx.new(|cx| Library::new(window, cx));
        let changed = cx.observe(&library, |_, _, cx| cx.notify());
        let opened = cx.subscribe_in(&library, window, |shell, _, work: &OpenWork, window, cx| {
            shell.open_work(work.id, work.write, window, cx);
        });
        let [settings_search, plugin_search] = ["検索", "プラグインを検索"].map(|placeholder| {
            cx.new(|cx| {
                TextInput::new(window, cx)
                    .placeholder(placeholder)
                    .text_size(px(13.))
            })
        });
        let searches = [&settings_search, &plugin_search].map(|search| {
            cx.subscribe(search, |_, search, event, cx| match event {
                TextInputEvent::Change => cx.notify(),
                TextInputEvent::Escape => {
                    search.update(cx, |search, cx| search.clear(cx));
                    cx.notify();
                }
                _ => {}
            })
        });
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut shell = Self {
            entries: plugins
                .into_iter()
                .map(|plugin| Entry {
                    plugin,
                    access: Access::Off,
                })
                .collect(),
            enabled,
            // 契約の確認は、アカウントを作るときにサーバーとつなぐ。
            plan: Plan::Free,
            shortcuts: Shortcuts::load(cx),
            recording: None,
            sidebar_open: None,
            panel: None,
            right_open: false,
            left_width: PANEL_WIDTH,
            right_width: RIGHT_WIDTH,
            library,
            _library: [changed, opened],
            writings: Vec::new(),
            open: None,
            settings: None,
            settings_scroll: ScrollHandle::new(),
            settings_search,
            fields: Fields::new(window, cx),
            plugin_filter: None,
            plugin_search,
            _searches: searches,
            focus,
            _appearance: appearance,
            _online: cx.observe_global::<Online>(|_, cx| cx.notify()),
            // 焦点のある欄が、サイドバーごと閉じるなどして消えても、キーを受けられるようにする。
            _focus_lost: cx
                .on_focus_lost(window, |shell, window, cx| window.focus(&shell.focus, cx)),
        };
        shell.refresh_plugins(window, cx);
        shell
    }

    fn writing(&self) -> Option<&Writing> {
        let open = self.open?;
        self.writings.iter().find(|writing| writing.work == open)
    }

    /// 作品を開く。`write` なら、すぐ書けるようにする。
    fn open_work(&mut self, id: WorkId, write: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(outline) = self.library.read(cx).outline(id) else {
            return;
        };
        if self.writings.iter().all(|writing| writing.work != id) {
            let writing = self.start_writing(id, outline, window, cx);
            self.writings.push(writing);
        }
        self.library
            .update(cx, |library, cx| library.note_opened(id, cx));
        self.open = Some(id);
        self.panel = None;
        self.settings = None;
        self.reveal_desk(window, cx);
        // 右のサイドバーは、作品が替わっても開いたままにする。
        self.set_right_open(self.right_open, cx);
        // 本棚の欄や行は消えるので、焦点を残さない。
        window.focus(&self.focus, cx);
        if write && let Some(writing) = self.writing() {
            writing
                .desk
                .clone()
                .update(cx, |desk, cx| desk.write(window, cx));
        }
    }

    fn start_writing(
        &self,
        work: WorkId,
        outline: Entity<Outline>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Writing {
        let selected = cx.subscribe_in(&outline, window, |shell, _, _: &Selected, window, cx| {
            shell.reveal_desk(window, cx);
        });
        let grabbed = cx.subscribe_in(
            &outline,
            window,
            |shell, _, grabbed: &Grabbed, window, cx| {
                // 長押しした話を置けるように、隠れている執筆面を出す。
                if grabbed.moved {
                    shell.reveal_desk(window, cx);
                }
            },
        );
        let changed = cx.observe(&outline, |_, _, cx| cx.notify());
        let desk = cx.new(|cx| Desk::new(outline.clone(), window, cx));
        let open_right = cx.subscribe(&desk, |shell, _, _: &OpenRight, cx| {
            shell.set_right_open(true, cx);
        });
        Writing {
            work,
            outline,
            desk,
            contributions: self
                .entries
                .iter()
                .map(|entry| entry.contribute(work, window, cx))
                .collect(),
            _events: [selected, grabbed, changed, open_right],
        }
    }

    /// 本棚に戻る。もう本棚なら、サイドバーを出す。
    fn show_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.settings.take().is_some();
        if self.open.take().is_none() && !settings {
            return self.show_sidebar(cx);
        }
        window.focus(&self.focus, cx);
        self.panel = None;
        if is_compact(window) {
            self.sidebar_open = Some(false);
        }
        cx.notify();
    }

    /// 設定を開く。もう開いていれば閉じて、元の画面に戻る。
    fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.recording = None;
        if self.settings.take().is_none() {
            self.settings = Some(Section::Account);
            self.settings_scroll = ScrollHandle::new();
            self.plugin_filter = None;
            for search in [&self.settings_search, &self.plugin_search] {
                search.update(cx, |search, cx| search.clear(cx));
            }
        }
        self.panel = None;
        if is_compact(window) {
            self.sidebar_open = Some(false);
        }
        // 隠れる画面の欄に、焦点を残さない。
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// 設定の分類を選ぶ。狭い窓では左の面を閉じて、中身を見せる。
    pub fn show_settings(&mut self, section: Section, window: &Window, cx: &mut Context<Self>) {
        self.settings = Some(section);
        self.recording = None;
        self.settings_scroll = ScrollHandle::new();
        if is_compact(window) {
            self.sidebar_open = Some(false);
        }
        cx.notify();
    }

    /// キーの入力を待っていればそのキーを割り当て、そうでなければ、割り当てた操作をする。
    fn press(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = Keys::pressed(&event.keystroke, cx);
        if self.settings == Some(Section::Shortcuts) && self.recording.is_some() {
            cx.stop_propagation();
            return self.record(keys, cx);
        }
        if let Some(command) = self.shortcuts.find(&keys) {
            cx.stop_propagation();
            if !event.is_held {
                self.run(command, window, cx);
            }
        }
    }

    pub fn focus_frame(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        // 開いているメニューを、ほかの画面に移っても残さない。
        self.library
            .update(cx, |library, cx| library.close_menu(cx));
        if let Some(writing) = self.writing() {
            let (outline, desk) = (writing.outline.clone(), writing.desk.clone());
            outline.update(cx, |outline, cx| outline.close_menu(cx));
            desk.update(cx, |desk, cx| desk.let_go(cx));
        }
        match command {
            Command::Library => return self.show_library(window, cx),
            Command::Settings => return self.toggle_settings(window, cx),
            Command::LeftSide => return self.toggle_side(is_compact(window), cx),
            Command::Search => {
                let settings = self.settings;
                self.show_sidebar(cx);
                self.settings = settings;
                return match (settings, self.writing()) {
                    (Some(_), _) => {
                        window.focus(&self.settings_search.focus_handle(cx), cx);
                    }
                    (None, Some(writing)) => {
                        let outline = writing.outline.clone();
                        outline.update(cx, |outline, cx| outline.focus_search(window, cx));
                    }
                    (None, None) => {
                        // 本棚の検索欄は、右の面にある。
                        if is_compact(window) {
                            self.sidebar_open = Some(false);
                        }
                        self.library
                            .update(cx, |library, cx| library.focus_search(window, cx));
                    }
                };
            }
            _ => {}
        }
        if !self.writing_shown() {
            return;
        }
        let Some(writing) = self.writing() else {
            return;
        };
        let (outline, desk) = (writing.outline.clone(), writing.desk.clone());
        match command {
            Command::RightSide => return self.set_right_open(!self.right_open, cx),
            Command::AddChapter => {
                self.show_sidebar(cx);
                outline.update(cx, |outline, cx| outline.add_chapter(cx));
                return;
            }
            Command::AddEpisode => outline.update(cx, |outline, cx| outline.add_here(cx)),
            Command::NextEpisode => desk.update(cx, |desk, cx| desk.step(true, window, cx)),
            Command::PreviousEpisode => desk.update(cx, |desk, cx| desk.step(false, window, cx)),
            Command::CloseTab => desk.update(cx, |desk, cx| desk.close_shown(window, cx)),
            Command::Split => desk.update(cx, |desk, cx| desk.split_shown(window, cx)),
            Command::Turn => desk.update(cx, |desk, cx| desk.turn_shown(window, cx)),
            _ => {}
        }
        self.reveal_desk(window, cx);
    }

    /// 執筆画面を出しているか。
    fn writing_shown(&self) -> bool {
        self.open.is_some() && self.settings.is_none()
    }

    /// 右のサイドバーは、執筆画面にだけ出す。
    fn right_shown(&self) -> bool {
        self.right_open && self.writing_shown()
    }

    /// 許されることが変わったプラグインだけ、差し込むものを作り直す。
    fn refresh_plugins(&mut self, window: &mut Window, cx: &mut App) {
        for (index, entry) in self.entries.iter_mut().enumerate() {
            let manifest = entry.plugin.manifest();
            let next = access(self.enabled.contains(manifest.id), manifest.tier, self.plan);
            if next != entry.access {
                entry.access = next;
                for writing in &mut self.writings {
                    writing.contributions[index] = entry.contribute(writing.work, window, cx);
                }
            }
        }
    }

    /// 開いている作品に、プラグインが差し込むもの。
    fn contributed(&self) -> impl Iterator<Item = (&'static Manifest, &Contributions)> {
        let contributions = self
            .writing()
            .into_iter()
            .flat_map(|writing| &writing.contributions);
        self.entries
            .iter()
            .map(|entry| entry.plugin.manifest())
            .zip(contributions)
    }

    pub fn set_enabled(
        &mut self,
        id: &'static str,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if on {
            self.enabled.insert(id.to_owned());
        } else {
            self.enabled.remove(id);
        }
        let ids: Vec<_> = self.enabled.iter().map(String::as_str).collect();
        host::get(cx).save(ENABLED, &ids.join(","));
        self.refresh_plugins(window, cx);
        cx.notify();
    }

    pub fn toggle_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        self.panel = (self.panel != Some(panel)).then_some(panel);
        self.settings = None;
        cx.notify();
    }

    fn status(&self, cx: &App) -> Status {
        let online = cx.try_global::<Online>().is_none_or(|online| online.0);
        if !online {
            Status::Offline
        } else if self.library.read(cx).saved(cx) {
            Status::Saved
        } else {
            Status::Unsaved
        }
    }

    fn sidebar_open(&self, compact: bool) -> bool {
        self.sidebar_open.unwrap_or(!compact)
    }

    /// 左上のボタン。ゴミ箱なども含めて、帯の右隣を閉じる。閉じていればサイドバーを開く。
    fn toggle_side(&mut self, compact: bool, cx: &mut Context<Self>) {
        self.sidebar_open = Some(!(self.panel.is_some() || self.sidebar_open(compact)));
        self.panel = None;
        cx.notify();
    }

    fn show_sidebar(&mut self, cx: &mut Context<Self>) {
        self.settings = None;
        self.sidebar_open = Some(true);
        self.panel = None;
        cx.notify();
    }

    fn set_right_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.right_open = open;
        if let Some(writing) = self.writing() {
            writing
                .desk
                .clone()
                .update(cx, |desk, cx| desk.set_right_open(open, cx));
        }
        cx.notify();
    }

    /// 右のサイドバーを、執筆面と並べる幅が無いか。
    fn right_covers(&self, window: &Window) -> bool {
        let compact = is_compact(window);
        let left = if self.panel.is_some() || self.sidebar_open(compact) {
            self.left_width.min(PANEL_WIDTH)
        } else {
            0.
        };
        let right = self.right_width.min(RIGHT_WIDTH);
        window.viewport_size().width < px(RAIL_WIDTH + left + DESK_WIDTH + right)
    }

    /// 執筆面の幅を残して、左右のサイドバーの幅を決める。
    fn widths(&self, window: &Window) -> Widths {
        let compact = is_compact(window);
        let room = f32::from(window.viewport_size().width) - RAIL_WIDTH - DESK_WIDTH;
        let open = !compact && (self.panel.is_some() || self.sidebar_open(compact));
        let beside = self.right_shown() && !self.right_covers(window);
        let right = beside.then(|| {
            let left = if open {
                self.left_width.min(PANEL_WIDTH)
            } else {
                0.
            };
            self.right_width.min(room - left)
        });
        Widths {
            left: open.then(|| self.left_width.min(room - right.unwrap_or(0.))),
            right,
        }
    }

    /// 境目を `x` に動かす。反対側のサイドバーと執筆面の幅は残す。
    fn resize_to(&mut self, side: Side, x: Pixels, window: &Window, cx: &mut Context<Self>) {
        let widths = self.widths(window);
        let viewport = f32::from(window.viewport_size().width);
        let room = viewport - RAIL_WIDTH - DESK_WIDTH;
        let x = f32::from(x);
        match side {
            Side::Left => {
                let most = room - widths.right.unwrap_or(0.);
                self.left_width = (x - RAIL_WIDTH).min(most).max(MIN_SIDE_WIDTH);
            }
            Side::Right => {
                let most = room - widths.left.unwrap_or(0.);
                self.right_width = (viewport - x).min(most).max(MIN_SIDE_WIDTH);
            }
        }
        cx.notify();
    }

    /// サイドバーと執筆面の境目。
    fn handles(&self, widths: Widths, cx: &mut Context<Self>) -> Vec<ResizeHandle> {
        let left = widths.left.map(|width| {
            let handle = ResizeHandle::from_left("left-grip", px(RAIL_WIDTH + width));
            (handle, Side::Left)
        });
        let right = widths.right.map(|width| {
            let handle = ResizeHandle::from_right("right-grip", px(width));
            (handle, Side::Right)
        });
        [left, right]
            .into_iter()
            .flatten()
            .map(|(handle, side)| {
                handle.on_drag(cx.listener(move |shell, x: &Pixels, window, cx| {
                    shell.resize_to(side, *x, window, cx)
                }))
            })
            .collect()
    }

    /// サイドバーが執筆面を隠していれば、閉じる。
    fn reveal_desk(&mut self, window: &Window, cx: &mut Context<Self>) {
        if is_compact(window) {
            self.sidebar_open = Some(false);
            self.panel = None;
        }
        if self.right_covers(window) {
            self.set_right_open(false, cx);
        }
        cx.notify();
    }

    fn top_left(&self, compact: bool, open: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = cx.entity();
        let title = match self.open {
            _ if self.settings.is_some() => "設定".into(),
            Some(work) => self.library.read(cx).name(work),
            None => "Fuminel".into(),
        };
        div()
            .flex_none()
            .h(px(TOP_HEIGHT))
            // gpui はマウスが動くまで、窓の左上の角にあるとみなす。ボタンを角に触れさせない。
            .pl(px(1.))
            .flex()
            .items_center()
            .child(
                rail_button(
                    "side",
                    IconName::PanelLeft,
                    if open {
                        "サイドバーを閉じる"
                    } else {
                        "サイドバーを開く"
                    },
                )
                .on_click(move |_, _, cx| {
                    shell.update(cx, |shell, cx| shell.toggle_side(compact, cx))
                }),
            )
            .when(open, |top| {
                top.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pl(px(17.))
                        .pr(px(8.))
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                )
            })
    }

    fn rail(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let shell = cx.entity();
        let writing = self.open.is_some();
        let items = self.contributed().flat_map(|(manifest, contributions)| {
            let plugin = manifest.id;
            let shell = shell.clone();
            contributions.rail.iter().map(move |item| {
                let shell = shell.clone();
                let panel = Panel::Plugin {
                    plugin,
                    item: item.id,
                };
                let id = SharedString::from(format!("{plugin}/{}", item.id));
                rail_button(id, item.icon, item.label.clone())
                    .selected(self.panel == Some(panel))
                    .on_click(move |_, _, cx| {
                        shell.update(cx, |shell, cx| shell.toggle_panel(panel, cx))
                    })
            })
        });
        let library = shell.clone();
        let sidebar = shell.clone();
        let trash = shell.clone();
        let settings = shell.clone();
        div()
            .flex_none()
            .w(px(RAIL_WIDTH))
            .h_full()
            .pt(px(4.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .when(writing, |rail| {
                rail.child(
                    rail_button("writing", IconName::BookOpen, "執筆")
                        .selected(
                            self.writing_shown()
                                && self.sidebar_open(compact)
                                && self.panel.is_none(),
                        )
                        .on_click(move |_, _, cx| {
                            sidebar.update(cx, |shell, cx| shell.show_sidebar(cx))
                        }),
                )
            })
            .children(items)
            .child(
                canvas(
                    |bounds, _, cx| {
                        cx.global_mut::<Frame>().left_edge = bounds.top()..bounds.bottom();
                    },
                    |_, _, _, _| (),
                )
                .flex_1(),
            )
            // 上は作品の中の切り替え、下は作品の外のもの。
            .child(
                rail_button("library", IconName::Library, "本棚")
                    .selected(!writing && self.panel.is_none() && self.settings.is_none())
                    .on_click(move |_, window, cx| {
                        library.update(cx, |shell, cx| shell.show_library(window, cx))
                    }),
            )
            .child(
                rail_button("trash", IconName::Trash2, "ゴミ箱")
                    .selected(self.panel == Some(Panel::Trash))
                    .on_click(move |_, _, cx| {
                        trash.update(cx, |shell, cx| shell.toggle_panel(Panel::Trash, cx))
                    }),
            )
            .child(
                rail_button("settings", IconName::Settings, "設定")
                    .selected(self.settings.is_some())
                    .on_click(move |_, window, cx| {
                        settings.update(cx, |shell, cx| shell.toggle_settings(window, cx))
                    }),
            )
    }

    /// ゴミ箱。本棚では作品を、執筆画面では章と話のあとにプラグインの中身を並べる。
    fn trash(&self, cx: &App) -> impl IntoElement + use<> {
        let lists = match self.writing() {
            None => vec![("作品", library::trash(&self.library, cx).into_any_element())],
            Some(writing) => {
                let outline = outline::trash(&writing.outline, cx).into_any_element();
                let plugins = self.contributed().filter_map(|(manifest, contributions)| {
                    let list = contributions.trash.clone()?;
                    Some((manifest.name, list.into_any_element()))
                });
                std::iter::once(("章と話", outline))
                    .chain(plugins)
                    .collect()
            }
        };
        let sections = lists.into_iter().map(|(name, list)| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(PanelHeading::new(name))
                .child(list)
        });
        side_panel("trash-panel")
            .px(px(8.))
            .pt(px(4.))
            .pb(px(16.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(sections)
    }

    fn plugin_panel(&self, plugin: &str, item: &str) -> Option<AnyElement> {
        let (_, contributions) = self
            .contributed()
            .find(|(manifest, _)| manifest.id == plugin)?;
        let item = contributions.rail.iter().find(|i| i.id == item)?;
        Some(
            side_panel("plugin-panel")
                .px(px(8.))
                .pt(px(6.))
                .pb(px(8.))
                .child(item.panel.clone())
                .into_any_element(),
        )
    }

    /// 右のサイドバー。中身はまだ無い。
    fn right(
        &self,
        compact: bool,
        width: Option<f32>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let shell = cx.entity();
        div()
            .h_full()
            .flex()
            .flex_col()
            .map(|right| match width {
                Some(width) => right.flex_none().w(px(width)),
                None => right.flex_1().min_w_0(),
            })
            .child(
                div()
                    .flex_none()
                    .h(px(TOP_HEIGHT))
                    // 執筆面にある開くボタンと、同じ場所に置く。
                    .pr(px(if compact { 6. } else { 13. }))
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(
                        IconButton::new(
                            "close-right",
                            Icon::path(PANEL_RIGHT),
                            "右のサイドバーを閉じる",
                        )
                        .tooltip_side(TooltipSide::Left)
                        .on_click(move |_, _, cx| {
                            shell.update(cx, |shell, cx| shell.set_right_open(false, cx))
                        }),
                    ),
            )
            .child(
                div()
                    .px(px(8.))
                    .pt(px(12.))
                    .child(PanelNote::new("まだ何もありません。")),
            )
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let compact = is_compact(window);
        let side = match self.panel {
            Some(Panel::Trash) => Some(self.trash(cx).into_any_element()),
            Some(Panel::Plugin { plugin, item }) => self.plugin_panel(plugin, item),
            None => self
                .sidebar_open(compact)
                .then(|| match (self.settings, self.writing()) {
                    (Some(section), _) => self.settings_side(section, cx).into_any_element(),
                    (None, Some(writing)) => writing.outline.clone().into_any_element(),
                    (None, None) => library::side(&self.library, cx).into_any_element(),
                }),
        };
        let open = side.is_some();
        let covered = compact && open;
        let right_shown = self.right_shown();
        let right_covers = right_shown && self.right_covers(window);
        let widths = self.widths(window);
        let left_width = px(RAIL_WIDTH + widths.left.unwrap_or(0.));
        let status = px(if compact { 0. } else { STATUS_HEIGHT });
        let frame = cx.global_mut::<Frame>();
        frame.rail_width = px(RAIL_WIDTH);
        frame.right_edge = px(TOP_HEIGHT)..window.viewport_size().height - status;
        let left = div()
            .h_full()
            .flex()
            .flex_col()
            .map(|left| {
                if covered {
                    left.flex_1().min_w_0()
                } else {
                    left.flex_none().w(left_width)
                }
            })
            .child(self.top_left(compact, open, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.rail(compact, cx))
                    .children(side.map(|side| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(1.))
                                    .mt(px(8.))
                                    .mb(px(8.))
                                    .bg(theme.border),
                            )
                            .child(side)
                    })),
            );
        let writing = self.writing_shown();
        let overlays: Vec<_> = self
            .contributed()
            .filter(|_| writing)
            .filter_map(|(_, contributions)| contributions.overlay.clone())
            .map(|overlay| div().absolute().inset_0().child(overlay))
            .collect();
        let width = f32::from(window.viewport_size().width - left_width);
        let page = match (self.settings, self.writing()) {
            (Some(section), _) => self.settings_page(section, open, compact, width, window, cx),
            (None, Some(writing)) => writing.desk.clone().into_any_element(),
            (None, None) => {
                self.library.update(cx, |library, _| library.width = width);
                self.library.clone().into_any_element()
            }
        };
        let work = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .when(!right_covers, |work| work.child(page))
            .when(right_shown, |work| {
                work.child(self.right(compact, widths.right, cx))
            });
        let root = div()
            .capture_key_down(cx.listener(Self::press))
            .on_action(cx.listener(|shell, _: &ShowDesk, window, cx| shell.reveal_desk(window, cx)))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.surface_raised)
            .text_color(theme.text_primary)
            .font_family(theme.font_sans.clone())
            .text_size(px(14.))
            .line_height(relative(1.5))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(left)
                    .when(!covered, |body| body.child(work))
                    .children(self.handles(widths, cx)),
            )
            // 字数は、作るときにここへ出す。
            .when(!compact, |root| {
                root.child(
                    div()
                        .flex_none()
                        .h(px(STATUS_HEIGHT))
                        .px(px(6.))
                        .flex()
                        .items_center()
                        .child(self.status(cx).badge(cx)),
                )
            })
            // 狭い窓で目次が執筆面を隠している間は、出さない。
            .when(!covered, |root| root.children(overlays));
        egpui::focus::root(root, &self.focus, cx)
    }
}

/// 端末と設定に合わせて、明暗を決める。
fn paint(window: &Window, cx: &mut App) {
    let appearance = Display::get(cx).appearance(window.appearance());
    cx.set_global(theme(appearance));
    cx.refresh_windows();
}

/// 左の帯と、その上に置くボタン。
fn rail_button(
    id: impl Into<ElementId>,
    icon: IconName,
    label: impl Into<SharedString>,
) -> IconButton {
    IconButton::new(id, Icon::new(icon), label)
        .size(IconButtonSize::Lg)
        .tooltip_side(TooltipSide::Right)
}

pub(crate) fn is_compact(window: &Window) -> bool {
    window.viewport_size().width < px(COMPACT_WIDTH)
}

/// 本棚や設定を載せる、縁の付いた面。
pub(crate) fn page_frame(compact: bool, theme: &Theme) -> Div {
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .border_l_1()
        .border_color(theme.border)
        .rounded(px(if compact { 0. } else { 8. }))
        .bg(theme.bg)
        .when(!compact, |page| {
            page.mt(px(6.))
                .mr(px(6.))
                .border_t_1()
                .border_r_1()
                .border_b_1()
        })
}

/// 帯の右隣に出す面。
pub(crate) fn side_panel(id: &'static str) -> Stateful<Div> {
    div().id(id).flex_1().min_w_0().h_full().overflow_y_scroll()
}
