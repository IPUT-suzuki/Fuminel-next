//! 端末に残す文書：本棚と、作品ごとの中身。

use std::{
    collections::BTreeMap,
    rc::{Rc, Weak},
    time::Duration,
};

use async_channel::Sender;
use fuminel_core::{Aside, Batch, Field, Id, MARK, Mirror, Parent, Replica, State, Value};
use fuminel_protocol::Doc;
use fuminel_sync::{LIBRARY, doc_of};
use gpui::{App, AppContext, AsyncApp, Context, Entity, EventEmitter, Global, Task, WeakEntity};
use web_time::Instant;

use crate::{
    cloud,
    host::{self, WriteRequest, Written},
    images,
    login::now,
    status::Status,
};

/// 書くのをこれだけ止めたら残す。
const PAUSE: Duration = Duration::from_millis(500);
/// 書き続けていても、これだけたったら残す。
const LONGEST: Duration = Duration::from_secs(2);
/// 残せなかったときに、もう一度試すまでの間。
const RETRY: Duration = Duration::from_secs(5);
/// 端末の番号を残す名前。
const DEVICE: &str = "device";
/// 最後に開いていた話を残す名前。
const HERE: &str = "here";

/// 残すたびに替わる印を残す名前。同じ端末のほかの画面が先に残したことが、これで分かる。
const STAMP: &str = "stamp";
/// 画面の印を残しておく長さ（秒）。早く消すと、まだ開いている画面が、残っている変更をもう一度重ねる。
const MARKED: u64 = 60 * 60 * 24 * 30;
/// 控えを残した画面が、そのまま残し終えるのを待つ長さ。これより後まで控えがあれば、その画面は閉じている。
const CLOSED: Duration = Duration::from_secs(5);

/// これから送る変更がこれより多くたまったら区切り、書くたびに残す量を小さく保つ。
const LONG: usize = 500;

/// 利用者が中身を変えた。
pub(crate) struct Edited {
    /// ほかの端末に、すぐ見せるもの。書いた字数や開いた時刻は、急がない。
    pub urgent: bool,
}

/// 変更を端末に残し始めた。
pub(crate) struct Saving;

/// 同じ端末のほかの画面が残したものに合わせた。
pub(crate) struct Followed {
    /// クラウドから受け取った変更のうち、残していなかったものが戻った。続きをもう一度受け取る。
    pub back: bool,
}

/// 同じ端末のほかの画面が、文書と一緒に残したもの。
pub(crate) struct Beside {
    pub name: String,
    pub bytes: Vec<u8>,
}

impl Global for Beside {}

/// 取り分けた中身を残した作品で、まだ本棚に足していない印を残す名前の頭。後ろに番号を付ける。
pub(crate) const COPIED: &str = "copied/";

/// 取り分けた中身を、新しい作品として残した。本棚に足すのは [`crate::library`] の側で行う。
pub(crate) struct Copied;

impl Global for Copied {}

/// 文書と一緒に残すものを作る。名前と中身を返す。
type MakeBeside = Rc<dyn Fn(&Document) -> (String, Vec<u8>)>;

pub(crate) struct Document {
    /// 端末に残すときの名前。
    name: String,
    replica: Replica,
    /// 最後に開いていた話。この端末だけで覚える。
    here: Option<Id>,
    /// `here` を残していない。
    moved: bool,
    /// 数えたが、まだ文書に入れていない、1時間ごとの書いた字数。
    counted: BTreeMap<u32, u64>,
    beside: Option<MakeBeside>,
    /// 端末に残っているはずの印。残している途中のものは、残せたものとして扱う。
    stamp: Option<Vec<u8>>,
    /// ほかの画面が先に残したので、読み直して合わせる。
    late: bool,
    /// 送ると決めたまとまりを、この画面が送る。
    in_charge: bool,
    /// 残していない変更のうち、初めと終わりのものの時刻。
    unsaved: Option<(Instant, Instant)>,
    saving: Option<Task<()>>,
    /// 残している途中のものの数。
    writing: usize,
    failed: bool,
    /// 残してあるものを読めない。新しい Fuminel が書いた。
    outdated: bool,
    /// 残している途中のものが済むのを待っている。
    waiting: Vec<Sender<Result<(), String>>>,
    /// 控えと印に付ける、この画面の名前。
    screen: String,
    /// 控えを残してある。
    jotted: bool,
    /// 残し終えていない変更を、控えられなかった。
    bare: bool,
    /// ほかの画面の控えのうち、重ねたが、まだ残しても控えてもいないもの。画面の名前と、重ねた控え。
    restored: BTreeMap<String, Vec<u8>>,
    /// もう要らない印。次に残すときに消す。
    old_marks: Vec<String>,
    /// 取り分けた中身を残している途中の数。残し終えるまで、この文書を残さない。先に残すと、途中で閉じたときに、
    /// 取り分けた中身が消える。
    copying: usize,
    /// 作品が消えたので、もう何も残さない。
    gone: bool,
    /// 日本語入力の変換の途中の欄が、終わるまで持っている印。
    composing: Weak<()>,
}

