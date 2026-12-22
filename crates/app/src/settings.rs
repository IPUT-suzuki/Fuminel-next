//! 設定。いまはプラグインのオン・オフだけ。

use egpui::{Icon, PanelHeading, PanelNote, SettingRow, StretchSwitch};
use fuminel_plugin::{Access, Tier};
use gpui::{Context, div, prelude::*, px};

use crate::shell::{Entry, Shell, side_panel};

impl Shell {
    pub(crate) fn settings(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let rows: Vec<_> = self
            .entries
            .iter()
            .map(|entry| self.plugin_row(entry, cx))
            .collect();
        side_panel("settings-panel")
            .px(px(8.))
            .pt(px(4.))
            .pb(px(16.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .child(PanelHeading::new("プラグイン"))
                    .child(PanelNote::new("この端末で使うものを選びます。")),
            )
            .children(rows)
    }

    fn plugin_row(&self, entry: &Entry, cx: &mut Context<Self>) -> impl IntoElement + use<> {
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
        let row = SettingRow::new(manifest.name)
            .icon(Icon::new(manifest.icon))
            .active(enabled)
            .control(
                StretchSwitch::new(id)
                    .checked(enabled)
                    .disabled(locked)
                    .on_change(cx.listener(move |shell, on: &bool, window, cx| {
                        shell.set_enabled(id, *on, window, cx);
                    })),
            )
            .description(manifest.description);
        match note {
            Some(note) => row.description(note),
            None => row,
        }
    }
}
