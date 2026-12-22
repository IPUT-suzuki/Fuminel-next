//! 本棚：作品の一覧。アプリを開くと最初に出る。
//!
//! 作品ごとに目次を1つ持つ。執筆面は、作品を開いたときに画面の枠が作る。

use std::cmp::Reverse;

use egpui::{
    ActiveTheme, AddTile, Button, ButtonSize, ButtonVariant, Icon, IconButton, IconName,
    InlineField, ListRow, PanelHeading, PanelNote, PaperFolder, PaperFolderSwatch, PaperFolderTone,
    PopupMenu, PopupMenuItem, ResumeCard, SearchField, TextInput, TextInputEvent, TooltipSide,
    scrollbar::{self, Scrollbar},
};
use fuminel_plugin::fold;
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, FontWeight, MouseDownEvent, Pixels,
    Point, ScrollHandle, SharedString, Subscription, Window, div, prelude::*, px, relative, rgb,
};
use jiff::{ToSpan, Zoned, civil::Date};

use crate::{
    activity::{Record, Span},
    assets::PENCIL,
    openings::Openings,
    outline::{Outline, Wrote},
    rename::Rename,
    shell::{is_compact, side_panel},
};

pub(crate) type WorkId = usize;

/// 題名を付けていない作品の呼び名。
const UNTITLED: &str = "無題の作品";
/// フォルダの間。
const GAP: f32 = 20.;
/// 本棚の面の左右の余白。広がった紙がはみ出す分より広くする。
const SIDE: f32 = 32.;
/// 本棚の面がこれより狭ければ、「続きから」と書いた字数の札を縦に並べる。
const BESIDE_WIDTH: f32 = 680.;
/// 手前の紙に渡す字数。見えるのは初めの数行だけ。
const OPENING: usize = 120;

struct Work {
    id: WorkId,
    title: String,
    done: bool,
    trashed: bool,
    /// 開いた順の番号。大きいほど新しい。
    opened: usize,
    outline: Entity<Outline>,
    /// 目次が変わると捨てて、次に描くときに作り直す。
    summary: Option<Summary>,
    _events: [Subscription; 2],
}

/// 目次から取り出して、本棚に出すもの。
struct Summary {
    count: usize,
    /// 書き出し。
    opening: SharedString,
    /// 最後に開いた話の名前と、その終わりの一文。
    last: (SharedString, SharedString),
}

impl Summary {
    fn new(outline: &Outline) -> Self {
        let count = outline
            .episodes()
            .flat_map(|(_, _, text)| text.chars())
            .filter(|c| !c.is_whitespace())
            .count();
        let opening = outline
            .episodes()
            .find(|(_, _, text)| !text.trim().is_empty())
            .map(|(_, _, text)| text.trim_end().chars().take(OPENING).collect::<String>())
            .unwrap_or_default();
        let selected = outline.selected();
        let last = outline
            .episodes()
            .find(|(id, ..)| Some(*id) == selected)
            .or_else(|| outline.episodes().next())
            .map(|(_, name, text)| (name, last_sentence(text).to_owned().into()))
            .unwrap_or_default();
        Self {
            count,
            opening: opening.into(),
            last,
        }
    }
}

/// 終わりの一文。後ろに続く閉じかっこも含める。
fn last_sentence(text: &str) -> &str {
    let line = text.trim_end().lines().last().unwrap_or_default().trim();
    let (mut start, mut ended) = (0, false);
    for (at, c) in line.char_indices() {
        if "。！？!?".contains(c) {
            ended = true;
        } else if ended && !"」』）)】〕］]".contains(c) {
            (start, ended) = (at, false);
        }
    }
    &line[start..]
}

impl Work {
    fn name(&self) -> SharedString {
        match self.title.as_str() {
            "" => UNTITLED.into(),
            title => title.to_owned().into(),
        }
    }

    fn tone(&self) -> PaperFolderTone {
        PaperFolderTone::ALL[self.id % PaperFolderTone::ALL.len()]
    }
}

/// 出す作品の絞り込み。
#[derive(Clone, Copy, PartialEq)]
enum Filter {
    All,
    Writing,
    Done,
}

