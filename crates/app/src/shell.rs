//! 執筆画面の枠。
//!
//! 左の帯とサイドバーは同じ地に置き、執筆面だけを縁の付いた1枚の面にする。
//! 窓の一番下には細い帯がある。

use egpui::{
    ActiveTheme, Icon, IconButton, IconButtonSize, IconName, PanelHeading, PanelNote, ResizeHandle,
    TooltipSide,
};
use fuminel_plugin::{Access, Contributions, Frame, Plan, Plugin, ShowDesk, access};
use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, FocusHandle, FontWeight, Pixels,
    SharedString, Stateful, Subscription, Window, canvas, div, prelude::*, px, relative,
};

use crate::{
    EnabledPlugins,
    assets::PANEL_RIGHT,
    desk::{Desk, OpenRight},
    look::theme,
    outline::{Grabbed, Outline, Selected},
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
/// これより狭い窓では、サイドバーと設定を執筆面の代わりに出す。
const COMPACT_WIDTH: f32 = 640.;

pub(crate) struct Entry {
    pub plugin: Box<dyn Plugin>,
    pub access: Access,
    contributions: Contributions,
}

/// サイドバーの代わりに出す面。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Panel {
    Settings,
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

pub(crate) struct Shell {
    pub entries: Vec<Entry>,
    /// 知らない id も残す。新しい版で足したプラグインの設定を、古い版で消さないため。
    enabled: EnabledPlugins,
    pub plan: Plan,
    save: Box<dyn Fn(&EnabledPlugins)>,
    /// 利用者が開閉するまでは `None`。広い窓では開き、執筆面を隠す狭い窓では閉じておく。
    sidebar_open: Option<bool>,
    /// サイドバーと同じ場所に出し、閉じるとサイドバーに戻す。
    panel: Option<Panel>,
    right_open: bool,
    /// 利用者が決めた幅。窓が狭ければ、これより狭く出す。
    left_width: f32,
    right_width: f32,
    outline: Entity<Outline>,
    _outline: [Subscription; 3],
    desk: Entity<Desk>,
    _desk: Subscription,
    focus: FocusHandle,
    _appearance: Subscription,
    _online: Subscription,
}

impl Shell {
    pub fn new(
        plugins: Vec<Box<dyn Plugin>>,
        enabled: EnabledPlugins,
        save: Box<dyn Fn(&EnabledPlugins)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.set_global(Frame::default());
        cx.set_global(theme(window.appearance()));
        let appearance = cx.observe_window_appearance(window, |_, window, cx| {
            cx.set_global(theme(window.appearance()));
            cx.refresh_windows();
        });
        let outline = cx.new(|cx| Outline::new(window, cx));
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
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut shell = Self {
            entries: plugins
                .into_iter()
                .map(|plugin| Entry {
                    plugin,
                    access: Access::Off,
                    contributions: Contributions::default(),
                })
                .collect(),
            enabled,
            // 契約の確認は、アカウントを作るときにサーバーとつなぐ。
            plan: Plan::Free,
            save,
            sidebar_open: None,
            panel: None,
            right_open: false,
            left_width: PANEL_WIDTH,
            right_width: RIGHT_WIDTH,
            outline,
            _outline: [selected, grabbed, changed],
            desk,
            _desk: open_right,
            focus,
            _appearance: appearance,
            _online: cx.observe_global::<Online>(|_, cx| cx.notify()),
        };
        shell.refresh_plugins(window, cx);
        shell
    }

    /// 許されることが変わったプラグインだけ、差し込むものを作り直す。
    fn refresh_plugins(&mut self, window: &mut Window, cx: &mut App) {
        for entry in &mut self.entries {
            let manifest = entry.plugin.manifest();
            let next = access(self.enabled.contains(manifest.id), manifest.tier, self.plan);
            if next != entry.access {
                entry.access = next;
                entry.contributions = match next {
                    Access::Off => Contributions::default(),
                    _ => entry.plugin.activate(next, window, cx),
                };
            }
        }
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
        (self.save)(&self.enabled);
        self.refresh_plugins(window, cx);
        cx.notify();
    }

    pub fn toggle_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        self.panel = (self.panel != Some(panel)).then_some(panel);
        cx.notify();
    }

    fn status(&self, cx: &App) -> Status {
        let online = cx.try_global::<Online>().is_none_or(|online| online.0);
        if !online {
            Status::Offline
        } else if self.outline.read(cx).saved() {
            Status::Saved
        } else {
            Status::Unsaved
        }
    }

    fn sidebar_open(&self, compact: bool) -> bool {
        self.sidebar_open.unwrap_or(!compact)
    }

    /// 左上のボタン。設定も含めて、帯の右隣を閉じる。閉じていればサイドバーを開く。
    fn toggle_side(&mut self, compact: bool, cx: &mut Context<Self>) {
        self.sidebar_open = Some(!(self.panel.is_some() || self.sidebar_open(compact)));
        self.panel = None;
        cx.notify();
    }

    fn show_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = Some(true);
        self.panel = None;
        cx.notify();
    }

    fn set_right_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.right_open = open;
        self.desk
            .update(cx, |desk, cx| desk.set_right_open(open, cx));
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
        let beside = self.right_open && !self.right_covers(window);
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

    /// サイドバーや設定が執筆面を隠していれば、閉じる。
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
                        .pl(px(17.))
                        .font_weight(FontWeight::MEDIUM)
                        .child("Fuminel"),
                )
            })
    }

    fn rail(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let shell = cx.entity();
        let items = self.entries.iter().flat_map(|entry| {
            let plugin = entry.plugin.manifest().id;
            let shell = shell.clone();
            entry.contributions.rail.iter().map(move |item| {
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
            .child(
                rail_button("writing", IconName::BookOpen, "執筆")
                    .selected(self.sidebar_open(compact) && self.panel.is_none())
                    .on_click(move |_, _, cx| {
                        sidebar.update(cx, |shell, cx| shell.show_sidebar(cx))
                    }),
            )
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
            .child(
                rail_button("trash", IconName::Trash2, "ゴミ箱")
                    .selected(self.panel == Some(Panel::Trash))
                    .on_click(move |_, _, cx| {
                        trash.update(cx, |shell, cx| shell.toggle_panel(Panel::Trash, cx))
                    }),
            )
            .child(
                rail_button("settings", IconName::Settings, "設定")
                    .selected(self.panel == Some(Panel::Settings))
                    .on_click(move |_, _, cx| {
                        settings.update(cx, |shell, cx| shell.toggle_panel(Panel::Settings, cx))
                    }),
            )
    }

    /// ゴミ箱。中身はプラグインが出す。
    fn trash(&self) -> impl IntoElement + use<> {
        let sections: Vec<_> = self
            .entries
            .iter()
            .filter_map(|entry| {
                let list = entry.contributions.trash.clone()?;
                Some((entry.plugin.manifest().name, list))
            })
            .map(|(name, list)| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(PanelHeading::new(name))
                    .child(list)
            })
            .collect();
        let empty = sections.is_empty();
        side_panel("trash-panel")
            .px(px(8.))
            .pt(px(4.))
            .pb(px(16.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(sections)
            .when(empty, |panel| {
                panel.child(PanelNote::new("何も入っていません。"))
            })
    }

    fn plugin_panel(&self, plugin: &str, item: &str) -> Option<AnyElement> {
        let entry = self
            .entries
            .iter()
            .find(|e| e.plugin.manifest().id == plugin)?;
        let item = entry.contributions.rail.iter().find(|i| i.id == item)?;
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
            Some(Panel::Settings) => Some(self.settings(cx).into_any_element()),
            Some(Panel::Trash) => Some(self.trash().into_any_element()),
            Some(Panel::Plugin { plugin, item }) => self.plugin_panel(plugin, item),
            None => self
                .sidebar_open(compact)
                .then(|| self.outline.clone().into_any_element()),
        };
        let open = side.is_some();
        let covered = compact && open;
        let right_covers = self.right_covers(window);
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
        let overlays: Vec<_> = self
            .entries
            .iter()
            .filter_map(|entry| entry.contributions.overlay.clone())
            .map(|overlay| div().absolute().inset_0().child(overlay))
            .collect();
        let work = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .when(!(self.right_open && right_covers), |work| {
                work.child(self.desk.clone())
            })
            .when(self.right_open, |work| {
                work.child(self.right(compact, widths.right, cx))
            });
        let root = div()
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
            // 狭い窓で目次や設定が執筆面を隠している間は、出さない。
            .when(!covered, |root| root.children(overlays));
        egpui::focus::root(root, &self.focus, cx)
    }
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

/// 帯の右隣に出す面。
pub(crate) fn side_panel(id: &'static str) -> Stateful<Div> {
    div().id(id).flex_1().min_w_0().h_full().overflow_y_scroll()
}
