//! QR コードの絵。

use gpui::{Bounds, IntoElement, black, canvas, fill, point, prelude::*, px, size, white};
use qrcodegen::{QrCode, QrCodeEcc};

/// 周りに空ける、白い所の幅（升の数）。
const QUIET: i32 = 4;

/// 1辺が `side` px の QR コード。画面が暗くても読めるように、いつも白い地に黒で描く。
pub(crate) fn qr(text: &str, side: f32) -> impl IntoElement + use<> {
    let code = QrCode::encode_text(text, QrCodeEcc::Medium).expect("アドレスは長すぎない");
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            window.paint_quad(fill(bounds, white()));
            let count = code.size() + QUIET * 2;
            // 升の境目がぼやけないように、画面の点の数にそろえる。
            let scale = window.scale_factor();
            let cell = (side * scale / count as f32).floor() / scale;
            let start = (side - cell * code.size() as f32) / 2.;
            let start = (start * scale).round() / scale;
            for y in 0..code.size() {
                let mut x = 0;
                while x < code.size() {
                    // 続く黒い升は、1つの四角にまとめる。
                    let from = x;
                    while code.get_module(x, y) {
                        x += 1;
                    }
                    if x > from {
                        let at = |place: i32| px(start + cell * place as f32);
                        let origin = bounds.origin + point(at(from), at(y));
                        let size = size(px(cell * (x - from) as f32), px(cell));
                        window.paint_quad(fill(Bounds { origin, size }, black()));
                    }
                    x += 1;
                }
            }
        },
    )
    .size(px(side))
}
