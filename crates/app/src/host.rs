//! 端末ごとの入口（`apps/*`）に任せること。

use std::{pin::Pin, rc::Rc};

use async_channel::Receiver;
use gpui::{App, Global};

/// 端末に頼んだことの返事。失敗したら、その説明。
pub type Request<T> = Pin<Box<dyn Future<Output = Result<T, String>>>>;

/// 読み込んでいるフォント。
pub type FontRequest = Request<Vec<u8>>;

/// 残してある中身の、名前と中身。
pub type ReadRequest = Request<Vec<(String, Vec<u8>)>>;
pub type WriteRequest = Request<()>;

/// 端末ごとに違う、覚えておく場所とフォントの置き場所と、通信。
pub trait Host {
    /// 作品などの中身のうち、名前が `prefix` で始まるものを、すべて読む。
    fn read(&self, prefix: &str) -> ReadRequest;
    /// 作品などの中身を残す。`None` は消す。全部を残すか、1つも残さないかのどちらかにする。
    ///
    /// 画面を閉じる直前にも呼ぶので、返したものを待たなくても始める。先に呼んだものを先に残す。
    fn write(&self, parts: Vec<(String, Option<Vec<u8>>)>) -> WriteRequest;
    /// [`Host::save`] で残した設定。
    fn load(&self, key: &str) -> Option<String>;
    /// この端末に設定を残す。
    fn save(&self, key: &str, value: &str);
    /// 同梱の日本語フォントを読む。大きいので、画面を開くのと並べて読むか、使うときに読む。
    fn font(&self, file: &'static str) -> FontRequest;

    /// [`Host::keep`] で残した鍵やログインの印を、すべて読む。
    fn kept(&self) -> ReadRequest;
    /// 鍵やログインの印を、その端末でいちばん守られた所に残す。`None` は消す。
    fn keep(&self, name: &str, secret: Option<Vec<u8>>) -> WriteRequest;
    /// HTTP で頼む。`body` があれば POST にする。`url` に `/` で始まるものを渡すと、Fuminel のサーバーに頼む。
    /// 返事の番号と中身を返す。
    fn fetch(
        &self,
        url: &str,
        headers: &[(&str, String)],
        body: Option<&str>,
    ) -> Request<(u16, String)>;
    /// Fuminel のサーバーの `/sync` に、WebSocket でつなぐ。
    fn dial(&self) -> Request<Line>;
    /// ログインのために、ほかのページへ移る。終わると [`Host::address`] に戻ってくる。
    fn visit(&self, url: &str);
    /// Fuminel を開くアドレス。
    fn address(&self) -> String;
    /// 開いたときのアドレスの、[`Host::address`] より後ろ。1度だけ返し、アドレスから消す。
    fn arrival(&self) -> String;
    /// 文を `file` という名前のファイルにして、利用者に渡す。
    fn download(&self, file: &str, text: &str);
    /// ほかの端末の画面に出す、この端末の名前。
    fn label(&self) -> String;
}

/// サーバーとつながっている1本の線。
pub struct Line {
    /// 1つ送る。捨てると切れる。
    pub send: Box<dyn Fn(Vec<u8>)>,
    /// 届いたもの。切れると終わる。
    pub heard: Receiver<Vec<u8>>,
}

/// どこからでも使えるように、起動するときに置く。
struct Shared(Rc<dyn Host>);

impl Global for Shared {}

/// いまのアカウントの中身に付ける、名前の頭。1つの端末で、いくつものアカウントを使っても混ざらないようにする。
#[derive(Default)]
struct Shelf(String);

impl Global for Shelf {}

/// この端末で初めに使ったアカウントを残す名前。
const OWNER: &str = "owner";

pub(crate) fn set(host: Rc<dyn Host>, cx: &mut App) {
    cx.set_global(Shared(host));
    cx.set_global(Shelf::default());
}

pub(crate) fn get(cx: &App) -> Rc<dyn Host> {
    cx.global::<Shared>().0.clone()
}

/// 中身を残す場所を、このアカウントのものにする。初めのアカウントは、ログインする前からの中身を引き継ぐ。
pub(crate) fn use_shelf(account: &str, cx: &mut App) {
    let host = get(cx);
    let owner = host.load(OWNER);
    if owner.is_none() {
        host.save(OWNER, account);
    }
    let first = owner.is_none_or(|owner| owner == account);
    let shelf = match first {
        true => String::new(),
        false => format!("at-{account}/"),
    };
    cx.set_global(Shelf(shelf));
}

/// いまのアカウントの中身を読む。
pub(crate) fn read(prefix: &str, cx: &App) -> ReadRequest {
    let shelf = cx.global::<Shelf>().0.clone();
    let reading = get(cx).read(&format!("{shelf}{prefix}"));
    Box::pin(async move {
        let mut parts = reading.await?;
        for (name, _) in &mut parts {
            name.drain(..shelf.len());
        }
        Ok(parts)
    })
}

/// いまのアカウントの中身を残す。
pub(crate) fn write(parts: Vec<(String, Option<Vec<u8>>)>, cx: &App) -> WriteRequest {
    let shelf = &cx.global::<Shelf>().0;
    let parts = parts.into_iter();
    let parts = parts.map(|(name, bytes)| (format!("{shelf}{name}"), bytes));
    get(cx).write(parts.collect())
}

/// いまのアカウントの中身を、端末からすべて消す。
pub(crate) fn erase(prefixes: &[&str], cx: &App) -> WriteRequest {
    let host = get(cx);
    let shelf = cx.global::<Shelf>().0.clone();
    let reading: Vec<_> = prefixes
        .iter()
        .map(|prefix| host.read(&format!("{shelf}{prefix}")))
        .collect();
    Box::pin(async move {
        let mut parts = Vec::new();
        for reading in reading {
            let names = reading.await?.into_iter().map(|(name, _)| (name, None));
            parts.extend(names);
        }
        host.write(parts).await?;
        // ほかのアカウントが、消した所を自分のものとして使い始めないようにする。
        if shelf.is_empty() {
            host.save(OWNER, "-");
        }
        Ok(())
    })
}
