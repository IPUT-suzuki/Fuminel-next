//! Web 版の入口。`www/main.js` が [`start`] を呼ぶ。
#![cfg(target_family = "wasm")]

use std::{cell::RefCell, rc::Rc};

use fuminel_app::{FontRequest, Host, Line, Picked, ReadRequest, Request, WriteRequest, Written};
use gpui::{App, Application, AsyncApp, BgraImage};
use gpui_platform_web::{CanvasFontFallback, WebBackendPreference, WebPlatform};
use js_sys::Promise;
use wasm_bindgen::{JsCast, prelude::*};
use wasm_bindgen_futures::{JsFuture, future_to_promise, spawn_local};

/// 値は `localStorage` に、作品は IndexedDB に残し、フォントは配信元から取る。
struct Browser {
    /// フォントを置いてある所。
    fonts: String,
    /// `www/main.js` が先に取り始めたゴシック。使えるのは一度だけ。
    gothic: RefCell<Option<Promise>>,
    disk: Disk,
    keys: Keys,
    net: Net,
    image: Image,
}

#[wasm_bindgen]
extern "C" {
    /// `www/disk.js` の、作品などの中身を残す場所。
    #[wasm_bindgen(js_name = Disk)]
    pub type Disk;

    #[wasm_bindgen(method)]
    fn read(this: &Disk, prefix: &str) -> Promise;

    #[wasm_bindgen(method)]
    fn names(this: &Disk) -> Promise;

    #[wasm_bindgen(method)]
    fn write(this: &Disk, parts: js_sys::Array, name: &str, before: JsValue) -> Promise;

    #[wasm_bindgen(method)]
    fn erase(this: &Disk, prefixes: Vec<String>) -> Promise;

    #[wasm_bindgen(method)]
    fn lasts(this: &Disk) -> Promise;

    #[wasm_bindgen(method, js_name = reopenOthers)]
    fn reopen_others(this: &Disk);

    /// `www/keys.js` の、鍵とログインの印を残す場所。
    #[wasm_bindgen(js_name = Keys)]
    pub type Keys;

    #[wasm_bindgen(method)]
    fn all(this: &Keys) -> Promise;

    #[wasm_bindgen(method)]
    fn keep(this: &Keys, name: &str, bytes: JsValue) -> Promise;

    /// `www/net.js` にあるもの。
    #[wasm_bindgen(js_name = Net)]
    pub type Net;

    #[wasm_bindgen(method)]
    fn address(this: &Net) -> String;

    #[wasm_bindgen(method)]
    fn arrival(this: &Net) -> String;

    #[wasm_bindgen(method)]
    fn label(this: &Net) -> String;

    #[wasm_bindgen(method)]
    fn download(this: &Net, file: &str, text: &str);

    #[wasm_bindgen(method)]
    fn print(this: &Net, title: &str, words: Vec<String>, text: &str);

    #[wasm_bindgen(method)]
    fn ask(this: &Net, url: &str, headers: js_sys::Array, body: Option<&str>) -> Promise;

    #[wasm_bindgen(method)]
    fn put(this: &Net, url: &str, bytes: Vec<u8>) -> Promise;

    #[wasm_bindgen(method)]
    fn get(this: &Net, url: &str) -> Promise;

    #[wasm_bindgen(method, getter, js_name = Line)]
    fn line(this: &Net) -> js_sys::Function;

    #[wasm_bindgen(js_name = Line)]
    type Socket;

    #[wasm_bindgen(method, getter)]
    fn opened(this: &Socket) -> Promise;

    #[wasm_bindgen(method)]
    fn send(this: &Socket, bytes: &[u8]);

    #[wasm_bindgen(method)]
    fn close(this: &Socket);

    /// `www/image.js` にあるもの。
    #[wasm_bindgen(js_name = Image)]
    pub type Image;

    #[wasm_bindgen(method)]
    fn pick(this: &Image, side: u32) -> Promise;

    #[wasm_bindgen(method)]
    fn decode(this: &Image, bytes: Vec<u8>) -> Promise;
}

/// 捨てると切れる接続。
struct Connection {
    socket: Socket,
    _hear: Closure<dyn Fn(js_sys::Uint8Array)>,
    _end: Closure<dyn Fn()>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.socket.close();
    }
}

thread_local! {
    /// 画面の外から呼ばれたときに使う。
    static APP: RefCell<Option<AsyncApp>> = const { RefCell::new(None) };
}

