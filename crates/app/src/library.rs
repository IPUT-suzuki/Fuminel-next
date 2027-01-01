//! 本棚：作品の一覧。アプリを開くと最初に出る。
//!
//! 作品の題名や印は、本棚の文書に持つ。作品の中身は作品ごとの文書にあり、開くときに読む。

mod work;

use std::{cell::RefCell, cmp::Reverse};

use egpui::{
    ActiveTheme, AddTile, Button, ButtonSize, ButtonVariant, Icon, IconButton, IconName, ListRow,
    PanelHeading, PanelNote, PaperFolder, PaperFolderSwatch, PopupMenu, PopupMenuItem, ResumeCard,
    SearchField, TextInput, TextInputEvent, TooltipSide,
    scrollbar::{self, Scrollbar},
};
use fuminel_core::{Field, Id, Parent, Value};
use fuminel_plugin::{WorkId, fold};
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, Focusable, FontWeight,
    MouseDownEvent, Pixels, Point, ScrollHandle, SharedString, Subscription, Task, Window, div,
    prelude::*, px, relative, rgb,
};
use jiff::{Timestamp, ZonedDateTime, civil::Date, tz::TimeZone};

use crate::{
    activity::{Record, Span, count_label},
    assets::PENCIL,
    cloud::{self, CloudEvent},
    contents::Contents,
    document::{self, Beside, COPIED, Copied, Document, Edited, Saving, work_name},
    frame::{is_compact, page_frame, side_panel},
    host::{self, WriteRequest},
    images,
    openings::Openings,
    outline::{Outline, Wrote},
    rename::Rename,
    scroll::stop_at_ends,
    status::Status,
};
pub(crate) use work::date_label;
use work::{Filter, Sort, Summary, UNTITLED, Work};

/// フォルダの間。
const GAP: f32 = 20.;
/// 本棚の面の左右の余白。広がった紙がはみ出す分より広くする。
const SIDE: f32 = 32.;
/// 本棚の面がこれより狭ければ、「続きから」と書いた字数の札を縦に並べる。
const BESIDE_WIDTH: f32 = 680.;
/// 作品ごとの、本棚に出すものを残す名前。
const SUMMARY: &str = "summary/";
/// 更新した時刻を、これより細かくは残さない。
const EDITED_STEP: u64 = 60_000;

/// ほかの所で消された作品の、送っていない文を残している間、作品の名前を残す名前。
fn lost_name(id: WorkId) -> String {
    format!("{SUMMARY}{id:016x}/name")
}

/// 本棚に出すものを残す名前から、作品の番号を求める。
fn summarized(name: &str) -> Option<WorkId> {
    Id::from_str_radix(name.strip_prefix(SUMMARY)?, 16).ok()
}

/// 開いているメニュー。開く場所は、窓の左上から測る。
#[derive(Clone, Copy)]
enum Menu {
    Work(WorkId, Point<Pixels>),
    Sort(Point<Pixels>),
}

/// 利用者が作品を開いた。
pub(crate) struct OpenWork {
    pub id: WorkId,
    /// 開いて、すぐ書けるようにする。
    pub write: bool,
}

/// 開いていたかもしれない作品が消えた。
pub(crate) struct Erased(pub WorkId);

/// 作品が、ほかの端末で消された。
#[derive(Clone)]
pub(crate) struct Gone {
    pub id: WorkId,
    pub name: SharedString,
    /// この端末から送っていない変更があれば、作品の文の全部。
    pub text: Option<String>,
}

/// 作品の中にあるものの数。
#[derive(Clone, Copy)]
pub(crate) struct Inside {
    pub episodes: usize,
    pub materials: usize,
}

/// オフラインで書いた分を、作品のコピーとして本棚に足した。
#[derive(Clone)]
pub(crate) struct Copy {
    pub id: WorkId,
    pub name: SharedString,
}

/// 利用者が、作品を消そうとしている。元に戻せないので、画面の枠が確かめてから [`Library::delete`] を呼ぶ。
pub(crate) struct AskDelete(pub WorkId);

pub(crate) struct Library {
    /// 本棚の文書。読み終わるまでは `None`。
    document: Option<Entity<Document>>,
    /// 読めなかった本棚か作品の、お知らせの題と理由。
    trouble: Option<(SharedString, SharedString)>,
    works: Vec<Work>,
    /// この画面で消した作品。
    deleting: Vec<WorkId>,
    /// 書いた字数。作品を消しても残す。
    record: Record,
    span: Span,
    filter: Filter,
    sort: Sort,
    /// 一覧で出す。そうでなければフォルダで出す。
    list: bool,
    search: Entity<TextInput>,
    rename: Option<Rename<WorkId>>,
    menu: Option<Menu>,
    scroll: ScrollHandle,
    /// 作品が1つも無い間だけ持つ。
    openings: Option<Entity<Openings>>,
    /// 開くために読んでいる作品。ほかの作品を押したら、読むのをやめる。
    opening: Option<Task<()>>,
    /// クラウドに追いつかせている、開いていない作品。
    fetching: Option<(WorkId, Entity<Document>)>,
    _fetching: Option<Subscription>,
    _cloud: Option<Subscription>,
    /// 本棚の面の幅。描く前に、画面の枠が入れる。
    pub width: f32,
    _search: Subscription,
    _document: Option<Subscription>,
    _beside: Subscription,
    _copied: Subscription,
}

impl EventEmitter<OpenWork> for Library {}
impl EventEmitter<Erased> for Library {}
impl EventEmitter<Gone> for Library {}
impl EventEmitter<Copy> for Library {}
impl EventEmitter<AskDelete> for Library {}