impl Filter {
    fn takes(self, work: &Work) -> bool {
        match self {
            Filter::All => true,
            Filter::Writing => !work.done,
            Filter::Done => work.done,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Edited,
    Title,
    Count,
}

impl Sort {
    const ALL: [Self; 3] = [Self::Edited, Self::Title, Self::Count];

    fn label(self) -> &'static str {
        match self {
            Sort::Edited => "更新日時",
            Sort::Title => "題名",
            Sort::Count => "文字数",
        }
    }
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

pub(crate) struct Library {
    works: Vec<Work>,
    next: WorkId,
    opened: usize,
    /// 作品の題名や並びに、保存していない変更が無い。中身の方は目次が持つ。
    saved: bool,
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
    /// 本棚の面の幅。描く前に、画面の枠が入れる。
    pub width: f32,
    _search: Subscription,
}

impl EventEmitter<OpenWork> for Library {}

impl Library {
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
        Self {
            works: Vec::new(),
            next: 0,
            opened: 0,
            saved: true,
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
            width: 0.,
            _search: events,
        }
    }

    fn work(&self, id: WorkId) -> Option<&Work> {
        self.works.iter().find(|work| work.id == id)
    }

    fn work_mut(&mut self, id: WorkId) -> Option<&mut Work> {
        self.works.iter_mut().find(|work| work.id == id)
    }

    /// ゴミ箱に入れていない作品。
    fn listed(&self) -> impl Iterator<Item = &Work> {
        self.works.iter().filter(|work| !work.trashed)
    }

    pub fn name(&self, id: WorkId) -> SharedString {
        self.work(id).map(Work::name).unwrap_or_default()
    }

    pub fn outline(&self, id: WorkId) -> Option<Entity<Outline>> {
        self.work(id).map(|work| work.outline.clone())
    }

    /// 本棚にも、どの作品の中身にも、保存していない変更が無い。
    pub fn saved(&self, cx: &App) -> bool {
        self.saved && self.works.iter().all(|work| work.outline.read(cx).saved())
    }

    /// 「最近の作品」のいちばん上に出す。
    pub fn note_opened(&mut self, id: WorkId, cx: &mut Context<Self>) {
        self.opened += 1;
        let opened = self.opened;
        if let Some(work) = self.work_mut(id) {
            work.opened = opened;
            cx.notify();
        }
    }

    fn watch(id: WorkId, outline: &Entity<Outline>, cx: &mut Context<Self>) -> [Subscription; 2] {
        let changed = cx.observe(outline, move |library, _, cx| {
            if let Some(work) = library.work_mut(id) {
                work.summary = None;
                cx.notify();
            }
        });
        let wrote = cx.subscribe(outline, |library, _, wrote: &Wrote, cx| {
            library.record.add(&Zoned::now(), wrote.0);
            cx.notify();
        });
        [changed, wrote]
    }

    /// 作品を足して開く。
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.next;
        self.next += 1;
        let outline = cx.new(|cx| Outline::new(window, cx));
        let events = Self::watch(id, &outline, cx);
        self.works.push(Work {
            id,
            title: String::new(),
            done: false,
            trashed: false,
            opened: 0,
            outline,
            summary: None,
            _events: events,
        });
        self.saved = false;
        self.openings = None;
        cx.emit(OpenWork { id, write: true });
        cx.notify();
    }

    fn open(&mut self, id: WorkId, write: bool, cx: &mut Context<Self>) {
        cx.emit(OpenWork { id, write });
    }

    /// 作品を書き換えて、保存していないことにする。
    fn change(&mut self, id: WorkId, change: impl FnOnce(&mut Work), cx: &mut Context<Self>) {
        if let Some(work) = self.work_mut(id) {
            change(work);
            self.saved = false;
            cx.notify();
        }
    }