/// まだ残していない変更を、すべて残す。残し終えたら解決する promise を返す。
#[wasm_bindgen]
pub fn flush() -> Promise {
    wait(fuminel_app::flush)
}

/// 画面が見えているかを伝える。隠れたら [`flush`] と同じことをし、クラウドにも送る。
#[wasm_bindgen]
pub fn set_visible(visible: bool) -> Promise {
    wait(move |cx| fuminel_app::set_visible(visible, cx))
}

/// ほかのタブが端末に残したものを伝える。
#[wasm_bindgen]
pub fn written(parts: js_sys::Array, before: JsValue) {
    let part = |part: JsValue| {
        let part = js_sys::Array::from(&part);
        Some((part.get(0).as_string()?, bytes(part.get(1))))
    };
    let parts = parts.into_iter().filter_map(part).collect();
    if let Some(app) = APP.with_borrow(Clone::clone) {
        app.update(|cx| fuminel_app::written(parts, bytes(before), cx));
    }
}

/// 端末に残せていないものがある。
#[wasm_bindgen]
pub fn is_failed() -> bool {
    let app = APP.with_borrow(Clone::clone);
    app.is_some_and(|app| app.update(fuminel_app::is_failed))
}

/// ほかのタブが `localStorage` に残した設定か控えの名前を伝える。
#[wasm_bindgen]
pub fn setting_changed(key: &str) {
    if key.starts_with(DRAFT) {
        if let Some(app) = APP.with_borrow(Clone::clone) {
            app.update(fuminel_app::jotted);
        }
        return;
    }
    if let (Some(app), Some(key)) = (APP.with_borrow(Clone::clone), key.strip_prefix(PREFIX)) {
        app.update(|cx| fuminel_app::setting_changed(key, cx));
    }
}

fn wait(start: impl FnOnce(&mut App) -> Vec<WriteRequest>) -> Promise {
    let app = APP.with_borrow(Clone::clone);
    let writing = app.map(|app| app.update(start)).unwrap_or_default();
    future_to_promise(async move {
        for write in writing {
            write.await?;
        }
        Ok(JsValue::UNDEFINED)
    })
}

