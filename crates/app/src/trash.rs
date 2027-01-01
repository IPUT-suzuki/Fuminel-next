//! ゴミ箱：作品から消したものの一覧と、選んだものを読む面。目次・資料・プラグインに分け、章やフォルダの中もそのまま見せる。
//! 中身は作品の文書に持つ。

use std::{cmp::Reverse, collections::HashSet};

use egpui::{
    ActiveTheme, Button, ButtonSize, ButtonVariant, Icon, IconButton, IconName, PageEditor,
    PanelHeading, PanelNote, PopupMenu, PopupMenuItem, TextInput,
};
use fuminel_core::{Field, Id, Parent, State};
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, EventEmitter, FontWeight, MouseDownEvent,
    Pixels, Point, ScrollHandle, SharedString, Stateful, Subscription, Window, div, prelude::*, px,
};

use crate::{
    assets::MATERIAL,
    cloud,
    contents::Entry,
    display::{Display, Face},
    frame::{is_compact, page_frame},
    outline::{AskErase, DAY, KEEP, Outline, Revised},
    page, paper,
    plugins::Plugins,
    rare,
    recovery::{actions, note},
    scroll::stop_at_ends,
    tree::{Guides, ROW, base_row, divider, menu_button, row_name},
};

/// 元に戻すか、完全に消すもの。
#[derive(Clone, PartialEq)]
enum Target {
    All,
    /// 目次か資料か、1つのプラグイン。
    Section(SharedString),
    Item(Id),
}

/// 狭い窓では一覧を閉じて、選んだものを見せる。
pub(crate) struct Seen;

/// ゴミ箱に並べるもの。章かフォルダのすぐ後ろに、その中のものを並べる。
#[derive(Clone)]
struct Thrown {
    id: Id,
    name: SharedString,
    kind: Kind,
    icon: Icon,
    /// ゴミ箱に移した時刻。章かフォルダの中のものは、その章かフォルダの時刻。
    at: u64,
    /// 入っていた章かフォルダの名前。いちばん上にあったものには無い。
    from: Option<SharedString>,
    /// いくつの章かフォルダと一緒に移したか。
    depth: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// 章かフォルダ。
    Holder,
    Episode,
    Material,
    /// プラグインのもの。
    Plain,
}

/// 目次か資料か、1つのプラグインの、ゴミ箱に移したもの。新しく移したものを先に並べる。
struct Section {
    key: SharedString,
    name: SharedString,
    items: Vec<Thrown>,
}

impl Section {
    /// そのものをゴミ箱に移したもの。中にあったものは入れない。
    fn tops(&self) -> impl Iterator<Item = &Thrown> {
        self.items.iter().filter(|item| item.depth == 0)
    }
}

/// 読む面に出す中身。
enum Inside {
    Text(Entity<TextInput>),
    Material(Entity<PageEditor>),
}

pub(crate) struct Trash {
    outline: Entity<Outline>,
    plugins: Entity<Plugins>,
    /// 執筆面の代わりに読んでいるもの。`None` なら執筆面を出す。
    shown: Option<Id>,
    /// 読んでいるものと、そのときの文の版。
    reading: Option<(Id, u64, Inside)>,
    /// 一覧で畳んでいる章とフォルダ。
    folded: HashSet<Id>,
    /// 開いているメニュー。開く場所は、窓の左上から測る。
    menu: Option<(Target, Point<Pixels>)>,
    scroll: ScrollHandle,
    text: ScrollHandle,
    _events: [Subscription; 2],
}

impl EventEmitter<Seen> for Trash {}
impl EventEmitter<AskErase> for Trash {}

/// 自動で消えるまでの、残りの日数。
fn left(at: u64, cx: &App) -> String {
    let left = at.saturating_add(KEEP).saturating_sub(cloud::now(cx));
    match left.div_ceil(DAY) {
        0 => "まもなく".into(),
        days => format!("{days}日"),
    }
}

/// プラグインのものを呼ぶ名前。
pub(crate) fn plugin_name(id: &str, plugins: &Plugins) -> SharedString {
    let mut manifests = plugins.entries().iter().map(|entry| entry.manifest());
    let manifest = manifests.find(|manifest| manifest.id == id);
    manifest.map_or("プラグイン".into(), |manifest| manifest.name.into())
}

