//! Web 版の入口。`www/main.js` が [`start`] を呼ぶ。
#![cfg(target_family = "wasm")]

use std::{cell::RefCell, rc::Rc};

use fuminel_app::{FontRequest, Host, ReadRequest, WriteRequest};
use gpui::{App, Application, AsyncApp};
use gpui_platform_web::{CanvasFontFallback, WebBackendPreference, WebPlatform};
use js_sys::Promise;
use wasm_bindgen::{JsCast, prelude::*};
use wasm_bindgen_futures::{JsFuture, future_to_promise};

/// 値は `localStorage` に残し、フォントは配信元から取る。
struct Browser {
    /// フォントを置いてある所。
    fonts: String,
    /// `www/main.js` が先に取り始めたゴシック。使えるのは一度だけ。
    gothic: RefCell<Option<Promise>>,
    disk: Disk,
}

#[wasm_bindgen]
extern "C" {
    /// `www/disk.js` の、作品などの中身を残す場所。
    #[wasm_bindgen(js_name = Disk)]
    pub type Disk;

    #[wasm_bindgen(method)]
    fn read(this: &Disk, prefix: &str) -> Promise;

    #[wasm_bindgen(method)]
    fn write(this: &Disk, parts: js_sys::Array) -> Promise;
}

thread_local! {
    /// 画面の外から呼ばれたときに使う。
    static APP: RefCell<Option<AsyncApp>> = const { RefCell::new(None) };
}

/// まだ残していない変更を、すべて残す。残し終えたら解決する promise を返す。
#[wasm_bindgen]
pub fn flush() -> Promise {
    let app = APP.with_borrow(Clone::clone);
    let writing = app
        .map(|app| app.update(fuminel_app::flush))
        .unwrap_or_default();
    future_to_promise(async move {
        for write in writing {
            write.await?;
        }
        Ok(JsValue::UNDEFINED)
    })
}

/// 画面を開く。開き終えたら `opened` を呼び、開けなければ理由を渡す。
#[wasm_bindgen]
pub fn start(fonts: String, gothic: Promise, disk: Disk, opened: js_sys::Function) {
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
            APP.set(Some(cx.to_async()));
            let opening = fuminel_app::open(
                Browser {
                    fonts,
                    gothic: RefCell::new(Some(gothic)),
                    disk,
                },
                cx,
            );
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
    fn read(&self, prefix: &str) -> ReadRequest {
        let reading = JsFuture::from(self.disk.read(prefix));
        Box::pin(async move {
            let parts = reading.await.map_err(message)?;
            let part = |part: JsValue| {
                let part: js_sys::Array = part.dyn_into().ok()?;
                let bytes: js_sys::Uint8Array = part.get(1).dyn_into().ok()?;
                Some((part.get(0).as_string()?, bytes.to_vec()))
            };
            let parts = js_sys::Array::from(&parts).into_iter().map(part);
            parts
                .collect::<Option<_>>()
                .ok_or_else(|| "残してある中身の形が違います".to_owned())
        })
    }

    fn write(&self, parts: Vec<(String, Option<Vec<u8>>)>) -> WriteRequest {
        let parts = parts.into_iter().map(|(name, bytes)| {
            let bytes = bytes.map(|bytes| js_sys::Uint8Array::from(&bytes[..]).into());
            js_sys::Array::of2(&name.into(), &bytes.unwrap_or(JsValue::UNDEFINED))
        });
        let writing = JsFuture::from(self.disk.write(parts.collect()));
        Box::pin(async move { writing.await.map(|_| ()).map_err(message) })
    }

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
        let started = file
            .starts_with("NotoSans")
            .then(|| self.gothic.take())
            .flatten();
        let path = format!("{}/{file}", self.fonts);
        Box::pin(async move { read(started, &path).await.map_err(message) })
    }
}

/// JavaScript のエラーの説明。
fn message(error: JsValue) -> String {
    match error.dyn_ref::<js_sys::Error>() {
        Some(error) => String::from(error.message()),
        None => format!("{error:?}"),
    }
}

/// もう取り始めていればその続きを、そうでなければ `path` を取る。
async fn read(started: Option<Promise>, path: &str) -> Result<Vec<u8>, JsValue> {
    let request = match started {
        Some(request) => request,
        None => {
            let window = web_sys::window().ok_or("window がありません")?;
            window.fetch_with_str(path)
        }
    };
    let response: web_sys::Response = JsFuture::from(request).await?.dyn_into()?;
    if !response.ok() {
        return Err(response.status().into());
    }
    let bytes = JsFuture::from(response.array_buffer()?).await?;
    Ok(js_sys::Uint8Array::new(&bytes).to_vec())
}
