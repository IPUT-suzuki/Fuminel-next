//! 同じアカウントの端末どうしをつなぐ。
//!
//! アカウントごとに部屋を1つ作り、変更は部屋の中で1つずつ順番に扱う。番号を付けた順番のとおりに、
//! どの端末にも届く。

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use fuminel_crypto::{
    Account, PUBLIC_SIZE,
    pairing::{Request, Route},
    sha256, verify,
};
use fuminel_protocol::{
    Doc, LABEL_LENGTH, NewDevice, PAIRING_SECONDS, Refusal, SIGN_RECOVER, Sealed, ToClient,
    ToServer, encode, signed,
};
use tokio::sync::{Mutex, Notify, OwnedSemaphorePermit, Semaphore, mpsc};

use crate::{
    login::Login,
    store::{Kept, Store},
};

/// 1つのアカウントで、同時につなげる数。
const LINKS: usize = 30;
/// そのうち、まだ承認されていない端末の数。別に数え、ログインだけを持つ人が正規の端末を締め出せないようにする。
const STRANGERS: usize = 5;
/// 1つのアカウントに、同時に送りかけてよい文書の大きさ（KiB）。受け取らない端末に、メモリを使わせない。
const SENDING: u32 = 128 << 10;
/// 承認を頼める数と、数える長さ。
const ASKS: usize = 10;
const ASKS_IN: Duration = Duration::from_secs(600);
/// 封をしたまとまりは、これより小さくならない。
const SMALLEST: usize = 512;
/// 包んだ主鍵の大きさの上限。
const WRAPPED: usize = 1024;

pub struct Hub {
    pub store: Store,
    pub login: Login,
    rooms: Mutex<HashMap<Account, Arc<Mutex<Room>>>>,
    next: AtomicU64,
}

/// 端末に送るもの。送り終えると、大きさの枠を返す。
pub struct Parcel {
    pub bytes: Vec<u8>,
    pub space: Option<OwnedSemaphorePermit>,
}

/// 1つのアカウントで、いまつながっている端末。
struct Room {
    links: Vec<Link>,
    asks: Vec<Ask>,
    /// 最近、承認を頼まれた時刻。
    asked: VecDeque<Instant>,
    /// 送りかけてよい、残りの大きさ。
    space: Arc<Semaphore>,
}

impl Default for Room {
    fn default() -> Self {
        Self {
            links: Vec::new(),
            asks: Vec::new(),
            asked: VecDeque::new(),
            space: Arc::new(Semaphore::new(SENDING as usize)),
        }
    }
}

struct Link {
    id: u64,
    /// 承認済みの端末の番号。まだなら `None`。
    device: Option<u64>,
    docs: HashSet<Doc>,
    out: mpsc::Sender<Parcel>,
    close: Arc<Notify>,
}

/// 承認の頼み。
struct Ask {
    request: Request,
    label: String,
    /// 頼んだ端末と、そのログインの印。
    from: u64,
    token: String,
    /// 番号で確かめている端末。
    approver: Option<u64>,
    until: Instant,
}

/// 接続の側が持つ、部屋の中の自分。
pub struct Seat {
    account: Account,
    room: Arc<Mutex<Room>>,
    id: u64,
    pub device: Option<u64>,
    token: String,
    nonce: [u8; 32],
    pub out: mpsc::Receiver<Parcel>,
    /// サーバーの側から切る。
    pub close: Arc<Notify>,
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
    fn send(&self, message: &ToClient) {
        self.send_bytes(encode(message));
    }

    /// 受け取るのが遅い端末のために、ため込まない。切れば、つなぎ直したときに続きを受け取れる。
    fn send_bytes(&self, bytes: Vec<u8>) {
        self.send_parcel(Parcel { bytes, space: None });
    }

    fn send_parcel(&self, parcel: Parcel) {
        if self.out.try_send(parcel).is_err() {
            self.close.notify_one();
        }
    }
}

impl Room {
    fn known(&self) -> impl Iterator<Item = &Link> {
        self.links.iter().filter(|link| link.device.is_some())
    }

