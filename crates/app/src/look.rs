//! 画面の色。部品は egpui のものを使う。

use egpui::Theme;
use gpui::{App, Hsla, Window, WindowAppearance, rgb};

use crate::display::Display;

/// 明暗ごとの色。`surface_raised` を帯とサイドバーの地、`bg` を執筆面、
/// `surface_hover` を選んでいるものの地に使う。
pub(crate) fn theme(appearance: WindowAppearance) -> Theme {
    let hex = |color: u32| -> Hsla { rgb(color).into() };
    let mut theme = match appearance {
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
    };
    // 等幅の書体は、読み込む量を減らすために入れていない。
    theme.font_mono = theme.font_sans.clone();
    theme
}

/// 執筆面の上の、タブを並べる段の地。
pub(crate) fn tab_strip(theme: &Theme) -> Hsla {
    rgb(if theme.is_dark() { 0x18191b } else { 0xf4f6f7 }).into()
}

/// 端末と設定に合わせて、明暗を決める。
pub(crate) fn paint(window: &Window, cx: &mut App) {
    let appearance = Display::get(cx).appearance(window.appearance());
    cx.set_global(theme(appearance));
    cx.refresh_windows();
}