impl Trash {
    pub fn new(outline: Entity<Outline>, plugins: Entity<Plugins>, cx: &mut Context<Self>) -> Self {
        let events = [
            cx.observe(&outline, |_, _, cx| cx.notify()),
            cx.subscribe(&outline, |trash, _, _: &Revised, cx| {
                trash.follow(cx);
                cx.notify();
            }),
        ];
        Self {
            outline,
            plugins,
            shown: None,
            reading: None,
            folded: HashSet::new(),
            menu: None,
            scroll: ScrollHandle::new(),
            text: ScrollHandle::new(),
            _events: events,
        }
    }

    fn state<'a>(&self, cx: &'a App) -> &'a State {
        self.outline.read(cx).document().read(cx).state()
    }

    /// 元に戻したか消したものを読んでいたら、執筆面に戻す。
    fn follow(&mut self, cx: &App) {
        let state = self.state(cx);
        let gone = |id: Id| !state.in_trash(id);
        self.menu
            .take_if(|(target, _)| matches!(target, Target::Item(id) if gone(*id)));
        if self.shown.is_some_and(gone) {
            self.shown = None;
            self.reading = None;
        }
    }

    /// 執筆面に戻す。
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.shown.take().is_some() {
            self.reading = None;
            cx.notify();
        }
    }

    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        cx.notify();
    }

    fn see(&mut self, id: Id, cx: &mut Context<Self>) {
        self.shown = Some(id);
        self.text = ScrollHandle::new();
        cx.emit(Seen);
        cx.notify();
    }

    /// ゴミ箱の中身。空のものは出さない。
    fn sections(&self, cx: &App) -> Vec<Section> {
        let state = self.state(cx);
        let plugins = self.plugins.read(cx);
        let children = state.children();
        let mut tops: Vec<(Id, u64)> = state.trash().collect();
        tops.sort_by_key(|(id, at)| (Reverse(*at), *id));
        let mut sections = vec![
            Section {
                key: "outline".into(),
                name: "目次".into(),
                items: Vec::new(),
            },
            Section {
                key: "materials".into(),
                name: "資料".into(),
                items: Vec::new(),
            },
        ];
        // 2台が互いの中に移して輪になったフォルダを、くり返し出さない。
        let mut seen = HashSet::new();
        for (top, at) in tops {
            let Some((parent, _)) = state.place(top) else {
                continue;
            };
            let section = match parent {
                Parent::Root | Parent::Node(_) => 0,
                Parent::Materials | Parent::Folder(_) => 1,
                Parent::Plugin(plugin) => {
                    let key = format!("plugin/{plugin}");
                    let found = sections.iter().position(|section| section.key == key);
                    found.unwrap_or_else(|| {
                        sections.push(Section {
                            key: key.into(),
                            name: plugin_name(plugin, plugins),
                            items: Vec::new(),
                        });
                        sections.len() - 1
                    })
                }
            };
            let mut waiting = vec![(top, 0)];
            while let Some((id, depth)) = waiting.pop() {
                if !seen.insert(id) {
                    continue;
                }
                let inside = [Parent::Node(id), Parent::Folder(id)];
                let inside = inside.iter().filter_map(|parent| children.get(parent));
                let inside: Vec<Id> = inside.flatten().copied().collect();
                // 別に移したものは、そちらにだけ出す。
                let inside = inside.into_iter().rev();
                let inside = inside.filter(|id| state.trashed(*id).is_none());
                waiting.extend(inside.map(|id| (id, depth + 1)));
                sections[section]
                    .items
                    .push(self.thrown(id, at, depth, state, plugins));
            }
        }
        sections.retain(|section| !section.items.is_empty());
        sections
    }

    fn thrown(&self, id: Id, at: u64, depth: usize, state: &State, plugins: &Plugins) -> Thrown {
        let entry = Entry::new(id, state);
        let chapter = |id: Id| Entry::new(id, state).name("章");
        let folder = |id: Id| Entry::new(id, state).name("フォルダ");
        let parent = state.place(id).map(|(parent, _)| parent);
        let (kind, name, from) = match parent {
            Some(Parent::Node(holder)) => (Kind::Episode, entry.name("話"), Some(chapter(*holder))),
            Some(Parent::Root) if state.flag(id, Field::Episode) => {
                (Kind::Episode, entry.name("話"), None)
            }
            Some(Parent::Root) | None => (Kind::Holder, entry.name("章"), None),
            Some(parent @ (Parent::Materials | Parent::Folder(_))) => {
                let from = parent.holder().map(folder);
                match state.flag(id, Field::Folder) {
                    true => (Kind::Holder, entry.name("フォルダ"), from),
                    false => (Kind::Material, entry.name("資料"), from),
                }
            }
            Some(Parent::Plugin(plugin)) => {
                // 題が無いので、文の初めで見分ける。
                let mut lines = state.paragraphs(id).map(|(_, line)| line.text.trim());
                let first = lines.find(|line| !line.is_empty());
                let name = first.map(|line| SharedString::from(line.to_owned()));
                let name =
                    name.unwrap_or_else(|| format!("空の{}", plugin_name(plugin, plugins)).into());
                (Kind::Plain, name, None)
            }
        };
        let icon = match (kind, parent) {
            (Kind::Holder, _) => Icon::new(IconName::Folder),
            (Kind::Material, _) => Icon::path(MATERIAL),
            (Kind::Plain, Some(Parent::Plugin(plugin))) => {
                let mut manifests = plugins.entries().iter().map(|entry| entry.manifest());
                let manifest = manifests.find(|manifest| manifest.id == &**plugin);
                Icon::new(manifest.map_or(IconName::FileText, |manifest| manifest.icon))
            }
            _ => Icon::new(IconName::FileText),
        };
        Thrown {
            id,
            name,
            kind,
            icon,
            at,
            from,
            depth,
        }
    }

    fn restore(&mut self, target: &Target, cx: &mut Context<Self>) {
        let ids = ids(target, &self.sections(cx));
        self.outline
            .update(cx, |outline, cx| outline.untrash(&ids, cx));
    }

    /// 完全に消してよいか、画面の枠に確かめてもらう。
    fn ask_erase(&mut self, target: &Target, cx: &mut Context<Self>) {
        let sections = self.sections(cx);
        let ids = ids(target, &sections);
        let count = ids.len();
        let all =
            format!("{count}件が、中にあるものごと、すべての端末から消えます。元に戻せません。");
        let (title, text) = match target {
            Target::All => ("ゴミ箱を空にしますか".into(), all),
            Target::Section(key) => {
                let section = sections.iter().find(|section| section.key == *key);
                let name = section.map_or("".into(), |section| section.name.clone());
                (format!("ゴミ箱の「{name}」を空にしますか"), all)
            }
            Target::Item(id) => {
                let mut items = sections.iter().flat_map(|section| &section.items);
                let Some(item) = items.find(|item| item.id == *id) else {
                    return;
                };
                let inside = match item.kind {
                    Kind::Holder => "中にあるものも、",
                    _ => "",
                };
                (
                    format!("「{}」を完全に削除しますか", item.name),
                    format!("{inside}すべての端末から消えます。元に戻せません。"),
                )
            }
        };
        if !ids.is_empty() {
            cx.emit(AskErase {
                ids,
                title: title.into(),
                text: text.into(),
            });
        }
    }

    fn menu(&self, cx: &mut Context<Self>) -> Option<PopupMenu> {
        let (target, at) = self.menu.clone()?;
        let trash = cx.entity();
        let (restore, erase) = (trash.clone(), trash.clone());
        let (back, away) = labels(&target);
        let other = target.clone();
        Some(
            PopupMenu::new("trash-menu", at)
                .item(
                    PopupMenuItem::new(back)
                        .icon(Icon::new(IconName::Undo2))
                        .on_select(move |_, cx| {
                            restore.update(cx, |trash, cx| trash.restore(&target, cx))
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new(away)
                        .icon(Icon::new(IconName::Trash2))
                        .on_select(move |_, cx| {
                            erase.update(cx, |trash, cx| trash.ask_erase(&other, cx))
                        }),
                )
                .on_close(move |_, cx| trash.update(cx, |trash, cx| trash.close_menu(cx))),
        )
    }

    fn open_menu(&mut self, target: Target, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = Some((target, at));
        cx.notify();
    }

    /// 一覧の行。章とフォルダは開け閉めし、ほかは読む面に出す。
    fn row(
        &self,
        item: &Thrown,
        guide: Option<usize>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = item.id;
        let holds = item.kind == Kind::Holder;
        let lit = self.shown == Some(id);
        let open = !self.folded.contains(&id);
        let listed = self.menu.as_ref();
        let listed = listed.is_some_and(|(target, _)| *target == Target::Item(id));
        let icon = (!holds).then(|| item.icon.clone());
        let button = IconButton::new(
            ("thrown-menu", id),
            Icon::new(IconName::Ellipsis),
            "メニュー",
        )
        .on_click(cx.listener(move |trash, event: &ClickEvent, _, cx| {
            trash.open_menu(Target::Item(id), event.position(), cx)
        }));
        // 中のものは、章やフォルダと一緒に消えるので、日数はいちばん上にだけ出す。
        let days = (item.depth == 0).then(|| {
            div()
                .flex_none()
                .text_size(px(11.))
                .text_color(cx.theme().text_muted)
                .child(left(item.at, cx))
        });
        let row = base_row(("thrown", id), icon, open, lit, (item.depth, guide), cx)
            .child(row_name(item.name.clone()))
            .children(days)
            .on_click(cx.listener(move |trash, _, _, cx| {
                if !holds {
                    return trash.see(id, cx);
                }
                if !trash.folded.remove(&id) {
                    trash.folded.insert(id);
                }
                cx.notify();
            }))
            .on_menu(cx.listener(move |trash, event: &MouseDownEvent, _, cx| {
                trash.open_menu(Target::Item(id), event.position, cx)
            }))
            // 指では重ねて出すことができないので、選んでいる行と狭い窓では、いつも出す。
            .trailing(menu_button(button, compact || lit || listed));
        div().flex_none().group(ROW).child(row)
    }

    /// 1つの区分の、見出しと行。
    fn section(&self, section: &Section, compact: bool, cx: &mut Context<Self>) -> Div {
        // 畳んだものの中を除く。
        let mut closed = None;
        let shown = section.items.iter().filter(|item| {
            closed = closed.filter(|closed| item.depth > *closed);
            let shown = closed.is_none();
            if shown && self.folded.contains(&item.id) {
                closed = Some(item.depth);
            }
            shown
        });
        let shown: Vec<&Thrown> = shown.collect();
        let rows = shown.iter().map(|item| {
            let open = item.kind == Kind::Holder && !self.folded.contains(&item.id);
            (item.depth, open)
        });
        let lit = shown.iter().position(|item| self.shown == Some(item.id));
        let guides = Guides::new(&rows.collect::<Vec<_>>(), lit);
        let rows = shown.iter().enumerate();
        let rows: Vec<_> = rows
            .map(|(at, item)| self.row(item, guides.of(at), compact, cx))
            .collect();
        let target = Target::Section(section.key.clone());
        let button = IconButton::new(
            SharedString::from(format!("{}/menu", section.key)),
            Icon::new(IconName::Ellipsis),
            "メニュー",
        )
        .on_click(cx.listener(move |trash, event: &ClickEvent, _, cx| {
            trash.open_menu(target.clone(), event.position(), cx)
        }));
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(divider(cx))
            .child(PanelHeading::new(section.name.clone()).trailing(button))
            .children(rows)
    }

    /// 話や資料、付箋の文を、読むだけの欄に入れる。文が変わっていなければ、前の欄を使う。
    fn read(&mut self, item: &Thrown, window: &mut Window, cx: &mut Context<Self>) {
        let document = self.outline.read(cx).document().read(cx);
        let (replica, doc) = (document.replica(), document.doc());
        let revision = replica.text_revision(item.id);
        let same = |(id, at, _): &(Id, u64, _)| (*id, *at) == (item.id, revision);
        if self.reading.as_ref().is_some_and(same) {
            return;
        }
        let text = replica.text(item.id);
        let inside = match item.kind {
            Kind::Material => Inside::Material(cx.new(|cx| {
                let mut editor = paper::editor(doc, window, cx).placeholder("");
                editor.set_blocks(page::read(&text), cx);
                editor.set_read_only(true, cx);
                editor
            })),
            kind => Inside::Text(cx.new(|cx| {
                let input = TextInput::new(window, cx).multiline(true);
                let input = input.ruby(kind == Kind::Episode);
                let mut input = input.default_value(text);
                input.set_read_only(true, cx);
                input
            })),
        };
        self.reading = Some((item.id, revision, inside));
    }

    fn body(&self, item: &Thrown, compact: bool, cx: &App) -> Option<AnyElement> {
        let (.., inside) = self.reading.as_ref()?;
        let display = Display::get(cx);
        let side = px(if compact { 20. } else { 32. });
        Some(match inside {
            Inside::Text(text) => {
                let face = match item.kind {
                    Kind::Episode => display.face(),
                    _ => Face::Gothic,
                };
                self.scrolling()
                    .items_center()
                    .child(
                        div()
                            .flex_none()
                            .w_full()
                            .max_w(display.text_size() * display.measure + px(1.) + side * 2.)
                            .px(side)
                            .pt(px(24.))
                            .pb(px(80.))
                            .font(rare::full_font(face, cx))
                            .text_size(display.text_size())
                            .line_height(display.line_height())
                            .child(text.clone()),
                    )
                    .into_any_element()
            }
            Inside::Material(page) => div()
                .flex_1()
                .min_h_0()
                .font(rare::full_font(Face::Gothic, cx))
                .child(page.clone())
                .into_any_element(),
        })
    }

    fn scrolling(&self) -> Stateful<Div> {
        div()
            .id("trash-text")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.text)
            .flex()
            .flex_col()
    }

    /// 執筆面の代わりに出す、選んだものを読む面。選んでいなければ `None`。
    pub fn page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self.shown?;
        let sections = self.sections(cx);
        let mut items = sections.iter().flat_map(|section| &section.items);
        let item = items.find(|item| item.id == id)?;
        let compact = is_compact(window);
        let theme = cx.theme().clone();
        let days = match left(item.at, cx) {
            soon if soon == "まもなく" => soon,
            days => format!("あと{days}で"),
        };
        let text = match &item.from {
            Some(from) => format!("ゴミ箱・「{from}」にあった・{days}自動削除"),
            None => format!("ゴミ箱・{days}自動削除"),
        };
        self.read(item, window, cx);
        let body = self.body(item, compact, cx);
        let button = |id, label, variant| {
            Button::new(id)
                .label(label)
                .size(ButtonSize::Sm)
                .variant(variant)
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
                            .child(item.name.clone()),
                    )
                    .child(note(text, cx)),
            )
            .child(
                actions()
                    .child(
                        button("close-trash", "閉じる", ButtonVariant::Outline)
                            .on_click(cx.listener(|trash, _, _, cx| trash.close(cx))),
                    )
                    .child(
                        button("erase-shown", "完全に削除", ButtonVariant::Outline).on_click(
                            cx.listener(move |trash, _, _, cx| {
                                trash.ask_erase(&Target::Item(id), cx)
                            }),
                        ),
                    )
                    .child(
                        button("restore-shown", "元に戻す", ButtonVariant::Primary).on_click(
                            cx.listener(move |trash, _, _, cx| {
                                trash.restore(&Target::Item(id), cx)
                            }),
                        ),
                    ),
            );
        let page = page_frame(compact, &theme)
            .flex()
            .flex_col()
            .child(head)
            .children(body)
            .child(stop_at_ends(&self.text));
        Some(page.into_any_element())
    }
}

