//! Fuminel の印。タブとホーム画面のアイコン（`apps/web/www/icon.svg`）と同じ形にする。

use egpui::{ActiveTheme, Icon};
use gpui::{App, Div, Pixels, div, prelude::*, rgb};

use crate::assets::{LOGO_CURSOR, LOGO_LINES};

/// 縦の3行と、書きかけの行の先にあるカーソル。
pub(crate) fn mark(size: Pixels, cx: &App) -> Div {
    let theme = cx.theme();
    let cursor = rgb(if theme.is_dark() { 0x5b8cff } else { 0x2563eb });
    div()
        .relative()
        .flex_none()
        .size(size)
        .child(Icon::path(LOGO_LINES).size(size).color(theme.text_primary))
        .child(
            div()
                .absolute()
                .inset_0()
                .child(Icon::path(LOGO_CURSOR).size(size).color(cursor)),
        )
}
