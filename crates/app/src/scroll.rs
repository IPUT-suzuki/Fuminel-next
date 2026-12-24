//! 指で送る面の、端での止まり方。

use gpui::{IntoElement, ScrollEvent, ScrollHandle, ScrollSource, canvas, prelude::*, px};

/// 縦に送る面の後ろに置き、端に着いたら指の勢いを止める。
///
/// gpui は端に着いたあとも見えない勢いを数え続け、その間の次の1回を、勢いを止めただけの指とみなす。
/// 端の先へ送る動きを面に渡さなければ、gpui は何も動かなかったと見て勢いを終える。
pub(crate) fn stop_at_ends(scroll: &ScrollHandle) -> impl IntoElement + use<> {
    let scroll = scroll.clone();
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                if !phase.bubble()
                    || event.source != ScrollSource::Touch
                    || !scroll.bounds().contains(&event.position)
                {
                    return;
                }
                let by = event.delta.pixel_delta(px(1.), window.viewport_size()).y;
                let at = scroll.offset().y;
                if by > px(0.) && at >= px(0.) || by < px(0.) && at <= -scroll.max_offset().y {
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .size_0()
}