/// 元に戻すか消すもの。
fn ids(target: &Target, sections: &[Section]) -> Vec<Id> {
    let tops = |section: &Section| section.tops().map(|item| item.id).collect::<Vec<_>>();
    match target {
        Target::All => sections.iter().flat_map(tops).collect(),
        Target::Section(key) => {
            let sections = sections.iter().filter(|section| section.key == *key);
            sections.flat_map(tops).collect()
        }
        Target::Item(id) => vec![*id],
    }
}

/// 元に戻すことと、完全に消すことの呼び方。
fn labels(target: &Target) -> (&'static str, &'static str) {
    match target {
        Target::All => ("すべて元に戻す", "ゴミ箱を空にする"),
        Target::Section(_) => ("すべて元に戻す", "すべて完全に削除"),
        Target::Item(_) => ("元に戻す", "完全に削除"),
    }
}

impl Render for Trash {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.sections(cx);
        let empty = sections.is_empty();
        let compact = is_compact(window);
        let button = |id: &'static str, icon: IconName, target: Target, cx: &mut Context<Self>| {
            let (back, away) = labels(&target);
            let label = if id == "restore-all" { back } else { away };
            IconButton::new(id, Icon::new(icon), label).on_click(cx.listener(
                move |trash, _, _, cx| match id {
                    "restore-all" => trash.restore(&target, cx),
                    _ => trash.ask_erase(&target, cx),
                },
            ))
        };
        let heading = (!empty).then(|| {
            PanelHeading::new("30日たつと自動で削除")
                .trailing(button("restore-all", IconName::Undo2, Target::All, cx))
                .trailing(button("erase-all", IconName::Trash2, Target::All, cx))
        });
        let rows: Vec<_> = sections
            .iter()
            .map(|section| self.section(section, compact, cx))
            .collect();
        div()
            .size_full()
            .px(px(8.))
            .pt(px(6.))
            .pb(px(8.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .text_size(px(13.))
            .children(heading)
            .child(
                div()
                    .id("trash-rows")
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
                            "空です。この作品から消したものが入ります。30日たつと、自動で削除されます。",
                        ))
                    }),
            )
            .child(stop_at_ends(&self.scroll))
            .children(self.menu(cx))
    }
}
