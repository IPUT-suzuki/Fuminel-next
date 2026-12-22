//! 付箋に収まる文字の大きさ。

use egpui::fit_text;
use gpui::{Pixels, SharedString, Size, Window, px};

/// 文字の大きさと行の高さ。先頭がふだんの大きさで、収まらなければ順に小さくする。
/// これより小さいと読めないので、最後の大きさでも収まらない文は巻いて読む。
const SIZES: [(Pixels, Pixels); 6] = [
    (px(14.), px(22.)),
    (px(13.), px(20.)),
    (px(12.), px(19.)),
    (px(11.), px(17.)),
    (px(10.), px(16.)),
    (px(9.), px(14.)),
];

/// `area` に収まる、いちばん大きい文字の大きさと行の高さ。
pub fn fit(text: &SharedString, area: Size<Pixels>, window: &Window) -> (Pixels, Pixels) {
    fit_text(text, area, &SIZES, window).unwrap_or(SIZES[0])
}
