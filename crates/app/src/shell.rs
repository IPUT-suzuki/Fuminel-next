//! 画面の枠。本棚か、開いた作品の執筆画面か、設定を出す。
//!
//! 左の帯とサイドバーは同じ地に置き、本棚と執筆面と設定だけを縁の付いた1枚の面にする。
//! 窓の一番下には細い帯がある。

use std::{collections::HashMap, rc::Rc, time::Duration};

use egpui::{
    ActiveTheme, Button, ButtonSize, ButtonVariant, Icon, IconButton, IconButtonSize, IconName,
    PanelNote, ResizeHandle, TextInput, TextInputEvent, TooltipSide,
    form::{Checkbox, Input},
    motion::{self, Tween},
};
use fuminel_core::Id;
use fuminel_plugin::{Access, Contributions, Frame, Manifest, Plugin, ShowDesk, WorkId};
use gpui::{
    AnyElement, App, Context, ElementId, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    KeyDownEvent, Pixels, SharedString, Subscription, Task, Window, canvas, deferred, div,
    prelude::*, px, relative,
};

use crate::{
    assets::{HISTORY, NOTEBOOK, PANEL_RIGHT},
    cloud::{self, LogInAgain},
    desk::{Desk, OpenRight, Tabs},
    display::{self, Display, Face},
    frame::{RAIL_WIDTH, STATUS_HEIGHT, TOP_HEIGHT, WIDE_RAIL_WIDTH, is_compact, kept, side_panel},
    library::{self, AskDelete, Erased, Gone, Inside, Library, OpenWork},
    logo,
    materials::Materials,
    notices::{self, Beside, Forget, Notices, SeeVersions},
    outline::{self, Grabbed, Outline, Selected},
    plugins::{Entry, Plugins},
    rare,
    recovery::{actions, note},
    settings::{self, Chosen, Settings},
    shortcuts::{Command, Keys, Shortcuts},
    status::{Online, Status},
    versions::{self, AskForget, AskRestore, Reading, Versions},
};

/// 左右のサイドバーの、境目を動かすまでの幅。
const PANEL_WIDTH: f32 = 220.;
const RIGHT_WIDTH: f32 = 260.;
/// 境目を動かして狭くできる幅。
const MIN_SIDE_WIDTH: f32 = 160.;
/// 執筆面がこれより狭くなるなら、右のサイドバーを執筆面の代わりに出す。
const DESK_WIDTH: f32 = 320.;
/// 閉じた作品を、手放せるか確かめるまでの間。
const LINGER: Duration = Duration::from_secs(5);
/// カーソルが乗ってから、左の帯を広げるまでの間。通り過ぎるだけでは広げない。
const REST: Duration = Duration::from_millis(200);

/// サイドバーの代わりに出す面。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Panel {
    Notices,
    Materials,
    Versions,
    /// プラグインが帯に足したボタンの面。
    Plugin {
        plugin: &'static str,
        item: &'static str,
    },
}

