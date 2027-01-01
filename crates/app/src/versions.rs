//! バージョン：その時の作品の全部の写し。一覧と、中の話や資料を読む面。中身は作品の文書に持つ。

use std::cmp::Reverse;

use egpui::{
    ActiveTheme, Button, ButtonSize, ButtonVariant, Icon, IconButton, IconName, ListRow,
    PageEditor, PanelHeading, PanelNote, PopupMenu, PopupMenuItem, TextInput,
};
use fuminel_core::{Id, Snapshot, Why};
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, EventEmitter, FontWeight, MouseDownEvent,
    Pixels, Point, ScrollHandle, SharedString, Subscription, Window, div, prelude::*, px,
};
use jiff::{Timestamp, ZonedDateTime, tz::TimeZone};

use crate::{
    assets::MATERIAL,
    cloud,
    contents::Contents,
    display::{Display, Face},
    frame::{is_compact, page_frame},
    library::date_label,
    outline::{Outline, Revised},
    page, paper, rare,
    recovery::{actions, note},
    scroll::stop_at_ends,
    tree::{DEEPEST, STEP, row_name},
};

/// 話か資料を読む面を開いた。
pub(crate) struct Reading;

/// 利用者がバージョンを消そうとしている。元に戻せないので、画面の枠が確かめる。
pub(crate) struct AskForget(pub Id);

/// 利用者が作品か、その中の1つの話か資料を、バージョンに戻そうとしている。いまの中身が消えるので、画面の枠が
/// 確かめる。
pub(crate) struct AskRestore(pub Id, pub Option<Id>);

/// 読む面に出す中身。
enum Inside {
    Episode(Entity<TextInput>),
    Material(Entity<PageEditor>),
}

pub(crate) struct Versions {
    outline: Entity<Outline>,
    /// 中の一覧を出しているバージョンと、その中身。
    open: Option<(Id, Contents)>,
    /// `open` の中の、読んでいる話か資料と、その文。
    reading: Option<(Id, Inside)>,
    /// 開いているメニュー。開く場所は、窓の左上から測る。
    menu: Option<(Id, Point<Pixels>)>,
    scroll: ScrollHandle,
    text: ScrollHandle,
    _events: [Subscription; 2],
}

impl EventEmitter<Reading> for Versions {}
impl EventEmitter<AskForget> for Versions {}
impl EventEmitter<AskRestore> for Versions {}

/// 残した日時。
pub(crate) fn time(snapshot: &Snapshot) -> SharedString {
    let at = Timestamp::from_millisecond(snapshot.at as i64).unwrap_or_default();
    date_label(
        &at.to_zoned_datetime(TimeZone::system()),
        &ZonedDateTime::now(),
    )
}

/// 残したわけ。`me` は、この端末の番号。
pub(crate) fn why(snapshot: &Snapshot, me: Id, cx: &App) -> SharedString {
    let why = match snapshot.why {
        Why::Asked => "手動で残した",
        Why::Offline => "オフラインで書いた分",
    };
    if snapshot.by == me {
        return why.into();
    }
    let cloud = cloud::get(cx);
    let name = cloud.and_then(|cloud| Some(cloud.read(cx).device_name(snapshot.by)?.to_owned()));
    let name = name.unwrap_or_else(|| "ほかの端末".into());
    format!("{why}・{name}").into()
}

impl Versions {
    pub fn new(outline: Entity<Outline>, cx: &mut Context<Self>) -> Self {
        let events = [
            cx.observe(&outline, |_, _, cx| cx.notify()),
            cx.subscribe(&outline, |versions, _, _: &Revised, cx| {
                versions.follow(cx);
                cx.notify();
            }),
        ];
        Self {
            outline,
            open: None,
            reading: None,
            menu: None,
            scroll: ScrollHandle::new(),
            text: ScrollHandle::new(),
            _events: events,
        }
    }

