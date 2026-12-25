//! ログインの印と、サーバーへのつなぎ方。画面は `gate.rs`、同期は `cloud.rs` にある。

use std::{cell::RefCell, rc::Rc, time::Duration};

use async_channel::Receiver;
use fuminel_crypto::{Account, Signer};
use fuminel_protocol::{Gatherer, ToClient, ToServer, VERSION, split};
use fuminel_sync::{
    Identity,
    login::{self, Config, LoginError, Request, Session},
};
use gpui::{App, AsyncApp, FutureExt};
use web_time::SystemTime;

use crate::host;

/// サーバーの設定を覚えておく名前。つながっていなくても開けるようにする。
const CONFIG: &str = "config";
const SESSION: &str = "session";
/// 承認された端末の鍵を残す名前の頭。
const IDENTITY: &str = "identity-";
/// 加わる手続きの途中の、端末の番号と鍵。途中でやり直しても、同じ端末として扱われるようにする。
const SIGNER: &str = "signer";
/// Google のログインの間だけ残す値。
const VERIFIER: &str = "google";
/// サーバーの返事を待つ長さ。
const PATIENCE: Duration = Duration::from_secs(20);

pub(crate) fn now() -> u64 {
    let now = SystemTime::UNIX_EPOCH.elapsed();
    now.unwrap_or_default().as_secs()
}

/// アカウントの番号の、名前に使う形。
pub(crate) fn account_name(account: &Account) -> String {
    format!("{:032x}", u128::from_be_bytes(*account))
}

fn identity_name(account: &Account) -> String {
    format!("{IDENTITY}{}", account_name(account))
}

/// 起動するときに読む、ログインの様子。
pub(crate) struct Kept {
    pub session: Option<Session>,
    identities: Vec<(String, Vec<u8>)>,
    pub verifier: Option<String>,
}

impl Kept {
    pub async fn read(cx: &AsyncApp) -> Result<Self, String> {
        let mut kept = cx.update(|cx| host::get(cx).kept()).await?;
        let mut take = |name: &str| {
            let at = kept.iter().position(|(each, _)| each == name)?;
            Some(kept.swap_remove(at).1)
        };
        Ok(Self {
            session: take(SESSION).and_then(|bytes| Session::from_bytes(&bytes)),
            verifier: take(VERIFIER).and_then(|bytes| String::from_utf8(bytes).ok()),
            identities: kept,
        })
    }

    /// この端末に鍵のあるアカウントの名前。
    pub fn accounts(&self) -> impl Iterator<Item = &str> {
        let names = self.identities.iter();
        names.filter_map(|(name, _)| name.strip_prefix(IDENTITY))
    }

    /// 印を残してあるアカウントが、この端末で開ける。
    pub fn can_open(&self) -> bool {
        let session = self.session.as_ref();
        session.is_some_and(|session| self.identity(&session.account).is_some())
    }

    /// このアカウントで承認されている、この端末の鍵。
    pub fn identity(&self, account: &Account) -> Option<Identity> {
        let name = identity_name(account);
        let (_, bytes) = self.identities.iter().find(|(each, _)| *each == name)?;
        Identity::from_bytes(bytes)
    }
}

/// サーバーの設定。クラウドを使わないサーバーなら `None`。
pub(crate) async fn config(cx: &AsyncApp) -> Result<Option<Config>, String> {
    let host = cx.update(|cx| host::get(cx));
    let executor = cx.background_executor().clone();
    let read = |text: &str| serde_json::from_str(text).map_err(|error| error.to_string());
    let asking = {
        let host = host.clone();
        async move {
            let asking = host.fetch("/config.json", &[], None);
            let answer = asking.with_timeout(PATIENCE, &executor).await;
            let (status, body) = answer.map_err(|_| "サーバーの返事がありません")??;
            if status != 200 {
                return Err(format!("サーバーの返事が {status} です"));
            }
            let config = read(&body)?;
            host.save(CONFIG, &body);
            Ok(config)
        }
    };
    match host.load(CONFIG).map(|kept| read(&kept)) {
        Some(Ok(config)) => {
            // 待たずに開き、変わっていれば次に開くときに使う。
            cx.foreground_executor().spawn(asking).detach();
            Ok(config)
        }
        _ => asking.await,
    }
}

async fn send(request: Request, cx: &AsyncApp) -> Result<(u16, String), LoginError> {
    let Request { url, headers, body } = request;
    let asking = cx.update(|cx| host::get(cx).fetch(&url, &headers, Some(&body)));
    let answer = asking.with_timeout(PATIENCE, cx.background_executor());
    let answer = answer.await.map_err(|_| LoginError::Other)?;
    answer.map_err(|_| LoginError::Other)
}

