//! 同じ段落が2台で別々に書かれたときに、並べて見せて、残すほうを選んでもらう。

use egpui::{ActiveTheme, Button, ButtonSize, ButtonVariant};
use fuminel_core::{Field, Id, Parent};
use fuminel_plugin::Access;
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, SharedString, Window, div, prelude::*, px,
};

use crate::{cloud, frame::is_compact, outline::Outline, plugins::Plugins, recovery::note};

/// 並べる文の、これより長い分は送って見る。
const HEIGHT: f32 = 320.;

/// まだ選んでいない段落の数。ゴミ箱にあるものと、書けないプラグインのものは数えない。
pub(crate) fn count(outline: &Entity<Outline>, plugins: &Entity<Plugins>, cx: &App) -> usize {
    split(outline, plugins, cx).count()
}

fn split<'a>(
    outline: &'a Entity<Outline>,
    plugins: &'a Entity<Plugins>,
    cx: &'a App,
) -> impl Iterator<Item = (Id, Id)> + 'a {
    let (outline, plugins) = (outline.read(cx), plugins.read(cx));
    let replica = outline.document().read(cx).replica();
    replica
        .split()
        .map(|(id, paragraph)| (id, paragraph.of))
        .filter(|(_, of)| outline.has(*of) || plugin(outline, plugins, *of, cx).is_some())
}

/// ゴミ箱に無い付箋などなら、それを作ったプラグインの名前。オフか、読むだけのプラグインなら `None`。
fn plugin(outline: &Outline, plugins: &Plugins, id: Id, cx: &App) -> Option<&'static str> {
    let state = outline.document().read(cx).state();
    let (Parent::Plugin(plugin), _) = state.place(id)? else {
        return None;
    };
    if state.text(id, Field::Trashed).is_some() {
        return None;
    }
    let mut entries = plugins.entries().iter();
    let entry = entries.find(|entry| entry.manifest().id == &**plugin)?;
    (entry.access == Access::Full).then_some(entry.manifest().name)
}

/// 初めの1か所を選んでもらう。もう無ければ `None`。
pub(crate) fn choice<V: 'static>(
    outline: &Entity<Outline>,
    plugins: &Entity<Plugins>,
    window: &Window,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    let left = count(outline, plugins, cx);
    let (id, of) = split(outline, plugins, cx).next()?;
    let theme = cx.theme().clone();
    let name = match plugin(outline.read(cx), plugins.read(cx), of, cx) {
        Some(plugin) => plugin.into(),
        None => outline.read(cx).name(of),
    };
    let replica = outline.read(cx).document().read(cx).replica();
    let me = replica.me();
    let versions = replica.state().paragraph(id)?.versions.clone();
    let whose = |by: Id| -> SharedString {
        if by == me {
            return "この端末".into();
        }
        let cloud = cloud::get(cx);
        let label = cloud.and_then(|cloud| Some(cloud.read(cx).device_name(by)?.to_owned()));
        label.unwrap_or_else(|| "ほかの端末".into()).into()
    };
    let columns: Vec<_> = versions
        .iter()
        .map(|version| (version.seq, whose(version.by), version.text.clone()))
        .collect();
    let columns = columns.into_iter().map(|(seq, whose, text)| {
        let outline = outline.clone();
        let text = match text.as_deref() {
            None | Some("") => note("（この段落は無い）", cx).into_any_element(),
            Some(text) => SharedString::from(text.to_owned()).into_any_element(),
        };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().font_weight(FontWeight::MEDIUM).child(whose))
            .child(
                div()
                    .id(("version", seq))
                    .flex_1()
                    .max_h(px(HEIGHT))
                    .overflow_y_scroll()
                    .p(px(12.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(theme.border)
                    .child(text),
            )
            .child(
                Button::new(("keep", seq))
                    .label("こちらを残す")
                    .size(ButtonSize::Sm)
                    .variant(ButtonVariant::Outline)
                    .full_width(true)
                    .on_click(move |_, _, cx| {
                        outline.update(cx, |outline, cx| outline.choose(id, seq, cx))
                    }),
            )
    });
    let columns = div()
        .flex()
        .gap(px(12.))
        .when(is_compact(window), |columns| columns.flex_col())
        .children(columns);
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("どちらを残しますか（{name}・残り{left}か所）")),
            )
            .child(columns)
            .child(note("選ばなかったほうは、ゴミ箱に入ります。", cx))
            .into_any_element(),
    )
}
