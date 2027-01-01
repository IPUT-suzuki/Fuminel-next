//! 同じアカウントの端末どうしをつなぐ。
//!
//! アカウントごとに部屋を1つ作り、変更は部屋の中で1つずつ順番に扱う。番号を付けた順番のとおりに、
//! どの端末にも届く。

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

use axum::body::Bytes;
use fuminel_crypto::{
    Account, Given, Holder, PUBLIC_SIZE,
    pairing::{Request, Route},
    sha256, verify,
};
use fuminel_protocol::{
    Doc, IMAGE, Image, ImageAnswer, LABEL_LENGTH, LIBRARY, LIVE, MANIFEST, NewDevice, Opened,
    PAIRING_SECONDS, Refusal, SIGN_HELLO, SIGN_RECOVER, Sealed, Tag, ToClient, ToServer, encode,
    signed,
};
use tokio::{
    sync::{Mutex, MutexGuard, Notify, OwnedSemaphorePermit, Semaphore, mpsc},
    time::timeout,
};

use crate::{
    flow::Flows,
    ledger::{DOCS, Ledger, Never, Next},
    login::{Login, Session, is_proven},
    meter::{Quotas, Reader},
    storage::Storage,
    store::{Added, Renewed, Replaced, Store, Words, image_path},
};

/// 1つのアカウントで、同時につなげる数。
const LINKS: usize = 30;
/// これとは別の、まだ承認されていない端末の数。ログインだけを持つ人が正規の端末を締め出せないようにする。
/// 席を奪い合うには、これより多くのログインが要る。
const STRANGERS: usize = 30;
/// 1つのアカウントと、全体で、端末が送りかけにしてよい大きさ（KiB）。いちばん大きいもの（32MiB）を、
/// 2台が同時に送れる。
const COMING: usize = 64 << 10;
const WHOLE_COMING: usize = 192 << 10;
/// 1つのアカウントと、全体で、端末が受け取りかけにしてよい大きさ（KiB）。送りかけとは分け、
/// 片方が埋まっても、もう片方は使えるようにする。容量いっぱいの作品（100MB）を1つ送れる。
const GOING: usize = 96 << 10;
const WHOLE_GOING: usize = 320 << 10;
/// 受け取りかけのうち、小さいものだけに使う枠（KiB）と、小さいとする大きさ。大きいものが上の枠を埋めても、
/// ふつうの作品は開けるようにする。足りなければ、上の枠も使う。
const GOING_SHORT: usize = 2 << 10;
const WHOLE_GOING_SHORT: usize = 64 << 10;
const SHORT: usize = 1 << 20;
/// これより小さいものは、大きさの枠を使わない。ためられる数は [`WAITING`] で限る。
const TINY: usize = 1 << 10;
/// 1つの接続に、ためておける数。
const WAITING: usize = 256;
/// 1回のログインと、1つのアカウントで承認を頼める数と、数える長さ。
const ASKS: usize = 10;
const WHOLE_ASKS: usize = 50;
const ASKS_IN: Duration = Duration::from_secs(600);
/// 封をしたまとまりは、これより小さくならない。
const SMALLEST: usize = 512;
/// 包んだ主鍵の大きさの上限。前の鍵も入るので、端末を外すたびに32バイト増える。約470回は外せる。
const WRAPPED: usize = 16 << 10;
/// 主鍵を受け取る公開の鍵の大きさの上限。
const HOLDER: usize = 2048;
/// 承認する端末の返事の大きさの上限。
const CLAIM: usize = 2048;
/// 部屋の中で、データベースの返事を待つ長さ。データベースの側の期限（30秒）と、まとめて保存する係の期限（35秒）より
/// 長くする。線が黙って途切れても、同じアカウントのほかの端末を待たせ続けない。
const PATIENCE: Duration = Duration::from_secs(40);
/// 1つのアカウントで、画像の置き場に同時に頼める数。
const PICTURES: usize = 16;
/// 画像のほかに、台帳が1枚に数える大きさ。
const ROW: u64 = 256;
/// 画像を使っている文書の記録は、いっぱいでも残す。残さないと、使っている画像が消える。ただし、これより多くは
/// 超えさせない。
const OVER: i64 = 1_000_000;
/// もう使わない画像を片付ける間隔。
const SWEEPING: Duration = Duration::from_secs(600);

pub struct Hub {
    pub store: Store,
    pub login: Login,
    pub quotas: Quotas,
    /// 画像の置き場。無ければ、画像は使えない。
    storage: Option<Storage>,
    rooms: Mutex<HashMap<Account, Arc<Mutex<Room>>>>,
    next: AtomicU64,
    /// 全体で使える、残りの大きさ。送りかけと、受け取りかけ。
    coming: Arc<Semaphore>,
    going: Arc<Semaphore>,
    going_short: Arc<Semaphore>,
}

/// 使ってよい大きさの枠。
#[derive(Clone)]
pub struct Budget {
    account: Arc<Semaphore>,
    whole: Arc<Semaphore>,
    /// 1つのアカウントの枠。
    most: usize,
    /// 小さいものが先に使う枠。
    short: Option<Arc<Budget>>,
}

/// 使っている枠。手放すと返す。
pub type Space = [OwnedSemaphorePermit; 2];

impl Budget {
    pub fn new(most: usize, whole: &Arc<Semaphore>) -> Self {
        Self {
            account: Arc::new(Semaphore::new(most)),
            whole: whole.clone(),
            most,
            short: None,
        }
    }

    /// 小さいものは、先に `short` を使う。
    fn with_short(self, short: Budget) -> Self {
        let short = Some(Arc::new(short));
        Self { short, ..self }
    }

    /// `size` バイトの枠を取る。もう無ければ `None`。
    pub fn take(&self, size: usize) -> Option<Space> {
        let short = self.short.as_ref().filter(|_| size <= SHORT);
        if let Some(space) = short.and_then(|short| short.take(size)) {
            return Some(space);
        }
        // 枠より大きいものも、ほかに何も無ければ通す。
        let size = size.div_ceil(1 << 10).min(self.most);
        // 1つのアカウントは、全体の残りの半分までしか使えない。いくつかのアカウントが枠を埋めても、
        // ほかの人が小さいものを送り、受け取る分は残る。
        let used = self.most - self.account.available_permits();
        if used + size > self.whole.available_permits() {
            return None;
        }
        let take = |from: &Arc<Semaphore>| from.clone().try_acquire_many_owned(size as u32).ok();
        Some([take(&self.account)?, take(&self.whole)?])
    }
}

/// 取った枠を、`size` バイトの分まで減らす。
fn shrink(space: &mut Space, size: usize) {
    for permit in space {
        let rest = permit.num_permits().saturating_sub(size.div_ceil(1 << 10));
        drop(permit.split(rest));
    }
}

/// 端末に送るもの。いくつもの端末に送るときも、中身は1つを分け合う。
#[derive(Clone)]
pub struct Parcel {
    pub bytes: Bytes,
    /// どの端末にも送り終えると、枠を返す。
    pub space: Option<Arc<Space>>,
}

