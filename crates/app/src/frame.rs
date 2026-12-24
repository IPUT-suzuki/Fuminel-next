//! どの画面でも使う、面の形と大きさ。

use egpui::Theme;
use gpui::{Div, Stateful, StyleRefinement, Window, div, prelude::*, px};

/// 左の帯の幅。
pub(crate) const RAIL_WIDTH: f32 = 40.;
/// ボタンの名前を出している間の、左の帯の幅。右隣の面にかぶせる。
pub(crate) const WIDE_RAIL_WIDTH: f32 = 144.;
/// 窓の一番下の、細い帯の高さ。狭い窓では出さない。
pub(crate) const STATUS_HEIGHT: f32 = 24.;
/// 左上の段と、執筆面のタブの段の高さ。
pub(crate) const TOP_HEIGHT: f32 = 36.;
/// これより狭い窓では、サイドバーを執筆面の代わりに出す。
const COMPACT_WIDTH: f32 = 640.;

pub(crate) fn is_compact(window: &Window) -> bool {
    window.viewport_size().width < px(COMPACT_WIDTH)
}

/// 本棚や設定を載せる、縁の付いた面。
pub(crate) fn page_frame(compact: bool, theme: &Theme) -> Div {
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .border_l_1()
        .border_color(theme.border)
        .rounded(px(if compact { 0. } else { 8. }))
        .bg(theme.bg)
        .when(!compact, |page| {
            page.mt(px(6.))
                .mr(px(6.))
                .border_t_1()
                .border_r_1()
                .border_b_1()
        })
}

/// 変わっていなければ、前に描いたものをそのまま使う面の大きさ。入れ物いっぱいに広げる。
///
/// 描くときに読むものが変わったら、その面が自分で知らせる。大きさが変わったときは、知らせなくてよい。
pub(crate) fn kept() -> StyleRefinement {
    StyleRefinement::default().min_w_0().size_full()
}

/// 帯の右隣に出す面。
pub(crate) fn side_panel(id: &'static str) -> Stateful<Div> {
    div().id(id).flex_1().min_w_0().h_full().overflow_y_scroll()
}
