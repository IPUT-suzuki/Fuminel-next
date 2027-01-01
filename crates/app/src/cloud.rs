//! クラウドとの同期。承認済みの端末で、サーバーと1本の接続を保ち、開いている文書の変更をやり取りする。
//!
//! 変更はためてから送る。書く手が1秒止まったときと、書き続けている間の5秒ごとに、変えた所だけを送って残す。
//! ほかの端末も同じ文書を開いていれば、残す前の文も仮の文として流し、すぐに見せる。
//! 開いていない作品は、つながったときに1つずつ追いつかせる。

use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    time::Duration,
};

use async_channel::Receiver;
use fuminel_core::{Id, Parent, Replica};
use fuminel_crypto::{
    Recovery,
    pairing::{Answer, Approver, Request, Route, Scanned},
    sha256,
};
use fuminel_protocol::{
    Device, Doc, Image, ImageAnswer, Keys, Mark, Refusal, ToClient, ToServer, Usage,
};
use fuminel_sync::{
    Docs, Identity, LIBRARY, Trouble, doc_of,
    login::{Config, LoginError, Session},
};
use gpui::{
    App, AppContext, AsyncApp, Context, Entity, EventEmitter, FutureExt, Global, Subscription,
    Task, WeakEntity,
};
use web_time::Instant;

use crate::{
    document::{self, Document, Edited, Followed},
    host, images,
    login::{self, Backoff, Sender, Wire},
    status::Status,
};

/// 書く手が止まってから、送るまで待つ長さ。
const REST: Duration = Duration::from_secs(1);
/// 書き続けていても、これより長くは待たない。
const LONGEST: Duration = Duration::from_secs(5);
/// 日本語入力の変換が終わったかを確かめる間。
const COMPOSING: Duration = Duration::from_millis(200);
/// ほかの端末も開いているときに、書いている途中の文を流す間隔。
const FLOW: Duration = Duration::from_millis(100);
/// 書いた字数など、急がないもの。
const CALM: Duration = Duration::from_secs(30);
/// 同じ端末のほかの画面が送るはずの変更が、これだけたっても残っていたら、この画面が送る。
const ELSEWHERE: Duration = Duration::from_secs(10);
/// 端末に残し終えるのを待つ長さ。
const PATIENCE: Duration = Duration::from_secs(20);
/// 何も届かなければ、切れているとみなすまでの長さ。サーバーは45秒ごとに何かを送る。
const SILENCE: Duration = Duration::from_secs(100);
/// 画面が隠れてから、接続を切るまでの長さ。
const HIDDEN: Duration = Duration::from_secs(300);
/// これより長く隠れていたら、切れたのに気づいていないことがあるので、つなぎ直す。
const DOZED: Duration = Duration::from_secs(60);
/// 本人と確かめてから、また聞くまでの長さ。サーバーの期限（`PROOF_SECONDS`）より短くし、続きの操作が間に合うようにする。
const ASK_AGAIN: u64 = 600;
/// サーバーが、中身のほかに、まとまり1つの大きさとして数える分。
const ROW: u64 = 256;
/// 前に見た復元コードの照合値を残す名前。
pub(crate) const SEEN: &str = "recovery-";
/// 知っている端末を残す名前。
pub(crate) const KNOWN: &str = "devices-";
/// 文書ごとに、どこまで同期したかを残す名前。
pub(crate) const SYNCED: &str = "synced/";

/// 文書を、どこまで同期したか。
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Reach {
    /// この端末にある番号。
    seq: u64,
    /// まだ送っていない変更がある。
    pub pending: bool,
    /// その番号のまとまりの照合値。前の Fuminel が残した記録と、送っていない変更があるときの記録には無い。
    mark: Option<Mark>,
}

impl Reach {
    fn of(replica: &Replica) -> Self {
        let (seq, pending) = (replica.seq(), replica.is_pending());
        let mark = replica.trace(seq).filter(|_| !pending);
        Self { seq, pending, mark }
    }
}

/// 文書ごとの、どこまで同期したか。
#[derive(Default)]
pub(crate) struct Synced(HashMap<Doc, Reach>);

impl Global for Synced {}

/// いまのアカウントのクラウド。使わなければ `None`。
#[derive(Default)]
struct Current(Option<Entity<Cloud>>);

impl Global for Current {}

pub(crate) fn get(cx: &App) -> Option<Entity<Cloud>> {
    cx.try_global::<Current>()?.0.clone()
}

/// サーバーの時計が、この端末の時計より進んでいる長さ（ミリ秒）。
struct Ahead(i64);

impl Global for Ahead {}

/// いまの時刻（1970年からのミリ秒）。つないだことがあれば、サーバーの時計に合わせる。
pub(crate) fn now(cx: &App) -> u64 {
    let ahead = cx.try_global::<Ahead>().map_or(0, |ahead| ahead.0);
    crate::library::now().saturating_add_signed(ahead)
}

/// 文書を開いたので、同期を始める。
pub(crate) fn watch(name: &str, document: &Entity<Document>, cx: &mut App) {
    if let (Some(cloud), Some(doc)) = (get(cx), doc_of(name)) {
        cloud.update(cx, |cloud, cx| cloud.watch(doc, document, cx));
    }
}

/// クラウドを使うのに、まだ1度も同期していない文書か。
pub(crate) fn is_unknown(name: &str, cx: &App) -> bool {
    let known = |doc| cx.global::<Synced>().0.contains_key(&doc);
    get(cx).is_some() && !doc_of(name).is_some_and(known)
}

/// 文書の同期が終わっている。つながっていなければ、送っていない変更が無い。
pub(crate) fn is_done(name: &str, replica: &Replica, cx: &App) -> bool {
    let (Some(cloud), Some(doc)) = (get(cx), doc_of(name)) else {
        return true;
    };
    let cloud = cloud.read(cx);
    match cloud.sender {
        Some(_) => cloud.docs.is_settled(doc, replica),
        None => !replica.is_pending(),
    }
}

/// 文書と一緒に残す、どこまで同期したかの記録。
pub(crate) fn note(name: &str, replica: &Replica, cx: &mut App) -> (String, Option<Vec<u8>>) {
    let at = Reach::of(replica);
    if let Some(doc) = doc_of(name) {
        cx.default_global::<Synced>().0.insert(doc, at);
    }
    let mark = at.mark.as_ref().map_or(&[][..], |mark| mark);
    let bytes = [&at.seq.to_be_bytes()[..], &[u8::from(at.pending)], mark].concat();
    (format!("{SYNCED}{name}"), Some(bytes))
}

/// 記録を読む。
async fn read_synced(cx: &AsyncApp) -> Result<Synced, String> {
    let parts = cx.update(|cx| host::read(SYNCED, cx)).await?;
    let parts = parts.iter();
    let parts = parts.filter_map(|(name, bytes)| read_note(name, bytes));
    Ok(Synced(parts.collect()))
}

/// 文書の番号と、記録の中身。
pub(crate) fn read_note(name: &str, bytes: &[u8]) -> Option<(Doc, Reach)> {
    let (seq, rest) = bytes.split_first_chunk()?;
    let (pending, mark) = rest.split_first()?;
    let at = Reach {
        seq: u64::from_be_bytes(*seq),
        pending: *pending == 1,
        mark: mark.try_into().ok(),
    };
    Some((doc_of(name.strip_prefix(SYNCED)?)?, at))
}

/// 同じ端末のほかの画面が残した記録を写す。記録でなければ `false`。
pub(crate) fn noted(name: &str, bytes: &[u8], cx: &mut App) -> bool {
    let Some((doc, at)) = read_note(name, bytes) else {
        return false;
    };
    cx.default_global::<Synced>().0.insert(doc, at);
    if let Some(cloud) = get(cx) {
        cloud.update(cx, |cloud, cx| cloud.look_after(cx));
    }
    true
}

/// 画面の側に頼むこと。
pub(crate) enum CloudEvent {
    /// 開いていない作品に、新しい変更がある。読んで、同期が終わるまで持っておいてもらう。
    Behind(Id),
    /// 開いた文書の同期が、いったん終わった。
    Settled,
    /// この端末では、もう開けない。
    Left(Leaving),
}