    fn start_rename(&mut self, id: WorkId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(title) = self.work(id).map(|work| work.title.clone()) else {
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
        if keep && self.work(rename.target).is_some_and(|w| w.title != title) {
            self.change(rename.target, |work| work.title = title, cx);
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
            .listed()
            .filter(|work| self.filter.takes(work))
            .filter(|work| {
                let name = fold(&work.name());
                query.split_whitespace().all(|word| name.contains(word))
            })
            .collect();
        match self.sort {
            Sort::Edited => {
                works.sort_by_key(|work| Reverse(work.outline.read(cx).edited().timestamp()))
            }
            Sort::Title => works.sort_by_key(|work| fold(&work.name())),
            Sort::Count => {
                works.sort_by_key(|work| Reverse(work.summary.as_ref().map_or(0, |s| s.count)))
            }
        }
        works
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
        Some(menu.on_close(move |_, cx| {
            library.update(cx, |library, cx| {
                library.menu = None;
                cx.notify();
            })
        }))
    }

    fn work_menu(
        &self,
        id: WorkId,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<PopupMenu> {
        let done = self.work(id)?.done;
        let (rename, finish, trash) = (cx.entity(), cx.entity(), cx.entity());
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
                                library.change(id, |work| work.done = !done, cx)
                            })
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new("削除")
                        .icon(Icon::new(IconName::Trash2))
                        .on_select(move |_, cx| {
                            trash.update(cx, |library, cx| {
                                library.change(id, |work| work.trashed = true, cx)
                            })
                        }),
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

    /// 題名を変えている作品なら、その下に欄を出す。
    fn with_field(&self, id: WorkId, element: impl IntoElement) -> AnyElement {
        match &self.rename {
            Some(rename) if rename.target == id => div()
                .relative()
                .flex_none()
                .child(element)
                .child(InlineField::new(&rename.input).floating())
                .into_any_element(),
            _ => element.into_any_element(),
        }
    }

    fn folder(&self, work: &Work, width: f32, now: &Zoned, cx: &mut Context<Self>) -> AnyElement {
        let id = work.id;
        let small = width < 200.;
        let (count, opening) = work
            .summary
            .as_ref()
            .map(|summary| (summary.count, summary.opening.clone()))
            .unwrap_or_default();
        let date = date_label(work.outline.read(cx).edited(), now);
        let folder = PaperFolder::new(("work", id), work.tone())
            .width(px(width))
            .text(opening)
            .on_click(cx.listener(move |library, _, _, cx| library.open(id, false, cx)))
            .on_menu(cx.listener(move |library, event: &MouseDownEvent, _, cx| {
                library.open_menu(Menu::Work(id, event.position), cx)
            }))
            .action(self.menu_button(id, cx).color(rgb(0xe6e6ea)))
            .child(
                div()
                    .line_clamp(2)
                    .text_ellipsis()
                    .text_size(px(if small { 14. } else { 17. }))
                    .line_height(px(if small { 19. } else { 24. }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(work.name()),
            )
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
            );
        self.with_field(id, folder)
    }

    fn row(&self, work: &Work, now: &Zoned, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = work.id;
        let theme = cx.theme().clone();
        let count = work.summary.as_ref().map_or(0, |summary| summary.count);
        let date = date_label(work.outline.read(cx).edited(), now);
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
            .on_click(cx.listener(move |library, _, _, cx| library.open(id, false, cx)))
            .on_menu(cx.listener(move |library, event: &MouseDownEvent, _, cx| {
                library.open_menu(Menu::Work(id, event.position), cx)
            }))
            .child(PaperFolderSwatch::new(work.tone()))
            .child(div().flex_1().min_w_0().truncate().child(work.name()))
            .child(column(76., count_label(count)))
            .when(!compact, |row| {
                let state = if work.done { "完結" } else { "執筆中" };
                row.child(column(84., date))
                    .child(column(48., state.into()))
            })
            .trailing(self.menu_button(id, cx));
        self.with_field(id, row)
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
        let work = self
            .listed()
            .max_by_key(|work| work.outline.read(cx).edited().timestamp())?;
        let (episode, sentence) = work.summary.as_ref()?.last.clone();
        let id = work.id;
        let caption = format!("続きから　{}　{episode}", work.name());
        Some(
            ResumeCard::new("resume", caption, sentence)
                .on_click(cx.listener(move |library, _, _, cx| library.open(id, true, cx))),
        )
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

fn count_label(count: usize) -> SharedString {
    format!("{}字", grouped(count)).into()
}

/// 3桁ごとに区切った数。
pub(crate) fn grouped(count: usize) -> String {
    let digits = count.to_string();
    let mut label = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            label.push(',');
        }
        label.push(digit);
    }
    label
}

/// 「今日 9:05」「昨日 23:40」「12/18」「2025/12/31」。
fn date_label(at: &Zoned, now: &Zoned) -> SharedString {
    let time = format!("{}:{:02}", at.hour(), at.minute());
    let (day, today) = (at.date(), now.date());
    let label = if day == today {
        format!("今日 {time}")
    } else if today
        .checked_sub(1.day())
        .is_ok_and(|yesterday| day == yesterday)
    {
        format!("昨日 {time}")
    } else if day.year() == today.year() {
        format!("{}/{}", day.month(), day.day())
    } else {
        format!("{}/{}/{}", day.year(), day.month(), day.day())
    };
    label.into()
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
                let count = library.listed().filter(|work| filter.takes(work)).count();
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
        let mut recent: Vec<_> = library.listed().collect();
        recent.sort_by_key(|work| Reverse(work.opened));
        let empty = recent.is_empty();
        let recent = recent.into_iter().map(|work| {
            let id = work.id;
            ListRow::new(("recent", id))
                .on_click(cx.listener(move |library, _, _, cx| library.open(id, false, cx)))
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

/// ゴミ箱に入れた作品の一覧。
pub(crate) fn trash(library: &Entity<Library>, cx: &App) -> impl IntoElement + use<> {
    let works = &library.read(cx).works;
    let rows: Vec<_> = works
        .iter()
        .filter(|work| work.trashed)
        .map(|work| {
            let id = work.id;
            let library = library.clone();
            ListRow::new(("trashed", id))
                .child(PaperFolderSwatch::new(work.tone()))
                .child(div().flex_1().min_w_0().truncate().child(work.name()))
                .trailing(
                    IconButton::new(("restore", id), Icon::new(IconName::Undo2), "戻す").on_click(
                        move |_, _, cx| {
                            library.update(cx, |library, cx| {
                                library.change(id, |work| work.trashed = false, cx)
                            })
                        },
                    ),
                )
        })
        .collect();
    let empty = rows.is_empty();
    div()
        .id("trashed-works")
        .flex()
        .flex_col()
        .gap(px(2.))
        .text_size(px(13.))
        .children(rows)
        .when(empty, |list| {
            list.child(PanelNote::new("何も入っていません。"))
        })
}

impl Render for Library {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for work in &mut self.works {
            if work.summary.is_none() {
                work.summary = Some(Summary::new(work.outline.read(cx)));
            }
        }
        let theme = cx.theme().clone();
        let compact = is_compact(window);
        let now = Zoned::now();
        let shown = self.shown(cx);
        let count = shown.len();
        let none = self.listed().next().is_none();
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
                .when(!none, |list| list.child(add))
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
            if !none {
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
        let nothing = (count == 0 && !none).then(|| PanelNote::new("当たる作品はありません。"));
        let long = Scrollbar::shown(&self.scroll, true);
        let radius = px(if compact { 0. } else { 8. });
        let (side, top) = if compact { (14., 12.) } else { (SIDE, 18.) };
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .border_l_1()
            .border_color(theme.border)
            .rounded(radius)
            .bg(theme.bg)
            .when(!compact, |shelf| {
                shelf
                    .mt(px(6.))
                    .mr(px(6.))
                    .border_t_1()
                    .border_r_1()
                    .border_b_1()
            })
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
                    .when(!none, |shelf| shelf.child(self.tools(compact, cx)))
                    .child(works.flex_none())
                    .children(nothing)
                    .when(none, |shelf| shelf.child(self.empty(cx)))
                    .when(!none, |shelf| {
                        shelf.child(PanelNote::new(
                            "まだ保存されません。再読み込みすると消えます。",
                        ))
                    }),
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
            .children(self.menu(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_sentence_keeps_its_closing_bracket() {
        assert_eq!(last_sentence("海だ。「早いね。」\n\n"), "「早いね。」");
        assert_eq!(last_sentence("海だ。坂の下に光って"), "坂の下に光って");
        assert_eq!(last_sentence(""), "");
    }

    #[test]
    fn counts_are_grouped_by_thousands() {
        assert_eq!(count_label(0), "0字");
        assert_eq!(count_label(104820), "104,820字");
    }
}
