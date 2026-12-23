//! 「プラグイン」の中身。

use egpui::{Badge, PanelNote, PluginCard, SearchField, StretchSwitch, chart::SegmentedControl};
use fuminel_plugin::{Access, Tier, access, fold};
use gpui::{AnyElement, Context, div, prelude::*, px};

use super::Settings;
use crate::plugins::Entry;

impl Settings {
    /// プラグインの一覧。オンかオフか、名前か説明の言葉で絞れる。
    pub(super) fn plugins_page(
        &self,
        compact: bool,
        two_columns: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entries = self.plugins.read(cx).entries().to_vec();
        let on = |entry: &Entry| entry.access != Access::Off;
        let all = entries.len();
        let used = entries.iter().filter(|entry| on(entry)).count();
        let filter = SegmentedControl::new("plugin-filter", self.plugin_filter)
            .option(None, format!("すべて {all}"))
            .option(Some(true), format!("オン {used}"))
            .option(Some(false), format!("オフ {}", all - used))
            .on_change(cx.listener(|settings, filter: &Option<bool>, _, cx| {
                settings.plugin_filter = *filter;
                cx.notify();
            }));
        let word = fold(self.plugin_search.read(cx).value());
        let cards: Vec<_> = entries
            .iter()
            .filter(|entry| self.plugin_filter.is_none_or(|wanted| wanted == on(entry)))
            .filter(|entry| {
                let manifest = entry.manifest();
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
        let manifest = entry.manifest();
        let id = manifest.id;
        let enabled = entry.access != Access::Off;
        // 契約していなければオンにできない。契約が切れたあとに、オフにすることはできる。
        let plan = self.plugins.read(cx).plan;
        let locked = !enabled && access(true, manifest.tier, plan) != Access::Full;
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
                    .on_change(cx.listener(move |settings, on: &bool, _, cx| {
                        settings
                            .plugins
                            .update(cx, |plugins, cx| plugins.set_enabled(id, *on, cx));
                    })),
            )
    }
}