/// 消してよいか、確かめているもの。
enum Deleting {
    /// 作品。うっかり消さないように、名前を入力してもらう。
    Work {
        id: WorkId,
        name: Entity<TextInput>,
        /// 数え終わるまでは `None`。
        inside: Option<Inside>,
        _events: Subscription,
        _looking: Task<()>,
    },
    /// 章か話か資料。`quiet` なら、次からは確かめない。
    Item {
        outline: Entity<Outline>,
        id: Id,
        quiet: bool,
    },
    Version(Entity<Outline>, Id),
    /// 消えるのは、いまの中身。作品か、その中の1つをバージョンに戻す。
    Current(Entity<Versions>, Id, Option<Id>),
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

/// 開いた作品の執筆面。ほかの作品を開いたら、残し終えて同期も終えてから手放す。
struct Writing {
    work: WorkId,
    outline: Entity<Outline>,
    materials: Entity<Materials>,
    versions: Entity<Versions>,
    desk: Entity<Desk>,
    /// プラグインが差し込むものと、作ったときに許されていたこと。`Plugins::entries` と同じ順に並べる。
    contributions: Vec<(Access, Contributions)>,
    _events: [Subscription; 9],
}

pub(crate) struct Shell {
    plugins: Entity<Plugins>,
    _plugins: Subscription,
    /// 利用者が開閉するまでは `None`。広い窓では開き、執筆面を隠す狭い窓では閉じておく。
    sidebar_open: Option<bool>,
    /// サイドバーと同じ場所に出し、閉じるとサイドバーに戻す。
    panel: Option<Panel>,
    deleting: Option<Deleting>,
    right_open: bool,
    /// 左の帯を広げて、ボタンの名前を出している。
    rail_wide: bool,
    /// カーソルが帯に乗ったままかを待っている。
    resting: Option<Task<()>>,
    /// 利用者が決めた幅。窓が狭ければ、これより狭く出す。
    left_width: f32,
    right_width: f32,
    library: Entity<Library>,
    _library: [Subscription; 5],
    writings: Vec<Writing>,
    /// 手放した作品で開いていたタブ。
    tabs: HashMap<WorkId, Tabs>,
    /// 閉じた作品を手放すのを待っている。
    releasing: Option<Task<()>>,
    /// 開いている作品。`None` なら本棚を出す。
    open: Option<WorkId>,
    /// 最後に開いた作品。本棚に戻っても、すぐ続きを書けるように手放さない。
    last: Option<WorkId>,
    settings: Entity<Settings>,
    _settings: [Subscription; 2],
    /// 本棚や執筆画面の代わりに、設定を出す。
    settings_open: bool,
    focus: FocusHandle,
    _online: Subscription,
    _cloud: Option<Subscription>,
    notices: Entity<Notices>,
    _notices: [Subscription; 3],
    _log_in: [Subscription; 2],
    _focus_lost: Subscription,
}

impl EventEmitter<LogInAgain> for Shell {}

impl Shell {
    pub fn new(plugins: Vec<Rc<dyn Plugin>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_global(Frame::default());
        let plugins = cx.new(|cx| Plugins::new(plugins, cx));
        let switched = cx.observe_in(&plugins, window, |shell, _, window, cx| {
            shell.refresh_plugins(window, cx);
            // オフになったプラグインの面は、もう無い。
            if let Some(Panel::Plugin { plugin, item }) = shell.panel
                && shell.plugin_panel(plugin, item, cx).is_none()
            {
                shell.panel = None;
            }
            cx.notify();
        });
        let library = cx.new(|cx| Library::new(window, cx));
        let changed = cx.observe(&library, |_, _, cx| cx.notify());
        let opened = cx.subscribe_in(&library, window, |shell, _, work: &OpenWork, window, cx| {
            shell.open_work(work.id, work.write, window, cx);
        });
        let erased = cx.subscribe_in(&library, window, |shell, _, work: &Erased, window, cx| {
            shell.writings.retain(|writing| writing.work != work.0);
            shell.tabs.remove(&work.0);
            // 設定を開いていれば、そのままにする。
            if shell.open.take_if(|open| *open == work.0).is_some() && !shell.settings_open {
                shell.panel = None;
                window.focus(&shell.focus, cx);
            }
            cx.notify();
        });
        let ask_delete = cx.subscribe_in(
            &library,
            window,
            |shell, _, work: &AskDelete, window, cx| {
                shell.ask_delete(work.0, window, cx);
            },
        );
        let gone = cx.subscribe(&library, |shell, _, gone: &Gone, cx| {
            let gone = gone.clone();
            shell
                .notices
                .update(cx, |notices, cx| notices.tell_gone(gone, cx));
        });
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let settings = cx.new(|cx| Settings::new(plugins.clone(), focus.clone(), window, cx));
        let settings_events = [
            cx.observe(&settings, |_, _, cx| cx.notify()),
            // 狭い窓では左の面を閉じて、選んだ分類の中身を見せる。
            cx.subscribe_in(&settings, window, |shell, _, _: &Chosen, window, cx| {
                if is_compact(window) {
                    shell.sidebar_open = Some(false);
                }
                cx.notify();
            }),
        ];
        let notices = cx.new(|cx| Notices::new(plugins.clone(), cx));
        let noticed = [
            cx.subscribe(&notices, |_, _, _: &notices::Changed, cx| cx.notify()),
            cx.subscribe_in(&notices, window, |shell, _, _: &SeeVersions, window, cx| {
                // 本棚や設定からでも、その作品に戻って見せる。
                if let (false, Some(id)) = (shell.writing_shown(), shell.last) {
                    shell.open_work(id, false, window, cx);
                }
                shell.panel = Some(Panel::Versions);
                cx.notify();
            }),
            cx.subscribe(&notices, |shell, _, Forget(id), cx| {
                let library = &shell.library;
                library.update(cx, |library, cx| library.forget(*id, cx));
            }),
        ];
        let log_in = [
            cx.subscribe(&notices, |_, _, _: &LogInAgain, cx| cx.emit(LogInAgain)),
            cx.subscribe(&settings, |_, _, _: &LogInAgain, cx| cx.emit(LogInAgain)),
        ];
        Self {
            plugins,
            _plugins: switched,
            sidebar_open: None,
            panel: None,
            deleting: None,
            right_open: false,
            rail_wide: false,
            resting: None,
            left_width: PANEL_WIDTH,
            right_width: RIGHT_WIDTH,
            library,
            _library: [changed, opened, erased, ask_delete, gone],
            writings: Vec::new(),
            tabs: HashMap::new(),
            releasing: None,
            open: None,
            last: None,
            settings,
            _settings: settings_events,
            settings_open: false,
            focus,
            _cloud: cloud::get(cx).map(|cloud| cx.observe(&cloud, |_, _, cx| cx.notify())),
            notices,
            _notices: noticed,
            _log_in: log_in,
            _online: cx.observe_global::<Online>(|_, cx| cx.notify()),
            // 焦点のある欄が、サイドバーごと閉じるなどして消えても、キーを受けられるようにする。
            _focus_lost: cx.on_focus_lost(window, |shell, window, cx| {
                // 窓の中の欄だけが消えたのなら、その窓に残す。
                let near = window.focus_lost_restore_target(cx);
                window.focus(near.as_ref().unwrap_or(&shell.focus), cx);
                // 閉じた窓は、開いたボタンに焦点を返す。そのボタンも消えていれば、ここで受け取る。
                cx.on_next_frame(window, |shell, window, cx| {
                    if !shell.focus.contains_focused(window, cx) {
                        window.focus(&shell.focus, cx);
                    }
                });
            }),
        }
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
            if let Some(tabs) = self.tabs.remove(&id) {
                let desk = writing.desk.clone();
                desk.update(cx, |desk, cx| desk.restore(&tabs, window, cx));
            }
            self.writings.push(writing);
        }
        self.library
            .update(cx, |library, cx| library.note_opened(id, cx));
        self.open = Some(id);
        self.last = Some(id);
        self.panel = None;
        self.settings_open = false;
        self.reveal_desk(window, cx);
        self.release_later(window, cx);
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
        let materials = cx.new(|cx| Materials::new(outline.clone(), window, cx));
        let versions = cx.new(|cx| Versions::new(outline.clone(), cx));
        let [seen, reading, ask_delete, ask_forget, ask_restore] = [
            cx.observe(&versions, |_, _, cx| cx.notify()),
            cx.subscribe_in(&versions, window, |shell, _, _: &Reading, window, cx| {
                // 狭い窓では一覧を閉じて、読む面を見せる。
                if is_compact(window) {
                    shell.sidebar_open = Some(false);
                    shell.panel = None;
                }
                cx.notify();
            }),
            cx.subscribe(&outline, |shell, outline, ask: &outline::AskDelete, cx| {
                shell.deleting = Some(Deleting::Item {
                    outline,
                    id: ask.0,
                    quiet: false,
                });
                cx.notify();
            }),
            cx.subscribe(&versions, {
                let outline = outline.clone();
                move |shell, _, ask: &AskForget, cx| {
                    shell.deleting = Some(Deleting::Version(outline.clone(), ask.0));
                    cx.notify();
                }
            }),
            cx.subscribe(&versions, |shell, versions, ask: &AskRestore, cx| {
                shell.deleting = Some(Deleting::Current(versions, ask.0, ask.1));
                cx.notify();
            }),
        ];
        let desk = cx.new(|cx| Desk::new(outline.clone(), window, cx));
        let open_right = cx.subscribe(&desk, |shell, _, _: &OpenRight, cx| {
            shell.set_right_open(true, cx);
        });
        let document = outline.read(cx).document().clone();
        let entries = self.plugins.read(cx).entries().to_vec();
        Writing {
            work,
            outline,
            materials,
            versions,
            desk,
            contributions: entries
                .iter()
                .map(|entry| (entry.access, entry.contribute(&document, window, cx)))
                .collect(),
            _events: [
                selected,
                grabbed,
                changed,
                open_right,
                seen,
                reading,
                ask_delete,
                ask_forget,
                ask_restore,
            ],
        }
    }