/// ログインを頼み、もらった印を残す。
///
/// 別のアカウントを開ける印が残っていれば、替えない。加わり終えるまでは、前のアカウントで開けるようにする。
pub(crate) async fn enter(request: Request, cx: &AsyncApp) -> Result<Session, LoginError> {
    let (status, body) = send(request, cx).await?;
    let session = login::read(status, &body, now())?;
    let kept = Kept::read(cx).await;
    let other = |kept: &Kept| {
        let before = kept.session.as_ref();
        before.is_some_and(|before| before.account != session.account) && kept.can_open()
    };
    if kept.is_ok_and(|kept| !other(&kept)) {
        // 残せなければ、次に開くときにログインし直すことになるだけ。
        let _ = keep_session(Some(&session), cx).await;
    }
    Ok(session)
}

/// 本人と確かめるために、もう一度ログインする。いまのログインは替えず、もらった印も残さない。
pub(crate) async fn again(request: Request, cx: &AsyncApp) -> Result<Session, LoginError> {
    let (status, body) = send(request, cx).await?;
    login::read(status, &body, now())
}

/// メールの番号を送ってもらうなど、中身の無い返事の頼み。
pub(crate) async fn ask(request: Request, cx: &AsyncApp) -> Result<(), LoginError> {
    let (status, body) = send(request, cx).await?;
    login::check(status, &body)
}

/// あと `spare` 秒のうちに切れるなら、新しい印をもらう。
pub(crate) async fn fresh(
    config: &Config,
    session: &Session,
    spare: u64,
    cx: &AsyncApp,
) -> Result<Session, LoginError> {
    let lasts = |session: &Session| session.expires > now() + spare;
    if lasts(session) {
        return Ok(session.clone());
    }
    // 取り直すための印は、1度使うと替わる。同じ端末のほかの画面が先に取り直していれば、それを使う。
    let kept = async || {
        let kept = Kept::read(cx).await.ok()?.session;
        kept.filter(|kept| kept.account == session.account)
    };
    let newest = kept().await.unwrap_or_else(|| session.clone());
    if newest.access != session.access && lasts(&newest) {
        return Ok(newest);
    }
    match enter(config.refresh(&newest), cx).await {
        Err(LoginError::Ended) => {
            let again = kept().await.filter(|kept| kept.refresh != newest.refresh);
            again.ok_or(LoginError::Ended)
        }
        result => result,
    }
}

/// ログインの印を取り消す。切れていれば、取り直してから頼む。取り直した印は、端末に残さない。
pub(crate) async fn end(
    config: &Config,
    mut session: Session,
    cx: &AsyncApp,
) -> Result<(), LoginError> {
    if session.expires <= now() {
        let (status, body) = send(config.refresh(&session), cx).await?;
        session = login::read(status, &body, now())?;
    }
    ask(config.sign_out(&session), cx).await
}

async fn keep(name: &str, secret: Option<Vec<u8>>, cx: &AsyncApp) -> Result<(), String> {
    cx.update(|cx| host::get(cx).keep(name, secret)).await
}

pub(crate) async fn keep_session(session: Option<&Session>, cx: &AsyncApp) -> Result<(), String> {
    keep(SESSION, session.map(Session::to_bytes), cx).await
}

/// やめたログインの印を、端末から消す。ほかのアカウントの印は残す。
pub(crate) async fn drop_session(session: &Session, cx: &AsyncApp) {
    let Ok(kept) = Kept::read(cx).await else {
        return;
    };
    let same = kept.session.as_ref();
    let same = same.is_some_and(|kept| kept.account == session.account);
    if same {
        let _ = keep_session(None, cx).await;
    }
}

pub(crate) async fn keep_verifier(verifier: Option<&str>, cx: &AsyncApp) -> Result<(), String> {
    keep(VERIFIER, verifier.map(|text| text.as_bytes().to_vec()), cx).await
}

/// 加わる手続きに使う、端末の番号と鍵。
///
/// 番号は、加わるたびに新しくする。使い回すと、前の登録がクラウドに残っているときに加われず、クラウドを控えから
/// 戻したときに、外した端末とみなされる。
pub(crate) async fn newcomer(cx: &AsyncApp) -> Result<(u64, Signer), String> {
    let kept = cx.update(|cx| host::get(cx).kept()).await?;
    let kept = kept.into_iter().find(|(name, _)| name == SIGNER);
    // 番号の無い、前の Fuminel が残したものは使わない。
    let kept = kept.and_then(|(_, bytes)| {
        let (device, seed) = bytes.split_first_chunk()?;
        let seed = <[u8; 64]>::try_from(seed).ok()?;
        Some((u64::from_be_bytes(*device), Signer::from_seed(&seed.into())))
    });
    if let Some(kept) = kept {
        return Ok(kept);
    }
    let (device, signer) = (fuminel_core::new_id(), Signer::new());
    let bytes = [&device.to_be_bytes()[..], &signer.seed()[..]].concat();
    keep(SIGNER, Some(bytes), cx).await?;
    Ok((device, signer))
}