impl Library {
    /// 読めなかった本棚か作品の、お知らせの題と理由。
    pub fn trouble(&self) -> Option<(SharedString, SharedString)> {
        self.trouble.clone()
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        // 作品が無いときは、検索欄を出していない。
        if !self.works.is_empty() {
            window.focus(&self.search.focus_handle(cx), cx);
        }
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("検索")
                .text_size(px(13.))
        });
        let events = cx.subscribe_in(&search, window, |_, search, event, _, cx| match event {
            TextInputEvent::Change => cx.notify(),
            TextInputEvent::Escape => {
                search.update(cx, |search, cx| search.clear(cx));
                cx.notify();
            }
            _ => {}
        });
        cx.spawn(async move |library, cx| {
            let read = cx.update(|cx| {
                (
                    host::read(SUMMARY, cx),
                    Document::load("library".into(), cx),
                )
            });
            let summaries = read.0.await.unwrap_or_default();
            let document = read.1.await;
            library.update(cx, |library, cx| library.start(document, summaries, cx))
        })
        .detach();
        Self {
            document: None,
            trouble: None,
            works: Vec::new(),
            deleting: Vec::new(),
            record: Record::default(),
            span: Span::Year,
            filter: Filter::All,
            sort: Sort::Edited,
            list: false,
            search,
            rename: None,
            menu: None,
            scroll: ScrollHandle::new(),
            openings: None,
            opening: None,
            fetching: None,
            _fetching: None,
            _cloud: cloud::get(cx).map(|cloud| cx.subscribe(&cloud, Self::follow_cloud)),
            width: 0.,
            _search: events,
            _document: None,
            _beside: cx.observe_global::<Beside>(|library, cx| {
                let Beside { name, bytes } = cx.global();
                library.read_summary(name, bytes);
                cx.notify();
            }),
            _copied: cx.observe_global::<Copied>(|library, cx| library.take_copies(cx)),
        }
    }

    fn work(&self, id: WorkId) -> Option<&Work> {
        self.works.iter().find(|work| work.id == id)
    }

    fn work_mut(&mut self, id: WorkId) -> Option<&mut Work> {
        self.works.iter_mut().find(|work| work.id == id)
    }

    pub fn name(&self, id: WorkId) -> SharedString {
        self.work(id).map(Work::name).unwrap_or_default()
    }

    pub fn has(&self, id: WorkId) -> bool {
        self.work(id).is_some()
    }

    /// 読み込んである作品の目次。
    pub fn outline(&self, id: WorkId) -> Option<Entity<Outline>> {
        self.work(id)?.outline.clone()
    }

    /// 本棚の文書を読み終わった。
    fn start(
        &mut self,
        document: Result<Entity<Document>, String>,
        summaries: Vec<(String, Vec<u8>)>,
        cx: &mut Context<Self>,
    ) {
        match document {
            Ok(document) => {
                self._document = Some(cx.observe(&document, |library, _, cx| {
                    library.follow(cx);
                    cx.notify();
                }));
                self.document = Some(document);
                self.follow(cx);
                for (name, bytes) in &summaries {
                    self.read_summary(name, bytes);
                }
                // 消し終える前に閉じた作品と、送っていない文を残してある作品が、端末に残っている。
                let left = summaries.iter().filter_map(|(name, _)| summarized(name));
                let left = left.filter(|id| self.is_erased(*id, cx));
                let (mut ids, mut lost) = (Vec::new(), Vec::new());
                for id in left {
                    let kept = summaries.iter().find(|(name, _)| *name == lost_name(id));
                    match kept {
                        Some((_, name)) => {
                            let name = String::from_utf8_lossy(name).into_owned();
                            lost.push((id, name.into(), false));
                        }
                        None => ids.push(id),
                    }
                }
                self.put_away(ids, lost, cx);
                self.take_copies(cx);
            }
            Err(error) => {
                self.trouble = Some(("本棚を開けませんでした".into(), error.into()));
            }
        }
        cx.notify();
    }

    /// オフラインで書いた分を残した作品を、本棚に足す。足し終える前に閉じた分も、次に開いたときに足す。
    fn take_copies(&mut self, cx: &mut Context<Self>) {
        let reading = host::read(COPIED, cx);
        cx.spawn(async move |library, cx| {
            let marks = reading.await.unwrap_or_default();
            if marks.is_empty() {
                return;
            }
            let Ok(saving) = library.update(cx, |library, cx| {
                marks
                    .iter()
                    .for_each(|(name, mark)| library.take_copy(name, mark, cx));
                document::flush(cx)
            }) else {
                return;
            };
            for saving in saving {
                if saving.await.is_err() {
                    return;
                }
            }
            for (name, mark) in marks {
                let erasing = (name.clone(), None);
                let writing = cx.update(|cx| host::write(vec![erasing], (name, Some(mark)), cx));
                let _ = writing.await;
            }
            // 開いていないので、送るのはここで頼む。
            cx.update(|cx| {
                if let Some(cloud) = cloud::get(cx) {
                    cloud.update(cx, |cloud, cx| cloud.look_after(cx));
                }
            });
        })
        .detach();
    }

    fn take_copy(&mut self, name: &str, mark: &[u8], cx: &mut Context<Self>) {
        let id = name.strip_prefix(COPIED);
        let id = id.and_then(|id| Id::from_str_radix(id, 16).ok());
        let (Some(id), Some((from, at)), Some(shelf)) =
            (id, mark.split_first_chunk(), self.document.clone())
        else {
            return;
        };
        if self.has(id) || self.is_erased(id, cx) {
            return;
        }
        let from = WorkId::from_be_bytes(*from);
        let at = at.try_into().map_or_else(|_| now(), u64::from_be_bytes);
        let day = Timestamp::from_millisecond(at as i64).unwrap_or_default();
        let day = day.to_zoned_datetime(TimeZone::system());
        let name = self.work(from).map_or(UNTITLED.into(), Work::name);
        // 元の作品のすぐ後ろに並べ、「続きから」には元の作品を出す。
        let edited = self
            .work(from)
            .map_or(at, |work| work.edited.saturating_sub(1));
        let name = format!(
            "{name}（オフラインのコピー {}月{}日）",
            day.month(),
            day.day()
        );
        shelf.update(cx, |shelf, cx| {
            shelf.change(cx, |replica| replica.add(id, Parent::Root));
            shelf.set(
                id,
                Field::Title,
                Some(Value::Text(name.as_str().into())),
                cx,
            );
            shelf.set(id, Field::Edited, Some(Value::Number(edited)), cx);
        });
        self.follow(cx);
        cx.emit(Copy {
            id,
            name: name.into(),
        });
        cx.notify();
    }

    fn read_summary(&mut self, name: &str, bytes: &[u8]) {
        let work = summarized(name).and_then(|id| self.work_mut(id));
        if let (Some(work), Some(summary)) = (work, Summary::read(bytes)) {
            work.summary = summary;
        }
    }

    /// 文書に合わせて、作品の並びを作り直す。
    fn follow(&mut self, cx: &mut Context<Self>) {
        let Some(document) = &self.document else {
            return;
        };
        let state = document.read(cx).state();
        let mut before = std::mem::take(&mut self.works);
        let ids = state.children().remove(&Parent::Root).unwrap_or_default();
        for id in ids {
            let title = state.text(id, Field::Title).cloned();
            let title = title.map(SharedString::from).unwrap_or_default();
            let at = before.iter().position(|work| work.id == id);
            let old = at.map(|at| before.swap_remove(at));
            let (summary, outline, events) = old
                .map(|work| (work.summary, work.outline, work._events))
                .unwrap_or_default();
            self.works.push(Work {
                id,
                title,
                done: state.flag(id, Field::Done),
                opened: state.number(id, Field::Opened).unwrap_or_default(),
                edited: state.number(id, Field::Edited).unwrap_or_default(),
                summary,
                outline,
                _events: events,
            });
        }
        self.record = Record::new(state.wrote());
        // ほかの画面で消されたら、メニューを閉じる。
        self.menu = self.menu.filter(|menu| match menu {
            Menu::Work(id, _) => self.works.iter().any(|work| work.id == *id),
            Menu::Sort(_) => true,
        });
        before.retain(|work| state.erased(work.id));
        let mine = std::mem::take(&mut self.deleting);
        let (mine, lost): (Vec<_>, Vec<_>) =
            before.into_iter().partition(|work| mine.contains(&work.id));
        let ids = mine.iter().map(|work| work.id).collect();
        let lost = lost.iter();
        let lost = lost.map(|work| (work.id, work.name(), work.outline.is_some()));
        self.put_away(ids, lost.collect(), cx);
    }

    /// 本棚から消えた作品を片付ける。`lost` は、ほかの所で消された作品と、その名前と、開いていたか。
    ///
    /// `lost` に送っていない文があれば、利用者がお知らせを閉じるまで、端末に残す。
    fn put_away(
        &mut self,
        mut ids: Vec<WorkId>,
        lost: Vec<(WorkId, SharedString, bool)>,
        cx: &mut Context<Self>,
    ) {
        let looking = lost.into_iter().map(|(id, name, open)| {
            let looking = document::peek(&work_name(id), cx);
            (id, name, open, looking)
        });
        let looking: Vec<_> = looking.collect();
        cx.spawn(async move |library, cx| {
            for (id, name, open, looking) in looking {
                let left = looking.await.filter(|replica| replica.is_pending());
                let text = left.map(|replica| Contents::new(&replica).plain(&replica));
                let _ = library.update(cx, |library, cx| {
                    match text.is_some() {
                        true => {
                            // 開き直しても、もう一度知らせられるようにする。
                            let kept = (lost_name(id), Some(name.as_bytes().to_vec()));
                            let writing = host::write(vec![kept], (lost_name(id), None), cx);
                            cx.spawn(async move |_, _| writing.await).detach();
                            drop(library.close(&[id], cx));
                        }
                        false => ids.push(id),
                    }
                    if open || text.is_some() {
                        cx.emit(Gone { id, name, text });
                    }
                });
            }
            let _ = library.update(cx, |library, cx| library.clear(ids, cx));
        })
        .detach();
    }

    fn is_erased(&self, id: WorkId, cx: &App) -> bool {
        let document = self.document.as_ref();
        document.is_some_and(|document| document.read(cx).state().erased(id))
    }

    /// 作品を消す。元に戻せない。
    pub fn delete(&mut self, id: WorkId, cx: &mut Context<Self>) {
        if let Some(document) = self.document.clone() {
            self.deleting.push(id);
            document.update(cx, |document, cx| {
                document.change(cx, |replica| replica.delete(id))
            });
            self.follow(cx);
            cx.notify();
        }
    }

    /// 作品の中にあるものを数える。この端末にまだ無ければ `None`。
    pub fn look_inside(&self, id: WorkId, cx: &mut App) -> Task<Option<Inside>> {
        let looking = document::peek(&work_name(id), cx);
        cx.spawn(async move |_| {
            let replica = looking.await?;
            let contents = Contents::new(&replica);
            Some(Inside {
                episodes: contents.episodes().count(),
                materials: contents.materials.iter().filter(|m| !m.folder).count(),
            })
        })
    }

    /// 本棚から消えた作品の中身を、端末とクラウドから消す。ほかの画面やほかの端末で消したときも、
    /// ここで片付ける。
    fn clear(&mut self, ids: Vec<WorkId>, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let saving = self.close(&ids, cx);
        self.wipe(ids, saving, cx);
    }

    /// 本棚から消えた作品を閉じて、クラウドから消す。端末に残し終えるのを待つものを返す。
    fn close(&mut self, ids: &[WorkId], cx: &mut Context<Self>) -> Vec<WriteRequest> {
        let saving = document::flush(cx);
        for id in ids {
            document::discard(&work_name(*id), cx);
            if let Some(cloud) = cloud::get(cx) {
                cloud.update(cx, |cloud, cx| cloud.erase(*id, cx));
                if self.fetching.take_if(|(each, _)| each == id).is_some() {
                    self._fetching = None;
                    cloud.update(cx, |cloud, cx| cloud.fetch_next(cx));
                }
            }
            cx.emit(Erased(*id));
        }
        saving
    }

    /// 閉じた作品の中身を、端末から消す。
    fn wipe(&self, ids: Vec<WorkId>, saving: Vec<WriteRequest>, cx: &mut Context<Self>) {
        let mut names = Vec::new();
        let state = self
            .document
            .as_ref()
            .map(|library| library.read(cx).state());
        // 本棚の文書でも使っている画像は残す。
        let shared = |id: &WorkId| state.map(|state| images::found(*id, state));
        let images: Vec<_> = ids
            .iter()
            .map(|id| (*id, shared(id).unwrap_or_default()))
            .collect();
        for id in ids {
            let name = work_name(id);
            for (draft, _) in host::jotted(&format!("{name}/"), cx) {
                host::jot(&draft, None, cx);
            }
            names.push(format!("{}{name}", cloud::SYNCED));
            names.push(format!("{SUMMARY}{id:016x}"));
            names.push(format!("{name}/"));
        }
        cx.spawn(async move |_, cx| {
            // 消したことを、先に残す。中身だけが消えると、空の作品が本棚に残る。
            for saving in saving {
                if saving.await.is_err() {
                    return;
                }
            }
            names.extend(images::names_of(images, cx).await);
            // 消せなければ、次に開いたときに消す。
            let _ = cx.update(|cx| host::erase(&names, cx)).await;
        })
        .detach();
    }

    /// ほかの所で消された作品の、残しておいた文を、端末から消す。
    pub fn forget(&mut self, id: WorkId, cx: &mut Context<Self>) {
        self.wipe(vec![id], Vec::new(), cx);
    }

    /// 本棚と、開いた作品を、端末に残し終えているか。
    pub fn status(&self, cx: &App) -> Status {
        // 本棚を開けなければ、何も残せない。
        if self.trouble.is_some() && self.document.is_none() {
            return Status::Failed;
        }
        let works = self.works.iter().filter_map(|work| work.outline.as_ref());
        let documents = works.map(|outline| outline.read(cx).document());
        documents
            .chain(&self.document)
            .map(|document| document.read(cx).status())
            .max()
            .unwrap_or(Status::Saved)
    }

    fn set(&mut self, id: Id, field: Field, value: Option<Value>, cx: &mut Context<Self>) {
        if let Some(document) = self.document.clone() {
            document.update(cx, |document, cx| document.set(id, field, value, cx));
            self.follow(cx);
            cx.notify();
        }
    }

    /// 「最近の作品」のいちばん上に出す。
    pub fn note_opened(&mut self, id: WorkId, cx: &mut Context<Self>) {
        self.set(id, Field::Opened, Some(Value::Number(now())), cx);
    }

    /// 作品の中身を読む。残すたびに、本棚に出すものも一緒に残す。
    fn load(id: WorkId, cx: &mut App) -> Task<Result<Entity<Document>, String>> {
        let loading = Document::load(work_name(id), cx);
        cx.spawn(async move |cx| {
            let document = loading.await?;
            cx.update(|cx| Self::summarize_beside(id, &document, cx));
            Ok(document)
        })
    }

    fn summarize_beside(id: WorkId, document: &Entity<Document>, cx: &mut App) {
        // 残すたびに、変わった話だけを数え直す。
        let contents = RefCell::new(Contents::default());
        document.update(cx, |document, _| {
            document.set_beside(move |document| {
                let mut contents = contents.borrow_mut();
                contents.update(document.replica());
                let summary = Summary::new(&contents, document.here());
                (format!("{SUMMARY}{id:016x}"), summary.write())
            });
        });
    }

    /// 開いていない作品を、クラウドに追いつかせる。
    fn follow_cloud(
        &mut self,
        cloud: Entity<cloud::Cloud>,
        event: &CloudEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            CloudEvent::Behind(id) => {
                let id = *id;
                // 同じ作品を待っている間に切れて、つなぎ直したときも、読み直せばすぐ同じものが返る。
                let loading = Self::load(id, cx);
                cx.spawn(async move |library, cx| {
                    let document = loading.await;
                    library.update(cx, |library, cx| match document {
                        Ok(document) if !library.is_erased(id, cx) => {
                            library.fetching = Some((id, document));
                            // 読む前から開いていれば、もう終わっていることがある。
                            library.finish_fetching(cx);
                        }
                        // 読めない作品は、開いたときに理由を出す。
                        _ => cloud.update(cx, |cloud, cx| cloud.fetch_next(cx)),
                    })
                })
                .detach();
            }
            CloudEvent::Settled => self.finish_fetching(cx),
            CloudEvent::Left(_) => {}
        }
    }

    /// 追いつかせた作品を残し終えたら手放し、次に進む。
    fn finish_fetching(&mut self, cx: &mut Context<Self>) {
        let (Some((id, document)), Some(cloud)) = (&self.fetching, cloud::get(cx)) else {
            return;
        };
        let id = *id;
        if !cloud.read(cx).has_settled(id) {
            return;
        }
        if document.read(cx).status() == Status::Saving {
            let saved = cx.observe(document, |library, _, cx| library.finish_fetching(cx));
            self._fetching = Some(saved);
            return;
        }
        let document = document.read(cx);
        let summary = Summary::new(&Contents::new(document.replica()), document.here());
        if let Some(work) = self.work_mut(id) {
            work.summary = summary;
        }
        self._fetching = None;
        self.fetching = None;
        cloud.update(cx, |cloud, cx| cloud.fetch_next(cx));
        cx.notify();
    }

    /// 作品の中身を本棚につなぐ。
    fn connect(
        &mut self,
        id: WorkId,
        document: Entity<Document>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(shelf) = self.document.clone() else {
            return;
        };
        Self::summarize_beside(id, &document, cx);
        let edited = cx.subscribe(&document, move |library, _, _: &Edited, cx| {
            let (now, at) = (now(), library.work(id).map_or(0, |work| work.edited));
            if now >= at + EDITED_STEP || now < at {
                library.set(id, Field::Edited, Some(Value::Number(now)), cx);
            }
        });
        // 残し終えたかどうかを、下のバーに出す。
        let saved = cx.observe(&document, |_, _, cx| cx.notify());
        // 書いた字数は、作品を残すときに、まとめて本棚に入れる。
        let saving = cx.subscribe(&document, |library, _, _: &Saving, cx| {
            if let Some(document) = &library.document {
                document.update(cx, |document, cx| document.tally(cx));
            }
        });
        let outline = cx.new(|cx| Outline::new(document, shelf, window, cx));
        let wrote = cx.subscribe(&outline, |library, _, wrote: &Wrote, cx| {
            library.count(wrote.0, cx);
        });
        if let Some(work) = self.work_mut(id) {
            work.outline = Some(outline);
            work._events = vec![edited, saved, saving, wrote];
        }
    }

    /// 書いた字数を、この1時間のものとして数える。
    fn count(&mut self, count: usize, cx: &mut Context<Self>) {
        if let Some(document) = &self.document {
            let hour = Record::hour_of(&ZonedDateTime::now());
            document.update(cx, |document, _| document.count(hour, count));
        }
    }

    /// 閉じた作品の中身を手放す。本棚に出すものだけを残す。
    pub fn let_go(&mut self, id: WorkId, cx: &mut Context<Self>) {
        self.summarize(cx);
        if let Some(work) = self.work_mut(id) {
            work.outline = None;
            work._events.clear();
        }
    }

    /// 本棚に出す前に、開いている作品の中身から作り直す。
    fn summarize(&mut self, cx: &App) {
        for work in &mut self.works {
            if let Some(outline) = &work.outline {
                let outline = outline.read(cx);
                work.summary = Summary::new(outline.contents(), outline.document().read(cx).here());
            }
        }
    }

    /// 作品を足して開く。
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shelf) = self.document.clone() else {
            return;
        };
        let id = shelf.update(cx, |shelf, cx| {
            let id = shelf.add(Parent::Root, cx);
            shelf.set(id, Field::Edited, Some(Value::Number(now())), cx);
            id
        });
        self.follow(cx);
        let document = Document::new(work_name(id), cx);
        document.update(cx, |document, cx| {
            let chapter = document.add(Parent::Root, cx);
            document.add(Parent::Node(chapter), cx);
        });
        self.connect(id, document, window, cx);
        self.opening = None;
        self.openings = None;
        cx.emit(OpenWork { id, write: true });
        cx.notify();
    }

    /// 作品を開く。まだ読み込んでいなければ、読んでから開く。続けて押したら、最後に押したものだけを開く。
    fn open(&mut self, id: WorkId, write: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.opening = None;
        // 前のわけを下げ、また開けなかったときに、もう一度知らせる。
        if self.trouble.take().is_some() {
            cx.notify();
        }
        if self.outline(id).is_some() {
            return cx.emit(OpenWork { id, write });
        }
        let loading = Self::load(id, cx);
        self.opening = Some(cx.spawn_in(window, async move |library, cx| {
            let document = loading.await;
            let _ = library.update_in(cx, |library, window, cx| match document {
                Ok(document) => {
                    library.connect(id, document, window, cx);
                    cx.emit(OpenWork { id, write });
                }
                Err(error) => {
                    let name = library.name(id);
                    let title = format!("「{name}」を開けませんでした");
                    library.trouble = Some((title.into(), error.into()));
                    cx.notify();
                }
            });
        }));
    }

    fn start_rename(&mut self, id: WorkId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(title) = self.work(id).map(|work| work.title.to_string()) else {
            return;
        };
        let end = Self::end_rename;
        self.rename = Some(Rename::start(id, title, UNTITLED.into(), end, window, cx));
        cx.notify();
    }

    fn end_rename(&mut self, keep: bool, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        // 閉じて欄が消えるときにも Blur が届く。
        let Some(rename) = self.rename.take() else {
            return;
        };
        let title = rename.title(cx);
        if keep {
            let title = (!title.is_empty()).then(|| Value::Text(title.into()));
            self.set(rename.target, Field::Title, title, cx);
        }
        if back {
            rename.give_back(window, cx);
        }
        cx.notify();
    }

    /// 絞り込みと検索に当たる作品を、並べ替えて返す。
    fn shown(&self, cx: &App) -> Vec<&Work> {
        let query = fold(self.search.read(cx).value());
        let mut works: Vec<_> = self
            .works
            .iter()
            .filter(|work| self.filter.takes(work))
            .filter(|work| {
                let name = fold(&work.name());
                query.split_whitespace().all(|word| name.contains(word))
            })
            .collect();
        match self.sort {
            Sort::Edited => works.sort_by_key(|work| Reverse(work.edited)),
            Sort::Title => works.sort_by_key(|work| fold(&work.name())),
            Sort::Count => works.sort_by_key(|work| Reverse(work.summary.count)),
        }
        works
    }

    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        cx.notify();
    }

    fn open_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        self.menu = Some(menu);
        cx.notify();
    }

    fn menu(&self, cx: &mut Context<Self>) -> Option<PopupMenu> {
        let library = cx.entity();
        let menu = match self.menu? {
            Menu::Work(id, at) => self.work_menu(id, at, cx)?,
            Menu::Sort(at) => {
                PopupMenu::new("sort-menu", at).items(Sort::ALL.into_iter().map(|sort| {
                    let library = library.clone();
                    PopupMenuItem::new(sort.label())
                        .checked(sort == self.sort)
                        .on_select(move |_, cx| {
                            library.update(cx, |library, cx| {
                                library.sort = sort;
                                cx.notify();
                            })
                        })
                }))
            }
        };
        Some(menu.on_close(move |_, cx| library.update(cx, |library, cx| library.close_menu(cx))))
    }

    fn work_menu(
        &self,
        id: WorkId,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<PopupMenu> {
        let done = self.work(id)?.done;
        let (rename, finish, delete) = (cx.entity(), cx.entity(), cx.entity());
        let (label, icon) = if done {
            ("執筆中に戻す", Icon::path(PENCIL))
        } else {
            ("完結にする", Icon::new(IconName::Check))
        };
        Some(
            PopupMenu::new("work-menu", at)
                .item(
                    PopupMenuItem::new("題名を変更")
                        .icon(Icon::path(PENCIL))
                        .on_select(move |window, cx| {
                            rename.update(cx, |library, cx| library.start_rename(id, window, cx))
                        }),
                )
                .item(
                    PopupMenuItem::new(label)
                        .icon(icon)
                        .on_select(move |_, cx| {
                            finish.update(cx, |library, cx| {
                                let done = (!done).then_some(Value::Flag(true));
                                library.set(id, Field::Done, done, cx)
                            })
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new("削除")
                        .icon(Icon::new(IconName::Trash2))
                        .on_select(move |_, cx| delete.update(cx, |_, cx| cx.emit(AskDelete(id)))),
                ),
        )
    }

    fn menu_button(&self, id: WorkId, cx: &mut Context<Self>) -> IconButton {
        IconButton::new(("menu", id), Icon::new(IconName::Ellipsis), "メニュー").on_click(
            cx.listener(move |library, event: &ClickEvent, _, cx| {
                library.open_menu(Menu::Work(id, event.position()), cx)
            }),
        )
    }

    /// 題名を変えている作品なら、その欄。
    fn renaming(&self, id: WorkId) -> Option<&Rename<WorkId>> {
        self.rename.as_ref().filter(|rename| rename.target == id)
    }

    fn folder(
        &self,
        work: &Work,
        width: f32,
        now: &ZonedDateTime,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = work.id;
        let small = width < 200.;
        let (count, opening) = (work.summary.count, work.summary.opening.clone());
        let date = date_label(&work.edited(), now);
        let folder = PaperFolder::new(("work", id), work.tone())
            .width(px(width))
            .text(opening);
        let rename = self.renaming(id);
        let folder = match rename {
            // 欄を押しても、作品を開かない。
            Some(_) => folder,
            None => folder.on_click(
                cx.listener(move |library, _, window, cx| library.open(id, false, window, cx)),
            ),
        };
        let name = match rename {
            Some(rename) => div()
                .flex()
                .text_color(cx.theme().text_primary)
                .child(rename.field())
                .into_any_element(),
            None => div()
                .line_clamp(2)
                .text_ellipsis()
                .text_size(px(if small { 14. } else { 17. }))
                .line_height(px(if small { 19. } else { 24. }))
                .font_weight(FontWeight::SEMIBOLD)
                .child(work.name())
                .into_any_element(),
        };
        folder
            .on_menu(cx.listener(move |library, event: &MouseDownEvent, _, cx| {
                library.open_menu(Menu::Work(id, event.position), cx)
            }))
            .action(self.menu_button(id, cx).color(rgb(0xe6e6ea)))
            .child(name)
            .child(
                div()
                    .mt(px(3.))
                    // 右下のボタンに重ねない。
                    .mr(px(26.))
                    .flex()
                    .gap(px(8.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(if small { 11. } else { 13. }))
                    .text_color(rgb(0xe6e6ea))
                    .child(count_label(count))
                    .when(!small, |line| line.child(date)),
            )
            .into_any_element()
    }

    fn row(
        &self,
        work: &Work,
        now: &ZonedDateTime,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = work.id;
        let theme = cx.theme().clone();
        let count = work.summary.count;
        let date = date_label(&work.edited(), now);
        let column = |width: f32, text: SharedString| {
            div()
                .flex_none()
                .w(px(width))
                .text_right()
                .text_size(px(12.))
                .text_color(theme.text_secondary)
                .child(text)
        };
        let row = ListRow::new(("work", id))
            .text_color(theme.text_primary)
            .gap(px(10.))
            .child(PaperFolderSwatch::new(work.tone()));
        let row = match self.renaming(id) {
            Some(rename) => row.child(rename.field()),
            None => row
                .child(div().flex_1().min_w_0().truncate().child(work.name()))
                .on_click(
                    cx.listener(move |library, _, window, cx| library.open(id, false, window, cx)),
                ),
        };
        row.on_menu(cx.listener(move |library, event: &MouseDownEvent, _, cx| {
            library.open_menu(Menu::Work(id, event.position), cx)
        }))
        .child(column(76., count_label(count)))
        .when(!compact, |row| {
            let state = if work.done { "完結" } else { "執筆中" };
            row.child(column(84., date))
                .child(column(48., state.into()))
        })
        .trailing(self.menu_button(id, cx))
        .into_any_element()
    }

    /// 見出しと、作品の数。
    fn heading(&self, count: usize, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .whitespace_nowrap()
            .child(
                div()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("本棚"),
            )
            .child(
                div()
                    .pt(px(3.))
                    .text_size(px(13.))
                    .text_color(theme.text_secondary)
                    .child(format!("{count}作品")),
            )
    }

    /// 作品のすぐ上の段：検索、フォルダと一覧の切り替え、並べ替え。
    fn tools(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let view = |id: &'static str, icon: IconName, label: &'static str, list: bool| {
            IconButton::new(id, Icon::new(icon), label)
                .tooltip_side(TooltipSide::Bottom)
                .selected(self.list == list)
                .on_click(cx.listener(move |library, _, _, cx| {
                    library.list = list;
                    cx.notify();
                }))
        };
        let views = [
            view("folders", IconName::Folder, "フォルダで表示", false),
            view("list", IconName::List, "一覧で表示", true),
        ];
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .map(|search| match compact {
                        true => search.flex_1().min_w_0(),
                        false => search.w(px(190.)),
                    })
                    .child(SearchField::new(&self.search).clear_label("検索をやめる")),
            )
            .children(views)
            .child(
                Button::new("sort")
                    .label(self.sort.label())
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Sm)
                    .right_icon(
                        Icon::new(IconName::ChevronDown)
                            .size(px(14.))
                            .color(theme.text_secondary),
                    )
                    .on_click(cx.listener(|library, event: &ClickEvent, _, cx| {
                        library.open_menu(Menu::Sort(event.position()), cx)
                    })),
            )
    }

    /// 「続きから」の札と、書いた字数の札。狭ければ縦に並べる。
    fn top_cards(
        &self,
        today: Date,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let resume = self.resume(cx)?;
        let beside = self.width >= BESIDE_WIDTH;
        let cell = if beside { 5. } else { 8. };
        let changed = cx.listener(|library, span: &Span, _, cx| {
            library.span = *span;
            cx.notify();
        });
        let activity = self.record.card(self.span, today, cell, changed, cx);
        let cards = div()
            .flex_none()
            .flex()
            .gap(px(if compact { 12. } else { 16. }));
        Some(if beside {
            cards
                .child(div().w(relative(0.34)).flex_none().child(resume.lines(5)))
                .child(div().flex_1().min_w_0().child(activity))
        } else {
            cards
                .flex_col()
                .child(div().child(resume))
                .child(div().child(activity))
        })
    }

    /// 最後に変えた作品へ戻る札。絞り込みの間は出さない。
    /// 検索の間は残す。消すと、下にある検索欄が打っている途中で動く。
    fn resume(&self, cx: &mut Context<Self>) -> Option<ResumeCard> {
        if self.filter != Filter::All {
            return None;
        }
        let work = self.works.iter().max_by_key(|work| work.edited)?;
        let (episode, sentence) = work.summary.last.clone();
        let id = work.id;
        let caption = format!("続きから　{}　{episode}", work.name());
        Some(ResumeCard::new("resume", caption, sentence).on_click(
            cx.listener(move |library, _, window, cx| library.open(id, true, window, cx)),
        ))
    }

    /// 作品の先頭に置く、作品を作る所。並べ替えても絞り込んでも、ここから動かない。
    fn add_tile(&self, radius: f32, cx: &mut Context<Self>) -> AddTile {
        AddTile::new("add-work", "新しい作品")
            .radius(px(radius))
            .on_click(cx.listener(|library, _, window, cx| library.add(window, cx)))
    }

    /// 作品が1つも無いとき。
    fn empty(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let openings = self
            .openings
            .get_or_insert_with(|| cx.new(Openings::new))
            .clone();
        let width = self.width;
        openings.update(cx, |openings, _| openings.width = width);
        div()
            .flex_grow(1.)
            .flex_shrink_0()
            .pt(px(24.))
            .pb(px(40.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child(openings)
            .child(
                div()
                    .mt(px(36.))
                    .mb(px(18.))
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("名作も、最初の一行から。"),
            )
            .child(
                Button::new("first-work")
                    .label("新しい作品を書く")
                    .size(ButtonSize::Sm)
                    .on_click(cx.listener(|library, _, window, cx| library.add(window, cx))),
            )
    }
}

/// いまの時刻（1970年からのミリ秒）。
pub(crate) fn now() -> u64 {
    Timestamp::now().as_millisecond().max(0) as u64
}

/// 本棚のときに帯の隣に出す面：作品を作る、絞り込み、最近の作品。
pub(crate) fn side(library: &Entity<Library>, cx: &mut App) -> impl IntoElement + use<> {
    library.update(cx, |library, cx| {
        let muted = cx.theme().text_secondary;
        let filters = [
            (Filter::All, "すべて", Icon::new(IconName::Library)),
            (Filter::Writing, "執筆中", Icon::path(PENCIL)),
            (Filter::Done, "完結", Icon::new(IconName::Check)),
        ];
        let filters = filters
            .into_iter()
            .enumerate()
            .map(|(index, (filter, label, icon))| {
                let count = library
                    .works
                    .iter()
                    .filter(|work| filter.takes(work))
                    .count();
                ListRow::new(("filter", index))
                    .selected(library.filter == filter)
                    .on_click(cx.listener(move |library, _, _, cx| {
                        library.filter = filter;
                        cx.notify();
                    }))
                    .child(icon.size(px(14.)).color(muted))
                    .child(div().flex_1().child(label))
                    .child(
                        div()
                            .pr(px(8.))
                            .text_size(px(12.))
                            .text_color(muted)
                            .child(count.to_string()),
                    )
            });
        let mut recent: Vec<_> = library.works.iter().collect();
        recent.sort_by_key(|work| Reverse(work.opened));
        let empty = recent.is_empty();
        let recent = recent.into_iter().map(|work| {
            let id = work.id;
            ListRow::new(("recent", id))
                .on_click(
                    cx.listener(move |library, _, window, cx| library.open(id, false, window, cx)),
                )
                .child(PaperFolderSwatch::new(work.tone()))
                .child(div().flex_1().min_w_0().truncate().child(work.name()))
        });
        side_panel("library-side")
            .px(px(8.))
            .pt(px(6.))
            .pb(px(8.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .text_size(px(13.))
            .child(
                ListRow::new("new-work")
                    .text_color(cx.theme().text_primary)
                    .on_click(cx.listener(|library, _, window, cx| library.add(window, cx)))
                    .child(Icon::new(IconName::Plus).size(px(14.)).color(muted))
                    .child("新しい作品"),
            )
            .child(div().pt(px(6.)).child(PanelHeading::new("作品")))
            .children(filters)
            .when(!empty, |side| {
                side.child(div().pt(px(6.)).child(PanelHeading::new("最近の作品")))
                    .children(recent)
            })
    })
}

impl Render for Library {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.summarize(cx);
        let theme = cx.theme().clone();
        let compact = is_compact(window);
        let now = ZonedDateTime::now();
        let shown = self.shown(cx);
        let count = shown.len();
        // 読み終わるまでは、空の本棚と見分けられない。
        let ready = self.document.is_some();
        let none = ready && self.works.is_empty();
        let works = if self.list {
            let rows: Vec<_> = shown
                .into_iter()
                .map(|work| self.row(work, &now, compact, cx))
                .collect();
            let add = div().h(px(56.)).mb(px(6.)).child(self.add_tile(10., cx));
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .when(ready && !none, |list| list.child(add))
                .children(rows)
        } else {
            // 右端を札とそろえる。縁と、広い窓で面の右に空ける分も引く。
            let (least, gap, room) = if compact {
                (150., 12., self.width - 14. * 2. - 2.)
            } else {
                (200., GAP, self.width - SIDE * 2. - 8.)
            };
            let columns = ((room + gap) / (least + gap)).floor().max(2.);
            // 4px ごとにして、絵を作り直す回数を減らす。余りは間に足す。
            let width = ((room - gap * (columns - 1.)) / columns / 4.).floor() * 4.;
            let width = width.max(116.);
            let gap = ((room - width * columns) / (columns - 1.)).max(gap);
            // 折り返しに任せると、端数の丸めで1つ少なく並ぶことがある。
            let mut cells = Vec::new();
            if ready && !none {
                let radius = 24. * width / f32::from(PaperFolder::WIDTH);
                let add = div()
                    .flex_none()
                    .w(px(width))
                    .h(PaperFolder::height(px(width)))
                    .pt(PaperFolder::back_top(px(width)))
                    .child(self.add_tile(radius, cx));
                cells.push(add.into_any_element());
            }
            cells.extend(
                shown
                    .into_iter()
                    .map(|work| self.folder(work, width, &now, cx)),
            );
            let mut cells = cells.into_iter().peekable();
            let mut rows = Vec::new();
            while cells.peek().is_some() {
                let row = cells.by_ref().take(columns as usize);
                rows.push(div().flex().gap(px(gap)).children(row));
            }
            div()
                .flex()
                .flex_col()
                .gap(px(if compact { 20. } else { 30. }))
                .children(rows)
        };
        let nothing =
            (ready && count == 0 && !none).then(|| PanelNote::new("当たる作品はありません。"));
        let long = Scrollbar::shown(&self.scroll, true);
        let (side, top) = if compact { (14., 12.) } else { (SIDE, 18.) };
        page_frame(compact, &theme)
            .child(
                div()
                    .id("shelf")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(px(side))
                    .pt(px(top))
                    .pb(px(32.))
                    .flex()
                    .flex_col()
                    .gap(px(18.))
                    .child(self.heading(count, cx))
                    .children(self.top_cards(now.date(), compact, cx))
                    .when(ready && !none, |shelf| shelf.child(self.tools(compact, cx)))
                    .child(works.flex_none())
                    .children(nothing)
                    .when(none, |shelf| shelf.child(self.empty(cx))),
            )
            .when(long, |shelf| {
                shelf.child(Scrollbar::new("shelf-bar".into(), &self.scroll, true).min_thumb(32.))
            })
            .child(scrollbar::watch_overflow(
                "shelf-bar".into(),
                &self.scroll,
                true,
                long,
                window,
                cx,
            ))
            .child(stop_at_ends(&self.scroll))
            .children(self.menu(cx))
    }
}
