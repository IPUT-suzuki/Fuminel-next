//! 設定。いまはプラグインのオン・オフだけ。

use egpui::{ActiveTheme, Icon, IconButton, IconButtonSize, IconName, StretchSwitch, TooltipSide};
use fuminel_plugin::{Access, Tier};
use gpui::{Context, FontWeight, div, prelude::*, px};

use crate::shell::{Entry, Shell, side_panel};

impl Shell {
    pub(crate) fn settings(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let rows: Vec<_> = self
            .entries
            .iter()
            .map(|entry| self.plugin_row(entry, cx))
            .collect();
        let shell = cx.entity();
        side_panel("settings-panel")
            .px(px(8.))
            .pb(px(16.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex_none()
                    .pt(px(4.))
                    .pl(px(8.))
                    .pr(px(1.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .font_weight(FontWeight::MEDIUM)
                    .child("設定")
                    .child(
                        IconButton::new("close-settings", Icon::new(IconName::X), "設定を閉じる")
                            .size(IconButtonSize::Lg)
                            .tooltip_side(TooltipSide::Right)
                            .on_click(move |_, _, cx| {
                                shell.update(cx, |shell, cx| shell.toggle_settings(cx))
                            }),
                    ),
            )
            .child(
                div()
                    .px(px(8.))
                    .text_size(px(12.))
                    .text_color(theme.text_secondary)
                    .child(div().font_weight(FontWeight::MEDIUM).child("プラグイン"))
                    .child("この端末で使うものを選びます。"),
            )
            .children(rows)
    }

    fn plugin_row(&self, entry: &Entry, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let manifest = entry.plugin.manifest();
        let id = manifest.id;
        let enabled = entry.access != Access::Off;
        // 契約していなければオンにできない。契約が切れたあとに、オフにすることはできる。
        let locked = !enabled && !self.plan.covers(manifest.tier);
        let note = match (manifest.tier, entry.access) {
            (Tier::Free, _) => None,
            (Tier::Plus, Access::ReadOnly) => Some("Plus の契約が切れているため、見るだけです。"),
            (Tier::Plus, _) => Some("Plus で使えます。"),
        };
        div()
            .w_full()
            .p(px(8.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .rounded(px(8.))
            .when(enabled, |row| row.bg(theme.surface_hover))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        Icon::new(manifest.icon)
                            .size(px(16.))
                            .color(theme.text_secondary),
                    )
                    .child(div().flex_1().min_w_0().child(manifest.name))
                    .child(
                        StretchSwitch::new(id)
                            .checked(enabled)
                            .disabled(locked)
                            .on_change(cx.listener(move |shell, on: &bool, window, cx| {
                                shell.set_enabled(id, *on, window, cx);
                            })),
                    ),
            )
            .children(
                [Some(manifest.description), note]
                    .into_iter()
                    .flatten()
                    .map(|text| {
                        div()
                            .text_size(px(12.))
                            .text_color(theme.text_secondary)
                            .child(text)
                    }),
            )
    }
}
