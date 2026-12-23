//! Fuminel の画面の枠。OS にもブラウザにも依存しない。
//!
//! 端末ごとの入口（`apps/*`）が、gpui を起動して [`open`] を呼ぶ。

mod activity;
mod assets;
mod contents;
mod desk;
mod display;
mod document;
mod editor;
mod frame;
mod host;
mod items;
mod library;
mod look;
mod openings;
mod outline;
mod plugins;
mod rename;
mod scroll;
mod settings;
mod shell;
mod shortcuts;
mod status;
mod typeset;
mod vertical;

use std::rc::Rc;

use fuminel_plugin::Plugin;
use gpui::{App, AppContext, Task, WindowOptions};

use shell::Shell;
use status::Online;

pub use assets::Assets;
pub use host::{FontRequest, Host, ReadRequest, WriteRequest};

/// 同梱するプラグイン。足すときはここに並べる。
fn plugins() -> Vec<Rc<dyn Plugin>> {
    vec![Rc::new(fuminel_sticky_notes::StickyNotes)]
}

/// ネットワークにつながっているかを伝える。伝えなければ、つながっているものとして扱う。
pub fn set_online(online: bool, cx: &mut App) {
    cx.set_global(Online(online));
    // 起動の途中には、まだ設定を読んでいない。
    if online && cx.has_global::<display::Display>() {
        display::load_fonts(cx);
    }
}

/// まだ残していない変更を、すべてすぐに残し始める。画面を閉じる前や隠れたときに呼び、返したものを待つ。
pub fn flush(cx: &mut App) -> Vec<WriteRequest> {
    document::flush(cx)
}

/// 窓を開く。
pub fn open(host: impl Host + 'static, cx: &mut App) -> Task<gpui::Result<()>> {
    egpui::init(cx);
    host::set(Rc::new(host), cx);
    display::init(cx);
    shortcuts::init(cx);
    let opening = cx.open_window(WindowOptions::default(), |window, cx| {
        cx.new(|cx| Shell::new(plugins(), window, cx))
    });
    cx.spawn(async move |_| opening.await.map(|_| ()))
}
