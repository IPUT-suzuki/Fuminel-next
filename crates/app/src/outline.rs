//! 目次：章と話の一覧と、名前の検索。話の本文もここに持つ。
//!
//! 中身はまだ保存しない。原稿の保存を作るときに、原稿の側へ移す。

use egpui::{
    ActiveTheme, Icon, IconButton, IconName, ListRow, SearchField, TextInput, TextInputEvent,
};
use gpui::{
    AnyElement, Context, Entity, EventEmitter, FontWeight, HitboxBehavior, LongPressEvent,
    MouseDownEvent, Pixels, Point, SharedString, Subscription, TouchPhase, Window, canvas, div,
    prelude::*, px,
};

use crate::assets::PENCIL;

/// 章と話で重ならない番号。
pub(crate) type Id = usize;

struct Chapter {
    id: Id,
    title: String,
    folded: bool,
    episodes: Vec<Episode>,
}

struct Episode {
    id: Id,
    title: String,
    text: SharedString,
}

/// 名前を付けていなければ、並び順の番号で呼ぶ。
fn chapter_name(index: usize, chapter: &Chapter) -> SharedString {
    name(&chapter.title, index, "章")
}

/// 話の番号は、章をまたいで続ける。
fn episode_name(index: usize, episode: &Episode) -> SharedString {
    name(&episode.title, index, "話")
}

fn name(title: &str, index: usize, unit: &str) -> SharedString {
    if title.is_empty() {
        format!("第{}{unit}", index + 1).into()
    } else {
        title.to_owned().into()
    }
}