/// 1つのアカウントで、いまつながっている端末。
struct Room {
    links: Vec<Link>,
    /// どの接続がどの文書を開いているか。
    flows: Arc<Flows>,
    asks: Vec<Ask>,
    /// 最近、承認を頼まれた時刻と、頼んだログイン。
    asked: VecDeque<(Instant, String)>,
    coming: Budget,
    going: Budget,
    /// アカウントの容量。
    space: u64,
    /// 文書ごとの番号と使用量。書いている間と、書けたか分からないときは `None`。
    ledger: Option<Ledger>,
    pictures: Arc<Semaphore>,
}

struct Link {
    id: u64,
    /// 承認済みの端末の番号。まだなら `None`。
    device: Option<u64>,
    /// ログイン1回ごとの番号。
    login: String,
    /// メールの番号で、本人と確かめた時刻。
    proven: u64,
    out: mpsc::Sender<Parcel>,
    close: Arc<Notify>,
    /// ためきれずに切った。続きが抜けるので、もう何も送らない。
    cut: Arc<AtomicBool>,
}

/// 承認の頼み。
struct Ask {
    request: Request,
    label: String,
    /// 頼んだ端末と、そのログインの印。
    from: u64,
    login: Arc<Session>,
    token: String,
    /// 番号で確かめている端末。
    approver: Option<u64>,
    until: Instant,
}

/// 接続の側が持つ、部屋の中の自分。
pub struct Seat {
    account: Account,
    room: Arc<Mutex<Room>>,
    pub id: u64,
    pub device: Option<u64>,
    pub login: Arc<Session>,
    /// 送りかけのものの枠。
    pub coming: Budget,
    pub flows: Arc<Flows>,
    token: String,
    nonce: [u8; 32],
    pub out: mpsc::Receiver<Parcel>,
    /// サーバーの側から切る。
    pub close: Arc<Notify>,
    /// 送り残しも捨てて切る。
    pub cut: Arc<AtomicBool>,
}

/// 接続を切る理由。
pub enum Leave {
    Refused(Refusal),
    /// データベースにつながらないなど。
    Trouble(String),
}

impl From<sqlx::Error> for Leave {
    fn from(error: sqlx::Error) -> Self {
        Self::Trouble(error.to_string())
    }
}

impl Link {
    /// 小さいものを送る。
    fn send(&self, message: &ToClient) {
        self.send_parcel(Parcel {
            bytes: encode(message).into(),
            space: None,
        });
    }

    fn send_parcel(&self, parcel: Parcel) {
        if !self.cut.load(Ordering::Relaxed) && self.out.try_send(parcel).is_err() {
            self.cut();
        }
    }

    /// 受け取るのが遅い端末のために、ため込まない。切れば、つなぎ直したときに続きを受け取れる。
    fn cut(&self) {
        self.cut.store(true, Ordering::Relaxed);
        self.close.notify_one();
    }
}

impl Room {
    fn known(&self) -> impl Iterator<Item = &Link> {
        self.links.iter().filter(|link| link.device.is_some())
    }

    fn link(&self, id: u64) -> Option<&Link> {
        self.links.iter().find(|link| link.id == id)
    }

    /// どの端末にも同じものを送る。大きさの枠が無ければ、ため込まずに切る。
    fn tell<'a>(&self, links: impl Iterator<Item = &'a Link>, message: &ToClient) {
        let mut links = links.peekable();
        if links.peek().is_none() {
            return;
        }
        let bytes = Bytes::from(encode(message));
        let space = (bytes.len() > TINY).then(|| self.going.take(bytes.len()).map(Arc::new));
        for link in links {
            match &space {
                None => link.send_parcel(Parcel {
                    bytes: bytes.clone(),
                    space: None,
                }),
                Some(None) => link.cut(),
                Some(Some(space)) => link.send_parcel(Parcel {
                    bytes: bytes.clone(),
                    space: Some(space.clone()),
                }),
            }
        }
    }

    fn tell_known(&self, message: &ToClient) {
        self.tell(self.known(), message);
    }

    /// `doc` を開いている、`but` のほかの端末に送る。
    fn tell_others(&self, doc: Doc, but: u64, message: &ToClient) {
        let here = self.flows.here(doc);
        let others = self.links.iter();
        let others = others.filter(|link| link.id != but && here.contains(&link.id));
        self.tell(others, message);
    }

    /// クラウドの部分が替わったことを、替えた端末と、`doc` を開いている端末に伝える。
    fn tell_compacted(&self, doc: Doc, by: u64, seq: u64, manifest: Vec<u8>) {
        let here = self.flows.here(doc);
        let links = self.links.iter();
        let links = links.filter(|link| link.id == by || here.contains(&link.id));
        self.tell(links, &ToClient::Compacted { doc, seq, manifest });
    }

    /// 1人だけか、ほかにもいるかが変わったら伝える。
    fn tell_company(&self, doc: Doc, came: Option<u64>) {
        let open = self.flows.here(doc);
        let here = || self.links.iter().filter(|link| open.contains(&link.id));
        let others = here().count() > 1;
        let message = ToClient::Others { doc, others };
        match (came, here().count()) {
            (Some(_), 2) | (None, 1) => here().for_each(|link| link.send(&message)),
            (Some(came), 3..) => here()
                .filter(|link| link.id == came)
                .for_each(|link| link.send(&message)),
            _ => {}
        }
    }

    /// 端末 `which` を外す。`None` なら、すべて外す。切れる前に届いていたものも、もう扱わない。
    fn remove(&mut self, which: Option<u64>, refusal: Refusal) {
        let mut left = Vec::new();
        for link in &mut self.links {
            if which.is_none() || link.device == which {
                link.send(&ToClient::Refused(refusal));
                link.close.notify_one();
                link.device = None;
                left.extend(self.flows.leave(link.id));
            }
        }
        for doc in left {
            self.tell_company(doc, None);
        }
    }

    /// いなくなった接続を片付ける。
    fn leave(&mut self, id: u64) {
        let Some(at) = self.links.iter().position(|link| link.id == id) else {
            return;
        };
        self.links.swap_remove(at);
        for doc in self.flows.leave(id) {
            self.tell_company(doc, None);
        }
        // 頼んだ端末も、番号で確かめていた端末も、いなくなったら終わりにする。
        let gone = |ask: &Ask| ask.from == id || ask.approver == Some(id);
        while let Some(at) = self.asks.iter().position(gone) {
            let ask = self.asks.swap_remove(at);
            self.end_ask(&ask, false);
            if ask.from != id
                && let Some(link) = self.link(ask.from)
            {
                link.send(&ToClient::Denied);
            }
        }
    }

    /// まだ承認されていない端末の席を1つ空ける。いちばん多く使っているログインの、いちばん古い席にする。
    /// 新しい人を断ると、ログインだけを持つ人が席を埋めて、持ち主が復元コードで戻るのをふさげる。
    /// `login` でつないでくる席も数え、同じログインでつなぎ直すだけでは、ほかのログインの席を奪えないようにする。
    fn make_seat(&mut self, login: &str) {
        let strangers = || self.links.iter().filter(|link| link.device.is_none());
        let used = |each: &str| {
            strangers().filter(|link| link.login == each).count() + usize::from(each == login)
        };
        let old = strangers().max_by_key(|link| (used(&link.login), std::cmp::Reverse(link.id)));
        if let Some(link) = old {
            link.send(&ToClient::Refused(Refusal::TooMany));
            link.close.notify_one();
            self.leave(link.id);
        }
    }

    /// 断ったログインの、まだ承認されていない席をすべて切る。同じ接続や別の席から、頼み直させない。
    fn deny(&mut self, login: &str) {
        let denied = self.links.iter();
        let denied = denied.filter(|link| link.device.is_none() && link.login == login);
        let denied: Vec<_> = denied.map(|link| link.id).collect();
        for id in denied {
            let asked = self.asks.iter().any(|ask| ask.from == id);
            if let Some(link) = self.link(id) {
                link.send(&match asked {
                    true => ToClient::Denied,
                    false => ToClient::Refused(Refusal::Login),
                });
                link.close.notify_one();
            }
            self.leave(id);
        }
    }

    fn end_ask(&self, ask: &Ask, approved: bool) {
        let id = ask.request.id;
        self.tell_known(&ToClient::AskEnded { id, approved });
    }
}