    /// 本棚に戻る。もう本棚なら、サイドバーを出す。
    fn show_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = std::mem::take(&mut self.settings_open);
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

    /// 閉じた作品を、しばらくしてから手放す。まだ手放せなければ、手放せるまで待つ。
    fn release_later(&self, window: &mut Window, cx: &mut Context<Self>) {
        // 変換の途中の文や、書きかけの名前は、次に描いて欄から焦点が外れたときに、文書に入る。
        cx.on_next_frame(window, |shell, _, cx| {
            shell.releasing = Some(cx.spawn(async move |shell, cx| {
                loop {
                    cx.background_executor().timer(LINGER).await;
                    let left = shell.update(cx, |shell, cx| shell.release(cx));
                    if !left.unwrap_or(false) {
                        return;
                    }
                }
            }));
        });
    }

    /// 閉じた作品のうち、残し終えて同期も終えたものを手放す。まだのものがあれば `true`。
    fn release(&mut self, cx: &mut Context<Self>) -> bool {
        let done = |writing: &mut Writing| {
            let document = writing.outline.read(cx).document();
            Some(writing.work) != self.last && document.read(cx).is_done(cx)
        };
        for writing in self.writings.extract_if(.., done).collect::<Vec<_>>() {
            let tabs = writing.desk.read(cx).kept_tabs(cx);
            self.tabs.insert(writing.work, tabs);
            self.library
                .update(cx, |library, cx| library.let_go(writing.work, cx));
        }
        self.writings.iter().any(|w| Some(w.work) != self.last)
    }

