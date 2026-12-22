//! Fuminel の画面の枠。OS にもブラウザにも依存しない。
//!
//! 端末ごとの入口（`apps/*`）が、gpui を起動して [`open`] を呼ぶ。

mod activity;
mod assets;
mod desk;
mod editor;
mod library;
mod look;
mod openings;
mod outline;
mod rename;
mod settings;
mod shell;
mod status;
mod typeset;
mod vertical;

use std::collections::BTreeSet;

use fuminel_plugin::Plugin;
use gpui::{App, AppContext, Task, WindowOptions};

use shell::Shell;
use status::Online;

pub use assets::Assets;

/// オンにしているプラグインの id。端末ごとに持つ。
pub type EnabledPlugins = BTreeSet<String>;

/// 同梱するプラグイン。足すときはここに並べる。
fn plugins() -> Vec<Box<dyn Plugin>> {
    vec![Box::new(fuminel_sticky_notes::StickyNotes::default())]
}

/// ネットワークにつながっているかを伝える。伝えなければ、つながっているものとして扱う。
pub fn set_online(online: bool, cx: &mut App) {
    cx.set_global(Online(online));
}

/// 窓を開く。`save` は、オン・オフが変わるたびに呼ぶ。
pub fn open(
    enabled: EnabledPlugins,
    save: impl Fn(&EnabledPlugins) + 'static,
    cx: &mut App,
) -> Task<gpui::Result<()>> {
    egpui::init(cx);
    let opening = cx.open_window(WindowOptions::default(), move |window, cx| {
        cx.new(|cx| Shell::new(plugins(), enabled, Box::new(save), window, cx))
    });
    cx.spawn(async move |_| opening.await.map(|_| ()))
}