impl EventEmitter<Edited> for Document {}
impl EventEmitter<Saving> for Document {}
impl EventEmitter<Followed> for Document {}

/// 残してある文書の部分。
struct Kept {
    parts: BTreeMap<String, Vec<u8>>,
    here: Option<Id>,
    stamp: Option<Vec<u8>>,
}

/// 新しい画面の番号。上の半分は作った時刻で、古い印を見分けるのに使う。
fn new_screen() -> Id {
    now() << 32 | fuminel_core::new_id() >> 32
}

/// もう要らない印の名前か。
fn is_old_mark(name: &str) -> bool {
    let screen = name.strip_prefix(MARK);
    let screen = screen.and_then(|screen| Id::from_str_radix(screen, 16).ok());
    screen.is_some_and(|screen| (screen >> 32).abs_diff(now()) > MARKED)
}

impl Kept {
    async fn read(name: &str, cx: &AsyncApp) -> Result<Self, String> {
        let prefix = format!("{name}/");
        let parts = cx.update(|cx| host::read(&prefix, cx)).await?;
        let parts = parts.into_iter();
        let mut parts: BTreeMap<_, _> = parts
            .filter_map(|(name, bytes)| Some((name.strip_prefix(&prefix)?.to_owned(), bytes)))
            .collect();
        let here = parts.remove(HERE);
        Ok(Self {
            here: here.and_then(|id| Some(Id::from_be_bytes(id.try_into().ok()?))),
            stamp: parts.remove(STAMP),
            parts,
        })
    }

    /// 端末に残したものが、ブラウザに消されている。利用者が選んで消したときは `false`。
    async fn is_lost(&self, name: &str, cx: &AsyncApp) -> Result<bool, String> {
        if self.stamp.is_some() || !self.parts.is_empty() {
            return Ok(false);
        }
        Ok(!cx.update(|cx| host::is_erased(name, cx)).await?)
    }
}

/// 画面を閉じるときに残す、開いている文書。
#[derive(Default)]
struct Opened(Vec<WeakEntity<Document>>);

impl Global for Opened {}

/// この端末の番号。設定に残せない端末でも途中で変わらないように、開いている間は持っておく。
struct Device(Id);

impl Global for Device {}

/// この端末の番号。
fn device(cx: &mut App) -> Id {
    if let Some(device) = cx.try_global::<Device>() {
        return device.0;
    }
    let saved = host::get(cx).load(DEVICE);
    let saved = saved.and_then(|id| Id::from_str_radix(&id, 16).ok());
    let id = saved.unwrap_or_else(fuminel_core::new_id);
    set_device(id, cx);
    id
}

/// クラウドに登録した番号を、文書でも使う。違うと、書いたものをクラウドが受け取らない。番号は、加わるたびに替わる。
pub(crate) fn set_device(id: Id, cx: &mut App) {
    host::get(cx).save(DEVICE, &format!("{id:016x}"));
    cx.set_global(Device(id));
}

/// 開いている文書。
fn opened(cx: &mut App) -> Vec<Entity<Document>> {
    let documents = std::mem::take(&mut cx.default_global::<Opened>().0);
    let documents = documents.iter().filter_map(WeakEntity::upgrade);
    let documents: Vec<_> = documents.filter(|each| !each.read(cx).gone).collect();
    cx.default_global::<Opened>().0 = documents.iter().map(Entity::downgrade).collect();
    documents
}

/// 作品の中身の文書の名前。
pub(crate) fn work_name(id: Id) -> String {
    format!("work-{id:016x}")
}

/// 開いている文書を探す。
fn find(name: &str, cx: &mut App) -> Option<Entity<Document>> {
    let mut opened = opened(cx).into_iter();
    opened.find(|document| document.read(cx).name == name)
}

