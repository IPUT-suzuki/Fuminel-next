//! 執筆画面の枠。
//!
//! 左の帯とサイドバーは同じ地に置き、執筆面だけを縁の付いた1枚の面にする。
//! 窓の一番下には細い帯がある。

use egpui::{ActiveTheme, Icon, IconButton, IconButtonSize, IconName, TooltipSide};
use fuminel_plugin::{Access, Contributions, Plan, Plugin, access};
use gpui::{
    App, Context, Div, ElementId, Entity, FocusHandle, FontWeight, SharedString, Stateful,
    Subscription, Window, div, prelude::*, px, relative,
};

use crate::{
    EnabledPlugins,
    assets::PANEL_RIGHT,
    desk::{Desk, OpenRight},
    look::theme,
    outline::{Grabbed, Outline, Selected},
};

const RAIL_WIDTH: f32 = 40.;
const PANEL_WIDTH: f32 = 220.;
const RIGHT_WIDTH: f32 = 260.;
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

pub(crate) struct Shell {
    pub entries: Vec<Entry>,
    /// 知らない id も残す。新しい版で足したプラグインの設定を、古い版で消さないため。
    enabled: EnabledPlugins,
    pub plan: Plan,
    save: Box<dyn Fn(&EnabledPlugins)>,
    /// 利用者が開閉するまでは `None`。広い窓では開き、執筆面を隠す狭い窓では閉じておく。
    sidebar_open: Option<bool>,
    /// 設定はサイドバーと同じ場所に出し、閉じるとサイドバーに戻す。
    settings_open: bool,
    right_open: bool,
    outline: Entity<Outline>,
    _outline: [Subscription; 2],
    desk: Entity<Desk>,
    _desk: Subscription,
    focus: FocusHandle,
    _appearance: Subscription,
}

impl Shell {
    pub fn new(
        plugins: Vec<Box<dyn Plugin>>,
        enabled: EnabledPlugins,
        save: Box<dyn Fn(&EnabledPlugins)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
            settings_open: false,
            right_open: false,
            outline,
            _outline: [selected, grabbed],
            desk,
            _desk: open_right,
            focus,
            _appearance: appearance,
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

    pub fn toggle_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_open = !self.settings_open;
        cx.notify();
    }

    fn sidebar_open(&self, compact: bool) -> bool {
        self.sidebar_open.unwrap_or(!compact)
    }

    /// 左上のボタン。設定も含めて、帯の右隣を閉じる。閉じていればサイドバーを開く。
    fn toggle_side(&mut self, compact: bool, cx: &mut Context<Self>) {
        self.sidebar_open = Some(!(self.settings_open || self.sidebar_open(compact)));
        self.settings_open = false;
        cx.notify();
    }

    fn show_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = Some(true);
        self.settings_open = false;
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
        let left = if self.settings_open || self.sidebar_open(compact) {
            RAIL_WIDTH + PANEL_WIDTH
        } else {
            RAIL_WIDTH
        };
        window.viewport_size().width < px(left + DESK_WIDTH + RIGHT_WIDTH)
    }

    /// サイドバーや設定が執筆面を隠していれば、閉じる。
    fn reveal_desk(&mut self, window: &Window, cx: &mut Context<Self>) {
        if is_compact(window) {
            self.sidebar_open = Some(false);
            self.settings_open = false;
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
                let on_click = item.on_click.clone();
                let shell = shell.clone();
                let id = SharedString::from(format!("{plugin}/{}", item.id));
                rail_button(id, item.icon, item.label.clone()).on_click(move |_, window, cx| {
                    // プラグインの画面は、執筆面の上に出る。
                    shell.update(cx, |shell, cx| shell.reveal_desk(window, cx));
                    on_click(window, cx);
                })
            })
        });
        let sidebar = shell.clone();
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
                    .selected(self.sidebar_open(compact) && !self.settings_open)
                    .on_click(move |_, _, cx| {
                        sidebar.update(cx, |shell, cx| shell.show_sidebar(cx))
                    }),
            )
            .children(items)
            .child(div().flex_1())
            .child(
                rail_button("settings", IconName::Settings, "設定")
                    .selected(self.settings_open)
                    .on_click(move |_, _, cx| {
                        settings.update(cx, |shell, cx| shell.toggle_settings(cx))
                    }),
            )
    }

    /// 右のサイドバー。中身はまだ無い。
    fn right(&self, compact: bool, covers: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let shell = cx.entity();
        div()
            .h_full()
            .flex()
            .flex_col()
            .map(|right| {
                if covers {
                    right.flex_1().min_w_0()
                } else {
                    right.flex_none().w(px(RIGHT_WIDTH))
                }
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
                    .px(px(16.))
                    .pt(px(12.))
                    .text_size(px(12.))
                    .text_color(theme.text_secondary)
                    .child("まだ何もありません。"),
            )
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let compact = is_compact(window);
        let side = if self.settings_open {
            Some(self.settings(cx).into_any_element())
        } else if self.sidebar_open(compact) {
            Some(self.outline.clone().into_any_element())
        } else {
            None
        };
        let open = side.is_some();
        let covered = compact && open;
        let right_covers = self.right_covers(window);
        let left = div()
            .h_full()
            .flex()
            .flex_col()
            .map(|left| match (open, compact) {
                (true, true) => left.flex_1().min_w_0(),
                (true, false) => left.flex_none().w(px(RAIL_WIDTH + PANEL_WIDTH)),
                (false, _) => left.flex_none().w(px(RAIL_WIDTH)),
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
        // 右のサイドバーを開閉しても動かないよう、画面の右端まで重ねる。
        let overlays: Vec<_> = self
            .entries
            .iter()
            .filter_map(|entry| entry.contributions.overlay.clone())
            .map(|overlay| {
                div()
                    .absolute()
                    .top(px(TOP_HEIGHT))
                    .bottom_0()
                    // 執筆面の縁の分。
                    .left(px(1.))
                    .right_0()
                    .child(overlay)
            })
            .collect();
        let root = div()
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
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(left)
                    .when(!covered, |body| {
                        body.child(
                            div()
                                .relative()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .flex()
                                .when(!(self.right_open && right_covers), |work| {
                                    work.child(self.desk.clone())
                                })
                                .when(self.right_open, |work| {
                                    work.child(self.right(compact, right_covers, cx))
                                })
                                .children(overlays),
                        )
                    }),
            )
            // 字数と保存の状態は、作るときにここへ出す。
            .when(!compact, |root| {
                root.child(div().flex_none().h(px(STATUS_HEIGHT)))
            });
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