impl Hub {
    pub fn new(store: Store, login: Login, storage: Option<Storage>) -> Self {
        Self {
            store,
            login,
            storage,
            quotas: Quotas::default(),
            rooms: Mutex::default(),
            next: AtomicU64::new(1),
            coming: Arc::new(Semaphore::new(WHOLE_COMING)),
            going: Arc::new(Semaphore::new(WHOLE_GOING)),
            going_short: Arc::new(Semaphore::new(WHOLE_GOING_SHORT)),
        }
    }

    /// 部屋に入る。`proof` は、承認済みの端末の番号と署名。確かめてから、初めに伝えることを送る。
    pub async fn enter(
        &self,
        login: Session,
        proof: Option<(u64, Vec<u8>)>,
        token: String,
        nonce: [u8; 32],
    ) -> Result<Seat, Leave> {
        let account = login.account;
        let device = proof.as_ref().map(|(device, _)| *device);
        let room = {
            let mut rooms = self.rooms.lock().await;
            // だれもいない部屋は片付ける。
            rooms.retain(|_, room| {
                Arc::strong_count(room) > 1
                    || room.try_lock().map_or(true, |room| !room.links.is_empty())
            });
            let new = || {
                let short = Budget::new(GOING_SHORT, &self.going_short);
                let going = Budget::new(GOING, &self.going).with_short(short);
                Arc::new(Mutex::new(Room {
                    links: Vec::new(),
                    flows: Arc::new(Flows::new(going.clone())),
                    asks: Vec::new(),
                    asked: VecDeque::new(),
                    coming: Budget::new(COMING, &self.coming),
                    going,
                    space: 0,
                    ledger: None,
                    pictures: Arc::new(Semaphore::new(PICTURES)),
                }))
            };
            rooms.entry(account).or_insert_with(new).clone()
        };
        let (sender, out) = mpsc::channel(WAITING);
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let close = Arc::new(Notify::new());
        let cut = Arc::new(AtomicBool::new(false));
        let (coming, flows) = {
            let mut inside = room.lock().await;
            let entering = async {
                let same = |link: &&Link| link.device.is_some() == device.is_some();
                let count = inside.links.iter().filter(same).count();
                if device.is_some() && count >= LINKS {
                    return Err(Leave::Refused(Refusal::TooMany));
                }
                if device.is_none() && count >= STRANGERS {
                    inside.make_seat(&login.id);
                }
                let link = Link {
                    id,
                    device,
                    login: login.id.clone(),
                    proven: 0,
                    out: sender,
                    close: close.clone(),
                    cut: cut.clone(),
                };
                match proof {
                    // 断ったログインかは、部屋の中で確かめ、断るのと行き違いに入れないようにする。
                    None => {
                        if self.store.is_denied(&account, &login.id).await? {
                            return Err(Leave::Refused(Refusal::Login));
                        }
                        let exists = self.store.recovery(&account).await?.is_some();
                        link.send(&ToClient::New { exists });
                    }
                    Some((device, signature)) => {
                        let readers = (Reader::Account(account), Reader::Login(login.id.clone()));
                        if !self.quotas.may_read(&readers.0, inside.space, 0)
                            || !self.quotas.may_read(&readers.1, 0, 0)
                        {
                            return Err(Leave::Refused(Refusal::TooMany));
                        }
                        let overview = self.store.overview(&account, device, &login.id).await?;
                        let overview = overview.ok_or(Leave::Refused(Refusal::Unknown))?;
                        // 端末の証明を確かめるまでは、何も伝えず、何も変えない。
                        let proven = overview.public.as_ref().is_some_and(|public| {
                            let message = signed(&nonce, &account, device, public);
                            verify(public, SIGN_HELLO, &message, &signature)
                        });
                        if !proven || overview.denied {
                            self.quotas.has_read(&readers.1, 0, overview.size);
                            return Err(Leave::Refused(match proven {
                                true => Refusal::Login,
                                false if overview.removed => Refusal::Removed,
                                false => Refusal::Unknown,
                            }));
                        }
                        self.quotas
                            .has_read(&readers.0, overview.ledger.space, overview.size);
                        self.store.see(&account, device, &login.id);
                        inside.space = overview.ledger.space;
                        let now = Instant::now();
                        inside.asks.retain(|ask| ask.until > now);
                        let asks = inside.asks.iter().filter(|ask| ask.approver.is_none());
                        let welcome = ToClient::Welcome {
                            docs: overview.docs,
                            usage: overview.ledger.usage(),
                            devices: overview.devices,
                            asks: asks
                                .map(|ask| (ask.request.clone(), ask.label.clone()))
                                .collect(),
                            recovery: sha256(&overview.recovery),
                            keys: overview.keys,
                            images: self.storage.is_some(),
                            now: UNIX_EPOCH.elapsed().map_or(0, |now| now.as_millis() as u64),
                        };
                        inside.ledger = Some(overview.ledger);
                        inside.tell([&link].into_iter(), &welcome);
                    }
                }
                inside.links.push(link);
                if device.is_some() {
                    inside.flows.enter(id);
                }
                Ok((inside.coming.clone(), inside.flows.clone()))
            };
            within(entering).await?
        };
        Ok(Seat {
            login: Arc::new(login),
            coming,
            flows,
            account,
            room,
            id,
            device,
            token,
            nonce,
            out,
            close,
            cut,
        })
    }