/// 開けなくなった理由。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Leaving {
    /// `true` なら、この端末の作品も消す。
    SignedOut(bool),
    /// ほかの端末から外された。
    Removed,
    /// この端末から、アカウントを削除した。
    Deleted,
    /// アカウントの削除を頼んだが、済んだかを確かめられない。
    Unsure,
    /// ほかの端末から、アカウントが削除された。
    DeletedElsewhere,
}

/// アカウントの削除を頼んだあとの様子。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Deletion {
    /// 返事を待っている。
    Asked,
    /// 返事が届く前に切れた。つなぎ直せば、済んだかが分かる。
    Cut,
    /// 届いていなかった。もう一度頼むかは、利用者が決める。
    Undone,
}

/// 切れたログインを、やり直してもらう。画面のいちばん外側まで送る。
pub(crate) struct LogInAgain;

/// 同期が止まっていて、利用者に直してもらうこと。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Halt {
    /// ログインが切れた。
    Login,
    /// 画面が古い。
    Outdated,
    /// クラウドに、この端末の登録が無い。外されたとは限らないので、鍵は消さない。
    Unknown,
}

/// まだ送っていない画像。
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Unsent {
    #[default]
    Nothing,
    Some,
    /// 容量がいっぱいで送れない。
    Full,
}

/// 開いている文書。
struct Watched {
    document: WeakEntity<Document>,
    /// 次に送る時刻。
    push: Option<Push>,
    /// 書いている途中の文を、これから流す。
    flow: Option<Task<()>>,
    /// 終わりに流した時刻。
    flowed: Option<Instant>,
    /// 送るまとまりを、端末に残している。
    staging: bool,
    /// 前に送ったものの返事が届いたら、すぐ次を送る。
    waiting: bool,
    /// つないでから、1度は続きを受け取り終えた。
    settled: bool,
    /// 変換が終わったら、続きを頼む。
    opening: Option<Task<()>>,
    _events: [Subscription; 3],
}

struct Push {
    at: Instant,
    /// 書き続けていても、この時刻には送る。
    limit: Instant,
    urgent: bool,
    _timer: Task<()>,
}

/// 新しい端末を承認している途中。
pub(crate) struct Approving {
    approver: Approver,
    pub label: String,
    pub stage: Stage,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Stage {
    /// QR を読んでもらうのを待っている。
    Scan,
    /// 番号が出るのを待っている。
    Wait,
    /// 番号を入力してもらう。前に違っていれば、あと何回か。
    Enter(Option<u8>),
    /// QR を読んだので、加えるかを聞く。
    Confirm,
    /// サーバーの返事を待っている。
    Sent,
    Approved,
    Failed,
    /// 同じ番号の端末が、もう登録されている。
    Taken,
}

/// ボタンを押したときに、クラウドにすること。
pub(crate) type Act = Box<dyn Fn(&mut Cloud, &mut Context<Cloud>)>;

pub(crate) struct Cloud {
    config: Config,
    session: Session,
    identity: Identity,
    docs: Docs,
    watched: HashMap<Doc, Watched>,
    /// つながっていて、承認済みと認められた。
    sender: Option<Sender>,
    linking: Option<Task<()>>,
    halt: Option<Halt>,
    hidden: Option<(Instant, Task<()>)>,
    /// クラウドにある文書の、つないだときの番号。
    /// 番号と、分かっていれば、その番号のまとまりの照合値。
    heads: HashMap<Doc, (u64, Option<Mark>)>,
    /// これから追いつかせる作品と、いま追いつかせているもの。
    behind: VecDeque<Id>,
    fetching: Option<Id>,
    /// 追いつかせようとして、うまくいかなかった作品。
    stuck: HashSet<Doc>,
    /// 完全に消したことを本棚に残せたら、クラウドからも消す作品。
    erasing: BTreeSet<Doc>,
    /// ほかの画面が送らずに閉じた変更が無いかを、しばらくして確かめる。
    looking: Option<Task<()>>,
    /// クラウドに残ったと分かっている分だけを数える。
    pub usage: Option<Usage>,
    /// 送って、残ったという返事を待っているものの大きさ。
    sending: HashMap<Doc, u64>,
    pub devices: Vec<Device>,
    /// 復元コードで加わり、もう外れた端末。
    gone: Vec<Device>,
    /// 知らないうちに加わった端末の番号。
    strangers: Vec<u64>,
    recovery: Option<[u8; 32]>,
    pub asks: Vec<(Request, String)>,
    pub approving: Option<Approving>,
    /// 読んだ QR。つながったら、頼みと合わせる。
    scanned: Option<Scanned>,
    /// ログアウトか削除を頼み、返事を待っている。
    leaving: Option<Leaving>,
    /// 頼んだ削除が、届いていなかった。
    undone: bool,
    /// 復元コードを替えるように頼んだ。
    renewing: Option<[u8; 32]>,
    /// これから替える復元コード。新しい主鍵を渡す相手が届いたら、替える。
    words: Option<Recovery>,
    /// ほかの端末で、復元コードが替えられた。
    replaced: bool,
    /// 本人と確かめたときの印と、その時刻。つなぎ直したときに、また送る。
    proof: Option<(String, u64)>,
    /// 外すように頼んだ端末。新しい主鍵を渡す相手が届いたら、外す。
    removing: Option<u64>,
    /// 復元コードにも、新しい主鍵を渡せる。
    recoverable: bool,
    /// サーバーで画像を使える。1度もつながっていなければ、使えるものとする。
    takes_images: bool,
    /// 画像について頼み、返事を待っているもの。
    pictures: HashMap<Image, async_channel::Sender<ImageAnswer>>,
    /// [`crate::images`] が伝える。
    unsent_images: Unsent,
    /// 何本目の接続か。
    link: u64,
}

impl EventEmitter<CloudEvent> for Cloud {}

/// 切れたか、つながらなかったあと。
#[derive(PartialEq)]
enum After {
    Retry,
    Stop,
}

impl Cloud {
    /// このアカウントの中身を使い始める。本棚を読む前に呼ぶ。
    pub async fn start(
        config: Config,
        session: Session,
        identity: Identity,
        scanned: Option<Scanned>,
        cx: &AsyncApp,
    ) -> Result<Entity<Self>, String> {
        let name = login::account_name(&identity.account);
        host::use_shelf(&name, cx).await?;
        cx.update(|cx| document::set_device(identity.device, cx));
        let synced = read_synced(cx).await?;
        Ok(cx.update(|cx| {
            cx.set_global(synced);
            let cloud = cx.new(|cx| {
                let mut cloud = Self {
                    config,
                    session,
                    identity,
                    docs: Docs::default(),
                    watched: HashMap::new(),
                    sender: None,
                    linking: None,
                    halt: None,
                    hidden: None,
                    heads: HashMap::new(),
                    behind: VecDeque::new(),
                    fetching: None,
                    stuck: HashSet::new(),
                    erasing: BTreeSet::new(),
                    looking: None,
                    usage: None,
                    sending: HashMap::new(),
                    devices: Vec::new(),
                    gone: Vec::new(),
                    strangers: Vec::new(),
                    recovery: None,
                    asks: Vec::new(),
                    approving: None,
                    scanned,
                    leaving: None,
                    undone: false,
                    renewing: None,
                    words: None,
                    replaced: false,
                    proof: None,
                    removing: None,
                    recoverable: false,
                    takes_images: true,
                    pictures: HashMap::new(),
                    unsent_images: Unsent::Nothing,
                    link: 0,
                };
                cloud.connect(cx);
                cloud
            });
            cx.set_global(Current(Some(cloud.clone())));
            cloud
        }))
    }

    /// クラウドの使用をやめる。
    pub fn stop(cx: &mut App) {
        cx.set_global(Current(None));
        cx.set_global(Synced::default());
    }

    pub fn email(&self) -> &str {
        &self.session.email
    }

    pub fn me(&self) -> u64 {
        self.identity.device
    }

    pub fn is_connected(&self) -> bool {
        self.sender.is_some()
    }

    pub fn halt(&self) -> Option<Halt> {
        self.halt
    }