/// 承認された端末の鍵を残す。残せなければ、次に開くときに使えないので、失敗にする。
pub(crate) async fn keep_identity(identity: &Identity, cx: &AsyncApp) -> Result<(), String> {
    let name = identity_name(&identity.account);
    keep(&name, Some(identity.to_bytes()), cx).await?;
    keep(SIGNER, None, cx).await
}

/// 新しくなった主鍵を残す。
pub(crate) fn keep_master(identity: &Identity, cx: &App) -> host::WriteRequest {
    let name = identity_name(&identity.account);
    host::get(cx).keep(&name, Some(identity.to_bytes()))
}

/// 端末から、鍵とログインの印を消す。
pub(crate) fn forget(account: &Account, cx: &App) -> Vec<host::WriteRequest> {
    let host = host::get(cx);
    [identity_name(account), SESSION.into(), SIGNER.into()]
        .iter()
        .map(|name| host.keep(name, None))
        .collect()
}

/// 端末から、ログインの印だけを消す。
pub(crate) fn forget_session(cx: &App) -> Vec<host::WriteRequest> {
    vec![host::get(cx).keep(SESSION, None)]
}

/// ほかのアカウントの鍵を消す。
pub(crate) async fn forget_others(accounts: &[String], cx: &AsyncApp) -> Result<(), String> {
    for account in accounts {
        keep(&format!("{IDENTITY}{account}"), None, cx).await?;
    }
    Ok(())
}

// --- つなぐ ---

/// 送る側。捨てると切れる。
#[derive(Clone)]
pub(crate) struct Sender(Rc<dyn Fn(Vec<u8>)>);

impl Sender {
    pub fn send(&self, message: &ToServer) {
        split(message).into_iter().for_each(|chunk| (self.0)(chunk));
    }
}

/// サーバーとの1本の接続。
pub(crate) struct Wire {
    pub sender: Sender,
    heard: Receiver<Vec<u8>>,
    /// 分けて届いている途中のもの。
    parts: RefCell<Gatherer>,
}

impl Wire {
    /// つないで、証明を送り、初めの返事を受け取る。署名に使う1回限りの値も返す。
    pub async fn open(
        hello: impl FnOnce(&[u8; 32]) -> ToServer,
        cx: &AsyncApp,
    ) -> Result<(Self, [u8; 32], ToClient), String> {
        let slow = || "サーバーの返事がありません".to_owned();
        let executor = cx.background_executor();
        let line = cx.update(|cx| host::get(cx).dial());
        let line = line.with_timeout(PATIENCE, executor).await;
        let line = line.map_err(|_| slow())??;
        let wire = Self {
            sender: Sender(line.send.into()),
            heard: line.heard,
            parts: RefCell::default(),
        };
        let Some(ToClient::Challenge(nonce)) = wire.next(PATIENCE, cx).await else {
            return Err(slow());
        };
        wire.sender.send(&hello(&nonce));
        let first = wire.next(PATIENCE, cx).await.ok_or_else(slow)?;
        Ok((wire, nonce, first))
    }

    /// まだ承認されていない端末としてつなぐ。
    pub async fn open_as_new(
        session: &Session,
        cx: &AsyncApp,
    ) -> Result<(Self, [u8; 32], ToClient), String> {
        let token = session.access.clone();
        let hello = |_: &[u8; 32]| ToServer::Hello {
            version: VERSION,
            token,
            device: None,
        };
        Self::open(hello, cx).await
    }

    /// 次に届いたもの。切れるか、`patience` の間に何も届かなければ `None`。
    pub async fn next(&self, patience: Duration, cx: &AsyncApp) -> Option<ToClient> {
        loop {
            let heard = self.heard.recv();
            let bytes = heard.with_timeout(patience, cx.background_executor()).await;
            let message = self.parts.borrow_mut().gather(&bytes.ok()?.ok()?);
            if let Some(message) = message.ok()? {
                return Some(message);
            }
        }
    }
}

/// 試すたびに待つ長さを伸ばす。
pub(crate) struct Backoff(Duration);

impl Backoff {
    const MOST: Duration = Duration::from_secs(60);

    pub fn new() -> Self {
        Self(Duration::from_secs(1))
    }

    /// 次に試すまで待つ長さ。サーバーが戻ったときに、どの端末も同時につながないように散らす。
    pub fn next(&mut self) -> Duration {
        let [spread] = fuminel_crypto::random();
        let wait = self.0.mul_f32(0.5 + f32::from(spread) / 255.);
        self.0 = (self.0 * 2).min(Self::MOST);
        wait
    }
}
