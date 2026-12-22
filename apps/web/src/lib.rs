//! Web 版の入口。`www/main.js` が [`start`] を呼ぶ。
#![cfg(target_family = "wasm")]

use fuminel_app::EnabledPlugins;
use gpui::App;
use wasm_bindgen::{JsCast, prelude::*};

const ENABLED_PLUGINS: &str = "fuminel.enabled-plugins";

/// 画面を開く。開き終えたら `opened` を呼び、開けなければ理由を渡す。
#[wasm_bindgen]
pub fn start(opened: js_sys::Function) {
    gpui_platform::web_init();
    gpui_platform::single_threaded_web()
        .with_assets(fuminel_app::Assets)
        .run(move |cx| {
            cx.set_reduce_motion(prefers_reduced_motion());
            watch_online(cx);
            let opening = fuminel_app::open(load_enabled(), save_enabled, cx);
            cx.spawn(async move |_| {
                let error = match opening.await {
                    Ok(()) => JsValue::UNDEFINED,
                    Err(error) => JsValue::from_str(&format!("{error:#}")),
                };
                let _ = opened.call1(&JsValue::NULL, &error);
            })
            .detach();
        });
}

/// つながったときと切れたときに、画面へ伝える。
fn watch_online(cx: &mut App) {
    let Some(window) = web_sys::window() else {
        return;
    };
    fuminel_app::set_online(window.navigator().on_line(), cx);
    for (event, online) in [("online", true), ("offline", false)] {
        let cx = cx.to_async();
        let changed = Closure::<dyn Fn()>::new(move || {
            cx.update(|cx| fuminel_app::set_online(online, cx));
        });
        let listening =
            window.add_event_listener_with_callback(event, changed.as_ref().unchecked_ref());
        if listening.is_ok() {
            // 画面を閉じるまで受け取る。
            changed.forget();
        }
    }
}

fn prefers_reduced_motion() -> bool {
    web_sys::window()
        .and_then(|window| {
            window
                .match_media("(prefers-reduced-motion: reduce)")
                .ok()?
        })
        .is_some_and(|query| query.matches())
}

/// 使えないブラウザの設定もある。そのときは、オン・オフを覚えないだけにする。
fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

/// id をコンマで並べて持つ。
fn load_enabled() -> EnabledPlugins {
    storage()
        .and_then(|storage| storage.get_item(ENABLED_PLUGINS).ok()?)
        .unwrap_or_default()
        .split(',')
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect()
}

fn save_enabled(enabled: &EnabledPlugins) {
    let ids = enabled.iter().map(String::as_str).collect::<Vec<_>>();
    let saved = storage().is_some_and(|s| s.set_item(ENABLED_PLUGINS, &ids.join(",")).is_ok());
    if !saved {
        web_sys::console::warn_1(&"プラグインのオン・オフを保存できませんでした".into());
    }
}