    /// 画面に出す、同期の様子。
    pub fn status(&self) -> Status {
        if self.halt.is_some() || self.trouble().is_some() || self.is_full() {
            return Status::Halted;
        }
        if self.sender.is_none() {
            return Status::Offline;
        }
        let busy = self.watched.iter().any(|(doc, watched)| {
            !watched.settled
                || watched.push.as_ref().is_some_and(|push| push.urgent)
                || watched.staging
                || self.docs.is_pushing(*doc)
        });
        match busy || self.fetching.is_some() {
            true => Status::Syncing,
            false => Status::Saved,
        }
    }

    /// 容量がいっぱいで、送れないものがある。
    pub fn is_full(&self) -> bool {
        self.unsent_images == Unsent::Full || self.watched.keys().any(|doc| self.docs.is_full(*doc))
    }

    pub fn trouble(&self) -> Option<Trouble> {
        self.watched.keys().find_map(|doc| self.docs.trouble(*doc))
    }

    /// 送って、返事を待っているものの大きさ。
    pub fn sending(&self) -> u64 {
        self.sending.values().sum()
    }

    /// 端末の作品をすべてクラウドに送り終えたと、確かめられないわけ。確かめられれば `None`。
    pub fn unsent(&self, cx: &App) -> Option<&'static str> {
        if self.sender.is_none() {
            return Some("つながっていないので、すべての作品を送り終えたかを確かめられません。");
        }
        if self.is_full() {
            return Some("クラウドの容量がいっぱいで、送っていない文か画像があります。");
        }
        if self.trouble().is_some() || !self.stuck.is_empty() {
            return Some("同期できない作品があります。");
        }
        if self.unsent_images != Unsent::Nothing {
            return Some("まだクラウドに送っていない画像があります。送り終えると、選べます。");
        }
        let library = self.watched.get(&LIBRARY);
        // つないでから、開いていない作品もすべて追いつかせ終えた。
        let caught_up = library.is_some_and(|library| library.settled)
            && self.behind.is_empty()
            && self.fetching.is_none();
        let kept = cx.global::<Synced>().0.values();
        let sent = self.watched.keys().all(|doc| {
            self.document(*doc)
                .is_none_or(|document| self.docs.is_settled(*doc, document.read(cx).replica()))
        });
        let drafted = !document::drafted(cx).is_empty() || !host::jotted("library/", cx).is_empty();
        let done = caught_up && sent && !drafted && kept.into_iter().all(|at| !at.pending);
        (!done).then_some("まだクラウドに送っていない文があります。送り終えると、選べます。")
    }

    fn send(&self, message: &ToServer) {
        if let Some(sender) = &self.sender {
            sender.send(message);
        }
    }

    // --- つなぐ ---

    /// いまの接続を捨てて、つなぎ直す。
    pub fn connect(&mut self, cx: &mut Context<Self>) {
        self.cut(cx);
        self.halt = None;
        self.linking = Some(cx.spawn(async move |cloud, cx| {
            let mut backoff = Backoff::new();
            loop {
                let start = Instant::now();
                if Self::talk(&cloud, cx).await == After::Stop {
                    return;
                }
                // すぐ切られ続けているときは、だんだん間をあける。
                if start.elapsed() > SILENCE {
                    backoff = Backoff::new();
                }
                cx.background_executor().timer(backoff.next()).await;
            }
        }));
    }

    /// 切れた。
    fn cut(&mut self, cx: &mut Context<Self>) {
        self.sender = None;
        self.docs.disconnect();
        self.fetching = None;
        self.behind.clear();
        self.stuck.clear();
        self.sending.clear();
        self.pictures.clear();
        (self.removing, self.words) = (None, None);
        for watched in self.watched.values_mut() {
            watched.push = None;
            watched.flow = None;
            watched.staging = false;
            watched.waiting = false;
            watched.settled = false;
            watched.opening = None;
        }
        // 続きが届かないので、ほかの端末が書いている途中の文は見せない。
        for doc in self.watched.keys() {
            if let Some(document) = self.document(*doc) {
                document.update(cx, |document, cx| {
                    document.sync(cx, Replica::clear_drafts);
                });
            }
        }
        if self
            .approving
            .as_ref()
            .is_some_and(|a| a.stage != Stage::Approved)
        {
            self.approving = None;
        }
        self.asks.clear();
        cx.notify();
    }

    pub fn set_online(&mut self, online: bool, cx: &mut Context<Self>) {
        match online {
            true if self.halt.is_none() && self.sender.is_none() => self.connect(cx),
            true => {}
            false => {
                self.linking = None;
                self.cut(cx);
            }
        }
    }