    /// 消えたバージョンを閉じる。中身は変わらないので、作り直さない。
    fn follow(&mut self, cx: &App) {
        let document = self.outline.read(cx).document().read(cx);
        let gone = |id: Id| document.state().snapshots().all(|(each, _)| each != id);
        self.menu.take_if(|(id, _)| gone(*id));
        if self.open.take_if(|(id, _)| gone(*id)).is_some() {
            self.reading = None;
        }
    }

    fn snapshot<'a>(&self, id: Id, cx: &'a App) -> Option<&'a Snapshot> {
        let state = self.outline.read(cx).document().read(cx).state();
        let mut snapshots = state.snapshots();
        snapshots.find_map(|(each, snapshot)| (each == id).then_some(snapshot))
    }

    /// バージョンの中の一覧を出す。もう出していれば閉じる。
    fn toggle(&mut self, id: Id, cx: &mut Context<Self>) {
        self.reading = None;
        if self.open.take_if(|(open, _)| *open == id).is_none() {
            let state = self.outline.read(cx).document().read(cx).state();
            let inside = state.at_version(id);
            self.open = inside.map(|inside| (id, Contents::of_version(&inside)));
        }
        cx.notify();
    }

    fn read(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let document = self.outline.read(cx).document().read(cx);
        let (state, document) = (document.state(), document.doc());
        let version = self.open.as_ref().map(|(version, _)| *version);
        let material = self.open.as_ref();
        let material = material.is_some_and(|(_, contents)| contents.is_material(id));
        let inside = version.and_then(|version| state.at_version(version));
        self.reading = inside.map(|inside| {
            let lines = inside.paragraphs(id).map(|(_, line)| line.text.clone());
            if !material {
                let text = lines.collect::<Vec<_>>().join("\n");
                let input = cx.new(|cx| {
                    let input = TextInput::new(window, cx).multiline(true).ruby(true);
                    let mut input = input.default_value(text);
                    input.set_read_only(true, cx);
                    input
                });
                return (id, Inside::Episode(input));
            }
            let text = lines.collect::<Vec<_>>().join("\n");
            let page = cx.new(|cx| {
                let mut editor = paper::editor(document, window, cx);
                editor.set_blocks(page::read(&text), cx);
                editor.set_read_only(true, cx);
                editor
            });
            (id, Inside::Material(page))
        });
        self.text = ScrollHandle::new();
        cx.emit(Reading);
        cx.notify();
    }

    /// 読む面を閉じ、執筆面に戻す。
    pub fn stop_reading(&mut self, cx: &mut Context<Self>) {
        if self.reading.take().is_some() {
            cx.notify();
        }
    }

    /// 作品か、その中の `only` だけを、バージョンに戻す。
    pub fn restore(&mut self, version: Id, only: Option<Id>, cx: &mut Context<Self>) {
        self.stop_reading(cx);
        self.outline.update(cx, |outline, cx| {
            outline.restore_version(version, only, cx);
            if let Some(id) = only {
                // 戻したものを執筆面に出す。
                outline.select(id, false, cx);
            }
        });
    }

    /// バージョンの中の話か資料の名前。
    pub fn name(&self, id: Id) -> Option<SharedString> {
        let (_, contents) = self.open.as_ref()?;
        Some(contents.name(id))
    }

    pub fn has(&self, version: Id, cx: &App) -> bool {
        self.snapshot(version, cx).is_some()
    }

    fn open_menu(&mut self, id: Id, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = Some((id, at));
        cx.notify();
    }

    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        cx.notify();
    }

    fn menu(&self, cx: &mut Context<Self>) -> Option<PopupMenu> {
        let (id, at) = self.menu?;
        let versions = cx.entity();
        let (restore, forget) = (versions.clone(), versions.clone());
        Some(
            PopupMenu::new("version-menu", at)
                .item(
                    PopupMenuItem::new("作品ごと戻す")
                        .icon(Icon::new(IconName::Undo2))
                        .on_select(move |_, cx| {
                            restore.update(cx, |_, cx| cx.emit(AskRestore(id, None)))
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new("削除")
                        .icon(Icon::new(IconName::Trash2))
                        .on_select(move |_, cx| forget.update(cx, |_, cx| cx.emit(AskForget(id)))),
                )
                .on_close(move |_, cx| versions.update(cx, |versions, cx| versions.close_menu(cx))),
        )
    }

    fn version_row(&self, id: Id, snapshot: &Snapshot, me: Id, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let open = self.open.as_ref().is_some_and(|(open, _)| *open == id);
        let arrow = match open {
            true => IconName::ChevronDown,
            false => IconName::ChevronRight,
        };
        let menu = IconButton::new(("menu", id), Icon::new(IconName::Ellipsis), "メニュー")
            .on_click(cx.listener(move |versions, event: &ClickEvent, _, cx| {
                versions.open_menu(id, event.position(), cx)
            }));
        let row = ListRow::new(("version", id))
            .pl(px(6.))
            .gap(px(4.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_primary)
            .child(Icon::new(arrow).size(px(14.)).color(theme.text_muted))
            .child(row_name(time(snapshot)))
            .on_click(cx.listener(move |versions, _, _, cx| versions.toggle(id, cx)))
            .on_menu(cx.listener(move |versions, event: &MouseDownEvent, _, cx| {
                versions.open_menu(id, event.position, cx)
            }))
            .trailing(menu);
        div().flex_none().pb(px(4.)).child(row).child(
            div()
                .pl(px(24.))
                .pr(px(8.))
                .text_size(px(12.))
                .text_color(theme.text_secondary)
                .child(why(snapshot, me, cx)),
        )
    }

    /// 開いているバージョンの中の、章と話と資料。
    fn inside(&self, contents: &Contents, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let muted = cx.theme().text_muted;
        let reading = self.reading.as_ref().map(|(id, _)| *id);
        let entry = |id: Id, left: f32, icon: Icon, name: SharedString, cx: &mut Context<Self>| {
            ListRow::new(("inside", id))
                .selected(reading == Some(id))
                .pl(px(left))
                .child(icon.size(px(14.)).color(muted))
                .child(row_name(name))
                .on_click(cx.listener(move |versions, _, window, cx| versions.read(id, window, cx)))
                .into_any_element()
        };
        let mut rows = Vec::new();
        for line in contents.lines() {
            let id = line.entry.id;
            if line.chapter {
                let row = ListRow::new(("inside", id))
                    .pl(px(24.))
                    .child(Icon::new(IconName::Folder).size(px(14.)).color(muted))
                    .child(row_name(line.name));
                rows.push(row.into_any_element());
            } else {
                let left = if line.within.is_some() { 38. } else { 24. };
                let icon = Icon::new(IconName::FileText);
                rows.push(entry(id, left, icon, line.name, cx));
            }
        }
        for material in &contents.materials {
            let (id, name) = (material.entry.id, material.name());
            let left = 24. + STEP * material.depth.min(DEEPEST) as f32;
            if material.folder {
                let row = ListRow::new(("inside", id))
                    .pl(px(left))
                    .child(Icon::new(IconName::Folder).size(px(14.)).color(muted))
                    .child(row_name(name));
                rows.push(row.into_any_element());
            } else {
                rows.push(entry(id, left, Icon::path(MATERIAL), name, cx));
            }
        }
        if rows.is_empty() {
            rows.push(PanelNote::new("章も話も資料もありません。").into_any_element());
        }
        rows
    }

    /// 執筆面の代わりに出す、読むだけの面。読んでいなければ `None`。
    pub fn reader(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ((version, contents), (id, inside)) = (self.open.as_ref()?, self.reading.as_ref()?);
        let (version, id) = (*version, *id);
        let material = contents.is_material(id);
        let when = time(self.snapshot(version, cx)?);
        let locked = self.outline.read(cx).locked(id);
        let compact = is_compact(window);
        let theme = cx.theme().clone();
        let display = Display::get(cx);
        let side = px(if compact { 20. } else { 32. });
        let line = display.line_height();
        let label = match material {
            true => "この資料だけ戻す",
            false => "この話だけ戻す",
        };
        let head = div()
            .flex_none()
            .px(px(16.))
            .py(px(10.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w(px(120.))
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(contents.name(id)),
                    )
                    .child(note(
                        match locked {
                            true => format!("{when} のバージョン。ロックを外すと戻せます。"),
                            false => format!("{when} のバージョン"),
                        },
                        cx,
                    )),
            )
            .child(
                actions()
                    .child(
                        Button::new("stop-reading")
                            .label("閉じる")
                            .size(ButtonSize::Sm)
                            .variant(ButtonVariant::Outline)
                            .on_click(cx.listener(|versions, _, _, cx| versions.stop_reading(cx))),
                    )
                    .child(
                        Button::new("restore-one")
                            .label(label)
                            .size(ButtonSize::Sm)
                            .disabled(locked)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(AskRestore(version, Some(id)))
                            })),
                    ),
            );
        let body = |text: &Entity<TextInput>| {
            div()
                .id("version-text")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.text)
                .flex()
                .flex_col()
                .items_center()
                .child(
                    div()
                        .flex_none()
                        .w_full()
                        .max_w(display.text_size() * display.measure + px(1.) + side * 2.)
                        .px(side)
                        .pt(px(24.))
                        .pb(px(80.))
                        .font(rare::full_font(display.face(), cx))
                        .text_size(display.text_size())
                        .line_height(line)
                        .child(text.clone()),
                )
        };
        let body = match inside {
            Inside::Episode(text) => body(text).into_any_element(),
            Inside::Material(page) => div()
                .flex_1()
                .min_h_0()
                .font(rare::full_font(Face::Gothic, cx))
                .child(page.clone())
                .into_any_element(),
        };
        let page = page_frame(compact, &theme)
            .flex()
            .flex_col()
            .child(head)
            .child(body)
            .child(stop_at_ends(&self.text));
        Some(page.into_any_element())
    }
}

