//! 画面の色と、画面の枠で使うアイコンのボタン。

use std::time::Duration;

use egpui::{ActiveTheme, DirectionalTooltip, Icon, IconName, Theme, TooltipSide};
use fuminel_plugin::Handler;
use gpui::{
    App, ElementId, FocusHandle, Hsla, Pixels, SharedString, Size, Window, WindowAppearance, div,
    prelude::*, px, rgb, size,
};

use crate::shell::is_compact;

/// 明暗ごとの色。`surface_raised` を帯とサイドバーの地、`bg` を執筆面、
/// `surface_hover` を選んでいるものの地に使う。
pub(crate) fn theme(appearance: WindowAppearance) -> Theme {
    let hex = |color: u32| -> Hsla { rgb(color).into() };
    match appearance {
        WindowAppearance::Dark | WindowAppearance::VibrantDark => Theme {
            bg: hex(0x1c1d20),
            surface_raised: hex(0x151618),
            surface_hover: hex(0x2a2c30),
            border: hex(0x2b2d31),
            ..Theme::dark()
        },
        WindowAppearance::Light | WindowAppearance::VibrantLight => Theme {
            bg: hex(0xfcfcfc),
            surface_raised: hex(0xf8f9fa),
            surface_hover: hex(0xe8eaeb),
            border: hex(0xe7eaed),
            ..Theme::light()
        },
    }
}

/// 執筆面の上の、タブを並べる段の地。
pub(crate) fn tab_strip(theme: &Theme) -> Hsla {
    rgb(if theme.is_dark() { 0x18191b } else { 0xf4f6f7 }).into()
}

/// キーで選べる要素の焦点と、焦点の枠を出すか。
pub(crate) fn keyed_focus(
    id: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) -> (FocusHandle, bool) {
    let focus = window
        .use_keyed_state((ElementId::from(id.into()), "focus"), cx, |_, cx| {
            cx.focus_handle().tab_stop(true)
        })
        .read(cx)
        .clone();
    let visible = egpui::focus::is_focus_visible(&focus, window, cx);
    (focus, visible)
}

/// 一覧の行の中に置く、小さなボタン。
pub(crate) fn row_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    icon: Icon,
    on_click: Handler,
) -> IconButton {
    IconButton {
        id: id.into(),
        label: label.into(),
        tip: TooltipSide::Bottom,
        icon: icon.size(px(14.)),
        selected: false,
        area: size(px(28.), px(32.)),
        face: px(24.),
        on_click,
    }
}

/// タブの中に置く、閉じるボタン。
pub(crate) fn tab_close(id: impl Into<SharedString>, on_click: Handler) -> IconButton {
    IconButton {
        id: id.into(),
        label: "閉じる".into(),
        tip: TooltipSide::Bottom,
        icon: Icon::new(IconName::X).size(px(12.)),
        selected: false,
        area: size(px(24.), px(30.)),
        face: px(18.),
        on_click,
    }
}

/// 28px の角丸のボタン。指でも押せるよう、押せる範囲は見た目より広い 38×36px にする。
pub(crate) fn icon_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    icon: IconName,
    selected: bool,
    on_click: Handler,
) -> impl IntoElement {
    let button = IconButton {
        id: id.into(),
        label: label.into(),
        tip: TooltipSide::Right,
        icon: Icon::new(icon).size(px(16.)),
        selected,
        area: size(px(38.), px(36.)),
        face: px(28.),
        on_click,
    };
    // gpui はマウスが動くまで、窓の左上の角にあるとみなす。左上のボタンを角に触れさせない。
    div().flex_none().mx(px(1.)).child(button)
}

#[derive(IntoElement)]
pub(crate) struct IconButton {
    id: SharedString,
    label: SharedString,
    /// 名前の吹き出しを出す側。
    tip: TooltipSide,
    icon: Icon,
    selected: bool,
    /// 押せる範囲。
    area: Size<Pixels>,
    /// 地の色が付く四角の一辺。
    face: Pixels,
    on_click: Handler,
}

impl IconButton {
    pub fn tip(mut self, side: TooltipSide) -> Self {
        self.tip = side;
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (focus, focused) = keyed_focus(self.id.clone(), window, cx);
        let radius = px(8.);
        let group = SharedString::from(format!("{}/hover", self.id));
        let tip = DirectionalTooltip::new(ElementId::from(self.id.clone()))
            .side(self.tip)
            .show_arrow(false)
            .delay_duration(Duration::from_millis(400))
            .content(self.label);
        let button = div()
            .id(self.id)
            .group(group.clone())
            .track_focus(&focus)
            .w(self.area.width)
            .h(self.area.height)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_click(move |_, window, cx| (self.on_click)(window, cx))
            .child(
                div()
                    .relative()
                    .size(self.face)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(radius)
                    .when(self.selected, |button| button.bg(theme.surface_hover))
                    .group_hover(group, |button| button.bg(theme.surface_hover))
                    .child(self.icon.color(if self.selected {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    }))
                    .when(focused, |button| {
                        button.child(egpui::focus::focus_visible(radius, theme.indicator_active))
                    }),
            );
        // 指で押したあとにも出て、狭い窓では隣の検索欄などを隠すので、広い窓だけに出す。
        if is_compact(window) {
            button.into_any_element()
        } else {
            tip.child(button).into_any_element()
        }
    }
}