    /// 設定を開く。もう開いていれば閉じて、元の画面に戻る。
    fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_open ^= true;
        self.settings.update(cx, |settings, cx| settings.reset(cx));
        self.panel = None;
        if is_compact(window) {
            self.sidebar_open = Some(false);
        }
        // 隠れる画面の欄に、焦点を残さない。
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// キーの入力を待っていればそのキーを割り当て、そうでなければ、割り当てた操作をする。
    fn press(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = Keys::pressed(&event.keystroke, cx);
        let asking = self.is_asking(cx);
        if !asking && self.settings_open && self.settings.read(cx).is_recording() {
            cx.stop_propagation();
            return self
                .settings
                .update(cx, |settings, cx| settings.record(keys, cx));
        }
        let writing = self.writing().filter(|_| self.writing_shown());
        let paper = writing.and_then(|writing| writing.desk.read(cx).paper(cx));
        let bold = event.keystroke.key == "b"
            && event.keystroke.modifiers.secondary(cx)
            && event.keystroke.modifiers.number_of_modifiers() == 1;
        if bold && paper.is_some_and(|paper| paper.is_selecting(window, cx)) {
            return;
        }
        if let Some(command) = Shortcuts::get(cx).find(&keys) {
            cx.stop_propagation();
            if !event.is_held && !asking {
                self.run(command, window, cx);
            }
        }
    }

    /// 確かめる窓が開いている。
    fn is_asking(&self, cx: &App) -> bool {
        let settings = self.settings_open && self.settings.read(cx).is_asking();
        let writing = self.writing().filter(|_| self.writing_shown());
        let paper = writing.and_then(|writing| writing.desk.read(cx).paper(cx));
        let linking = paper.is_some_and(|paper| paper.is_asking());
        settings || linking || self.deleting.is_some() || self.notices.read(cx).is_asking(cx)
    }

    fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        // 開いているメニューを、ほかの画面に移っても残さない。
        self.library
            .update(cx, |library, cx| library.close_menu(cx));
        if let Some(writing) = self.writing() {
            let (outline, desk) = (writing.outline.clone(), writing.desk.clone());
            let (materials, versions) = (writing.materials.clone(), writing.versions.clone());
            versions.update(cx, |versions, cx| versions.close_menu(cx));
            outline.update(cx, |outline, cx| outline.close_menu(cx));
            materials.update(cx, |materials, cx| materials.close_menu(cx));
            desk.update(cx, |desk, cx| desk.let_go(cx));
        }
        match command {
            Command::Library => return self.show_library(window, cx),
            Command::Settings => return self.toggle_settings(window, cx),
            Command::LeftSide => return self.toggle_side(is_compact(window), cx),
            Command::Search => {
                let settings = self.settings_open;
                self.show_sidebar(cx);
                self.settings_open = settings;
                return match self.writing() {
                    _ if settings => {
                        self.settings
                            .update(cx, |settings, cx| settings.focus_search(window, cx));
                    }
                    Some(writing) => {
                        let outline = writing.outline.clone();
                        outline.update(cx, |outline, cx| outline.focus_search(window, cx));
                    }
                    None => {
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
        self.open.is_some() && !self.settings_open
    }

    /// 右のサイドバーは、執筆画面にだけ出す。
    fn right_shown(&self) -> bool {
        self.right_open && self.writing_shown()
    }

    /// 許されることが変わったプラグインだけ、差し込むものを作り直す。
    fn refresh_plugins(&mut self, window: &mut Window, cx: &mut App) {
        let entries = self.plugins.read(cx).entries().to_vec();
        for writing in &mut self.writings {
            let document = writing.outline.read(cx).document().clone();
            for (entry, held) in entries.iter().zip(&mut writing.contributions) {
                if held.0 != entry.access {
                    *held = (entry.access, entry.contribute(&document, window, cx));
                }
            }
        }
    }

    /// 開いている作品に、プラグインが差し込むもの。
    fn contributed<'a>(
        &'a self,
        cx: &'a App,
    ) -> impl Iterator<Item = (&'static Manifest, &'a Contributions)> {
        let contributions = self
            .writing()
            .into_iter()
            .flat_map(|writing| &writing.contributions)
            .map(|(_, contributions)| contributions);
        let entries = self.plugins.read(cx).entries().iter();
        entries.map(Entry::manifest).zip(contributions)
    }

    fn toggle_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        self.panel = (self.panel != Some(panel)).then_some(panel);
        // お知らせは、設定を開いたまま見られる。
        self.settings_open &= panel == Panel::Notices;
        cx.notify();
    }

    fn status(&self, cx: &App) -> Status {
        let online = cx.try_global::<Online>().is_none_or(|online| online.0);
        let synced = cloud::get(cx).map_or(Status::Saved, |cloud| cloud.read(cx).status());
        let linked = if online {
            Status::Saved
        } else {
            Status::Offline
        };
        self.library.read(cx).status(cx).max(synced).max(linked)
    }

    fn sidebar_open(&self, compact: bool) -> bool {
        self.sidebar_open.unwrap_or(!compact)
    }

    /// 左上のボタン。資料なども含めて、帯の右隣を閉じる。閉じていればサイドバーを開く。
    fn toggle_side(&mut self, compact: bool, cx: &mut Context<Self>) {
        self.sidebar_open = Some(!(self.panel.is_some() || self.sidebar_open(compact)));
        self.panel = None;
        cx.notify();
    }

    fn show_sidebar(&mut self, cx: &mut Context<Self>) {
        self.settings_open = false;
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

    /// 執筆面を見せる。隠しているサイドバーや、バージョンを読む面があれば閉じる。
    fn reveal_desk(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(writing) = self.writing() {
            let versions = writing.versions.clone();
            versions.update(cx, |versions, cx| versions.stop_reading(cx));
        }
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
        let home = self.open.is_none() && !self.settings_open;
        let title = match self.open {
            _ if self.settings_open => "設定".into(),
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
                    Icon::new(IconName::PanelLeft),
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
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .font_weight(FontWeight::MEDIUM)
                        .children(home.then(|| logo::mark(px(16.), cx)))
                        .child(div().min_w_0().truncate().child(title)),
                )
            })
    }

    /// 帯にカーソルが乗ったら、少し待ってから広げる。離れたら、すぐに戻す。
    fn hover_rail(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.resting = hovered.then(|| {
            cx.spawn(async move |shell, cx| {
                cx.background_executor().timer(REST).await;
                let _ = shell.update(cx, |shell, cx| {
                    shell.rail_wide = true;
                    cx.notify();
                });
            })
        });
        if !hovered && std::mem::take(&mut self.rail_wide) {
            cx.notify();
        }
    }