/// 画面を開く。開き終えたら `opened` を呼び、開けなければ理由を渡す。
#[wasm_bindgen]
pub fn start(
    fonts: String,
    gothic: Promise,
    disk: Disk,
    keys: Keys,
    net: Net,
    image: Image,
    opened: js_sys::Function,
) {
    gpui_platform::web_init();
    // 同梱の書体に無い漢字は、分けた書体（`fuminel_app` の rare.rs）が届くまで、ブラウザの書体で描く。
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
                    keys,
                    net,
                    image,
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

/// `localStorage` の名前の頭。
const PREFIX: &str = "fuminel.";
/// 控えの名前の頭。
const DRAFT: &str = "fuminel-draft.";

fn storage_key(key: &str) -> String {
    format!("{PREFIX}{key}")
}

/// 貼り付けかドロップで、資料が受け取れたときだけ通常のテキスト貼り付けを止める。
#[wasm_bindgen]
pub fn receive_image(read: js_sys::Function, x: Option<f32>, y: Option<f32>) -> bool {
    let Some(app) = APP.with_borrow(Clone::clone) else {
        return false;
    };
    let at = x.zip(y).map(|(x, y)| gpui::point(gpui::px(x), gpui::px(y)));
    app.try_update(|cx| {
        fuminel_app::receive_image(
            at,
            |side| match read.call1(&JsValue::NULL, &side.into()) {
                Ok(value) => picked(Promise::resolve(&value)),
                Err(err) => Box::pin(async move { Err(message(err)) }),
            },
            cx,
        )
    })
    .unwrap_or(false)
}

fn picked(promise: Promise) -> Request<Option<Picked>> {
    let picking = JsFuture::from(promise);
    Box::pin(async move {
        let picked = picking.await.map_err(message)?;
        if picked.is_undefined() {
            return Ok(None);
        }
        let picked = js_sys::Array::from(&picked);
        let side = |at| picked.get(at).as_f64().unwrap_or_default() as u32;
        Ok(Some(Picked {
            bytes: bytes(picked.get(0)).unwrap_or_default(),
            width: side(1),
            height: side(2),
        }))
    })
}

impl Host for Browser {
    fn read(&self, prefix: &str) -> ReadRequest {
        parts(self.disk.read(prefix))
    }

    fn names(&self) -> Request<Vec<String>> {
        let reading = JsFuture::from(self.disk.names());
        Box::pin(async move {
            let names = js_sys::Array::from(&reading.await.map_err(message)?);
            Ok(names.iter().filter_map(|name| name.as_string()).collect())
        })
    }

    fn write(&self, parts: Vec<Written>, after: Written) -> Request<bool> {
        let parts = parts.into_iter();
        let parts = parts.map(|(name, bytes)| js_sys::Array::of2(&name.into(), &value(bytes)));
        let writing = self.disk.write(parts.collect(), &after.0, value(after.1));
        let writing = JsFuture::from(writing);
        Box::pin(async move { writing.await.map(|done| done.is_truthy()).map_err(message) })
    }

    // IndexedDB に残し終える前に、ページが無くなることがある。`localStorage` なら、すぐに書き終わる。
    fn jot(&self, name: &str, draft: Option<&[u8]>) -> bool {
        let (name, storage) = (format!("{DRAFT}{name}"), storage());
        let done = storage.is_some_and(|storage| match draft {
            Some(draft) => storage.set_item(&name, &to_hex(draft)).is_ok(),
            None => storage.remove_item(&name).is_ok(),
        });
        if !done {
            web_sys::console::warn_1(&"書いたものを控えられませんでした".into());
        }
        done
    }

    fn jotted(&self, prefix: &str) -> Vec<(String, Vec<u8>)> {
        let Some(storage) = storage() else {
            return Vec::new();
        };
        let names =
            (0..storage.length().unwrap_or_default()).filter_map(|at| storage.key(at).ok()?);
        let drafts = names.filter_map(|name| {
            let short = name.strip_prefix(DRAFT)?;
            let draft = short.starts_with(prefix).then(|| storage.get_item(&name));
            Some((short.to_owned(), from_hex(&draft?.ok()??)?))
        });
        drafts.collect()
    }

    fn erase(&self, prefixes: Vec<String>) -> WriteRequest {
        let erasing = JsFuture::from(self.disk.erase(prefixes));
        Box::pin(async move { erasing.await.map(|_| ()).map_err(message) })
    }

    fn lasts(&self) -> Request<bool> {
        let asking = JsFuture::from(self.disk.lasts());
        Box::pin(async move { asking.await.map(|lasts| lasts.is_truthy()).map_err(message) })
    }

    fn reopen_others(&self) {
        self.disk.reopen_others();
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

    fn font(&self, file: &str) -> FontRequest {
        let started = file
            .starts_with("NotoSans")
            .then(|| self.gothic.take())
            .flatten();
        let path = format!("{}/{file}", self.fonts);
        Box::pin(async move { read(started, &path).await.map_err(message) })
    }

    fn kept(&self) -> ReadRequest {
        parts(self.keys.all())
    }

    fn keep(&self, name: &str, secret: Option<Vec<u8>>) -> WriteRequest {
        let keeping = JsFuture::from(self.keys.keep(name, value(secret)));
        Box::pin(async move { keeping.await.map(|_| ()).map_err(message) })
    }

    fn fetch(
        &self,
        url: &str,
        headers: &[(&str, String)],
        body: Option<&str>,
    ) -> Request<(u16, String)> {
        let headers = headers
            .iter()
            .map(|(name, value)| js_sys::Array::of2(&(*name).into(), &value.into()));
        let asking = JsFuture::from(self.net.ask(url, headers.collect(), body));
        Box::pin(async move {
            let answer = js_sys::Array::from(&asking.await.map_err(message)?);
            let status = answer.get(0).as_f64().unwrap_or_default() as u16;
            Ok((status, answer.get(1).as_string().unwrap_or_default()))
        })
    }

    fn put(&self, url: &str, bytes: Vec<u8>) -> Request<u16> {
        let putting = JsFuture::from(self.net.put(url, bytes));
        Box::pin(async move {
            let status = putting.await.map_err(message)?;
            Ok(status.as_f64().unwrap_or_default() as u16)
        })
    }

    fn get(&self, url: &str) -> Request<(u16, Vec<u8>)> {
        let getting = JsFuture::from(self.net.get(url));
        Box::pin(async move {
            let answer = js_sys::Array::from(&getting.await.map_err(message)?);
            let status = answer.get(0).as_f64().unwrap_or_default() as u16;
            Ok((status, bytes(answer.get(1)).unwrap_or_default()))
        })
    }

    fn pick_image(&self, side: u32) -> Request<Option<Picked>> {
        picked(self.image.pick(side))
    }

    fn decode_image(&self, image: Vec<u8>) -> Request<BgraImage> {
        let decoding = JsFuture::from(self.image.decode(image));
        Box::pin(async move {
            let decoded = js_sys::Array::from(&decoding.await.map_err(message)?);
            let side = |at| decoded.get(at).as_f64().unwrap_or_default() as u32;
            let mut pixels = bytes(decoded.get(2)).unwrap_or_default();
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
            let image = BgraImage::from_bgra(side(0), side(1), pixels);
            image.map_err(|error| error.to_string())
        })
    }

    fn dial(&self) -> Request<Line> {
        let (sender, heard) = async_channel::unbounded();
        let ending = sender.clone();
        let hear = Closure::<dyn Fn(js_sys::Uint8Array)>::new(move |bytes: js_sys::Uint8Array| {
            let _ = sender.try_send(bytes.to_vec());
        });
        let end = Closure::<dyn Fn()>::new(move || {
            ending.close();
        });
        let handlers = js_sys::Array::of2(hear.as_ref(), end.as_ref());
        let socket = js_sys::Reflect::construct(&self.net.line(), &handlers);
        Box::pin(async move {
            let connection = Connection {
                socket: socket.map_err(message)?.unchecked_into(),
                _hear: hear,
                _end: end,
            };
            JsFuture::from(connection.socket.opened())
                .await
                .map_err(message)?;
            Ok(Line {
                send: Box::new(move |bytes| connection.socket.send(&bytes)),
                heard,
            })
        })
    }

    fn visit(&self, url: &str) {
        let url = url.to_owned();
        // 移る前に、ブラウザがその場で `is_failed` を呼ぶ。いまの処理が終わってから移らないと、二重に借りて落ちる。
        spawn_local(async move {
            if let Some(window) = web_sys::window() {
                let _ = window.location().set_href(&url);
            }
        });
    }

    fn address(&self) -> String {
        self.net.address()
    }

    fn arrival(&self) -> String {
        self.net.arrival()
    }

    fn download(&self, file: &str, text: &str) {
        self.net.download(file, text);
    }

    fn print(&self, title: &str, words: &[&str], text: &str) {
        let words = words.iter().map(|word| word.to_string()).collect();
        self.net.print(title, words, text);
    }

    fn label(&self) -> String {
        self.net.label()
    }
}

/// `localStorage` には文だけを残せる。
fn to_hex(bytes: &[u8]) -> String {
    let digit = |four: u8| char::from(b"0123456789abcdef"[usize::from(four)]);
    let digits = bytes.iter().flat_map(|byte| [byte >> 4, byte & 15]);
    digits.map(digit).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    let pairs = text.as_bytes().chunks(2);
    let byte = |pair: &[u8]| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok();
    pairs.map(byte).collect()
}

/// 残すものの、JavaScript での形。無ければ `undefined`。
fn value(bytes: Option<Vec<u8>>) -> JsValue {
    let bytes = bytes.map(|bytes| js_sys::Uint8Array::from(&bytes[..]).into());
    bytes.unwrap_or(JsValue::UNDEFINED)
}

fn bytes(value: JsValue) -> Option<Vec<u8>> {
    let bytes: js_sys::Uint8Array = value.dyn_into().ok()?;
    Some(bytes.to_vec())
}

/// `[名前, 中身]` の並びを読む。
fn parts(reading: Promise) -> ReadRequest {
    let reading = JsFuture::from(reading);
    Box::pin(async move {
        let parts = reading.await.map_err(message)?;
        let part = |part: JsValue| {
            let part: js_sys::Array = part.dyn_into().ok()?;
            Some((part.get(0).as_string()?, bytes(part.get(1))?))
        };
        let parts = js_sys::Array::from(&parts).into_iter().map(part);
        parts
            .collect::<Option<_>>()
            .ok_or_else(|| "残してある中身の形が違います".to_owned())
    })
}

/// JavaScript のエラーの説明。
fn message(error: JsValue) -> String {
    match error.dyn_ref::<js_sys::Error>() {
        // 説明の無いエラーもある。画面に出すので、種類の無いものの「Error: 」は外す。
        Some(error) => {
            let text = String::from(error.to_string());
            text.strip_prefix("Error: ").unwrap_or(&text).to_owned()
        }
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