/// 検索で、大文字と小文字、英数字と記号の全角と半角を区別しない。
fn fold(text: &str) -> String {
    text.trim()
        .chars()
        .map(|c| match c {
            '\u{3000}' => ' ',
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
            _ => c,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

struct Rename {
    id: Id,
    input: Entity<TextInput>,
    _events: Subscription,
}

/// 利用者が一覧で話を選んだ。
pub(crate) struct Selected(pub Id);

/// 利用者が一覧の話をつかんだ。動かして置くのは、執筆面の側で行う。
pub(crate) struct Grabbed {
    pub id: Id,
    pub position: Point<Pixels>,
    /// 長押しでつかんだので、動かす前から引いているとみなす。
    pub moved: bool,
}

pub(crate) struct Outline {
    chapters: Vec<Chapter>,
    /// 執筆面にタブが無いときは `None`。
    selected: Option<Id>,
    next: Id,
    search: Entity<TextInput>,
    rename: Option<Rename>,
    _search: Subscription,
}

impl EventEmitter<Selected> for Outline {}
impl EventEmitter<Grabbed> for Outline {}

impl Outline {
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
            chapters: vec![Chapter {
                id: 0,
                title: String::new(),
                folded: false,
                episodes: vec![Episode {
                    id: 1,
                    title: String::new(),
                    text: SharedString::default(),
                }],
            }],
            selected: Some(1),
            next: 2,
            search,
            rename: None,
            _search: events,
        }
    }

    /// 一覧で選んでいる話。いま書いている面に開いている話と同じ。
    pub fn selected(&self) -> Option<Id> {
        self.selected
    }

    /// 書く面が替わったので、選んでいる話を合わせる。
    pub fn show(&mut self, id: Option<Id>, cx: &mut Context<Self>) {
        self.selected = id;
        cx.notify();
    }

    pub fn name(&self, id: Id) -> SharedString {
        self.chapters
            .iter()
            .flat_map(|chapter| &chapter.episodes)
            .enumerate()
            .find(|(_, episode)| episode.id == id)
            .map(|(index, episode)| episode_name(index, episode))
            .unwrap_or_default()
    }

    pub fn text(&self, id: Id) -> SharedString {
        self.chapters
            .iter()
            .flat_map(|chapter| &chapter.episodes)
            .find(|episode| episode.id == id)
            .map(|episode| episode.text.clone())
            .unwrap_or_default()
    }

    pub fn write(&mut self, id: Id, text: SharedString, cx: &mut Context<Self>) {
        let episode = self
            .chapters
            .iter_mut()
            .flat_map(|chapter| &mut chapter.episodes)
            .find(|episode| episode.id == id);
        if let Some(episode) = episode {
            episode.text = text;
            cx.notify();
        }
    }

    fn new_id(&mut self) -> Id {
        self.next += 1;
        self.next - 1
    }

    /// 足したものが検索で隠れないようにする。
    fn clear_search(&self, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| search.clear(cx));
    }

    fn add_chapter(&mut self, cx: &mut Context<Self>) {
        let id = self.new_id();
        self.chapters.push(Chapter {
            id,
            title: String::new(),
            folded: false,
            episodes: Vec::new(),
        });
        self.clear_search(cx);
        cx.notify();
    }

    fn add_episode(&mut self, chapter: Id, cx: &mut Context<Self>) {
        let id = self.new_id();
        if let Some(chapter) = self.chapters.iter_mut().find(|c| c.id == chapter) {
            chapter.folded = false;
            chapter.episodes.push(Episode {
                id,
                title: String::new(),
                text: SharedString::default(),
            });
            self.clear_search(cx);
            self.select(id, cx);
        }
    }

    fn select(&mut self, id: Id, cx: &mut Context<Self>) {
        self.selected = Some(id);
        cx.emit(Selected(id));
        cx.notify();
    }

    fn toggle_folded(&mut self, id: Id, cx: &mut Context<Self>) {
        if let Some(chapter) = self.chapters.iter_mut().find(|c| c.id == id) {
            chapter.folded = !chapter.folded;
            cx.notify();
        }
    }

    fn title_mut(&mut self, id: Id) -> Option<&mut String> {
        self.chapters.iter_mut().find_map(|chapter| {
            if chapter.id == id {
                return Some(&mut chapter.title);
            }
            chapter
                .episodes
                .iter_mut()
                .find(|episode| episode.id == id)
                .map(|episode| &mut episode.title)
        })
    }

    fn start_rename(
        &mut self,
        id: Id,
        shown: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(title) = self.title_mut(id).cloned() else {
            return;
        };
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .default_value(title)
                .placeholder(shown)
                .text_size(px(13.))
        });
        let events =
            cx.subscribe_in(
                &input,
                window,
                move |outline, input, event, window, cx| match event {
                    TextInputEvent::Enter | TextInputEvent::Blur => {
                        // 入れ終えて欄が消えるときにも Blur が届く。
                        if outline.rename.as_ref().is_none_or(|rename| rename.id != id) {
                            return;
                        }
                        let title = input.read(cx).value().trim().to_owned();
                        if let Some(old) = outline.title_mut(id) {
                            *old = title;
                        }
                        outline.end_rename(matches!(event, TextInputEvent::Enter), window, cx);
                    }
                    TextInputEvent::Escape => outline.end_rename(true, window, cx),
                    _ => {}
                },
            );
        input.update(cx, |input, cx| {
            input.select_all(cx);
            input.focus(window, cx);
        });
        self.rename = Some(Rename {
            id,
            input,
            _events: events,
        });
        cx.notify();
    }

    fn end_rename(&mut self, leave: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.rename = None;
        if leave {
            egpui::focus::leave(window, cx);
        }
        cx.notify();
    }

    /// 名前の欄。直している間は入力欄にする。
    fn label(&self, id: Id, name: SharedString, cx: &Context<Self>) -> AnyElement {
        match &self.rename {
            Some(rename) if rename.id == id => div()
                .flex_1()
                .min_w_0()
                .px(px(4.))
                .rounded(px(4.))
                .border_1()
                .border_color(cx.theme().indicator_active)
                .bg(cx.theme().bg)
                .child(rename.input.clone())
                .into_any_element(),
            _ => div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(name)
                .into_any_element(),
        }
    }

    fn rename_button(&self, id: Id, name: SharedString, cx: &mut Context<Self>) -> IconButton {
        IconButton::new(("rename", id), Icon::path(PENCIL), "名前を変える").on_click(cx.listener(
            move |outline, _, window, cx| outline.start_rename(id, name.clone(), window, cx),
        ))
    }

    fn chapter_row(
        &self,
        chapter: &Chapter,
        name: SharedString,
        folded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let id = chapter.id;
        let renaming = self.rename.as_ref().is_some_and(|rename| rename.id == id);
        let arrow = if folded {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        };
        ListRow::new(("chapter", id))
            .pl(px(6.))
            .gap(px(4.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_primary)
            .child(Icon::new(arrow).size(px(14.)).color(theme.text_muted))
            .child(self.label(id, name.clone(), cx))
            .when(!renaming, |row| {
                row.on_click(cx.listener(move |outline, _, _, cx| outline.toggle_folded(id, cx)))
                    .trailing(self.rename_button(id, name, cx))
                    .trailing(
                        IconButton::new(("add-episode", id), Icon::new(IconName::Plus), "話を足す")
                            .on_click(
                                cx.listener(move |outline, _, _, cx| outline.add_episode(id, cx)),
                            ),
                    )
            })
            .into_any_element()
    }

    fn episode_row(
        &self,
        episode: &Episode,
        name: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().text_muted;
        let id = episode.id;
        let selected = self.selected == Some(id);
        let renaming = self.rename.as_ref().is_some_and(|rename| rename.id == id);
        ListRow::new(("episode", id))
            .selected(selected)
            .pl(px(24.))
            .when(!renaming, |row| {
                row.on_click(cx.listener(move |outline, _, _, cx| outline.select(id, cx)))
                    .on_press(cx.listener(move |_, event: &MouseDownEvent, _, cx| {
                        cx.emit(Grabbed {
                            id,
                            position: event.position,
                            moved: false,
                        });
                    }))
                    .child(grab_by_touch(id, cx.entity()))
            })
            .child(Icon::new(IconName::FileText).size(px(14.)).color(muted))
            .child(self.label(id, name.clone(), cx))
            // 指では重ねて出すことができないので、選んでいる話にいつも出す。
            .when(selected && !renaming, |row| {
                row.trailing(self.rename_button(id, name, cx))
            })
            .into_any_element()
    }

    /// 検索に当たる行だけを並べる。章の名前が当たれば、その章の話をすべて出す。
    fn rows(&self, query: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let hit = |name: &str| fold(name).contains(query);
        let mut rows = Vec::new();
        let mut number = 0;
        for (index, chapter) in self.chapters.iter().enumerate() {
            let name = chapter_name(index, chapter);
            let whole = hit(&name);
            let episodes: Vec<_> = chapter
                .episodes
                .iter()
                .enumerate()
                .map(|(i, episode)| (episode, episode_name(number + i, episode)))
                .filter(|(_, name)| whole || hit(name))
                .collect();
            number += chapter.episodes.len();
            if !whole && episodes.is_empty() {
                continue;
            }
            // 検索している間は、畳んだ章の中も見せる。
            let folded = chapter.folded && query.is_empty();
            rows.push(self.chapter_row(chapter, name, folded, cx));
            if !folded {
                for (episode, name) in episodes {
                    rows.push(self.episode_row(episode, name, cx));
                }
            }
        }
        rows
    }
}