/// 文書の中身を、開かずに見る。残し終えていない変更も入れる。この端末に無いか、読めなければ `None`。
pub(crate) fn peek(name: &str, cx: &mut App) -> Task<Option<Replica>> {
    if let Some(document) = find(name, cx) {
        return Task::ready(Some(document.read(cx).replica.clone()));
    }
    let (name, device) = (name.to_owned(), device(cx));
    cx.spawn(async move |cx| {
        let parts = Kept::read(&name, cx).await.ok()?.parts;
        let drafts = cx.update(|cx| host::jotted(&format!("{name}/"), cx));
        if parts.is_empty() && drafts.is_empty() {
            return None;
        }
        let marks = parts.iter().filter(|(name, _)| name.starts_with(MARK));
        let marks: Vec<_> = marks.map(|(n, bytes)| (n.clone(), bytes.clone())).collect();
        let mut replica = Replica::load(device, parts).ok()?;
        for (_, draft) in drafts {
            replica.restore(&draft, marks.iter().cloned());
        }
        Some(replica)
    })
}

/// 作品が消えた。開いていても、もう端末に残さない。
pub(crate) fn discard(name: &str, cx: &mut App) {
    if let Some(document) = find(name, cx) {
        document.update(cx, |document, _| {
            document.gone = true;
            document.unsaved = None;
        });
    }
}

/// 同じ端末のほかの画面が、印が `before` だったときに、`parts` を残した。
pub(crate) fn written(parts: Vec<Written>, before: Option<Vec<u8>>, cx: &mut App) {
    let parts = host::own(parts, cx);
    let stamped = |(name, _): &Written| Some(name.strip_suffix(STAMP)?.to_owned());
    let Some(prefix) = parts.iter().find_map(stamped) else {
        return;
    };
    let (mut told, mut stamp) = (Vec::new(), None);
    for (name, bytes) in parts {
        match (name.strip_prefix(&prefix), bytes) {
            (Some(STAMP), bytes) => stamp = bytes,
            (Some(HERE), _) => {}
            (Some(part), bytes) => told.push((part.to_owned(), bytes)),
            (None, Some(bytes)) if !cloud::noted(&name, &bytes, cx) => {
                cx.set_global(Beside { name, bytes });
            }
            (None, _) => {}
        }
    }
    if let Some(document) = find(prefix.trim_end_matches('/'), cx) {
        document.update(cx, |document, cx| {
            document.follow(&told, &before, stamp, cx);
        });
    }
}

/// 止まっていた画面が動き出した。ほかの画面が残したものを聞き逃していないか、確かめる。
pub(crate) fn check(cx: &mut App) {
    for document in opened(cx) {
        document.update(cx, |document, cx| document.check(cx));
    }
}

/// 残していない変更を、すべてすぐに残す。残している途中のものも返す。
///
/// 残し終える前に画面が閉じても消えないように、先に控える。
pub(crate) fn flush(cx: &mut App) -> Vec<WriteRequest> {
    let opened = opened(cx).into_iter();
    let flush = |document: Entity<Document>| {
        document.update(cx, |document, cx| {
            document.tally(cx);
            document.jot(cx);
            document.write_out(cx).or_else(|| document.written())
        })
    };
    opened.filter_map(flush).collect()
}

/// 端末に残せない文書がある。残し終えていない変更を、控えられなかったものも含む。
pub(crate) fn is_failed(cx: &mut App) -> bool {
    let mut opened = opened(cx).into_iter();
    opened.any(|document| document.read(cx).status() == Status::Failed)
}

/// 新しい Fuminel が残した文書がある。読み直すまで、この画面からは残せない。
pub(crate) fn is_outdated(cx: &mut App) -> bool {
    let mut opened = opened(cx).into_iter();
    opened.any(|document| document.read(cx).outdated)
}

/// 控えのある作品。
pub(crate) fn drafted(cx: &App) -> Vec<Id> {
    let drafts = host::jotted("work-", cx).into_iter();
    let id = |(name, _): (String, _)| {
        let (id, _) = name.strip_prefix("work-")?.split_once('/')?;
        Id::from_str_radix(id, 16).ok()
    };
    drafts.filter_map(id).collect()
}

