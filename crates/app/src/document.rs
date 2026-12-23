//! 端末に残す文書：本棚と、作品ごとの中身。

use std::{collections::BTreeMap, rc::Rc, time::Duration};

use fuminel_core::{Field, Id, Mirror, Parent, Replica, State, Value};
use gpui::{App, AppContext, Context, Entity, EventEmitter, Global, Task, WeakEntity};
use web_time::Instant;

use crate::{
    cloud,
    host::{self, WriteRequest},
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

/// これから送る変更がこれより多くたまったら区切り、書くたびに残す量を小さく保つ。
const LONG: usize = 500;

/// 利用者が中身を変えた。
pub(crate) struct Edited {
    /// ほかの端末に、すぐ見せるもの。書いた字数や開いた時刻は、急がない。
    pub urgent: bool,
}

/// 文書と一緒に残すものを作る。名前と中身を返す。
type Beside = Rc<dyn Fn(&Document) -> (String, Vec<u8>)>;

pub(crate) struct Document {
    /// 端末に残すときの名前。
    name: String,
    replica: Replica,
    /// 最後に開いていた話。この端末だけで覚える。
    here: Option<Id>,
    /// `here` を残していない。
    moved: bool,
    beside: Option<Beside>,
    /// 残していない変更のうち、初めと終わりのものの時刻。
    unsaved: Option<(Instant, Instant)>,
    saving: Option<Task<()>>,
    /// 残している途中のものの数。
    writing: usize,
    failed: bool,
}

impl EventEmitter<Edited> for Document {}

/// 画面を閉じるときに残す、開いている文書。
#[derive(Default)]
struct Opened(Vec<WeakEntity<Document>>);

impl Global for Opened {}

/// この端末の番号。
pub(crate) fn device(cx: &App) -> Id {
    let host = host::get(cx);
    let saved = host.load(DEVICE);
    let saved = saved.and_then(|id| Id::from_str_radix(&id, 16).ok());
    saved.unwrap_or_else(|| {
        let id = fuminel_core::new_id();
        host.save(DEVICE, &format!("{id:016x}"));
        id
    })
}

/// 開いている文書。
fn opened(cx: &mut App) -> Vec<Entity<Document>> {
    let documents = std::mem::take(&mut cx.default_global::<Opened>().0);
    let documents: Vec<_> = documents.iter().filter_map(WeakEntity::upgrade).collect();
    cx.default_global::<Opened>().0 = documents.iter().map(Entity::downgrade).collect();
    documents
}

/// 作品の中身の文書の名前。
pub(crate) fn work_name(id: Id) -> String {
    format!("work-{id:016x}")
}

/// 残していない変更を、すべてすぐに残す。
pub(crate) fn flush(cx: &mut App) -> Vec<WriteRequest> {
    opened(cx)
        .iter()
        .filter_map(|document| document.update(cx, |document, cx| document.write_out(cx)))
        .collect()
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
        let find = |name: &str, cx: &mut App| {
            let mut opened = opened(cx).into_iter();
            opened.find(|document| document.read(cx).name == name)
        };
        if let Some(document) = find(&name, cx) {
            return Task::ready(Ok(document));
        }
        let parts = host::read(&format!("{name}/"), cx);
        let device = device(cx);
        cx.spawn(async move |cx| {
            let mut parts: BTreeMap<_, _> = parts
                .await?
                .into_iter()
                .filter_map(|(key, bytes)| Some((key.split_once('/')?.1.to_owned(), bytes)))
                .collect();
            let here = parts
                .remove(HERE)
                .and_then(|id| Some(Id::from_be_bytes(id.try_into().ok()?)));
            let mut replica = Replica::load(device, parts).map_err(|error| error.to_string())?;
            Ok(cx.update(|cx| {
                if let Some(document) = find(&name, cx) {
                    return document;
                }
                // 番号をこの端末の中だけで決めたものは、クラウドの番号とは別のもの。
                if replica.seq() > 0 && cloud::is_unknown(&name, cx) {
                    replica.restart();
                }
                Self::with(name, replica, here, cx)
            }))
        })
    }

    fn with(name: String, replica: Replica, here: Option<Id>, cx: &mut App) -> Entity<Self> {
        let document = cx.new(|_| Self {
            name: name.clone(),
            replica,
            here,
            moved: false,
            beside: None,
            unsaved: None,
            saving: None,
            writing: 0,
            failed: false,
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
        if self.failed {
            Status::Failed
        } else if self.unsaved.is_some() || self.writing > 0 {
            Status::Saving
        } else {
            Status::Saved
        }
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

    /// クラウドとやり取りして進める。利用者の変更とは数えない。
    pub fn sync<R>(
        &mut self,
        cx: &mut Context<Self>,
        advance: impl FnOnce(&mut Replica) -> R,
    ) -> R {
        let (revision, pending) = (self.replica.revision(), self.replica.is_pending());
        let result = advance(&mut self.replica);
        if self.replica.is_dirty() {
            self.save_later(cx);
        }
        if (self.replica.revision(), self.replica.is_pending()) != (revision, pending) {
            cx.notify();
        }
        result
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

    // --- 残す ---

    fn save_later(&mut self, cx: &mut Context<Self>) {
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
        let left = |from: Instant, length: Duration| length.saturating_sub(from.elapsed());
        Some(left(last, PAUSE).min(left(first, LONGEST)))
    }

    /// 変わった部分だけを残し始める。残せなければ、残していないことに戻す。
    fn write_out(&mut self, cx: &mut Context<Self>) -> Option<WriteRequest> {
        self.unsaved.take()?;
        let cloud = cloud::get(cx).is_some();
        if !cloud {
            // クラウドが無ければ、この端末の中だけで番号を決める。
            while self.replica.outgoing().is_some() {
                let next = self.replica.seq() + 1;
                self.replica.acknowledge(next).expect("続きの番号にした");
            }
        } else if self.replica.open_len() > LONG {
            self.replica.outgoing();
        }
        let parts = self.replica.take_dirty();
        let names: Vec<String> = parts.iter().map(|(name, _)| name.clone()).collect();
        let moved = std::mem::take(&mut self.moved);
        let here = self.here.filter(|_| moved);
        let here = here.map(|here| (HERE.to_owned(), Some(here.to_be_bytes().to_vec())));
        let mut keyed: Vec<_> = parts
            .into_iter()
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
        let writing = host::write(keyed, cx);
        self.writing += 1;
        cx.notify();
        let document = cx.weak_entity();
        let cx = cx.to_async();
        Some(Box::pin(async move {
            let result = writing.await;
            let _ = document.update(&mut cx.clone(), |document, cx| {
                document.writing -= 1;
                document.failed = result.is_err();
                if result.is_err() {
                    let now = Instant::now();
                    document.replica.mark_dirty(names);
                    document.moved |= moved;
                    document.unsaved.get_or_insert((now, now));
                }
                cx.notify();
            });
            result
        }))
    }
}