    fn link(&self, id: u64) -> Option<&Link> {
        self.links.iter().find(|link| link.id == id)
    }

    fn tell_known(&self, message: &ToClient) {
        let bytes = encode(message);
        self.known().for_each(|link| link.send_bytes(bytes.clone()));
    }

    /// `doc` を開いている、`but` のほかの端末に送る。
    fn tell_others(&self, doc: Doc, but: u64, message: &ToClient) {
        let bytes = encode(message);
        self.links
            .iter()
            .filter(|link| link.id != but && link.docs.contains(&doc))
            .for_each(|link| link.send_bytes(bytes.clone()));
    }

    /// 1人だけか、ほかにもいるかが変わったら伝える。
    fn tell_company(&self, doc: Doc, came: Option<u64>) {
        let here = || self.links.iter().filter(|link| link.docs.contains(&doc));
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
    fn remove(&mut self, which: Option<u64>) {
        let mut left = Vec::new();
        for link in &mut self.links {
            if which.is_none() || link.device == which {
                link.send(&ToClient::Refused(Refusal::Removed));
                link.close.notify_one();
                link.device = None;
                left.extend(link.docs.drain());
            }
        }
        for doc in left {
            self.tell_company(doc, None);
        }
    }

    fn take_ask(&mut self, id: u64) -> Option<Ask> {
        let at = self.asks.iter().position(|ask| ask.request.id == id)?;
        Some(self.asks.swap_remove(at))
    }

    fn end_ask(&self, ask: &Ask, approved: bool) {
        let id = ask.request.id;
        self.tell_known(&ToClient::AskEnded { id, approved });
    }
}

impl Hub {
    pub fn new(store: Store, login: Login) -> Self {
        Self {
            store,
            login,
            rooms: Mutex::default(),
            next: AtomicU64::new(1),
        }
    }

    /// 部屋に入る。`device` は、証明の済んだ端末の番号。初めに伝えることも送る。
    pub async fn enter(
        &self,
        account: Account,
        device: Option<u64>,
        token: String,
        nonce: [u8; 32],
    ) -> Result<Seat, Leave> {
        let room = {
            let mut rooms = self.rooms.lock().await;
            // だれもいない部屋は片付ける。
            rooms.retain(|_, room| {
                Arc::strong_count(room) > 1
                    || room.try_lock().map_or(true, |room| !room.links.is_empty())
            });
            rooms.entry(account).or_default().clone()
        };
        let (sender, out) = mpsc::channel(256);
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let close = Arc::new(Notify::new());
        {
            let mut inside = room.lock().await;
            let same = |link: &&Link| link.device.is_some() == device.is_some();
            let most = if device.is_some() { LINKS } else { STRANGERS };
            if inside.links.iter().filter(same).count() >= most {
                return Err(Leave::Refused(Refusal::TooMany));
            }
            let link = Link {
                id,
                device,
                docs: HashSet::new(),
                out: sender,
                close: close.clone(),
            };
            match device {
                None => {
                    let exists = self.store.recovery(&account).await?.is_some();
                    link.send(&ToClient::New { exists });
                }
                Some(device) => {
                    let overview = self.store.overview(&account).await?;
                    // 証明を確かめたあと、ここに来るまでに外されたかもしれない。
                    if overview.devices.iter().all(|each| each.id != device) {
                        return Err(Leave::Refused(Refusal::Removed));
                    }
                    let now = Instant::now();
                    inside.asks.retain(|ask| ask.until > now);
                    let asks = inside.asks.iter().filter(|ask| ask.approver.is_none());
                    link.send(&ToClient::Welcome {
                        docs: overview.docs,
                        usage: overview.usage,
                        devices: overview.devices,
                        asks: asks
                            .map(|ask| (ask.request.clone(), ask.label.clone()))
                            .collect(),
                        recovery: sha256(&overview.recovery),
                    });
                }
            }
            inside.links.push(link);
        }
        Ok(Seat {
            account,
            room,
            id,
            device,
            token,
            nonce,
            out,
            close,
        })
    }