    /// 部屋を出る。
    pub async fn leave(&self, seat: Seat) {
        seat.room.lock().await.leave(seat.id);
    }

    /// 届いたものを扱う。
    pub async fn take(&self, seat: &Seat, message: ToServer) -> Result<(), Leave> {
        match seat.device {
            Some(device) => self.take_known(seat, device, message).await,
            None => self.take_stranger(seat, message).await,
        }
    }

    async fn take_known(&self, seat: &Seat, me: u64, message: ToServer) -> Result<(), Leave> {
        let account = &seat.account;
        if let ToServer::Live { doc, bytes } = message {
            if !(SMALLEST..=LIVE).contains(&bytes.len()) {
                return Err(Leave::Refused(Refusal::Broken));
            }
            seat.flows.pass(seat.id, me, doc, bytes);
            return Ok(());
        }
        if let ToServer::Prove { token } = message {
            let login = self.login.check(&token).await;
            let login = login.filter(|login| login.account == *account);
            let mut room = seat.room.lock().await;
            let link = room.links.iter_mut().find(|link| link.id == seat.id);
            if let (Some(login), Some(link)) = (login, link) {
                link.proven = login.proven;
            }
            return Ok(());
        }
        let room = seat.room.lock().await;
        if room.link(seat.id).is_none_or(|link| link.device.is_none()) {
            return Err(Leave::Refused(Refusal::Removed));
        }
        let removes = matches!(
            message,
            ToServer::RemoveDevice(_)
                | ToServer::Rotate { .. }
                | ToServer::SetRecovery { .. }
                | ToServer::DeleteAccount
        );
        let taken = within(self.take_in_room(seat, me, room, message)).await;
        if removes && matches!(taken, Err(Leave::Trouble(_))) {
            // 外せたか分からない。全員につなぎ直してもらい、データベースのとおりにする。
            seat.room.lock().await.links.iter().for_each(Link::cut);
        }
        taken
    }