    fn rail(
        &self,
        compact: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let target = if self.rail_wide && !compact && Display::get(cx).widens {
            WIDE_RAIL_WIDTH
        } else {
            RAIL_WIDTH
        };
        let width = motion::animate(window, cx, "rail-width", target, Tween::EASE_FAST);
        // 戻りきるまでは、名前を出したまま狭める。
        let wide = width > RAIL_WIDTH;
        let rail_button =
            |id: ElementId, icon, label: SharedString| rail_button(id, icon, label).labeled(wide);
        let theme = cx.theme().clone();
        let shell = cx.entity();
        let writing = self.open.is_some();
        let items = self.contributed(cx).flat_map(|(manifest, contributions)| {
            let plugin = manifest.id;
            let shell = shell.clone();
            contributions.rail.iter().map(move |item| {
                let shell = shell.clone();
                let panel = Panel::Plugin {
                    plugin,
                    item: item.id,
                };
                let id = SharedString::from(format!("{plugin}/{}", item.id));
                rail_button(id.into(), Icon::new(item.icon), item.label.clone())
                    .selected(self.panel == Some(panel))
                    .on_click(move |_, _, cx| {
                        shell.update(cx, |shell, cx| shell.toggle_panel(panel, cx))
                    })
            })
        });
        let notices = shell.clone();
        let library = shell.clone();
        let sidebar = shell.clone();
        let materials = shell.clone();
        let versions = shell.clone();
        let settings = shell.clone();
        let rail = div()
            .id("rail")
            .absolute()
            .left_0()
            .top_0()
            .w(px(width))
            .h_full()
            .pt(px(4.))
            .px(px(1.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .on_hover(cx.listener(|shell, hovered: &bool, _, cx| shell.hover_rail(*hovered, cx)))
            // 押して開いた面を、隠したままにしない。
            .on_click(cx.listener(|shell, _, _, cx| shell.hover_rail(false, cx)))
            // 広げている間は、右隣の面の上に出す。
            .when(wide, |rail| {
                rail.occlude()
                    .rounded_r(px(8.))
                    .bg(theme.surface_raised)
                    .shadow(theme.shadow_elevated.clone())
            })
            .when(writing, |rail| {
                rail.child(
                    rail_button(
                        "writing".into(),
                        Icon::new(IconName::BookOpen),
                        "執筆".into(),
                    )
                    .selected(
                        self.writing_shown() && self.sidebar_open(compact) && self.panel.is_none(),
                    )
                    .on_click(move |_, _, cx| {
                        sidebar.update(cx, |shell, cx| shell.show_sidebar(cx))
                    }),
                )
                .child(
                    rail_button("materials".into(), Icon::path(NOTEBOOK), "資料".into())
                        .selected(self.panel == Some(Panel::Materials))
                        .on_click(move |_, _, cx| {
                            materials
                                .update(cx, |shell, cx| shell.toggle_panel(Panel::Materials, cx))
                        }),
                )
                .child(
                    rail_button("versions".into(), Icon::path(HISTORY), "バージョン".into())
                        .selected(self.panel == Some(Panel::Versions))
                        .on_click(move |_, _, cx| {
                            versions.update(cx, |shell, cx| shell.toggle_panel(Panel::Versions, cx))
                        }),
                )
            })
            .children(items)
            .child(
                canvas(
                    |bounds, _, cx| {
                        let left_edge = bounds.top()..bounds.bottom();
                        if cx.global::<Frame>().left_edge != left_edge {
                            cx.global_mut::<Frame>().left_edge = left_edge;
                        }
                    },
                    |_, _, _, _| (),
                )
                .flex_1(),
            )
            // 上は作品の中の切り替え、下は作品の外のもの。
            .child(
                div()
                    .relative()
                    .flex()
                    .child(
                        rail_button(
                            "notices".into(),
                            Icon::new(IconName::Bell),
                            "お知らせ".into(),
                        )
                        .selected(self.panel == Some(Panel::Notices))
                        .on_click(move |_, _, cx| {
                            notices.update(cx, |shell, cx| shell.toggle_panel(Panel::Notices, cx))
                        }),
                    )
                    .children(notices::dot(&self.notices, cx)),
            )
            .child(
                rail_button(
                    "library".into(),
                    Icon::new(IconName::Library),
                    "本棚".into(),
                )
                .selected(!writing && self.panel.is_none() && !self.settings_open)
                .on_click(move |_, window, cx| {
                    library.update(cx, |shell, cx| shell.show_library(window, cx))
                }),
            )
            .child(
                rail_button(
                    "settings".into(),
                    Icon::new(IconName::Settings),
                    "設定".into(),
                )
                .selected(self.settings_open)
                .on_click(move |_, window, cx| {
                    settings.update(cx, |shell, cx| shell.toggle_settings(window, cx))
                }),
            );
        div()
            .relative()
            .flex_none()
            .w(px(RAIL_WIDTH))
            .h_full()
            .child(if wide {
                deferred(rail).into_any_element()
            } else {
                rail.into_any_element()
            })
    }

    /// 作品を消してよいか確かめる窓を開く。
    fn ask_delete(&mut self, id: WorkId, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| TextInput::new(window, cx));
        window.focus(&name.focus_handle(cx), cx);
        let events = cx.subscribe(&name, |shell, _, event, cx| match event {
            TextInputEvent::Enter => shell.delete(cx),
            TextInputEvent::Change => cx.notify(),
            _ => {}
        });
        let looking = self
            .library
            .update(cx, |library, cx| library.look_inside(id, cx));
        let looking = cx.spawn(async move |shell, cx| {
            let found = looking.await;
            let _ = shell.update(cx, |shell, cx| {
                if let Some(Deleting::Work { inside, .. }) = &mut shell.deleting {
                    *inside = found;
                    cx.notify();
                }
            });
        });
        self.deleting = Some(Deleting::Work {
            id,
            name,
            inside: None,
            _events: events,
            _looking: looking,
        });
        cx.notify();
    }

    /// 消してよいか確かめ終えたか。
    fn may_delete(&self, cx: &App) -> bool {
        match &self.deleting {
            Some(Deleting::Work { id, name, .. }) => {
                let same = name.read(cx).value().trim() == self.library.read(cx).name(*id).trim();
                same && !is_offline(cx)
            }
            Some(_) => true,
            None => false,
        }
    }

    /// 消してよいか確かめる窓。
    fn delete_dialog(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // 確かめている間に、ほかの端末で消えた。
        self.deleting.take_if(|deleting| match deleting {
            Deleting::Work { id, .. } => !self.library.read(cx).has(*id),
            Deleting::Item { outline, id, .. } => !outline.read(cx).shows(*id),
            Deleting::Version(outline, id) => {
                let state = outline.read(cx).document().read(cx).state();
                state.snapshots().all(|(each, _)| each != *id)
            }
            Deleting::Current(versions, version, _) => !versions.read(cx).has(*version, cx),
        });
        let ready = self.may_delete(cx);
        let body = self.deleting.as_ref().map(|deleting| {
            let (title, text, name) = match deleting {
                Deleting::Work {
                    id, name, inside, ..
                } => {
                    let what = match inside {
                        Some(inside) => format!(
                            "{}話、資料{}件、バージョン{}個",
                            inside.episodes, inside.materials, inside.versions
                        ),
                        None => "話、資料、バージョンなど、作品の中身".into(),
                    };
                    (
                        format!("「{}」を削除しますか", self.library.read(cx).name(*id)),
                        match is_offline(cx) {
                            true => "オフラインです。作品を削除できるのは、オンラインのときだけです。".into(),
                            false => {
                                format!("{what}が、すべての端末から消えます。元に戻せません。")
                            }
                        },
                        (!is_offline(cx)).then_some(name),
                    )
                }
                Deleting::Item { outline, id, .. } => {
                    let outline = outline.read(cx);
                    let inside = match outline.has_inside(*id) {
                        true => "中にあるものも、すべて消えます。",
                        false => "",
                    };
                    (
                        format!("「{}」を削除しますか", outline.name(*id)),
                        format!("{inside}元に戻せるのは、消した直後だけです。"),
                        None,
                    )
                }
                Deleting::Current(versions, _, only) => {
                    let name = only.and_then(|id| versions.read(cx).name(id));
                    let what = name.map_or("作品全体".into(), |name| format!("「{name}」"));
                    (
                        format!("{what}をこのバージョンに戻しますか"),
                        "いまの内容は消えます。残したいときは、先に「今のバージョンを残す」を押してください。"
                            .into(),
                        None,
                    )
                }
                Deleting::Version(outline, id) => {
                    let replica = outline.read(cx).document().read(cx).replica();
                    let mut snapshots = replica.state().snapshots();
                    let found = snapshots.find(|(each, _)| each == id);
                    let text = found.map(|(_, version)| {
                        let why = versions::why(version, replica.me(), cx);
                        format!("{}（{why}）。", versions::time(version))
                    });
                    (
                        "このバージョンを削除しますか".into(),
                        format!("{}元に戻せません。", text.unwrap_or_default()),
                        None,
                    )
                }
            };
            let name = name.map(|name| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(note("確かめるため、作品名を入力してください。", cx))
                    .child(Input::new(name))
            });
            let quiet = match deleting {
                Deleting::Item { quiet, .. } => Some(*quiet),
                _ => None,
            };
            let quiet = quiet.map(|quiet| {
                Checkbox::new("quiet")
                    .label("二度と表示しない")
                    .checked(quiet)
                    .on_change(cx.listener(|shell, on: &bool, _, cx| {
                        if let Some(Deleting::Item { quiet, .. }) = &mut shell.deleting {
                            *quiet = *on;
                            cx.notify();
                        }
                    }))
            });
            let done = match deleting {
                Deleting::Current(..) => "戻す",
                _ => "削除する",
            };
            let button = |id, label, variant| {
                Button::new(id)
                    .label(label)
                    .size(ButtonSize::Sm)
                    .variant(variant)
            };
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(note(text, cx))
                .children(name)
                .children(quiet)
                .child(
                    actions()
                        .child(button("keep", "やめる", ButtonVariant::Outline).on_click(
                            cx.listener(|shell, _, _, cx| {
                                shell.deleting = None;
                                cx.notify();
                            }),
                        ))
                        .child(
                            button("delete-now", done, ButtonVariant::Destructive)
                                .disabled(!ready)
                                .on_click(cx.listener(|shell, _, _, cx| shell.delete(cx))),
                        ),
                )
        });
        notices::dialog("delete", body.is_some(), 420., cx)
            .on_open_change(cx.listener(|shell, open: &bool, _, cx| {
                if !open {
                    shell.deleting = None;
                    cx.notify();
                }
            }))
            .children(body)
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        if !self.may_delete(cx) {
            return;
        }
        match self.deleting.take() {
            Some(Deleting::Work { id, .. }) => self
                .library
                .update(cx, |library, cx| library.delete(id, cx)),
            Some(Deleting::Item { outline, id, quiet }) => {
                if quiet {
                    display::change(cx, |display| display.confirms = false);
                }
                outline.update(cx, |outline, cx| outline.delete(id, cx))
            }
            Some(Deleting::Current(versions, version, only)) => {
                versions.update(cx, |versions, cx| versions.restore(version, only, cx))
            }
            Some(Deleting::Version(outline, id)) => {
                outline.update(cx, |outline, cx| outline.forget_version(id, cx))
            }
            None => {}
        }
        cx.notify();
    }

