//! Web 版の入口。`www/main.js` が [`start`] を呼ぶ。
#![cfg(target_family = "wasm")]

use std::rc::Rc;

use fuminel_app::{FontRequest, Host};
use gpui::{App, Application};
use gpui_platform_web::{CanvasFontFallback, WebBackendPreference, WebPlatform};
use wasm_bindgen::{JsCast, prelude::*};
use wasm_bindgen_futures::JsFuture;

/// 値は `localStorage` に残し、フォントは配信元の `fonts/` から取る。
struct Browser;

/// 画面を開く。開き終えたら `opened` を呼び、開けなければ理由を渡す。
#[wasm_bindgen]
pub fn start(opened: js_sys::Function) {
    gpui_platform::web_init();
    // 同梱の書体に無い漢字（鷗、髙など）は、ブラウザの書体で描く。
    let platform = WebPlatform::new_with_backend_and_font_fallback(
        false,
        WebBackendPreference::Auto,
        CanvasFontFallback::EmojiAndCjk,
    );
    Application::with_platform(Rc::new(platform))
        .with_assets(fuminel_app::Assets)
        .run(move |cx| {
            cx.set_reduce_motion(prefers_reduced_motion());
            watch_online(cx);
            let opening = fuminel_app::open(Browser, cx);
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

/// 使えないブラウザの設定もある。そのときは、覚えないだけにする。
fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

fn storage_key(key: &str) -> String {
    format!("fuminel.{key}")
}

impl Host for Browser {
    fn load(&self, key: &str) -> Option<String> {
        storage()?.get_item(&storage_key(key)).ok()?
    }

    fn save(&self, key: &str, value: &str) {
        let saved = storage().is_some_and(|s| s.set_item(&storage_key(key), value).is_ok());
        if !saved {
            web_sys::console::warn_1(&format!("設定を保存できませんでした：{key}").into());
        }
    }

    fn font(&self, file: &'static str) -> FontRequest {
        Box::pin(async move {
            fetch(&format!("fonts/{file}"))
                .await
                .map_err(|error| format!("{error:?}"))
        })
    }
}

async fn fetch(path: &str) -> Result<Vec<u8>, JsValue> {
    let window = web_sys::window().ok_or("window がありません")?;
    let response: web_sys::Response = JsFuture::from(window.fetch_with_str(path))
        .await?
        .dyn_into()?;
    if !response.ok() {
        return Err(response.status().into());
    }
    let bytes = JsFuture::from(response.array_buffer()?).await?;
    Ok(js_sys::Uint8Array::new(&bytes).to_vec())
}