    async fn take_in_room(
        &self,
        seat: &Seat,
        me: u64,
        mut room: MutexGuard<'_, Room>,
        message: ToServer,
    ) -> Result<(), Leave> {
        let account = &seat.account;
        let reply = |room: &Room, message: &ToClient| {
            if let Some(link) = room.link(seat.id) {
                link.send(message);
            }
        };
        // 開いたままの端末を触られただけで、作品を消されたり、持ち主が締め出されたりしないようにする。
        let grave = match &message {
            ToServer::RemoveDevice(device) => *device != me,
            ToServer::Rotate { .. } | ToServer::SetRecovery { .. } | ToServer::DeleteAccount => {
                true
            }
            _ => false,
        };
        if grave
            && !room
                .link(seat.id)
                .is_some_and(|link| is_proven(link.proven))
        {
            reply(&room, &ToClient::Unproven);
            return Ok(());
        }
        match message {
            ToServer::Open { doc, seq } => {
                // データベースの番号は、これより大きくならない。負の数に化けて、どれよりも前だと読まれる。
                if i64::try_from(seq).is_err() {
                    return Err(Leave::Refused(Refusal::Broken));
                }
                let reader = Reader::Account(*account);
                let ledger = self.ledger(account, &mut room).await?;
                let (erased, here) = (ledger.is_erased(doc), ledger.has(doc));
                let most = ledger.reading(doc, seq);
                room.ledger = Some(ledger);
                if erased {
                    reply(&room, &ToClient::Erased { doc });
                    return Ok(());
                }
                // 読む前に、読むかもしれない分の枠を取り、読んだあとで、使わない分を返す。
                let space = room.going.take(usize::try_from(most).unwrap_or(usize::MAX));
                let mut space = space.ok_or(Leave::Refused(Refusal::TooMany))?;
                if !self.quotas.may_read(&reader, room.space, most) {
                    return Err(Leave::Refused(Refusal::TooMany));
                }
                // 無い文書を開き続けて、覚えておくものを増やさせない。
                if !here && room.flows.count(seat.id) >= DOCS {
                    return Err(Leave::Refused(Refusal::TooMany));
                }
                let mut opened = Opened::default();
                if here {
                    let (read, senders) = self.store.read(account, doc, seq).await?;
                    opened = read;
                    // 書けたか分からなかったものが、あとから残っていた。
                    let agrees = |ledger: &Ledger| ledger.agrees(doc, opened.head);
                    room.ledger = room.ledger.take().filter(agrees);
                    if let Some(ledger) = &mut room.ledger {
                        ledger.learn(doc, senders);
                    }
                }
                let bytes = encode(&ToClient::Opened { doc, opened });
                self.quotas.has_read(&reader, room.space, bytes.len());
                shrink(&mut space, bytes.len());
                let bytes = bytes.into();
                if let Some(link) = room.link(seat.id) {
                    link.send_parcel(Parcel {
                        bytes,
                        space: Some(Arc::new(space)),
                    });
                }
                if room.flows.open(seat.id, doc) {
                    room.tell_company(doc, Some(seat.id));
                }
            }
            ToServer::Close { doc } => {
                if room.flows.close(seat.id, doc) {
                    room.tell_company(doc, None);
                }
            }
            ToServer::Push { doc, count, bytes } => {
                if bytes.len() < SMALLEST {
                    return Err(Leave::Refused(Refusal::Broken));
                }
                let next = self
                    .next(account, &mut room, doc, (me, count, bytes.len()))
                    .await?;
                let (mut ledger, next) = match next {
                    Ok(next) => next,
                    Err(never) => {
                        reply(&room, &refusal(doc, never));
                        return Ok(());
                    }
                };
                if !ledger.fits(doc, next) {
                    // つながっている間に、容量が増えているかもしれない。
                    ledger.space = self.store.space(account).await?;
                    room.space = ledger.space;
                }
                if !ledger.fits(doc, next) {
                    room.ledger = Some(ledger);
                    reply(&room, &ToClient::Full { doc });
                    return Ok(());
                }
                let pushing = self.store.push(account, doc, (me, count), next, &bytes);
                pushing.await?;
                ledger.keep(doc, me, count, next);
                let used = ledger.usage().used;
                room.ledger = Some(ledger);
                let seq = next.seq;
                let sealed = Sealed {
                    seq,
                    device: me,
                    count,
                    bytes,
                };
                room.tell_others(doc, seat.id, &ToClient::Batch { doc, sealed });
                let kept = ToClient::Kept {
                    doc,
                    count,
                    seq,
                    used,
                };
                reply(&room, &kept);
            }
            ToServer::Compact {
                doc,
                base,
                seq,
                parts,
                manifest,
            } => {
                check_parts(&parts, &manifest)?;
                let mut ledger = self.ledger(account, &mut room).await?;
                let spare = ledger.spare();
                let compacting =
                    self.store
                        .compact(account, doc, (base, seq), (parts, &manifest), spare);
                let replaced = compacting.await?;
                if let Replaced::Done(size, folded) = replaced {
                    ledger.replace(doc, seq, manifest.len(), (size, folded));
                }
                let usage = ledger.usage();
                room.ledger = Some(ledger);
                match replaced {
                    // 先に替えた端末のものが、もう届いている。
                    Replaced::Stale => {}
                    Replaced::Full => reply(&room, &ToClient::Full { doc }),
                    Replaced::Done(..) => {
                        room.tell_compacted(doc, seat.id, seq, manifest);
                        room.tell_known(&ToClient::Usage(usage));
                    }
                }
            }
            ToServer::Fold {
                doc,
                count,
                bytes,
                base,
                seq,
                parts,
                manifest,
            } => {
                check_parts(&parts, &manifest)?;
                if bytes.len() < SMALLEST {
                    return Err(Leave::Refused(Refusal::Broken));
                }
                let next = self
                    .next(account, &mut room, doc, (me, count, bytes.len()))
                    .await?;
                let (mut ledger, next) = match next {
                    Ok(next) => next,
                    Err(never) => {
                        reply(&room, &refusal(doc, never));
                        return Ok(());
                    }
                };
                if next.seq != seq {
                    room.ledger = Some(ledger);
                    reply(&room, &ToClient::Stale { doc });
                    return Ok(());
                }
                let (batch, spare) = ((me, count, &bytes[..]), ledger.spare());
                let folding =
                    self.store
                        .fold(account, doc, batch, (base, next), (parts, &manifest), spare);
                let replaced = folding.await?;
                if let Replaced::Done(size, folded) = replaced {
                    ledger.keep(doc, me, count, next);
                    ledger.replace(doc, seq, manifest.len(), (size, folded));
                }
                let usage = ledger.usage();
                room.ledger = Some(ledger);
                match replaced {
                    Replaced::Stale => reply(&room, &ToClient::Stale { doc }),
                    Replaced::Full => reply(&room, &ToClient::Full { doc }),
                    Replaced::Done(..) => {
                        let sealed = Sealed {
                            seq,
                            device: me,
                            count,
                            bytes,
                        };
                        room.tell_others(doc, seat.id, &ToClient::Batch { doc, sealed });
                        let kept = ToClient::Kept {
                            doc,
                            count,
                            seq,
                            used: usage.used,
                        };
                        reply(&room, &kept);
                        room.tell_compacted(doc, seat.id, seq, manifest);
                        room.tell_known(&ToClient::Usage(usage));
                    }
                }
            }
            ToServer::Erase { doc } => {
                // 本棚が無いと、ほかの作品も開けない。
                if doc == LIBRARY {
                    return Err(Leave::Refused(Refusal::Broken));
                }
                let ledger = self.ledger(account, &mut room).await?;
                if ledger.has(doc) {
                    self.store.erase(account, doc).await?;
                    // ほかの文書で使っている画像だけが残る。
                    self.recount(account, &mut room).await?;
                } else {
                    room.ledger = Some(ledger);
                }
            }
            ToServer::Upload { image, size } => {
                if !(1..=IMAGE).contains(&size) {
                    return Err(Leave::Refused(Refusal::Broken));
                }
                let answer = |answer| ToClient::Image { image, answer };
                let mut ledger = self.ledger(account, &mut room).await?;
                let found = self.store.image(account, image).await?;
                // 文書がまだクラウドに無いか、もう消した。
                if self.storage.is_none() || !ledger.has(image.doc) {
                    room.ledger = Some(ledger);
                    reply(&room, &answer(ImageAnswer::Later));
                    return Ok(());
                }
                if let Some((_, true)) = found {
                    room.ledger = Some(ledger);
                    reply(&room, &answer(ImageAnswer::Kept));
                    return Ok(());
                }
                // 前にも頼まれて上げ終えていなければ、もう数えてある。
                let counted = found.map_or(0, |(size, _)| size + ROW);
                let grown = (size + ROW).cast_signed() - counted.cast_signed();
                if grown > ledger.spare() {
                    // つながっている間に、容量が増えているかもしれない。
                    ledger.space = self.store.space(account).await?;
                    room.space = ledger.space;
                }
                if grown > 0 && grown > ledger.spare() {
                    room.ledger = Some(ledger);
                    reply(&room, &answer(ImageAnswer::Full));
                    return Ok(());
                }
                self.store.add_image(account, image, size).await?;
                self.recount(account, &mut room).await?;
                self.ask_storage(seat, &room, image, |storage, path| async move {
                    storage.put(path).await.map(ImageAnswer::Put)
                });
            }
            ToServer::Uploaded { image } => {
                let found = self.store.image(account, image).await?;
                match found {
                    Some((size, false)) => self.check_image(seat, &room, image, size),
                    found => {
                        let answer = match found {
                            Some(_) => ImageAnswer::Kept,
                            None => ImageAnswer::Later,
                        };
                        reply(&room, &ToClient::Image { image, answer });
                    }
                }
            }
            ToServer::Download { image } => {
                let reader = Reader::Account(*account);
                let found = self.store.image(account, image).await?;
                let answer = match found {
                    Some((size, true)) if self.quotas.may_read(&reader, room.space, size) => {
                        self.quotas.has_read(&reader, room.space, size as usize);
                        self.ask_storage(seat, &room, image, |storage, path| async move {
                            storage.get(path).await.map(ImageAnswer::Get)
                        });
                        return Ok(());
                    }
                    Some((_, true)) => ImageAnswer::Later,
                    _ => ImageAnswer::Missing,
                };
                reply(&room, &ToClient::Image { image, answer });
            }
            ToServer::Use { doc, image } => {
                let ledger = self.ledger(account, &mut room).await?;
                if doc != image.doc && ledger.has(doc) && ledger.spare() > -OVER {
                    self.store.use_image(account, doc, image).await?;
                    self.recount(account, &mut room).await?;
                } else {
                    room.ledger = Some(ledger);
                }
            }
            ToServer::RemoveDevice(device) if device == me => {
                self.store.remove_device(account, me).await?;
                room.remove(Some(me), Refusal::Removed);
                let devices = self.store.devices(account).await?;
                room.tell_known(&ToClient::Devices(devices));
            }
            ToServer::RemoveDevice(_) | ToServer::AskHolders => {
                self.tell_holders(&room, seat).await?
            }
            ToServer::Rotate {
                remove,
                generation,
                devices,
                recovery,
            } => {
                if recovery.wrapped.len() > WRAPPED {
                    return Err(Leave::Refused(Refusal::Broken));
                }
                if remove == me {
                    return self.tell_holders(&room, seat).await;
                }
                let renewed = Renewed::Removed(remove, &recovery);
                self.rotate(seat, &mut room, generation, renewed, devices)
                    .await?;
            }
            ToServer::Register(holder) => {
                check_holder(&holder)?;
                self.store.register(account, me, &holder).await?;
            }
            ToServer::SetRecovery {
                public,
                wrapped,
                holder,
                generation,
                devices,
            } => {
                check_sizes(&public, &wrapped)?;
                check_holder(&holder)?;
                let renewed = Renewed::Words {
                    public: &public,
                    wrapped: &wrapped,
                    holder: &holder,
                };
                if self
                    .rotate(seat, &mut room, generation, renewed, devices)
                    .await?
                {
                    room.tell_known(&ToClient::Recovery(sha256(&public)));
                }
            }
            ToServer::DeleteAccount => {
                self.store.delete_account(account).await?;
                room.remove(None, Refusal::Deleted);
            }
            ToServer::Claim { id, claim } => {
                if encode(&claim).len() > CLAIM {
                    return Err(Leave::Refused(Refusal::Broken));
                }
                let found = room.asks.iter_mut().find(|ask| ask.request.id == id);
                let ask = found.filter(|ask| {
                    ask.request.route == Route::Number
                        && ask.approver.is_none()
                        && ask.until > Instant::now()
                });
                let Some(ask) = ask else {
                    let approved = false;
                    reply(&room, &ToClient::AskEnded { id, approved });
                    return Ok(());
                };
                ask.approver = Some(seat.id);
                let from = ask.from;
                if let Some(link) = room.link(from) {
                    link.send(&ToClient::Claimed(claim));
                }
                // ほかの端末では、もう答えられない。
                let ended = ToClient::AskEnded {
                    id,
                    approved: false,
                };
                let others = room.known().filter(|link| link.id != seat.id);
                others.for_each(|link| link.send(&ended));
            }
            ToServer::Approve {
                id,
                claim,
                wrapped,
                generation,
            } => {
                if encode(&claim).len() > CLAIM || wrapped.len() > WRAPPED {
                    return Err(Leave::Refused(Refusal::Broken));
                }
                let allowed = |ask: &Ask| {
                    ask.until > Instant::now()
                        && (ask.request.route == Route::Scan || ask.approver == Some(seat.id))
                };
                let mut asks = room.asks.iter();
                let found = asks.position(|ask| ask.request.id == id && allowed(ask));
                let Some(at) = found else {
                    let approved = false;
                    reply(&room, &ToClient::AskEnded { id, approved });
                    return Ok(());
                };
                // データベースの返事が無いまま切れたときに、頼んだ端末を待たせ続けないように、頼みは最後に外す。
                let now = self.store.generation(account).await?;
                // 行き違いに主鍵が新しくなった。前の主鍵では、もう何も読めない。
                if generation != now {
                    let ask = room.asks.swap_remove(at);
                    if let Some(link) = room.link(ask.from) {
                        link.send(&ToClient::Denied);
                    }
                    room.end_ask(&ask, false);
                    return Ok(());
                }
                let added = self.add(account, &room.asks[at]).await?;
                let ask = room.asks.swap_remove(at);
                if let Some(refusal) = why(&added) {
                    if let Some(link) = room.link(ask.from) {
                        link.send(&ToClient::Refused(refusal));
                    }
                    room.end_ask(&ask, false);
                    if added == Added::Taken {
                        // 承認した端末には、わけも伝える。
                        reply(&room, &ToClient::AskTaken { id });
                    }
                    return Ok(());
                }
                if let Some(link) = room.link(ask.from) {
                    link.send(&ToClient::Approved { claim, wrapped });
                }
                room.end_ask(&ask, true);
                let devices = self.store.devices(account).await?;
                room.tell_known(&ToClient::Devices(devices));
            }
            ToServer::Deny { id } => {
                let found = room.asks.iter().find(|ask| ask.request.id == id);
                if let Some(ask) = found {
                    let (login, token) = (ask.login.id.clone(), ask.token.clone());
                    self.store.deny(account, &login).await?;
                    room.deny(&login);
                    drop(room);
                    self.login.sign_out(token).await;
                }
            }
            _ => return Err(Leave::Refused(Refusal::Broken)),
        }
        Ok(())
    }