/// ほかの画面が控えを残した。その画面が残し終えずに閉じていたら、開いている文書に重ねる。
pub(crate) fn pick_up(cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(CLOSED).await;
        for document in cx.update(opened) {
            let reading = document.update(cx, |document, cx| {
                let prefix = format!("{}/", document.name);
                let reading = || host::read(&format!("{prefix}{MARK}"), cx);
                let found = !host::jotted(&prefix, cx).is_empty();
                found.then(reading).map(|reading| (reading, prefix))
            });
            let Some((reading, prefix)) = reading else {
                continue;
            };
            let Ok(marks) = reading.await else { continue };
            let marks = marks
                .into_iter()
                .filter_map(|(name, bytes)| Some((name.strip_prefix(&prefix)?.to_owned(), bytes)));
            let marks: Vec<_> = marks.collect();
            document.update(cx, |document, cx| document.restore(&marks, cx));
        }
    })
    .detach();
}

impl Document {
    /// 新しい文書。
    pub fn new(name: String, cx: &mut App) -> Entity<Self> {
        Self::with(name, Replica::new(device(cx)), None, cx)
    }

    /// 残してある文書を読む。まだ無ければ空になる。読めない中身があれば、上から書いて消さないように開かない。
    ///
    /// もう開いていれば、それを返す。同じ文書を2つ開くと、片方の中身が消える。
    pub fn load(name: String, cx: &mut App) -> Task<Result<Entity<Self>, String>> {
        if let Some(document) = find(&name, cx) {
            return Task::ready(Ok(document));
        }
        let device = device(cx);
        cx.spawn(async move |cx| {
            let Kept { parts, here, stamp } = Kept::read(&name, cx).await?;
            let marks = parts.iter().filter(|(name, _)| name.starts_with(MARK));
            let marks: Vec<_> = marks.map(|(n, bytes)| (n.clone(), bytes.clone())).collect();
            let mut replica = Replica::load(device, parts).map_err(|error| error.to_string())?;
            Ok(cx.update(|cx| {
                if let Some(document) = find(&name, cx) {
                    return document;
                }
                // 番号をこの端末の中だけで決めたものは、クラウドの番号とは別のもの。
                if replica.seq() > 0 && cloud::is_unknown(&name, cx) {
                    replica.restart();
                }
                let document = Self::with(name, replica, here, cx);
                document.update(cx, |document, cx| {
                    document.stamp = stamp;
                    document.restore(&marks, cx);
                    let old = marks.into_iter().map(|(name, _)| name);
                    document.old_marks = old.filter(|name| is_old_mark(name)).collect();
                    // 読んでから開くまでに、ほかの画面が残しているかもしれない。
                    document.check(cx);
                });
                document
            }))
        })
    }

    fn with(name: String, mut replica: Replica, here: Option<Id>, cx: &mut App) -> Entity<Self> {
        let screen = new_screen();
        replica.set_screen(screen);
        let document = cx.new(|_| Self {
            name: name.clone(),
            replica,
            here,
            moved: false,
            counted: BTreeMap::new(),
            beside: None,
            stamp: None,
            late: false,
            in_charge: false,
            unsaved: None,
            saving: None,
            writing: 0,
            failed: false,
            outdated: false,
            waiting: Vec::new(),
            screen: format!("{screen:016x}"),
            jotted: false,
            bare: false,
            restored: BTreeMap::new(),
            old_marks: Vec::new(),
            copying: 0,
            gone: false,
            composing: Weak::new(),
        });
        cx.default_global::<Opened>().0.push(document.downgrade());
        cloud::watch(&name, &document, cx);
        document
    }

    /// 残すたびに、`beside` が作るものも一緒に残す。
    pub fn set_beside(&mut self, beside: impl Fn(&Self) -> (String, Vec<u8>) + 'static) {
        self.beside = Some(Rc::new(beside));
    }

    // --- 読む ---

    /// 文書の番号。
    pub fn doc(&self) -> Doc {
        doc_of(&self.name).unwrap_or(LIBRARY)
    }

    pub fn state(&self) -> &State {
        self.replica.state()
    }

    pub fn replica(&self) -> &Replica {
        &self.replica
    }

    pub fn here(&self) -> Option<Id> {
        self.here
    }

    /// 端末に残し終えているか。
    pub fn status(&self) -> Status {
        if self.failed || self.bare {
            Status::Failed
        } else if self.unsaved.is_some() || self.writing > 0 {
            Status::Saving
        } else {
            Status::Saved
        }
    }

    /// 端末に残し終え、クラウドとの同期も終えた。手放しても、何も失わない。
    pub fn is_done(&self, cx: &App) -> bool {
        self.status() == Status::Saved && cloud::is_done(&self.name, &self.replica, cx)
    }