    /// 画面が隠れたら、しばらくして切る。戻ったら、つなぎ直す。
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if !visible {
            let timer = cx.background_executor().timer(HIDDEN);
            let cutting = cx.spawn(async move |cloud, cx| {
                timer.await;
                let _ = cloud.update(cx, |cloud, cx| {
                    cloud.linking = None;
                    cloud.cut(cx);
                });
            });
            self.hidden.get_or_insert((Instant::now(), cutting));
        } else if let Some((since, _)) = self.hidden.take()
            && self.halt.is_none()
            && (self.linking.is_none() || since.elapsed() > DOZED)
        {
            self.connect(cx);
        }
    }

    /// つないで、切れるまで届いたものを扱う。
    async fn talk(cloud: &WeakEntity<Self>, cx: &mut AsyncApp) -> After {
        let Ok((config, session)) =
            cloud.read_with(cx, |cloud, _| (cloud.config.clone(), cloud.session.clone()))
        else {
            return After::Stop;
        };
        let halt = |halt: Halt, cx: &mut AsyncApp| {
            let _ = cloud.update(cx, |cloud, cx| {
                cloud.halt = Some(halt);
                cx.notify();
            });
            After::Stop
        };
        let session = match login::fresh(&config, &session, 60, cx).await {
            Ok(session) => session,
            Err(LoginError::Ended) if Self::left(cloud, None, cx) => return After::Stop,
            Err(LoginError::Ended) => return halt(Halt::Login, cx),
            Err(_) => return After::Retry,
        };
        let token = session.access.clone();
        let _ = cloud.update(cx, |cloud, _| cloud.session = session);
        let proof = cloud.clone();
        let app = cx.clone();
        let hello = move |nonce: &[u8; 32]| {
            let hello = proof.read_with(&app, |cloud, _| cloud.identity.hello(nonce, token));
            hello.expect("つなぐ仕事は Cloud が持っている")
        };
        let (wire, first) = match Wire::open(hello, cx).await {
            Ok((wire, _, first)) => (wire, first),
            Err(_) => return After::Retry,
        };
        match first {
            ToClient::Refused(Refusal::Removed) => {
                Self::left(cloud, Some(Leaving::Removed), cx);
                return After::Stop;
            }
            ToClient::Refused(Refusal::Unknown) if Self::left(cloud, None, cx) => {
                return After::Stop;
            }
            ToClient::Refused(Refusal::Unknown) => return halt(Halt::Unknown, cx),
            ToClient::Refused(Refusal::Version) => return halt(Halt::Outdated, cx),
            ToClient::Refused(Refusal::Login) => {
                // 取り消されたか、端末の時計がずれている。印を取り直して、もう一度試す。
                let ended = cloud.update(cx, |cloud, _| {
                    std::mem::replace(&mut cloud.session.expires, 0) == 0
                });
                return match ended {
                    Ok(false) => After::Retry,
                    _ if Self::left(cloud, None, cx) => After::Stop,
                    _ => halt(Halt::Login, cx),
                };
            }
            ToClient::Welcome { ref keys, .. } => {
                let followed = cloud.update(cx, |cloud, cx| cloud.follow(keys, cx));
                match followed {
                    Ok(true) => {}
                    Ok(false) => return halt(Halt::Unknown, cx),
                    Err(_) => return After::Stop,
                }
            }
            _ => return After::Retry,
        }
        let welcomed = cloud.update(cx, |cloud, cx| {
            cloud.sender = Some(wire.sender.clone());
            cloud.link += 1;
            cloud.hear(first, cx);
        });
        if welcomed.is_err() {
            return After::Stop;
        }
        while let Some(message) = wire.next(SILENCE, cx).await {
            if cloud
                .update(cx, |cloud, cx| cloud.hear(message, cx))
                .is_err()
            {
                return After::Stop;
            }
        }
        match cloud.update(cx, |cloud, cx| cloud.cut(cx)) {
            Ok(()) => After::Retry,
            Err(_) => After::Stop,
        }
    }

    /// つなぎ直しを断られた。この端末で開けなくなったなら、`true` を返す。`why` は、断られた理由から分かること。
    ///
    /// 頼んだログアウトは、どの理由でも、済んだことにする。頼んだ削除は、返事ごとに違う。
    ///
    /// - `Deleted` が届いた：済んだ。このときだけ、端末の作品も消す
    /// - `Welcome`：届いていなかった。利用者に知らせ、もう一度頼むかを決めてもらう
    /// - `Removed`：アカウントは残っていて、ほかの端末から外された
    /// - `Unknown` か、ログイン切れ：確かめられない。アカウントが消えると外した端末の記録も消えるので、済んでいても
    ///   こうなるが、クラウドを控えから戻したときや、ログインが取り消されたときも、同じになる
    fn left(cloud: &WeakEntity<Self>, why: Option<Leaving>, cx: &mut AsyncApp) -> bool {
        let left = cloud.update(cx, |cloud, cx| {
            let left = match cloud.leaving.take() {
                Some(Leaving::Deleted) => why.or(Some(Leaving::Unsure)),
                asked => asked.or(why),
            };
            if let Some(left) = left {
                cx.emit(CloudEvent::Left(left));
            }
            left.is_some()
        });
        left.unwrap_or(false)
    }

    /// 届いたものを扱う。
    fn hear(&mut self, message: ToClient, cx: &mut Context<Self>) {
        if let Some(doc) = message.doc() {
            return self.hear_doc(doc, message, cx);
        }
        match message {
            ToClient::Welcome {
                docs,
                usage,
                devices,
                asks,
                recovery,
                keys,
                images,
                now,
            } => {
                self.takes_images = images;
                cx.set_global(Ahead(now as i64 - crate::library::now() as i64));
                self.heads = docs
                    .into_iter()
                    .map(|(doc, head, mark)| (doc, (head, mark)))
                    .collect();
                self.usage = Some(usage);
                self.hear_devices(devices, cx);
                self.asks = asks;
                self.hear_recovery(recovery, cx);
                self.send_proof();
                self.recoverable = keys.recoverable;
                if !keys.registered {
                    self.send(&self.identity.register());
                }
                // 頼みが届く前に切れていた。
                match self.leaving {
                    Some(Leaving::Deleted) => (self.leaving, self.undone) = (None, true),
                    Some(_) => self.send(&ToServer::RemoveDevice(self.me())),
                    None => {}
                }
                let open: Vec<_> = self.watched.keys().copied().collect();
                open.into_iter().for_each(|doc| self.open(doc, cx));
                self.match_scanned();
            }
            ToClient::Usage(usage) => {
                self.usage = Some(usage);
                if usage.used < usage.limit && self.is_full() {
                    self.docs.make_room();
                    self.push_all(cx).detach();
                }
            }
            ToClient::Image { image, answer } => {
                if let Some(asked) = self.pictures.remove(&image) {
                    let _ = asked.try_send(answer);
                }
                return;
            }
            ToClient::Devices(devices) => self.hear_devices(devices, cx),
            ToClient::Recovery(recovery) => {
                (self.recoverable, self.words) = (true, None);
                self.hear_recovery(recovery, cx);
            }
            ToClient::Holders {
                generation,
                devices,
                recovery,
            } => {
                let identity = &self.identity;
                let renew = match (&self.words, self.removing.zip(recovery)) {
                    (Some(words), _) => identity.set_recovery(words, generation, devices),
                    (None, Some((remove, recovery))) => {
                        identity.rotate(remove, generation, devices, &recovery)
                    }
                    (None, None) => None,
                };
                if let Some(renew) = renew {
                    self.send(&renew);
                }
            }
            ToClient::Rekeyed { wrapped } => {
                self.removing = None;
                if !self.rekey(&wrapped, cx) {
                    // つなぎ直しても開けなければ、そこで止まる。
                    self.connect(cx);
                }
            }
            ToClient::Unproven => {
                self.proof = None;
                (self.removing, self.words) = (None, None);
                if self.leaving == Some(Leaving::Deleted) {
                    (self.leaving, self.undone) = (None, true);
                }
            }
            ToClient::Asked { request, label } => {
                self.asks.push((request, label));
                self.match_scanned();
            }
            ToClient::Revealed { id, nonce } => self.revealed(id, &nonce),
            ToClient::AskEnded { id, approved } => {
                self.asks.retain(|(request, _)| request.id != id);
                if let Some(approving) = self.approving_mut(id) {
                    // 鍵を渡す前に「承認した」と言われても、信じない。新しい端末は、この端末の画面を見て
                    // 鍵を受け取るので、偽の鍵を使わせることになる。
                    approving.stage = match approved && approving.stage == Stage::Sent {
                        true => Stage::Approved,
                        false => Stage::Failed,
                    };
                }
            }
            ToClient::AskTaken { id } => {
                self.asks.retain(|(request, _)| request.id != id);
                if let Some(approving) = self.approving_mut(id) {
                    approving.stage = Stage::Taken;
                }
            }
            ToClient::Refused(Refusal::Removed) => {
                // 削除を頼んだのと行き違いに外されたときは、作品を消さない。
                let leaving = self
                    .leaving
                    .filter(|leaving| matches!(leaving, Leaving::SignedOut(_)));
                cx.emit(CloudEvent::Left(leaving.unwrap_or(Leaving::Removed)));
            }
            ToClient::Refused(Refusal::Deleted) => {
                let leaving = self.leaving.filter(|leaving| *leaving == Leaving::Deleted);
                cx.emit(CloudEvent::Left(
                    leaving.unwrap_or(Leaving::DeletedElsewhere),
                ));
            }
            _ => {}
        }
        cx.notify();
    }

    // --- 文書 ---

    fn watch(&mut self, doc: Doc, document: &Entity<Document>, cx: &mut Context<Self>) {
        let events = [
            cx.subscribe(document, move |cloud, _, edited: &Edited, cx| {
                cloud.push_later(doc, edited.urgent, cx);
                if edited.urgent {
                    cloud.flow_later(doc, cx);
                }
            }),
            cx.subscribe(document, move |cloud, document, followed: &Followed, cx| {
                if followed.back {
                    cloud.open(doc, cx);
                } else if document.read(cx).replica().is_pending() {
                    cloud.push_in(ELSEWHERE, doc, false, cx);
                }
                cloud.flow_on(doc, cx);
                cloud.settle(doc, cx);
                if doc == LIBRARY {
                    cloud.finish_erasing(cx);
                }
                cx.notify();
            }),
            cx.observe_release(document, move |cloud, _, cx| {
                cloud.watched.remove(&doc);
                if let Some(close) = cloud.docs.close(doc) {
                    cloud.send(&close);
                }
                cx.notify();
            }),
        ];
        let watched = Watched {
            document: document.downgrade(),
            push: None,
            flow: None,
            flowed: None,
            staging: false,
            waiting: false,
            settled: false,
            opening: None,
            _events: events,
        };
        self.watched.insert(doc, watched);
        self.open(doc, cx);
    }

    fn document(&self, doc: Doc) -> Option<Entity<Document>> {
        self.watched.get(&doc)?.document.upgrade()
    }

    /// 続きを頼む。
    fn open(&mut self, doc: Doc, cx: &mut Context<Self>) {
        if self.sender.is_none() {
            return;
        }
        if let Some(document) = self.document(doc) {
            let master = &self.identity.master;
            let open = self.docs.open(doc, master, document.read(cx).replica());
            self.send(&open);
        }
    }

    /// 日本語入力の変換が終わったら、続きを頼む。
    fn open_later(&mut self, doc: Doc, document: Entity<Document>, cx: &mut Context<Self>) {
        let document = document.downgrade();
        let is_composing = move |cx: &AsyncApp| {
            let composing = document.read_with(cx, |document, _| document.is_composing());
            composing.unwrap_or(false)
        };
        let opening = cx.spawn(async move |cloud, cx| {
            while is_composing(cx) {
                cx.background_executor().timer(COMPOSING).await;
            }
            let _ = cloud.update(cx, |cloud, cx| cloud.open(doc, cx));
        });
        if let Some(watched) = self.watched.get_mut(&doc) {
            watched.opening = Some(opening);
        }
    }

    /// 届いたものから、クラウドの使用量を進める。いくつもの理由で、同じものがもう一度届くことがある。
    fn count(&mut self, doc: Doc, message: &ToClient) {
        let (seq, size) = match message {
            ToClient::Kept { seq, used, .. } => {
                self.sending.remove(&doc);
                if let Some(usage) = &mut self.usage {
                    usage.used = *used;
                }
                (*seq, 0)
            }
            ToClient::Batch { sealed, .. } => (sealed.seq, sealed.bytes.len() as u64 + ROW),
            ToClient::Opened { opened, .. } => {
                self.sending.remove(&doc);
                (opened.head, 0)
            }
            ToClient::Full { .. } | ToClient::Stale { .. } | ToClient::Erased { .. } => {
                self.sending.remove(&doc);
                return;
            }
            _ => return,
        };
        let head = self.heads.entry(doc).or_default();
        if seq > head.0 {
            *head = (seq, None);
            if let Some(usage) = &mut self.usage {
                usage.used += size;
            }
        }
    }

    fn hear_doc(&mut self, doc: Doc, message: ToClient, cx: &mut Context<Self>) {
        self.count(doc, &message);
        // 閉じたあとに、行き違いで届いたもの。
        let Some(document) = self.document(doc) else {
            return;
        };
        if matches!(message, ToClient::Opened { .. }) && document.read(cx).is_composing() {
            // 手元の分を取り分けるとき、変換の途中の文も入るように、終わるのを待つ。
            self.docs.put_off(doc);
            return self.open_later(doc, document, cx);
        }
        let now = match message {
            // 断られたら、あとから消したものと合わせて、もう一度試す。
            ToClient::Opened { .. } | ToClient::Others { .. } | ToClient::Full { .. } => true,
            ToClient::Kept { .. } | ToClient::Compacted { .. } => {
                self.watched.get(&doc).is_some_and(|w| w.waiting)
            }
            _ => false,
        };
        let kept = matches!(message, ToClient::Kept { .. });
        let live = matches!(message, ToClient::Live { .. });
        if matches!(message, ToClient::Opened { .. }) {
            // 前に送り終えなかったものがあれば、この画面が送る。
            document.update(cx, |document, _| document.take_charge());
        }
        let (docs, master) = (&mut self.docs, &self.identity.master);
        let answer = document.update(cx, |document, cx| {
            document.sync(cx, |replica| docs.receive(doc, message, master, replica))
        });
        if live {
            // 見せるだけのもので、同期は進んでいない。
            return;
        }
        if let Some(answer) = answer {
            self.send(&answer);
        }
        self.flow_on(doc, cx);
        if now || kept && document.read(cx).replica().has_queue() {
            self.push(doc, cx).detach();
        } else if kept {
            // 部分を替えるのは、返事を待っていないときだけできる。
            self.send_staged(doc, cx);
        }
        self.settle(doc, cx);
        if doc == LIBRARY {
            self.finish_erasing(cx);
        }
        cx.notify();
    }

    /// 同期がいったん終わったら、知らせる。
    fn settle(&mut self, doc: Doc, cx: &mut Context<Self>) {
        let (Some(document), Some(watched)) = (self.document(doc), self.watched.get_mut(&doc))
        else {
            return;
        };
        let trouble = self.docs.trouble(doc).is_some() || self.docs.is_full(doc);
        if watched.settled || !trouble && !self.docs.is_settled(doc, document.read(cx).replica()) {
            return;
        }
        watched.settled = true;
        // 照合値の無い記録は、確かめ終えたので書き直す。
        document.update(cx, |document, cx| {
            let at = Reach::of(document.replica());
            if at.mark.is_some() && cx.global::<Synced>().0.get(&doc) != Some(&at) {
                document.save_later(cx);
            }
        });
        cx.emit(CloudEvent::Settled);
        if doc == LIBRARY {
            self.find_behind(&document, cx);
        }
    }

    /// 本棚から完全に消えた作品を、クラウドからも消す。
    pub fn erase(&mut self, doc: Doc, cx: &mut Context<Self>) {
        self.watched.remove(&doc);
        if let Some(close) = self.docs.close(doc) {
            self.send(&close);
        }
        cx.default_global::<Synced>().0.remove(&doc);
        self.erasing.insert(doc);
        self.push(LIBRARY, cx).detach();
        self.finish_erasing(cx);
        cx.notify();
    }

    /// 消したことを本棚に残し終えていれば、作品の中身を消すように頼む。先に中身だけを消すと、ほかの端末の
    /// 本棚に、開けない作品が残る。
    ///
    /// 容量がいっぱいで本棚を送れなければ、先に消して空きを作る。
    fn finish_erasing(&mut self, cx: &mut Context<Self>) {
        let Some(library) = self.document(LIBRARY).filter(|_| self.sender.is_some()) else {
            return;
        };
        let library = library.read(cx);
        let full = self.docs.is_full(LIBRARY) && !self.docs.is_pushing(LIBRARY);
        if !full && !self.docs.is_settled(LIBRARY, library.replica()) {
            return;
        }
        for doc in std::mem::take(&mut self.erasing) {
            // 本棚を控えに合わせ直していると、消したことがまだ入っていない。
            if library.state().erased(doc) {
                // 作品の画像を、本棚の文書でも使っていれば残す。
                for image in images::found(doc, library.state()) {
                    self.use_image(LIBRARY, image);
                }
                self.send(&ToServer::Erase { doc });
            }
        }
    }

    // --- 画像 ---

    /// 画像を足せないわけ。足せれば `None`。
    pub fn refuses_image(&self, size: u64) -> Option<&'static str> {
        if !self.takes_images {
            return Some("いまは、画像を足せません。");
        }
        let full = self
            .usage
            .is_some_and(|usage| usage.used + size > usage.limit);
        full.then_some("クラウドの容量がいっぱいで、画像を足せません。")
    }

    /// 画像について頼む。切れたら、返事は来ない。つながっていなければ `None`。
    pub fn ask_image(&mut self, image: Image, ask: &ToServer) -> Option<Receiver<ImageAnswer>> {
        self.sender.as_ref()?;
        let (sender, answer) = async_channel::bounded(1);
        self.pictures.insert(image, sender);
        self.send(ask);
        Some(answer)
    }

    /// 画像を、初めに入れた文書のほかの、文書 `doc` でも使っていることを伝える。
    pub fn use_image(&self, doc: Doc, image: Image) {
        self.send(&ToServer::Use { doc, image });
    }

    pub fn seal_image(&self, image: Image, bytes: &[u8]) -> Vec<u8> {
        self.identity.master.seal_image(&image.to_string(), bytes)
    }

    pub fn open_image(&self, image: Image, sealed: &[u8]) -> Option<Vec<u8>> {
        self.identity.master.open_image(&image.to_string(), sealed)
    }

    /// 送っていない画像があるかが変わった。
    pub fn set_unsent_images(&mut self, unsent: Unsent, cx: &mut Context<Self>) {
        if self.unsent_images != unsent {
            self.unsent_images = unsent;
            cx.notify();
        }
    }

    /// クラウドに、文書がある。
    pub fn has(&self, doc: Doc) -> bool {
        self.heads.get(&doc).is_some_and(|(head, _)| *head > 0)
    }

    /// 何本目の接続か。つながっていなければ `None`。
    pub fn link(&self) -> Option<u64> {
        self.sender.as_ref().map(|_| self.link)
    }

    /// 開いていない作品のうち、クラウドと違うものを探す。
    fn find_behind(&mut self, library: &Entity<Document>, cx: &mut Context<Self>) {
        // 消すように頼む前に切れた作品が、クラウドに残っている。
        let state = library.read(cx).state();
        let left = self.heads.keys().filter(|doc| state.erased(**doc));
        self.erasing.extend(left);
        let mut children = library.read(cx).state().children();
        let works = children.remove(&Parent::Root).unwrap_or_default();
        let drafted = document::drafted(cx);
        let synced = &cx.global::<Synced>().0;
        let known: HashSet<Id> = self.heads.keys().copied().collect();
        let all = known.into_iter().chain(works).chain(synced.keys().copied());
        let all: HashSet<Id> = all.collect();
        let same = |doc: &Id| {
            // 残し終える前に閉じた変更がある。
            if drafted.contains(doc) {
                return false;
            }
            // クラウドにも手元にも無い作品は、まだだれも送っていない。
            let (head, mark) = self.heads.get(doc).copied().unwrap_or_default();
            // 番号が同じでも、クラウドが控えから戻されたあとで、ほかの端末が書いていることがある。
            synced.get(doc).is_some_and(|at| {
                at.seq == head && !at.pending && (mark.is_none() || at.mark == mark)
            })
        };
        self.behind = all
            .into_iter()
            .filter(|doc| *doc != LIBRARY && !self.watched.contains_key(doc) && !same(doc))
            .collect();
        self.fetch_next(cx);
    }

    /// 開いていない作品に、ほかの画面が送らずに閉じた変更が残っていたら、この画面が送る。
    pub fn look_after(&mut self, cx: &mut Context<Self>) {
        let timer = cx.background_executor().timer(ELSEWHERE);
        self.looking = Some(cx.spawn(async move |cloud, cx| {
            timer.await;
            let _ = cloud.update(cx, |cloud, cx| {
                if cloud.hidden.is_some() {
                    return;
                }
                let synced = &cx.global::<Synced>().0;
                let left = synced.iter().filter(|(_, at)| at.pending);
                let left = left
                    .map(|(doc, _)| *doc)
                    .filter(|doc| !cloud.watched.contains_key(doc) && !cloud.behind.contains(doc));
                let left: Vec<_> = left.collect();
                cloud.behind.extend(left);
                if cloud.fetching.is_none() {
                    cloud.fetch_next(cx);
                }
            });
        }));
    }

    /// 文書の同期が、つないでから1度は終わった。
    pub fn has_settled(&self, doc: Doc) -> bool {
        // 切れたら、次につないだときに続ける。
        let watched = self.watched.get(&doc);
        self.sender.is_none() || watched.is_none_or(|watched| watched.settled)
    }

    /// 次の作品を追いつかせる。画面の側が、前のものを手放してから呼ぶ。
    pub fn fetch_next(&mut self, cx: &mut Context<Self>) {
        if let Some(library) = self.document(LIBRARY) {
            let state = library.read(cx).state();
            self.behind.retain(|doc| !state.erased(*doc));
        }
        if let Some(doc) = self.fetching.take() {
            let settled = self.watched.get(&doc).is_some_and(|each| each.settled);
            let trouble = self.docs.trouble(doc).is_some() || self.docs.is_full(doc);
            match settled && !trouble {
                true => self.stuck.remove(&doc),
                false => self.stuck.insert(doc),
            };
        }
        if let Some(library) = self.document(LIBRARY) {
            let state = library.read(cx).state();
            self.stuck.retain(|doc| !state.erased(*doc));
        }
        self.fetching = self.behind.pop_front().filter(|_| self.sender.is_some());
        if let Some(doc) = self.fetching {
            cx.emit(CloudEvent::Behind(doc));
        }
        cx.notify();
    }

    /// 書いたので、しばらくためてから送る。急ぐものなら、書く手が止まるのを待つ。
    fn push_later(&mut self, doc: Doc, urgent: bool, cx: &mut Context<Self>) {
        if !urgent {
            return self.push_in(CALM, doc, false, cx);
        }
        let now = Instant::now();
        let push = self.watched.get(&doc).and_then(|w| w.push.as_ref());
        let limit = now + LONGEST;
        let limit = push.map_or(limit, |push| push.limit.min(limit));
        self.push_at((now + REST).min(limit), limit, doc, true, cx);
    }

    /// `wait` のあとに送る。もっと早く送ることになっていれば、そのままにする。
    fn push_in(&mut self, wait: Duration, doc: Doc, urgent: bool, cx: &mut Context<Self>) {
        let at = Instant::now() + wait;
        let push = self.watched.get(&doc).and_then(|w| w.push.as_ref());
        if push.is_none_or(|push| push.at > at) {
            self.push_at(at, at, doc, urgent, cx);
        }
    }

    fn push_at(
        &mut self,
        at: Instant,
        limit: Instant,
        doc: Doc,
        urgent: bool,
        cx: &mut Context<Self>,
    ) {
        // つながっていなければ、つないだときに送る。
        if self.sender.is_none() {
            return;
        }
        let Some(watched) = self.watched.get_mut(&doc) else {
            return;
        };
        let wait = at.saturating_duration_since(Instant::now());
        let timer = cx.background_executor().timer(wait);
        let pushing = cx.spawn(async move |cloud, cx| {
            timer.await;
            let _ = cloud.update(cx, |cloud, cx| cloud.push(doc, cx).detach());
        });
        watched.push = Some(Push {
            at,
            limit,
            urgent,
            _timer: pushing,
        });
        cx.notify();
    }

    /// 書いている途中の文を、ほかの端末に流す。続けて書いている間は、[`FLOW`] ごとにまとめる。
    fn flow_later(&mut self, doc: Doc, cx: &mut Context<Self>) {
        if !self.docs.has_others(doc) {
            return;
        }
        let Some(watched) = self.watched.get_mut(&doc) else {
            return;
        };
        if watched.flow.is_some() {
            return;
        }
        let since = watched.flowed.map_or(FLOW, |flowed| flowed.elapsed());
        let timer = cx.background_executor().timer(FLOW.saturating_sub(since));
        watched.flow = Some(cx.spawn(async move |cloud, cx| {
            timer.await;
            let _ = cloud.update(cx, |cloud, cx| {
                if let Some(watched) = cloud.watched.get_mut(&doc) {
                    (watched.flow, watched.flowed) = (None, Some(Instant::now()));
                }
                cloud.flow(doc, cx);
            });
        }));
    }

    /// 流してある文を、残ったあとの様子に合わせる。
    fn flow_on(&mut self, doc: Doc, cx: &mut Context<Self>) {
        if self.docs.is_flowing(doc) {
            self.flow(doc, cx);
        }
    }

    fn flow(&mut self, doc: Doc, cx: &mut Context<Self>) {
        let Some(document) = self.document(doc) else {
            return;
        };
        let (me, replica) = (self.identity.device, document.read(cx).replica());
        if let Some(live) = self.docs.flow(doc, me, replica) {
            self.send(&live);
        }
    }

    /// ためた変更を、端末に残し終えてから送る。返したものは、送ると終わる。
    fn push(&mut self, doc: Doc, cx: &mut Context<Self>) -> Task<()> {
        let done = Task::ready(());
        let (Some(document), Some(watched)) = (self.document(doc), self.watched.get_mut(&doc))
        else {
            return done;
        };
        watched.push = None;
        watched.waiting = watched.staging || self.docs.is_pushing(doc);
        if watched.staging {
            return done;
        }
        if !self.docs.can_push(doc) || !document.read(cx).replica().is_pending() {
            self.send_staged(doc, cx);
            return done;
        }
        if document.read(cx).is_theirs() {
            // 次も残っていたら、送っていた画面はもう無い。
            document.update(cx, |document, _| document.take_charge());
            self.push_in(ELSEWHERE, doc, false, cx);
            return done;
        }
        watched.staging = true;
        // 断られたら、あとから消したものと合わせて、もう一度試す。
        let full = self.docs.is_full(doc);
        let refused = full || self.docs.trouble(doc) == Some(Trouble::Large);
        let staging = document.update(cx, |document, cx| {
            if refused {
                document.sync(cx, |replica| replica.unsend(full));
            }
            document.stage(cx)
        });
        cx.spawn(async move |cloud, cx| {
            // 空きが無くて残せなくても、端末の返事が無くても、クラウドには送る。
            let _ = staging
                .with_timeout(PATIENCE, cx.background_executor())
                .await;
            let _ = cloud.update(cx, |cloud, cx| {
                if let Some(watched) = cloud.watched.get_mut(&doc) {
                    watched.staging = false;
                }
                let Some(document) = cloud.document(doc) else {
                    return;
                };
                let replica = document.read(cx).replica();
                if replica.sent().is_none() && replica.is_pending() {
                    // 残している間に、ほかの画面が送り終えた。残りはあとで送る。
                    cloud.push_later(doc, true, cx);
                } else {
                    cloud.send_staged(doc, cx);
                }
            });
        })
    }

    /// 送ると決めたまとまりを送る。変更がたまっていたら、クラウドの部分も替える。
    fn send_staged(&mut self, doc: Doc, cx: &mut Context<Self>) {
        let Some(document) = self.document(doc) else {
            return;
        };
        let me = self.identity.device;
        let docs = &mut self.docs;
        let (push, compact) = document.update(cx, |document, cx| {
            document.sync(cx, |replica| {
                let staged = replica.sent().is_some();
                let push = staged.then(|| docs.push(doc, me, replica)).flatten();
                (push, docs.compact(doc, replica))
            })
        });
        if let Some(ToServer::Push { bytes, .. }) = &push {
            self.sending.insert(doc, bytes.len() as u64 + ROW);
        }
        for message in [push, compact].into_iter().flatten() {
            self.send(&message);
        }
        cx.notify();
    }

    /// ためているものを、すべてすぐに送る。画面が隠れるときなどに呼ぶ。返したものは、送ると終わる。
    pub fn push_all(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let docs: Vec<_> = self.watched.keys().copied().collect();
        let pushes: Vec<_> = docs.into_iter().map(|doc| self.push(doc, cx)).collect();
        cx.spawn(async move |_, _| {
            for push in pushes {
                push.await;
            }
        })
    }

    // --- 端末とアカウント ---

    /// メールの番号で、本人と確かめた。もらった印は、確かめたことを示すためだけに使う。
    pub fn prove(&mut self, session: Session, cx: &mut Context<Self>) {
        self.proof = Some((session.access.clone(), login::now()));
        self.send_proof();
        let config = self.config.clone();
        cx.spawn(async move |_, cx| login::end(&config, session, cx).await)
            .detach();
    }

    /// 少し前に本人と確かめたので、もう聞かない。
    pub fn is_proven(&self) -> bool {
        let proof = self.proof.as_ref();
        proof.is_some_and(|(_, at)| login::now() < at + ASK_AGAIN)
    }

    fn send_proof(&self) {
        if let Some((token, _)) = &self.proof {
            let token = token.clone();
            self.send(&ToServer::Prove { token });
        }
    }

    /// ほかの端末を外す。残りの端末と復元コードに新しい主鍵を渡し、外した端末の鍵では、このあと書いたものを
    /// 読めなくする。
    pub fn remove_device(&mut self, id: u64) {
        (self.removing, self.words) = (Some(id), None);
        self.send(&ToServer::RemoveDevice(id));
    }

    /// 復元コードにも新しい主鍵を渡せる。前の Fuminel で作った復元コードには渡せない。
    pub fn is_recoverable(&self) -> bool {
        self.recoverable
    }

    /// つながったときに、離れている間に新しくなった主鍵を受け取る。いまの主鍵が分からなければ `false`。
    fn follow(&mut self, keys: &Keys, cx: &mut Context<Self>) -> bool {
        if keys.generation == self.identity.master.generation() {
            return true;
        }
        let wrapped = keys.wrapped.as_ref();
        wrapped.is_some_and(|wrapped| self.rekey(wrapped, cx))
            && keys.generation == self.identity.master.generation()
    }

    /// 新しい主鍵に替えて、端末に残す。残せなくても、次につないだときにまた受け取れる。
    fn rekey(&mut self, wrapped: &[u8], cx: &mut Context<Self>) -> bool {
        if !self.identity.rekey(wrapped) {
            return false;
        }
        self.docs.rekey(&self.identity.master);
        let keeping = login::keep_master(&self.identity, cx);
        cx.spawn(async move |_, _| keeping.await).detach();
        true
    }

    fn known_devices(&self) -> String {
        format!("{KNOWN}{}", login::account_name(&self.identity.account))
    }

    /// 端末の一覧が届いた。外れた端末は忘れ、また加わったら知らせられるようにする。
    ///
    /// 24語を盗まれると、だれも承認しないまま端末が加わる。
    fn hear_devices(&mut self, devices: Vec<Device>, cx: &mut Context<Self>) {
        (self.gone, self.devices) = devices.into_iter().partition(|device| device.gone);
        let (known, _) = self.tell_apart(cx);
        host::get(cx).save(&self.known_devices(), &known);
        self.compare_devices(cx);
    }

    /// 端末の一覧を、覚えているものと比べる。同じ端末のほかの画面が、知っているものとして覚えたときにも呼ぶ。
    pub fn compare_devices(&mut self, cx: &mut Context<Self>) {
        self.strangers = self.tell_apart(cx).1;
        cx.notify();
    }

    fn tell_apart(&self, cx: &App) -> (String, Vec<u64>) {
        let before = host::get(cx).load(&self.known_devices());
        let now = self.devices.iter().chain(&self.gone);
        let now: Vec<_> = now.map(|device| (device.id, device.gone)).collect();
        tell_apart(before.as_deref(), &now, self.me())
    }

    /// 知らないうちに加わった端末。もう外れたものもある。
    pub fn strangers(&self) -> impl Iterator<Item = &Device> {
        let devices = self.devices.iter().chain(&self.gone);
        devices.filter(|device| self.strangers.contains(&device.id))
    }

    /// 端末を、利用者が知っているものとして覚える。
    pub fn know_device(&mut self, id: u64, cx: &mut Context<Self>) {
        let host = host::get(cx);
        let name = self.known_devices();
        if let Some(known) = host.load(&name) {
            let gone = self.gone.iter().any(|device| device.id == id);
            host.save(&name, &format!("{known} {}", known_as(id, gone)));
        }
        self.strangers.retain(|each| *each != id);
        cx.notify();
    }

    /// 復元コードの控えが正しいか。
    pub fn is_recovery(&self, recovery: &Recovery) -> bool {
        self.recovery == Some(sha256(&recovery.signer().public()))
    }

    /// 復元コードを替える。前の24語で開けるものからは、このあとのものを読めないように、主鍵も新しくする。
    pub fn set_recovery(&mut self, recovery: &Recovery) {
        self.renewing = Some(sha256(&recovery.signer().public()));
        (self.words, self.removing) = (Some(recovery.clone()), None);
        self.send(&ToServer::AskHolders);
    }

    /// クラウドにある復元コードの照合値が届いた。前に見たものと違えば、利用者に知らせる。
    ///
    /// 盗んだ端末で替えておけば、その端末を外されても戻れてしまう。
    fn hear_recovery(&mut self, recovery: [u8; 32], cx: &mut Context<Self>) {
        self.recovery = Some(recovery);
        self.compare_recovery(cx);
    }

    /// 前に見た復元コードと比べる。同じ端末のほかの画面が、見たものとして覚えたときにも呼ぶ。
    pub fn compare_recovery(&mut self, cx: &mut Context<Self>) {
        let Some(recovery) = self.recovery else {
            return;
        };
        let seen = host::get(cx).load(&self.seen_recovery());
        self.replaced = seen.is_some_and(|seen| seen != hex(&recovery));
        if !self.replaced || self.renewing == Some(recovery) {
            self.accept_recovery(cx);
        }
    }

    pub fn is_recovery_replaced(&self) -> bool {
        self.replaced
    }

    /// いまの復元コードを、利用者が知っているものとして覚える。
    pub fn accept_recovery(&mut self, cx: &mut Context<Self>) {
        self.replaced = false;
        if let Some(recovery) = &self.recovery {
            let (name, new) = (self.seen_recovery(), hex(recovery));
            let host = host::get(cx);
            if host.load(&name).as_ref() != Some(&new) {
                host.save(&name, &new);
            }
        }
        cx.notify();
    }

    fn seen_recovery(&self) -> String {
        format!("{SEEN}{}", login::account_name(&self.identity.account))
    }

    /// ログアウトする。クラウドの一覧から外れたという返事を待って、この端末から鍵を消す。
    ///
    /// 待たずに消すと、もう使わない端末が、一覧に残ることがある。
    ///
    /// `erase` なら、この端末の作品も消す。
    pub fn sign_out(&mut self, erase: bool, cx: &mut Context<Self>) {
        self.leaving = Some(Leaving::SignedOut(erase));
        let pushing = self.push_all(cx);
        cx.spawn(async move |cloud, cx| {
            pushing.await;
            let _ = cloud.update(cx, |cloud, _| {
                cloud.send(&ToServer::RemoveDevice(cloud.me()));
            });
        })
        .detach();
    }

    /// クラウドに登録の無い端末から、鍵を消す。
    pub fn give_up(&mut self, cx: &mut Context<Self>) {
        cx.emit(CloudEvent::Left(Leaving::SignedOut(false)));
    }

    /// ログインの印を取り消すのに要るもの。
    pub fn login(&self) -> (Config, Session) {
        (self.config.clone(), self.session.clone())
    }

    /// アカウントと、クラウドと端末の作品をすべて消す。端末の作品は、クラウドから消えたという返事を待って消す。
    pub fn delete_account(&mut self, cx: &mut Context<Self>) {
        (self.leaving, self.undone) = (Some(Leaving::Deleted), false);
        self.send(&ToServer::DeleteAccount);
        cx.notify();
    }

    pub fn deletion(&self) -> Option<Deletion> {
        match self.leaving {
            Some(Leaving::Deleted) if self.sender.is_some() => Some(Deletion::Asked),
            Some(Leaving::Deleted) => Some(Deletion::Cut),
            _ => self.undone.then_some(Deletion::Undone),
        }
    }

    /// 削除をやめて、作品に戻る。頼みがもう届いていたら、ほかの端末で削除されたときと同じに扱い、作品の写しは残す。
    pub fn stop_deleting(&mut self, cx: &mut Context<Self>) {
        (self.leaving, self.undone) = (None, false);
        cx.notify();
    }

    pub fn account(&self) -> fuminel_crypto::Account {
        self.identity.account
    }

    // --- 新しい端末の承認 ---

    fn approving_mut(&mut self, id: u64) -> Option<&mut Approving> {
        let approving = self.approving.as_mut();
        approving.filter(|approving| approving.approver.request().id == id)
    }

    /// 承認の頼みに答え始める。
    pub fn approve(&mut self, id: u64, cx: &mut Context<Self>) {
        let found = self.asks.iter().find(|(request, _)| request.id == id);
        let Some((request, label)) = found.cloned() else {
            return;
        };
        let route = request.route;
        let Some(approver) = Approver::new(&self.identity.account, request) else {
            return;
        };
        if route == Route::Number {
            let claim = approver.claim().clone();
            self.send(&ToServer::Claim { id, claim });
        }
        self.approving = Some(Approving {
            approver,
            label,
            stage: match route {
                Route::Scan => Stage::Scan,
                Route::Number => Stage::Wait,
            },
        });
        cx.notify();
    }

    /// 読んだ QR を、届いている頼みと合わせる。
    fn match_scanned(&mut self) {
        let Some(scanned) = &self.scanned else {
            return;
        };
        let found = self.asks.iter().find(|(each, _)| each.id == scanned.id);
        let Some((request, label)) = found.cloned() else {
            return;
        };
        let Some(mut approver) = Approver::new(&self.identity.account, request) else {
            return;
        };
        let stage = match approver.scanned(scanned) {
            true => Stage::Confirm,
            false => Stage::Failed,
        };
        self.approving = Some(Approving {
            approver,
            label,
            stage,
        });
        self.scanned = None;
    }

    /// 読んだ QR の頼みが、もう無い。
    pub fn is_scan_late(&self) -> bool {
        self.scanned.is_some() && self.sender.is_some()
    }

    fn revealed(&mut self, id: u64, nonce: &[u8; 32]) {
        let Some(approving) = self.approving_mut(id) else {
            return;
        };
        if approving.stage != Stage::Wait {
            return;
        }
        if approving.approver.revealed(nonce) {
            approving.stage = Stage::Enter(None);
        } else {
            approving.stage = Stage::Failed;
            self.send(&ToServer::Deny { id });
        }
    }

    /// 番号を入力したか、QR で読んだ端末を加えると決めた。
    pub fn confirm(&mut self, code: Option<&str>, cx: &mut Context<Self>) {
        let Some(approving) = &mut self.approving else {
            return;
        };
        cx.notify();
        let id = approving.approver.request().id;
        if let Some(code) = code
            && let Answer::Wrong(left) = approving.approver.enter(code)
        {
            approving.stage = Stage::Enter(Some(left));
            if left == 0 {
                approving.stage = Stage::Failed;
                self.send(&ToServer::Deny { id });
            }
            return;
        }
        if let Some(wrapped) = approving.approver.wrap(&self.identity.master, code) {
            approving.stage = Stage::Sent;
            let claim = approving.approver.claim().clone();
            let device = approving.approver.request().device;
            self.know_device(device, cx);
            let generation = self.identity.master.generation();
            self.send(&ToServer::Approve {
                id,
                claim,
                wrapped,
                generation,
            });
        }
    }

    /// 承認しない。新しい端末のログインも取り消される。
    pub fn deny(&mut self, id: u64, cx: &mut Context<Self>) {
        self.send(&ToServer::Deny { id });
        self.asks.retain(|(request, _)| request.id != id);
        self.approving = None;
        cx.notify();
    }

    /// いま答えている頼みの番号。
    pub fn approving_id(&self) -> Option<u64> {
        let approving = self.approving.as_ref()?;
        Some(approving.approver.request().id)
    }

    /// 承認の窓を閉じる。
    pub fn close_approving(&mut self, cx: &mut Context<Self>) {
        self.scanned = None;
        self.approving = None;
        cx.notify();
    }
}