    /// 部屋から台帳を取り出す。無ければ、データベースから読む。使い終えたら戻す。
    async fn ledger(&self, account: &Account, room: &mut Room) -> Result<Ledger, Leave> {
        if let Some(ledger) = room.ledger.take() {
            return Ok(ledger);
        }
        let (ledger, size) = self.store.ledger(account).await?;
        room.space = ledger.space;
        self.quotas
            .has_read(&Reader::Account(*account), room.space, size);
        Ok(ledger)
    }

    /// 画像が増えるか減ったので、台帳を読み直して、使用量を伝える。
    async fn recount(&self, account: &Account, room: &mut Room) -> Result<(), Leave> {
        room.ledger = None;
        let ledger = self.ledger(account, room).await?;
        let usage = ledger.usage();
        room.ledger = Some(ledger);
        room.tell_known(&ToClient::Usage(usage));
        Ok(())
    }

    /// 画像の置き場に頼み、返事が来たら、頼んだ端末に送る。待つ間も、部屋と、ほかの頼みは止めない。
    fn ask_storage<F>(
        &self,
        seat: &Seat,
        room: &Room,
        image: Image,
        act: impl FnOnce(Storage, String) -> F + Send + 'static,
    ) where
        F: Future<Output = Option<ImageAnswer>> + Send,
    {
        let asking = room.pictures.clone().try_acquire_owned().ok();
        let asking = self.storage.clone().zip(asking);
        let path = image_path(&seat.account, image);
        let (room, id) = (seat.room.clone(), seat.id);
        tokio::spawn(async move {
            let answer = match asking {
                Some((storage, _asking)) => act(storage, path).await,
                None => None,
            };
            let answer = answer.unwrap_or(ImageAnswer::Later);
            if let Some(link) = room.lock().await.link(id) {
                link.send(&ToClient::Image { image, answer });
            }
        });
    }

    /// 上がった画像が、頼まれた大きさかを確かめる。アドレスは大きさを縛れないので、違えば使わない。
    fn check_image(&self, seat: &Seat, room: &Room, image: Image, size: u64) {
        let (store, account) = (self.store.clone(), seat.account);
        let place = seat.room.clone();
        self.ask_storage(seat, room, image, move |storage, path| async move {
            let real = storage.size(path).await??;
            let ending = async {
                let mut room = place.lock().await;
                let ended = store.end_image(&account, image, real == size).await?;
                if real != size {
                    // もう数えないので、次に使うときに読み直す。
                    room.ledger = None;
                }
                Ok(ended && real == size)
            };
            within(ending)
                .await
                .is_ok_and(|kept| kept)
                .then_some(ImageAnswer::Kept)
        });
    }