    /// 部屋を出る。
    pub async fn leave(&self, seat: Seat) {
        let mut room = seat.room.lock().await;
        let Some(at) = room.links.iter().position(|link| link.id == seat.id) else {
            return;
        };
        let link = room.links.swap_remove(at);
        for doc in link.docs {
            room.tell_company(doc, None);
        }
        // 頼んだ端末も、番号で確かめていた端末も、いなくなったら終わりにする。
        let gone = |ask: &Ask| ask.from == seat.id || ask.approver == Some(seat.id);
        while let Some(at) = room.asks.iter().position(gone) {
            let ask = room.asks.swap_remove(at);
            room.end_ask(&ask, false);
            if ask.from != seat.id
                && let Some(link) = room.link(ask.from)
            {
                link.send(&ToClient::Denied);
            }
        }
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
        let mut room = seat.room.lock().await;
        if room.link(seat.id).is_none_or(|link| link.device.is_none()) {
            return Err(Leave::Refused(Refusal::Removed));
        }
        let reply = |room: &Room, message: &ToClient| {
            if let Some(link) = room.link(seat.id) {
                link.send(message);
            }
        };
        match message {
            ToServer::Open { doc, seq } => {
                let opened = self.store.read(account, doc, seq).await?;
                let bytes = encode(&ToClient::Opened { doc, opened });
                let size = u32::try_from(bytes.len() >> 10).unwrap_or(u32::MAX);
                let space = room.space.clone().try_acquire_many_owned(size.min(SENDING));
                let space = space.map_err(|_| Leave::Refused(Refusal::TooMany))?;
                if let Some(link) = room.link(seat.id) {
                    link.send_parcel(Parcel {
                        bytes,
                        space: Some(space),
                    });
                }
                let mut links = room.links.iter_mut();
                let link = links.find(|link| link.id == seat.id);
                if link.is_some_and(|link| link.docs.insert(doc)) {
                    room.tell_company(doc, Some(seat.id));
                }
            }
            ToServer::Close { doc } => {
                let mut links = room.links.iter_mut();
                let link = links.find(|link| link.id == seat.id);
                if link.is_some_and(|link| link.docs.remove(&doc)) {
                    room.tell_company(doc, None);
                }
            }
            ToServer::Push { doc, count, bytes } => {
                if bytes.len() < SMALLEST {
                    return Err(Leave::Refused(Refusal::Broken));
                }
                let kept = self.store.push(account, doc, me, count, &bytes).await?;
                let answer = match kept {
                    Kept::Stale => ToClient::Stale { doc },
                    Kept::Full => ToClient::Full { doc },
                    Kept::Done(seq) => {
                        let sealed = Sealed {
                            seq,
                            device: me,
                            count,
                            bytes,
                        };
                        room.tell_others(doc, seat.id, &ToClient::Batch { doc, sealed });
                        ToClient::Kept { doc, count, seq }
                    }
                };
                reply(&room, &answer);
            }
            ToServer::Compact {
                doc,
                base,
                seq,
                parts,
                manifest,
            } => {
                let small = |part: &Option<Vec<u8>>| {
                    part.as_ref().is_some_and(|bytes| bytes.len() < SMALLEST)
                };
                if parts.iter().any(|(_, part)| small(part)) {
                    return Err(Leave::Refused(Refusal::Broken));
                }
                let compacting = self
                    .store
                    .compact(account, doc, (base, seq), parts, &manifest);
                match compacting.await? {
                    // 先に替えた端末のものが、もう届いている。
                    Kept::Stale => {}
                    Kept::Full => reply(&room, &ToClient::Full { doc }),
                    Kept::Done(()) => {
                        let message = ToClient::Compacted { doc, seq, manifest };
                        reply(&room, &message);
                        room.tell_others(doc, seat.id, &message);
                        let usage = self.store.usage(account).await?;
                        room.tell_known(&ToClient::Usage(usage));
                    }
                }
            }
            ToServer::RemoveDevice(device) => {
                self.store.remove_device(account, device).await?;
                room.remove(Some(device));
                let devices = self.store.devices(account).await?;
                room.tell_known(&ToClient::Devices(devices));
            }
            ToServer::SetRecovery { public, wrapped } => {
                check_sizes(&public, &wrapped)?;
                self.store.set_recovery(account, &public, &wrapped).await?;
                room.tell_known(&ToClient::Recovery(sha256(&public)));
            }
            ToServer::DeleteAccount => {
                self.store.delete_account(account).await?;
                room.remove(None);
            }
            ToServer::Claim { id, claim } => {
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
            ToServer::Approve { id, claim, wrapped } => {
                let allowed = |ask: &Ask| {
                    ask.until > Instant::now()
                        && (ask.request.route == Route::Scan || ask.approver == Some(seat.id))
                };
                let found = room
                    .asks
                    .iter()
                    .any(|ask| ask.request.id == id && allowed(ask));
                let Some(ask) = found.then(|| room.take_ask(id)).flatten() else {
                    let approved = false;
                    reply(&room, &ToClient::AskEnded { id, approved });
                    return Ok(());
                };
                self.add(account, &ask).await?;
                if let Some(link) = room.link(ask.from) {
                    link.send(&ToClient::Approved { claim, wrapped });
                }
                room.end_ask(&ask, true);
                let devices = self.store.devices(account).await?;
                room.tell_known(&ToClient::Devices(devices));
            }
            ToServer::Deny { id } => {
                if let Some(ask) = room.take_ask(id) {
                    if let Some(link) = room.link(ask.from) {
                        link.send(&ToClient::Denied);
                    }
                    room.end_ask(&ask, false);
                    drop(room);
                    self.login.sign_out(ask.token).await;
                }
            }
            _ => return Err(Leave::Refused(Refusal::Broken)),
        }
        Ok(())
    }

    async fn add(&self, account: &Account, ask: &Ask) -> Result<(), Leave> {
        let device = NewDevice {
            id: ask.request.device,
            public: ask.request.public.clone(),
            label: ask.label.clone(),
        };
        Ok(self.store.add_device(account, &device).await?)
    }

    async fn take_stranger(&self, seat: &Seat, message: ToServer) -> Result<(), Leave> {
        let account = &seat.account;
        let mut room = seat.room.lock().await;
        let answer = match message {
            ToServer::Create {
                device,
                recovery,
                wrapped,
            } => {
                let device = check_device(device)?;
                check_sizes(&recovery, &wrapped)?;
                let made = self.store.create(account, &device, &recovery, &wrapped);
                match made.await? {
                    true => ToClient::Joined { wrapped },
                    false => ToClient::Refused(Refusal::Exists),
                }
            }
            ToServer::Recover { device, signature } => {
                let device = check_device(device)?;
                let message = signed(&seat.nonce, account, device.id, &device.public);
                let kept = self.store.recovery(account).await?;
                match kept {
                    Some((public, wrapped))
                        if verify(&public, SIGN_RECOVER, &message, &signature) =>
                    {
                        self.store.add_device(account, &device).await?;
                        let devices = self.store.devices(account).await?;
                        room.tell_known(&ToClient::Devices(devices));
                        ToClient::Joined { wrapped }
                    }
                    _ => ToClient::Refused(Refusal::Recovery),
                }
            }
            ToServer::Ask { request, label } => {
                check_public(&request.public)?;
                let now = Instant::now();
                while room.asked.front().is_some_and(|at| now - *at > ASKS_IN) {
                    room.asked.pop_front();
                }
                if room.asked.len() >= ASKS {
                    return Err(Leave::Refused(Refusal::TooMany));
                }
                room.asked.push_back(now);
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

fn check_public(public: &[u8]) -> Result<(), Leave> {
    match public.len() == PUBLIC_SIZE {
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

fn check_device(device: NewDevice) -> Result<NewDevice, Leave> {
    check_public(&device.public)?;
    let label = clean(&device.label);
    Ok(NewDevice { label, ..device })
}

/// 端末の名前。ほかの端末の画面に出るので、見えない文字は外す。
fn clean(label: &str) -> String {
    let label = label.chars().filter(|c| !c.is_control());
    label.take(LABEL_LENGTH).collect()
}