/// 知っている端末として覚える形。外れたものは分けて、同じ番号でまた加わったら知らせられるようにする。
fn known_as(id: u64, gone: bool) -> String {
    format!("{id:x}{}", if gone { "-" } else { "" })
}

/// 前に覚えた端末と比べて、これから覚えるものと、知らない端末に分ける。初めて見るときは、すべて知っているものとする。
///
/// `now` は、端末の番号と、もう外れたか。
fn tell_apart(before: Option<&str>, now: &[(u64, bool)], me: u64) -> (String, Vec<u64>) {
    let before = before.map(|before| before.split_whitespace().collect::<HashSet<_>>());
    let is_known = |(id, gone): &(u64, bool)| {
        let knows = |gone| {
            let known = before.as_ref();
            known.is_none_or(|known| known.contains(&*known_as(*id, gone)))
        };
        *id == me || knows(false) || *gone && knows(true)
    };
    let (known, strangers): (Vec<_>, Vec<_>) = now.iter().partition(|device| is_known(device));
    let known: Vec<_> = known
        .iter()
        .map(|(id, gone)| known_as(*id, *gone))
        .collect();
    (
        known.join(" "),
        strangers.iter().map(|(id, _)| *id).collect(),
    )
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_devices_added_later_are_strangers() {
        let tell = |before: Option<&str>, now: &[u64], gone: &[u64]| {
            let now = now.iter().map(|id| (*id, false));
            let now: Vec<_> = now.chain(gone.iter().map(|id| (*id, true))).collect();
            tell_apart(before, &now, 1)
        };
        let (known, strangers) = tell(None, &[1, 2], &[]);
        assert_eq!((&*known, strangers), ("1 2", vec![]));
        let (known, strangers) = tell(Some(&known), &[1, 2, 31], &[]);
        assert_eq!((&*known, strangers), ("1 2", vec![31]));
        // 知っている端末が外れても知らせず、知らないうちに来て外れたものは知らせる。
        let (known, strangers) = tell(Some(&known), &[1], &[2, 31]);
        assert_eq!((&*known, strangers), ("1 2-", vec![31]));
        // 外した端末がまた加わったら、もう一度知らせる。
        assert_eq!(tell(Some(&known), &[1, 2], &[]).1, vec![2]);
        let (known, _) = tell(Some(&known), &[1], &[]);
        assert_eq!(tell(Some(&known), &[1, 2], &[]).1, vec![2]);
    }
}