    fn plugin_panel(&self, plugin: &str, item: &str, cx: &App) -> Option<AnyElement> {
        let (_, contributions) = self
            .contributed(cx)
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
            Some(Panel::Notices) => {
                let contributed = self.contributed(cx);
                let removed = contributed.filter_map(|(_, each)| each.removed.clone());
                let removed = removed.collect();
                Some(notices::panel(&self.notices, removed, cx).into_any_element())
            }
            Some(Panel::Materials) => self
                .writing()
                .map(|writing| writing.materials.clone().cached(kept()).into_any_element()),
            Some(Panel::Versions) => self
                .writing()
                .map(|writing| writing.versions.clone().cached(kept()).into_any_element()),
            Some(Panel::Plugin { plugin, item }) => self.plugin_panel(plugin, item, cx),
            None => self.sidebar_open(compact).then(|| match self.writing() {
                _ if self.settings_open => settings::side(&self.settings, cx),
                Some(writing) => writing.outline.clone().cached(kept()).into_any_element(),
                None => library::side(&self.library, cx).into_any_element(),
            }),
        };
        let open = side.is_some();
        let covered = compact && open;
        let right_shown = self.right_shown();
        let right_covers = right_shown && self.right_covers(window);
        let widths = self.widths(window);
        let left_width = px(RAIL_WIDTH + widths.left.unwrap_or(0.));
        let status = px(if compact { 0. } else { STATUS_HEIGHT });
        let frame = Frame {
            rail_width: px(RAIL_WIDTH),
            left_edge: cx.global::<Frame>().left_edge.clone(),
            right_edge: px(TOP_HEIGHT)..window.viewport_size().height - status,
        };
        if *cx.global::<Frame>() != frame {
            cx.set_global(frame);
        }
        let writing = self.writing_shown();
        // 本棚や設定を出している間も、お知らせを続ける。
        let last = self.writings.iter().find(|w| Some(w.work) == self.last);
        let work = last.map(|writing| {
            let name = self.library.read(cx).name(writing.work);
            (writing.work, name, writing.outline.clone())
        });
        let listed = self.panel == Some(Panel::Notices);
        let beside = match self.panel {
            Some(Panel::Notices) => Beside::Notices,
            Some(Panel::Versions) => Beside::Versions,
            _ => Beside::Other,
        };
        let unread = self.library.read(cx).trouble();
        self.notices
            .update(cx, |notices, cx| notices.show(work, unread, beside, cx));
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
                    .child(self.rail(compact, window, cx))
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
        let overlays: Vec<_> = self
            .contributed(cx)
            .filter(|_| writing)
            .filter_map(|(_, contributions)| contributions.overlay.clone())
            .map(|overlay| div().absolute().inset_0().child(overlay.cached(kept())))
            .collect();
        let width = f32::from(window.viewport_size().width - left_width);
        let page = match self.writing() {
            _ if self.settings_open => {
                self.settings.update(cx, |settings, _| {
                    settings.width = width;
                    settings.side_open = open && !listed;
                });
                self.settings.clone().into_any_element()
            }
            Some(writing) => {
                let (versions, desk) = (writing.versions.clone(), writing.desk.clone());
                let reader = versions.update(cx, |versions, cx| versions.reader(window, cx));
                reader.unwrap_or_else(|| desk.cached(kept()).into_any_element())
            }
            None => {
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
            .font(rare::full_font(Face::Gothic, cx))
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
                        .justify_end()
                        .child(self.status(cx).badge(cx)),
                )
            })
            // 狭い窓で目次が執筆面を隠している間は、出さない。
            .when(!covered, |root| root.children(overlays))
            .child(self.delete_dialog(cx))
            .child(self.notices.clone());
        egpui::focus::root(root, &self.focus, cx)
    }
}

/// クラウドを使っていて、つながっていない。
fn is_offline(cx: &App) -> bool {
    cloud::get(cx).is_some_and(|cloud| !cloud.read(cx).is_connected())
}

/// 左の帯と、その上に置くボタン。
fn rail_button(id: impl Into<ElementId>, icon: Icon, label: impl Into<SharedString>) -> IconButton {
    IconButton::new(id, icon, label)
        .size(IconButtonSize::Lg)
        .tooltip_side(TooltipSide::Right)
}