    /// 日本語入力の変換の途中で、まだ写していない文がある。
    pub fn is_composing(&self) -> bool {
        self.composing.strong_count() > 0
    }

    /// 変換が始まった。返した印を、どの欄も手放すまで、続いていることにする。
    pub fn compose(&mut self) -> Rc<()> {
        if let Some(composing) = self.composing.upgrade() {
            return composing;
        }
        let composing = Rc::new(());
        self.composing = Rc::downgrade(&composing);
        composing
    }

    // --- 書く ---

    /// 利用者の変更を加える。
    pub fn change<R>(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Replica) -> R,
    ) -> R {
        self.change_as(true, cx, change)
    }

    fn change_as<R>(
        &mut self,
        urgent: bool,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Replica) -> R,
    ) -> R {
        let before = self.replica.revision();
        let result = change(&mut self.replica);
        if self.replica.revision() != before {
            self.save_later(cx);
            cx.emit(Edited { urgent });
            cx.notify();
        }
        result
    }

    pub fn set(&mut self, id: Id, field: Field, value: Option<Value>, cx: &mut Context<Self>) {
        let urgent = !matches!(field, Field::Wrote(_) | Field::Edited | Field::Opened);
        self.change_as(urgent, cx, |replica| replica.set(id, field, value));
    }

    /// 書いた字数を数えておく。1文字ごとに呼ばれるので、文書には [`Self::tally`] でまとめて入れる。
    pub fn count(&mut self, hour: u32, count: usize) {
        *self.counted.entry(hour).or_default() += count as u64;
    }

    /// 数えておいた字数を、この端末の記録に足す。
    pub fn tally(&mut self, cx: &mut Context<Self>) {
        let me = self.replica.me();
        for (hour, count) in std::mem::take(&mut self.counted) {
            let field = Field::Wrote(hour);
            let before = self.state().number(me, field).unwrap_or_default();
            self.set(me, field, Some(Value::Number(before + count)), cx);
        }
    }

    /// クラウドとやり取りして進める。利用者の変更とは数えない。
    pub fn sync<R>(
        &mut self,
        cx: &mut Context<Self>,
        advance: impl FnOnce(&mut Replica) -> R,
    ) -> R {
        let (revision, pending) = (self.replica.revision(), self.replica.is_pending());
        let result = advance(&mut self.replica);
        if let Some(aside) = self.replica.take_aside() {
            self.copy_out(aside, cx);
        }
        if self.replica.is_dirty() {
            self.save_later(cx);
        }
        if (self.replica.revision(), self.replica.is_pending()) != (revision, pending) {
            cx.notify();
        }
        result
    }

    /// 取り分けた中身を、新しい作品として端末に残す。同じ端末のほかの画面が先に残していたら、それに任せる。
    fn copy_out(&mut self, Aside { id, state }: Aside, cx: &mut Context<Self>) {
        images::note_copied(id, &state, cx);
        let name = work_name(id);
        let mut copy = Replica::copy(self.replica.me(), state);
        let parts = copy.take_dirty().0.into_iter();
        let mut parts: Vec<_> = parts
            .map(|(part, bytes)| (format!("{name}/{part}"), bytes))
            .collect();
        parts.push(cloud::note(&name, &copy, cx));
        let from = [self.doc(), cloud::now(cx)].map(u64::to_be_bytes).concat();
        parts.push((format!("{COPIED}{id:016x}"), Some(from)));
        self.copying += 1;
        let document = cx.entity();
        cx.spawn(async move |_, cx| {
            loop {
                let fresh = (format!("{name}/fields"), None);
                let writing = cx.update(|cx| host::write(parts.clone(), fresh, cx));
                let failed = writing.await.is_err();
                document.update(cx, |document, cx| {
                    document.failed = failed;
                    document.copying -= usize::from(!failed);
                    cx.notify();
                });
                if !failed {
                    break;
                }
                cx.background_executor().timer(RETRY).await;
            }
            cx.update(|cx| cx.set_global(Copied));
        })
        .detach();
    }

    /// `parent` の中の終わりに、新しいものを足す。
    pub fn add(&mut self, parent: Parent, cx: &mut Context<Self>) -> Id {
        let id = fuminel_core::new_id();
        self.change(cx, |replica| replica.add(id, parent));
        id
    }

    /// 欄で書いた文を写す。
    pub fn write(&mut self, mirror: &mut Mirror, text: &str, cx: &mut Context<Self>) -> bool {
        self.change(cx, |replica| mirror.write(text, replica))
    }

    pub fn set_here(&mut self, here: Option<Id>, cx: &mut Context<Self>) {
        if here.is_some() && here != self.here {
            self.here = here;
            self.moved = true;
            self.save_later(cx);
        }
    }

    // --- 送る ---

    /// 送るまとまりを決めて、残し始める。残し終えてから送る。
    ///
    /// 残す前に送ると、ほかの画面が、同じ変更をもう一度送ることになる。
    pub fn stage(&mut self, cx: &mut Context<Self>) -> WriteRequest {
        self.in_charge |= self.replica.sent().is_none();
        self.sync(cx, |replica| replica.outgoing().is_some());
        let now = Instant::now();
        self.unsaved.get_or_insert((now, now));
        let writing = self.write_out(cx);
        writing.unwrap_or_else(|| Box::pin(async { Ok(()) }))
    }

    /// 送ると決めたまとまりを、ほかの画面が送っている途中か。
    pub fn is_theirs(&self) -> bool {
        self.replica.sent().is_some() && !self.in_charge
    }

    /// 送ると決めたまとまりが残っていれば、この画面が送ることにする。
    pub fn take_charge(&mut self) {
        self.in_charge = true;
    }

    // --- ほかの画面 ---

    /// ほかの画面が `parts` を残した。
    fn follow(
        &mut self,
        parts: &[Written],
        before: &Option<Vec<u8>>,
        stamp: Option<Vec<u8>>,
        cx: &mut Context<Self>,
    ) {
        if self.stamp == stamp {
            return;
        }
        if self.writing > 0 {
            self.late = true;
            return;
        }
        let (place, sent) = (self.place(), self.replica.sent().cloned());
        if self.stamp == *before && self.replica.follow(parts) {
            self.stamp = stamp;
            // ほかの画面が、残せなかった分も残してくれた。
            self.failed &= self.replica.is_dirty();
            self.followed(place, sent, cx);
        } else {
            self.catch_up_later(cx);
        }
    }

    /// 端末に残っている印が違えば、読み直す。
    fn check(&mut self, cx: &mut Context<Self>) {
        let reading = host::read(&format!("{}/{STAMP}", self.name), cx);
        cx.spawn(async move |document, cx| {
            let Ok(mut kept) = reading.await else { return };
            let stamp = kept.pop().map(|(_, bytes)| bytes);
            let _ = document.update(cx, |document, cx| {
                if document.writing == 0 && document.stamp != stamp {
                    document.catch_up_later(cx);
                }
            });
        })
        .detach();
    }

    fn catch_up_later(&self, cx: &mut Context<Self>) {
        let document = cx.entity();
        cx.spawn(async move |_, cx| {
            // 読めなければ、残せていないことを下のバーに出す。
            let _ = Self::catch_up(&document, cx).await;
        })
        .detach();
    }

    /// 残してあるものを読み直し、まだ残していない利用者の変更だけを重ねる。
    async fn catch_up(document: &Entity<Self>, cx: &mut AsyncApp) -> Result<(), String> {
        let look = |document: &Self, _: &App| (document.name.clone(), document.stamp.clone());
        let (name, mut before) = document.read_with(cx, look);
        let (kept, lost) = loop {
            let kept = Kept::read(&name, cx).await;
            let lost = match &kept {
                Ok(kept) if before.is_some() => kept.is_lost(&name, cx).await,
                _ => Ok(false),
            };
            let (_, now) = document.read_with(cx, look);
            if now == before {
                break (kept, lost);
            }
            // 読んでいる間に、この画面が残した。それより前のものに戻さない。
            before = now;
        };
        document.update(cx, |document, cx| {
            // 読んでいる間に残し始めたら、それが済んでから読み直す。
            if document.writing > 0 {
                document.late = true;
                return Ok(());
            }
            document.outdated = false;
            let (place, sent) = (document.place(), document.replica.sent().cloned());
            let read = kept.and_then(|kept| {
                if lost? {
                    // 空のものに合わせると、開いている文まで消える。手元にあるものを、すべて残し直す。
                    document.replica.mark_all_dirty();
                    document.moved = document.here.is_some();
                } else {
                    let reloaded = document.replica.reload(kept.parts);
                    document.outdated = reloaded.is_err();
                    reloaded.map_err(|error| error.to_string())?;
                }
                document.stamp = kept.stamp;
                Ok(())
            });
            document.late = false;
            document.failed = read.is_err();
            document.followed(place, sent, cx);
            read
        })
    }

    /// クラウドの変更を何番まで当てたかと、その照合値。
    fn place(&self) -> (u64, Option<[u8; 8]>) {
        let seq = self.replica.seq();
        (seq, self.replica.trace(seq))
    }

    /// 合わせたあとの片付け。`place` と `sent` は、合わせる前のもの。
    fn followed(
        &mut self,
        place: (u64, Option<[u8; 8]>),
        sent: Option<Batch>,
        cx: &mut Context<Self>,
    ) {
        if self.replica.sent() != sent.as_ref() {
            self.in_charge = false;
        }
        if self.replica.is_dirty() {
            self.save_later(cx);
        } else if !self.moved {
            self.unsaved = None;
        }
        if self.jotted || self.bare {
            // ほかの画面が代わりに残した分を、控えから外す。
            self.jot(cx);
        }
        // 番号が同じでも、クラウドが前の状態に戻る前のものに合わせたら、続きをつなげない。
        let now = self.place();
        let back = now.0 < place.0 || now.0 == place.0 && now.1 != place.1;
        cx.emit(Followed { back });
        cx.notify();
    }

    // --- 控える ---

    fn draft_name(&self, screen: &str) -> String {
        format!("{}/{screen}", self.name)
    }

    /// 残し終えていない変更を控える。無ければ、控えを消す。
    fn jot(&mut self, cx: &App) {
        if self.gone {
            return;
        }
        let draft = self.replica.draft();
        self.bare = false;
        if draft.is_some() || self.jotted {
            let done = host::jot(&self.draft_name(&self.screen), draft.as_deref(), cx);
            self.bare = draft.is_some() && !done;
            if done {
                self.jotted = draft.is_some();
            }
        }
        if !self.bare {
            // 引き取った変更は、もうこの画面の控えにも入っている。
            self.forget_drafts(self.restored.clone(), cx);
        }
    }

    /// 引き取った控えを消す。引き取ったあとで書き足されていたら、残しておく。
    fn forget_drafts(&mut self, drafts: BTreeMap<String, Vec<u8>>, cx: &App) {
        for (screen, draft) in drafts {
            let name = self.draft_name(&screen);
            let now = host::jotted(&name, cx);
            if now.iter().any(|(_, now)| *now == draft) {
                host::jot(&name, None, cx);
            }
            if self.restored.get(&screen) == Some(&draft) {
                self.restored.remove(&screen);
            }
        }
    }

    /// ほかの画面の控えのうち、まだ残っていない変更を重ねる。`marks` は、いま端末にある印。
    fn restore(&mut self, marks: &[(String, Vec<u8>)], cx: &mut Context<Self>) {
        let mut found = false;
        for (name, draft) in host::jotted(&format!("{}/", self.name), cx) {
            let screen = &name[self.name.len() + 1..];
            if screen == self.screen || self.restored.get(screen) == Some(&draft) {
                continue;
            }
            // 新しい Fuminel が控えたもので読めなければ、残しておく。
            let restored = self.replica.restore(&draft, marks.iter().cloned());
            let Some((left, new)) = restored else {
                continue;
            };
            found |= new;
            self.restored.insert(screen.to_owned(), draft.clone());
            if left == 0 {
                // どの変更も、もう端末に残っている。
                self.forget_drafts([(screen.to_owned(), draft)].into(), cx);
            }
        }
        if found {
            self.save_later(cx);
            cx.emit(Edited { urgent: true });
            cx.notify();
        }
    }

    // --- 残す ---

    /// 残している途中のものがあれば、済むのを待つ。
    fn written(&mut self) -> Option<WriteRequest> {
        (self.writing > 0).then(|| {
            let (done, waiting) = async_channel::bounded(1);
            self.waiting.push(done);
            Box::pin(async move { waiting.recv().await.unwrap_or(Ok(())) }) as WriteRequest
        })
    }

    pub fn save_later(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let first = self.unsaved.map_or(now, |(first, _)| first);
        self.unsaved = Some((first, now));
        if self.saving.is_none() {
            self.saving = Some(cx.spawn(async move |document, cx| {
                while let Ok(Some(wait)) = document.update(cx, |document, _| document.wait()) {
                    cx.background_executor().timer(wait).await;
                    let due = document.update(cx, |document, cx| {
                        let due = document.wait().is_some_and(|wait| wait.is_zero());
                        due.then(|| document.write_out(cx)).flatten()
                    });
                    let Ok(Some(writing)) = due else { continue };
                    if writing.await.is_err() {
                        cx.background_executor().timer(RETRY).await;
                    }
                }
                let _ = document.update(cx, |document, _| document.saving = None);
            }));
        }
    }

    /// 次に残すまで待つ長さ。残すものが無ければ `None`。
    fn wait(&self) -> Option<Duration> {
        let (first, last) = self.unsaved?;
        if self.copying > 0 {
            return Some(PAUSE);
        }
        let left = |from: Instant, length: Duration| length.saturating_sub(from.elapsed());
        Some(left(last, PAUSE).min(left(first, LONGEST)))
    }

    /// 変わった部分だけを残し始める。残せなければ、残していないことに戻す。
    fn write_out(&mut self, cx: &mut Context<Self>) -> Option<WriteRequest> {
        if self.copying > 0 {
            return None;
        }
        self.unsaved.take()?;
        if self.gone {
            return None;
        }
        cx.emit(Saving);
        let cloud = cloud::get(cx).is_some();
        if !cloud {
            // クラウドが無ければ、この端末の中だけで番号を決める。
            while self.replica.outgoing().is_some() {
                let next = self.replica.seq() + 1;
                self.replica.acknowledge(next).expect("続きの番号にした");
            }
        } else if self.replica.open_len() > LONG && self.replica.sent().is_none() {
            self.replica.outgoing();
            self.in_charge = true;
        }
        let (parts, count) = self.replica.take_dirty();
        let names: Vec<String> = parts.iter().map(|(name, _)| name.clone()).collect();
        let moved = std::mem::take(&mut self.moved);
        let here = self.here.filter(|_| moved);
        let here = here.map(|here| (HERE.to_owned(), Some(here.to_be_bytes().to_vec())));
        let old = std::mem::take(&mut self.old_marks).into_iter();
        let mut keyed: Vec<_> = old
            .map(|mark| (mark, None))
            .chain(parts)
            .chain(here)
            .map(|(part, bytes)| (format!("{}/{part}", self.name), bytes))
            .collect();
        if let Some(beside) = self.beside.clone() {
            let (name, bytes) = beside(self);
            keyed.push((name, Some(bytes)));
        }
        if cloud {
            keyed.push(cloud::note(&self.name, &self.replica, cx));
        }
        let restored = self.restored.clone();
        let stamp = Some(fuminel_core::new_id().to_be_bytes().to_vec());
        let place = format!("{}/{STAMP}", self.name);
        keyed.push((place.clone(), stamp.clone()));
        let before = std::mem::replace(&mut self.stamp, stamp.clone());
        let writing = host::write(keyed, (place, before.clone()), cx);
        self.writing += 1;
        cx.notify();
        // 残し終えるまで手放さない。先に残した画面があれば、合わせてからもう一度残す。
        let document = cx.entity();
        let (done, waiting) = async_channel::bounded(1);
        cx.spawn(async move |_, cx| {
            let written = writing.await;
            let late = document.update(cx, |document, cx| {
                document.writing -= 1;
                if written != Ok(false) {
                    document.failed = written.is_err();
                }
                if written == Ok(true) {
                    document.replica.saved(count);
                    document.bare = false;
                    if document.jotted {
                        document.jot(cx);
                    }
                    document.forget_drafts(restored, cx);
                } else {
                    document.replica.mark_dirty(names);
                    document.moved |= moved;
                    document.save_later(cx);
                    if document.stamp == stamp && written.is_err() {
                        document.stamp = before;
                    } else {
                        document.late = true;
                    }
                }
                cx.notify();
                document.late && document.writing == 0
            });
            let mut result = written.map(|_| ());
            if late {
                result = Self::catch_up(&document, cx).await;
                // 合わせられなければ、しばらくしてから試す。すぐに残しても、また断られる。
                if result.is_ok()
                    && let Some(again) = document.update(cx, |document, cx| document.write_out(cx))
                {
                    result = again.await;
                }
            }
            document.update(cx, |document, _| {
                if document.writing == 0 {
                    for waiting in document.waiting.drain(..) {
                        let _ = waiting.try_send(result.clone());
                    }
                }
            });
            let _ = done.try_send(result);
        })
        .detach();
        Some(Box::pin(
            async move { waiting.recv().await.unwrap_or(Ok(())) },
        ))
    }
}