impl Render for Versions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let replica = self.outline.read(cx).document().read(cx).replica();
        let me = replica.me();
        let snapshots = replica.state().snapshots();
        let mut snapshots: Vec<_> = snapshots.map(|(id, each)| (id, each.clone())).collect();
        snapshots.sort_by_key(|(id, each)| Reverse((each.at, *id)));
        let empty = snapshots.is_empty();
        let mut rows = Vec::new();
        for (id, snapshot) in &snapshots {
            rows.push(self.version_row(*id, snapshot, me, cx).into_any_element());
            if let Some((_, contents)) = self.open.as_ref().filter(|(open, _)| open == id) {
                rows.extend(self.inside(contents, cx));
            }
        }
        let theme = cx.theme();
        let keep = ListRow::new("keep-version")
            .text_color(theme.text_primary)
            .child(
                Icon::new(IconName::Plus)
                    .size(px(14.))
                    .color(theme.text_muted),
            )
            .child("今のバージョンを残す")
            .on_click(cx.listener(|versions, _, _, cx| {
                versions
                    .outline
                    .update(cx, |outline, cx| outline.keep_version(cx))
            }));
        div()
            .size_full()
            .px(px(8.))
            .pt(px(6.))
            .pb(px(8.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_size(px(13.))
            .child(keep)
            .child(PanelHeading::new("バージョン"))
            .child(
                div()
                    .id("version-rows")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    // 焦点の枠は行の外側に出るので、端で切れないように広げる。
                    .mx(px(-4.))
                    .mt(px(-4.))
                    .p(px(4.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(rows)
                    .when(empty, |list| {
                        list.child(PanelNote::new(
                            "その時の作品を、丸ごと残しておけます。オフラインで書いている間にオンラインのほうが進んでいたら、書いた分が自動でここに入ります。",
                        ))
                    }),
            )
            .child(stop_at_ends(&self.scroll))
            .children(self.menu(cx))
    }
}