/// 指では、長押ししてから話をつかむ。すぐ動かすと、一覧を送る。
fn grab_by_touch(id: Id, outline: Entity<Outline>) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
                if phase.bubble() && event.phase == TouchPhase::Started && hitbox.is_hovered(window)
                {
                    window.prevent_default();
                    outline.update(cx, |_, cx| {
                        cx.emit(Grabbed {
                            id,
                            position: event.position,
                            moved: true,
                        });
                    });
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

impl Render for Outline {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let typed = self.search.read(cx).value().to_owned();
        let rows = self.rows(&fold(&typed), cx);
        let empty = rows.is_empty();
        let outline = cx.entity();
        let note = |text: SharedString| {
            div()
                .flex_none()
                .px(px(8.))
                .text_size(px(12.))
                .text_color(theme.text_secondary)
                .child(text)
        };
        div()
            .size_full()
            .px(px(8.))
            .pt(px(6.))
            .pb(px(8.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_size(px(13.))
            .child(SearchField::new(&self.search).clear_label("検索をやめる"))
            .child(
                div()
                    .flex_none()
                    .pl(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_secondary)
                    .child("目次")
                    .child(
                        IconButton::new("add-chapter", Icon::new(IconName::Plus), "章を足す")
                            .on_click(move |_, _, cx| {
                                outline.update(cx, |outline, cx| outline.add_chapter(cx))
                            }),
                    ),
            )
            .child(
                div()
                    .id("outline-rows")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    // 焦点の枠は行の外側に出るので、端で切れないように広げる。
                    .mx(px(-4.))
                    .mt(px(-4.))
                    .p(px(4.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(rows)
                    .when(empty, |list| {
                        list.child(note(
                            format!("「{}」に当たる章と話はありません。", typed.trim()).into(),
                        ))
                    }),
            )
            .child(note(
                "まだ保存されません。再読み込みすると消えます。".into(),
            ))
    }
}
