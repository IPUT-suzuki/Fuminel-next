//! 端末ごとの入口（`apps/*`）に任せること。

use std::{pin::Pin, rc::Rc};

use async_channel::Receiver;
use gpui::{App, AsyncApp, Global};

/// 端末に頼んだことの返事。失敗したら、その説明。
pub type Request<T> = Pin<Box<dyn Future<Output = Result<T, String>>>>;

/// 読み込んでいるフォント。
pub type FontRequest = Request<Vec<u8>>;

/// 残してある中身の、名前と中身。
pub type ReadRequest = Request<Vec<(String, Vec<u8>)>>;
pub type WriteRequest = Request<()>;
/// 残すものの、名前と中身。`None` は消す。
pub type Written = (String, Option<Vec<u8>>);

/// 端末ごとに違う、覚えておく場所とフォントの置き場所と、通信。
pub trait Host {
    /// 作品などの中身のうち、名前が `prefix` で始まるものを、すべて読む。
    fn read(&self, prefix: &str) -> ReadRequest;
    /// 作品などの中身を残す。全部を残すか、1つも残さないかのどちらかにする。
    ///
    /// `after` の名前の所に、その中身が残っているときだけ残す。違えば、同じ端末のほかの画面が先に残しているので、
    /// 1つも残さずに `false` を返す。残したら、ほかの画面で [`crate::written`] を呼ぶ。
    ///
    /// 画面を閉じる直前にも呼ぶので、返したものを待たなくても始める。先に呼んだものを先に残す。
    fn write(&self, parts: Vec<Written>, after: (String, Option<Vec<u8>>)) -> Request<bool>;
    /// まだ残し終えていない変更を、画面が閉じても残る所に控える。`None` は消す。
    ///
    /// 画面を閉じる直前に呼ぶので、返すまでに控え終える。
    fn jot(&self, name: &str, draft: Option<&[u8]>);
    /// 控えのうち、名前が `prefix` で始まるもの。
    fn jotted(&self, prefix: &str) -> Vec<(String, Vec<u8>)>;
    /// 作品などの中身のうち、名前が `prefixes` のどれかで始まるものを、まとめて消す。
    fn erase(&self, prefixes: Vec<String>) -> WriteRequest;
    /// 残した作品を勝手に消さないように、ブラウザなどに頼む。約束されたら `true`。
    fn lasts(&self) -> Request<bool>;
    /// ログインのしかたが変わったので、同じ端末のほかの画面を開き直す。
    fn reopen_others(&self);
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

/// 残した作品を勝手に消さないと、約束された。
struct Lasting;

impl Global for Lasting {}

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

/// 残した作品を勝手に消さないように頼む。
pub(crate) fn ask_to_last(cx: &AsyncApp) {
    let asking = cx.update(|cx| get(cx).lasts());
    cx.spawn(async move |cx| {
        if asking.await == Ok(true) {
            cx.update(|cx| cx.set_global(Lasting));
        }
    })
    .detach();
}

/// 残した作品が、勝手に消されることは無い。
pub(crate) fn is_lasting(cx: &App) -> bool {
    cx.has_global::<Lasting>()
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
pub(crate) fn write(parts: Vec<Written>, after: Written, cx: &App) -> Request<bool> {
    let shelf = &cx.global::<Shelf>().0;
    let place = |(name, bytes)| (format!("{shelf}{name}"), bytes);
    get(cx).write(parts.into_iter().map(place).collect(), place(after))
}

/// いまのアカウントの変更を控える。
pub(crate) fn jot(name: &str, draft: Option<&[u8]>, cx: &App) {
    let shelf = &cx.global::<Shelf>().0;
    get(cx).jot(&format!("{shelf}{name}"), draft);
}

/// いまのアカウントの控えのうち、名前が `prefix` で始まるもの。
pub(crate) fn jotted(prefix: &str, cx: &App) -> Vec<(String, Vec<u8>)> {
    let shelf = &cx.global::<Shelf>().0;
    let mut drafts = get(cx).jotted(&format!("{shelf}{prefix}"));
    for (name, _) in &mut drafts {
        name.drain(..shelf.len());
    }
    drafts
}

/// ほかの画面が残したもののうち、いまのアカウントのもの。
pub(crate) fn own(parts: Vec<Written>, cx: &App) -> Vec<Written> {
    let Some(Shelf(shelf)) = cx.try_global() else {
        return Vec::new();
    };
    let own = |(name, bytes): Written| Some((name.strip_prefix(shelf)?.to_owned(), bytes));
    parts.into_iter().filter_map(own).collect()
}

/// いまのアカウントの中身のうち、名前が `prefixes` のどれかで始まるものを、控えも含めて消す。
pub(crate) fn erase<S: AsRef<str>>(prefixes: &[S], cx: &App) -> WriteRequest {
    let shelf = &cx.global::<Shelf>().0;
    let prefixes = prefixes.iter().map(AsRef::as_ref);
    let drafts = prefixes.clone().flat_map(|prefix| jotted(prefix, cx));
    drafts.for_each(|(name, _)| jot(&name, None, cx));
    get(cx).erase(prefixes.map(|prefix| format!("{shelf}{prefix}")).collect())
}

/// いまのアカウントの中身を、端末からすべて消す。
pub(crate) fn erase_all(prefixes: &[&str], cx: &App) -> WriteRequest {
    let host = get(cx);
    let shelf = cx.global::<Shelf>().0.clone();
    let erasing = erase(prefixes, cx);
    Box::pin(async move {
        erasing.await?;
        // ほかのアカウントが、消した所を自分のものとして使い始めないようにする。
        if shelf.is_empty() {
            host.save(OWNER, "-");
        }
        Ok(())
    })
}