    /// もう使わない画像を、ときどき片付ける。
    pub async fn sweep(&self) {
        let Some(storage) = &self.storage else { return };
        loop {
            match self.store.sweep(storage).await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(error) => eprintln!("使わない画像を片付けられませんでした：{error}"),
            }
            tokio::time::sleep(SWEEPING).await;
        }
    }

    /// 取り出した台帳と、端末の `count` 番目の、`size` バイトのまとまりを足す場所。足せないなら、台帳は部屋に戻す。
    async fn next(
        &self,
        account: &Account,
        room: &mut Room,
        doc: Doc,
        (device, count, size): (u64, u64, usize),
    ) -> Result<Result<(Ledger, Next), Never>, Leave> {
        let mut ledger = self.ledger(account, room).await?;
        if ledger.lacks_senders(doc) {
            ledger.learn(doc, self.store.senders(account, doc).await?);
        }
        Ok(match ledger.next(doc, device, count, size) {
            Ok(next) => Ok((ledger, next)),
            Err(never) => {
                room.ledger = Some(ledger);
                Err(never)
            }
        })
    }

    /// 新しい主鍵を渡す相手を、頼んだ端末に伝える。
    async fn tell_holders(&self, room: &Room, seat: &Seat) -> Result<(), Leave> {
        let reader = Reader::Account(seat.account);
        if !self.quotas.may_read(&reader, room.space, 0) {
            return Err(Leave::Refused(Refusal::TooMany));
        }
        let holders = self.store.holders(&seat.account).await?;
        let message = ToClient::Holders {
            generation: holders.generation,
            devices: holders.devices,
            recovery: holders.recovery,
        };
        let size = encode(&message).len();
        self.quotas.has_read(&reader, room.space, size);
        room.tell(room.link(seat.id).into_iter(), &message);
        Ok(())
    }

    /// 主鍵を新しくして、残りの端末に渡す。渡す相手が変わっていたら、伝え直して `false` を返す。
    async fn rotate(
        &self,
        seat: &Seat,
        room: &mut Room,
        generation: u64,
        renewed: Renewed<'_>,
        devices: Vec<(u64, Option<Given>)>,
    ) -> Result<bool, Leave> {
        let account = &seat.account;
        let mut given = devices.iter().filter_map(|(_, given)| given.as_ref());
        if given.any(|given| given.wrapped.len() > WRAPPED) {
            return Err(Leave::Refused(Refusal::Broken));
        }
        let remove = match &renewed {
            Renewed::Removed(remove, _) => Some(*remove),
            Renewed::Words { .. } => None,
        };
        let holders = self.store.holders(account).await?;
        let left = holders.devices.iter().map(|(id, _)| *id);
        let left: HashSet<_> = left.filter(|id| Some(*id) != remove).collect();
        let given: HashSet<_> = devices.iter().map(|(id, _)| *id).collect();
        // 相手を尋ねてから、端末が加わるか外れるかした。ここで進めると、加わった端末が開けなくなる。
        if generation != holders.generation
            || given != left
            || remove.is_some() && holders.recovery.is_none()
        {
            self.tell_holders(room, seat).await?;
            return Ok(false);
        }
        let logins = self.store.rotate(account, renewed, &devices).await?;
        if remove.is_some() {
            room.remove(remove, Refusal::Removed);
        }
        for (device, given) in devices {
            let Some(Given { wrapped, .. }) = given else {
                room.remove(Some(device), Refusal::Removed);
                continue;
            };
            let links = room.links.iter().filter(|link| link.device == Some(device));
            room.tell(links, &ToClient::Rekeyed { wrapped });
        }
        // 端末はもう外れているので、ログインを終わらせられなくても続ける。
        if !logins.is_empty()
            && let Err(error) = self.store.end_logins(account, &logins).await
        {
            eprintln!("外した端末のログインを終わらせられませんでした：{error}");
        }
        let devices = self.store.devices(account).await?;
        room.tell_known(&ToClient::Devices(devices));
        Ok(true)
    }

    async fn add(&self, account: &Account, ask: &Ask) -> Result<Added, Leave> {
        let device = NewDevice {
            id: ask.request.device,
            public: ask.request.public.clone(),
            label: ask.label.clone(),
        };
        Ok(self.store.add_device(account, &device, false).await?)
    }

    async fn take_stranger(&self, seat: &Seat, message: ToServer) -> Result<(), Leave> {
        let room = seat.room.lock().await;
        // 席を空けるために切られた。
        if room.link(seat.id).is_none() {
            return Err(Leave::Refused(Refusal::TooMany));
        }
        within(self.take_stranger_in_room(seat, room, message)).await
    }

    async fn take_stranger_in_room(
        &self,
        seat: &Seat,
        mut room: MutexGuard<'_, Room>,
        message: ToServer,
    ) -> Result<(), Leave> {
        let account = &seat.account;
        let answer = match message {
            ToServer::Create {
                device,
                recovery,
                wrapped,
                holder,
            } => {
                let device = check_device(device)?;
                check_sizes(&recovery, &wrapped)?;
                check_holder(&holder)?;
                let made = self
                    .store
                    .create(account, &device, &recovery, &wrapped, &holder);
                match made.await {
                    Ok(true) => ToClient::Joined {
                        wrapped,
                        given: None,
                    },
                    Ok(false) => ToClient::Refused(Refusal::Exists),
                    // ログインの利用者が、もう消えている。
                    Err(sqlx::Error::Database(error)) if error.is_foreign_key_violation() => {
                        ToClient::Refused(Refusal::Login)
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            ToServer::Recover { device, signature } => {
                let device = check_device(device)?;
                let message = signed(&seat.nonce, account, device.id, &device.public);
                let kept = self.store.recovery(account).await?;
                match kept {
                    Some(Words {
                        public,
                        wrapped,
                        given,
                    }) if verify(&public, SIGN_RECOVER, &message, &signature) => {
                        let added = self.store.add_device(account, &device, true).await?;
                        if let Some(refusal) = why(&added) {
                            ToClient::Refused(refusal)
                        } else {
                            let devices = self.store.devices(account).await?;
                            room.tell_known(&ToClient::Devices(devices));
                            ToClient::Joined { wrapped, given }
                        }
                    }
                    _ => ToClient::Refused(Refusal::Recovery),
                }
            }
            ToServer::Ask { request, label } => {
                check_public(&request.public)?;
                // 断るときに、このログインを取り消せるようにする。
                if !seat.login.lasts(PAIRING_SECONDS) {
                    return Err(Leave::Refused(Refusal::Login));
                }
                let now = Instant::now();
                while room
                    .asked
                    .front()
                    .is_some_and(|(at, _)| now - *at > ASKS_IN)
                {
                    room.asked.pop_front();
                }
                let mine = room.asked.iter().filter(|(_, id)| *id == seat.login.id);
                if mine.count() >= ASKS || room.asked.len() >= WHOLE_ASKS {
                    return Err(Leave::Refused(Refusal::TooMany));
                }
                room.asked.push_back((now, seat.login.id.clone()));
                // 確かめ方を選び直したら、前の頼みは終わりにする。
                let before = room.asks.iter().position(|ask| ask.from == seat.id);
                if let Some(at) = before {
                    let ask = room.asks.swap_remove(at);
                    room.end_ask(&ask, false);
                }
                let label = clean(&label);
                room.tell_known(&ToClient::Asked {
                    request: request.clone(),
                    label: label.clone(),
                });
                room.asks.push(Ask {
                    request,
                    label,
                    from: seat.id,
                    login: seat.login.clone(),
                    token: seat.token.clone(),
                    approver: None,
                    until: now + Duration::from_secs(PAIRING_SECONDS),
                });
                return Ok(());
            }
            ToServer::Reveal { nonce } => {
                let ask = room.asks.iter().find(|ask| ask.from == seat.id);
                if let Some(ask) = ask
                    && let Some(link) = ask.approver.and_then(|id| room.link(id))
                {
                    let id = ask.request.id;
                    link.send(&ToClient::Revealed { id, nonce });
                }
                return Ok(());
            }
            _ => return Err(Leave::Refused(Refusal::Broken)),
        };
        if let Some(link) = room.link(seat.id) {
            link.send(&answer);
        }
        Ok(())
    }
}

/// 部屋の中でデータベースとやり取りする。待ちすぎたら、接続を切って部屋を空ける。書けたか分からないものは、
/// 端末がつなぎ直して確かめる。
async fn within<T>(act: impl Future<Output = Result<T, Leave>>) -> Result<T, Leave> {
    let late = |_| Leave::Trouble("データベースの返事が無い".into());
    timeout(PATIENCE, act).await.map_err(late)?
}

/// まとまりを足せないことを、送ってきた端末に伝える。
fn refusal(doc: Doc, never: Never) -> ToClient {
    match never {
        Never::Stale => ToClient::Stale { doc },
        Never::Erased => ToClient::Erased { doc },
        Never::Full => ToClient::Full { doc },
    }
}

/// 端末を加えられなかったわけ。
fn why(added: &Added) -> Option<Refusal> {
    match added {
        Added::Done => None,
        Added::Taken => Some(Refusal::Taken),
        Added::Full => Some(Refusal::TooMany),
    }
}

fn check_public(public: &[u8]) -> Result<(), Leave> {
    match public.len() == PUBLIC_SIZE {
        true => Ok(()),
        false => Err(Leave::Refused(Refusal::Broken)),
    }
}

fn check_parts(parts: &[(Tag, Option<Vec<u8>>)], manifest: &[u8]) -> Result<(), Leave> {
    let mut parts = parts.iter().filter_map(|(_, bytes)| bytes.as_ref());
    match manifest.len() <= MANIFEST && parts.all(|bytes| bytes.len() >= SMALLEST) {
        true => Ok(()),
        false => Err(Leave::Refused(Refusal::Broken)),
    }
}

fn check_sizes(public: &[u8], wrapped: &[u8]) -> Result<(), Leave> {
    check_public(public)?;
    match wrapped.len() <= WRAPPED {
        true => Ok(()),
        false => Err(Leave::Refused(Refusal::Broken)),
    }
}

fn check_holder(holder: &Holder) -> Result<(), Leave> {
    match holder.public.len() <= HOLDER {
        true => Ok(()),
        false => Err(Leave::Refused(Refusal::Broken)),
    }
}

fn check_device(device: NewDevice) -> Result<NewDevice, Leave> {
    check_public(&device.public)?;
    let label = clean(&device.label);
    Ok(NewDevice { label, ..device })
}

/// 端末の名前。ほかの端末の画面に出るので、見えない文字と、向きを変える文字は外す。
fn clean(label: &str) -> String {
    let all: Vec<char> = label.chars().collect();
    let joins = |at: usize| {
        let around = at
            .checked_sub(1)
            .and_then(|at| all.get(at))
            .zip(all.get(at + 1));
        around.is_some_and(|(before, after)| is_emoji(*before) && is_emoji(*after))
    };
    let shown = |(at, c): (usize, &char)| match c {
        // いくつかをつないで1つにした絵文字は、ばらさない。
        '\u{200d}' => joins(at),
        c => !c.is_control() && !is_format(*c),
    };
    let kept = all.iter().enumerate().filter(|each| shown(*each));
    let label: String = kept.map(|(_, c)| c).take(LABEL_LENGTH).collect();
    label.trim_end_matches('\u{200d}').into()
}

fn is_emoji(c: char) -> bool {
    matches!(c, '\u{2190}'..='\u{21ff}' | '\u{2300}'..='\u{23ff}' | '\u{2600}'..='\u{27bf}'
        | '\u{2b00}'..='\u{2bff}' | '\u{fe0f}' | '\u{1f000}'..='\u{1faff}')
}

/// 書式の文字（Unicode の Cf）と、行と段落を分ける文字。
fn is_format(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}'
        | '\u{890}'..='\u{891}' | '\u{8e2}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
        | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}'
        | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1343f}' | '\u{1bca0}'..='\u{1bca3}'
        | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e007f}')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// いくつかのアカウントが使えるだけ使っても、ほかの人の分が残る。
    #[test]
    fn a_few_accounts_cannot_take_all_the_space() {
        for (most, whole) in [(COMING, WHOLE_COMING), (GOING, WHOLE_GOING)] {
            let whole = Arc::new(Semaphore::new(whole));
            let mut held = Vec::new();
            for _ in 0..8 {
                let budget = Budget::new(most, &whole);
                while let Some(space) = budget.take(64 << 10) {
                    held.push(space);
                }
            }
            assert!(Budget::new(most, &whole).take(200_000).is_some());
        }
    }

    /// 多くのアカウントが受け取らずにいても、ほかの人はふつうの作品を開ける。
    #[test]
    fn many_accounts_cannot_stop_others_from_opening() {
        let whole = Arc::new(Semaphore::new(WHOLE_GOING));
        let short = Arc::new(Semaphore::new(WHOLE_GOING_SHORT));
        let new = || Budget::new(GOING, &whole).with_short(Budget::new(GOING_SHORT, &short));
        let mut held = Vec::new();
        for _ in 0..30 {
            let budget = new();
            for size in [100_000_000, 10 << 20, 64 << 10] {
                held.extend(std::iter::from_fn(|| budget.take(size)));
            }
        }
        assert!(new().take(200_000).is_some());
        // 小さいものの枠を使い切っても、残りの枠を使える。
        drop(held);
        let budget = new();
        let held: Vec<_> = (0..40).map(|_| budget.take(SHORT)).collect();
        assert!(held.iter().all(Option::is_some));
    }

    #[test]
    fn a_label_keeps_only_what_is_seen() {
        for (label, shown) in [
            ("太郎の iPhone（ガ）", "太郎の iPhone（ガ）"),
            ("👨‍👩‍👧と❤️‍🔥", "👨‍👩‍👧と❤️‍🔥"),
            ("Mac\u{202e}\u{200b}\u{feff}\n", "Mac"),
            ("i\u{200d}Pad\u{200d}", "iPad"),
        ] {
            assert_eq!(clean(label), shown);
        }
        assert_eq!(clean(&"あ".repeat(99)).chars().count(), LABEL_LENGTH);
    }
}
