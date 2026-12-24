//! 資料：題と本文だけの、自由に書けるものの一覧。カテゴリでまとめられる。中身は作品の文書に持ち、執筆面のタブに開く。

use std::collections::HashSet;

use egpui::{
    ActiveTheme, Icon, IconButton, IconName, InlineField, ListRow, PanelNote, PopupMenu,
    PopupMenuItem, SearchField, TextInput, TextInputEvent,
};
use fuminel_core::Id;
use fuminel_plugin::fold;
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FontWeight, MouseDownEvent, Pixels, Point,
    ScrollHandle, SharedString, Subscription, Window, div, prelude::*, px,
};

use crate::{
    assets::{NOTEBOOK, PENCIL},
    frame::is_compact,
    outline::{Grabbed, Outline, Sent, grab_by_touch, row_name},
    rename::Rename,
    scroll::stop_at_ends,
};

/// 行か、その下に出す欄の相手。
#[derive(Clone, PartialEq)]
enum Target {
    Material(Id),
    /// 資料を入れる、新しいカテゴリ。
    NewCategory(Id),
    Category(SharedString),
}

pub(crate) struct Materials {
    outline: Entity<Outline>,
    /// 畳んでいるカテゴリ。
    folded: HashSet<SharedString>,
    search: Entity<TextInput>,
    rename: Option<Rename<Target>>,
    /// 開いているメニュー。開く場所は、窓の左上から測る。
    menu: Option<(Target, Point<Pixels>)>,
    scroll: ScrollHandle,
    /// 次に描くとき、足した資料の行が見える所まで送る。
    reveal: Option<Id>,
    _events: [Subscription; 2],
}

impl Materials {
    pub fn new(outline: Entity<Outline>, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
        let changed = cx.observe(&outline, |materials, outline, cx| {
            // ほかの画面で捨てられたら、メニューを閉じる。
            let outline = outline.read(cx);
            materials.menu.take_if(|(target, _)| match target {
                Target::Material(id) | Target::NewCategory(id) => !outline.has(*id),
                Target::Category(name) => {
                    let mut listed = outline.contents().listed_materials();
                    !listed.any(|material| material.category == *name)
                }
            });
            cx.notify();
        });
        Self {
            outline,
            folded: HashSet::new(),
            search,
            rename: None,
            menu: None,
            scroll: ScrollHandle::new(),
            reveal: None,
            _events: [events, changed],
        }
    }

    /// 使っているカテゴリ。中の資料を足した順に並べる。
    fn categories(&self, cx: &App) -> Vec<SharedString> {
        let mut names: Vec<SharedString> = Vec::new();
        for material in self.outline.read(cx).contents().listed_materials() {
            if !material.category.is_empty() && !names.contains(&material.category) {
                names.push(material.category.clone());
            }
        }
        names
    }

    /// 資料を足して開き、名前を付けられるようにする。名前を決めると、本文を書き始められる。
    fn add(&mut self, category: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| search.clear(cx));
        self.folded.remove(&category);
        let id = self.outline.update(cx, |outline, cx| {
            let id = outline.add_material(category, cx);
            outline.select(id, true, cx);
            id
        });
        self.reveal = Some(id);
        // 狭い窓では、開いた資料が一覧を隠す。
        if !is_compact(window) {
            cx.on_next_frame(window, move |materials, window, cx| {
                materials.start_rename(Target::Material(id), window, cx)
            });
        }
        cx.notify();
    }

    fn start_rename(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let outline = self.outline.read(cx);
        let (title, shown) = match &target {
            Target::Material(id) => {
                let Some(entry) = outline.contents().entry(*id) else {
                    return;
                };
                (entry.title.to_string(), outline.name(*id))
            }
            Target::NewCategory(_) => (String::new(), "カテゴリの名前".into()),
            Target::Category(name) => (name.to_string(), "カテゴリなし".into()),
        };
        self.rename = Some(Rename::start(
            target,
            title,
            shown,
            Self::end_rename,
            window,
            cx,
        ));
        cx.notify();
    }

    /// 欄を閉じる。`keep` なら書いた名前にし、`back` なら焦点を元の所へ戻す。
    fn end_rename(&mut self, keep: bool, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        // 閉じて欄が消えるときにも Blur が届く。
        let Some(rename) = self.rename.take() else {
            return;
        };
        let title = rename.title(cx);
        if keep {
            self.outline
                .update(cx, |outline, cx| match rename.target.clone() {
                    Target::Material(id) => outline.set_title(id, title, cx),
                    Target::NewCategory(_) if title.is_empty() => {}
                    Target::NewCategory(id) => outline.set_category(id, title.into(), cx),
                    Target::Category(name) => {
                        // ゴミ箱にあるものも変え、戻したときに同じカテゴリに入るようにする。
                        let materials = outline.contents().materials.iter();
                        let inside = materials.filter(|m| m.category == name);
                        let inside: Vec<Id> = inside.map(|m| m.entry.id).collect();
                        let title = SharedString::from(title);
                        for id in inside {
                            outline.set_category(id, title.clone(), cx);
                        }
                    }
                });
        }
        if back {
            rename.give_back(window, cx);
        }
        cx.notify();
    }

    /// 名前を付けている行なら、その下に欄を出す。
    fn with_field(&self, target: &Target, row: ListRow) -> AnyElement {
        let here = |rename: &&Rename<Target>| match (&rename.target, target) {
            (Target::NewCategory(id), Target::Material(row)) => id == row,
            (renamed, row) => renamed == row,
        };
        match self.rename.as_ref().filter(here) {
            Some(rename) => div()
                .relative()
                .flex_none()
                .child(row)
                .child(InlineField::new(&rename.input).floating())
                .into_any_element(),
            None => row.into_any_element(),
        }
    }

    fn open_menu(&mut self, target: Target, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = Some((target, at));
        cx.notify();
    }

    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        cx.notify();
    }

    fn menu(&self, compact: bool, cx: &mut Context<Self>) -> Option<PopupMenu> {
        let (target, at) = self.menu.clone()?;
        let materials = cx.entity();
        let rename = |label: &str, target: Target| {
            let materials = materials.clone();
            PopupMenuItem::new(label.to_owned()).on_select(move |window, cx| {
                let target = target.clone();
                materials.update(cx, |materials, cx| {
                    materials.start_rename(target, window, cx)
                })
            })
        };
        let menu = PopupMenu::new("materials-menu", at);
        let menu = match &target {
            Target::Material(id) | Target::NewCategory(id) => {
                let id = *id;
                let menu = if compact {
                    // 狭い窓には、面を1つしか出せない。
                    menu
                } else {
                    let send = |label: &str, icon: IconName, left: bool| {
                        let outline = self.outline.clone();
                        PopupMenuItem::new(label.to_owned())
                            .icon(Icon::new(icon))
                            .on_select(move |_, cx| {
                                outline.update(cx, |_, cx| cx.emit(Sent { id, left }))
                            })
                    };
                    menu.item(
                        PopupMenuItem::new("分割して移動")
                            .icon(Icon::new(IconName::Columns2))
                            .submenu([
                                send("左", IconName::ArrowLeft, true),
                                send("右", IconName::ArrowRight, false),
                            ]),
                    )
                    .separator()
                };
                let contents = self.outline.read(cx).contents();
                let mut listed = contents.listed_materials();
                let now = listed.find(|m| m.entry.id == id)?.category.clone();
                let put = |label: SharedString, category: SharedString| {
                    let outline = self.outline.clone();
                    PopupMenuItem::new(label)
                        .checked(category == now)
                        .on_select(move |_, cx| {
                            let category = category.clone();
                            outline.update(cx, |outline, cx| outline.set_category(id, category, cx))
                        })
                };
                let categories = self.categories(cx).into_iter();
                let mut choices = vec![put("なし".into(), "".into())];
                choices.extend(categories.map(|name| put(name.clone(), name)));
                choices.push(
                    rename("新しいカテゴリ", Target::NewCategory(id))
                        .icon(Icon::new(IconName::Plus)),
                );
                let trash = self.outline.clone();
                menu.item(rename("名前を変更", target).icon(Icon::path(PENCIL)))
                    .item(
                        PopupMenuItem::new("カテゴリ")
                            .icon(Icon::new(IconName::Folder))
                            .submenu(choices),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new("削除")
                            .icon(Icon::new(IconName::Trash2))
                            .on_select(move |_, cx| {
                                trash.update(cx, |outline, cx| outline.trash(id, cx))
                            }),
                    )
            }
            Target::Category(name) => {
                let (add, name) = (materials.clone(), name.clone());
                menu.item(
                    PopupMenuItem::new("資料を追加")
                        .icon(Icon::new(IconName::Plus))
                        .on_select(move |window, cx| {
                            let name = name.clone();
                            add.update(cx, |materials, cx| materials.add(name, window, cx))
                        }),
                )
                .item(rename("名前を変更", target).icon(Icon::path(PENCIL)))
            }
        };
        Some(
            menu.on_close(move |_, cx| {
                materials.update(cx, |materials, cx| materials.close_menu(cx))
            }),
        )
    }

    fn menu_button(
        &self,
        id: impl Into<gpui::ElementId>,
        target: Target,
        cx: &mut Context<Self>,
    ) -> IconButton {
        IconButton::new(id, Icon::new(IconName::Ellipsis), "メニュー").on_click(cx.listener(
            move |materials, event: &ClickEvent, _, cx| {
                materials.open_menu(target.clone(), event.position(), cx)
            },
        ))
    }

    fn category_row(&self, name: SharedString, folded: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let arrow = if folded {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        };
        let target = Target::Category(name.clone());
        let key = |kind: &str| SharedString::from(format!("{kind}-{name}"));
        let row = ListRow::new(key("category"))
            .pl(px(6.))
            .gap(px(4.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_primary)
            .child(Icon::new(arrow).size(px(14.)).color(theme.text_muted))
            .child(row_name(name.clone()))
            .on_click(cx.listener({
                let name = name.clone();
                move |materials, event: &ClickEvent, window, cx| {
                    // ダブルクリックでは、1回目で変えた開け閉めを元に戻す。
                    if !materials.folded.remove(&name) {
                        materials.folded.insert(name.clone());
                    }
                    if event.click_count() == 2 {
                        materials.start_rename(Target::Category(name.clone()), window, cx);
                    }
                    cx.notify();
                }
            }))
            .on_menu(cx.listener({
                let target = target.clone();
                move |materials, event: &MouseDownEvent, _, cx| {
                    materials.open_menu(target.clone(), event.position, cx)
                }
            }))
            .trailing(self.menu_button(key("category-menu"), target.clone(), cx));
        self.with_field(&target, row)
    }

    /// `indent` は、カテゴリの中に並べるときの字下げ。
    fn material_row(
        &self,
        id: Id,
        name: SharedString,
        indent: bool,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().text_muted;
        let target = Target::Material(id);
        let selected = self.outline.read(cx).selected() == Some(id);
        let row = ListRow::new(("material", id))
            .selected(selected)
            .pl(px(if indent { 24. } else { 6. }))
            .on_click(
                cx.listener(move |materials, event: &ClickEvent, window, cx| {
                    if event.click_count() == 2 {
                        materials.start_rename(Target::Material(id), window, cx);
                    } else {
                        materials
                            .outline
                            .update(cx, |outline, cx| outline.select(id, false, cx));
                    }
                }),
            )
            .on_press(
                cx.listener(move |materials, event: &MouseDownEvent, _, cx| {
                    materials.outline.update(cx, |_, cx| {
                        cx.emit(Grabbed {
                            id,
                            position: event.position,
                            moved: false,
                        })
                    });
                }),
            )
            .on_menu(
                cx.listener(move |materials, event: &MouseDownEvent, _, cx| {
                    materials.open_menu(Target::Material(id), event.position, cx)
                }),
            )
            .child(grab_by_touch(id, self.outline.clone()))
            .child(Icon::path(NOTEBOOK).size(px(14.)).color(muted))
            .child(row_name(name));
        // 指では重ねて出すことができないので、選んでいる資料と狭い窓では、いつも出す。
        let button = self.menu_button(("material-menu", id), target.clone(), cx);
        let open = self.menu.as_ref().is_some_and(|(menu, _)| *menu == target);
        let row = if compact || selected || open {
            row.trailing(button)
        } else {
            row.trailing_on_hover(button)
        };
        self.with_field(&target, row)
    }

    /// 検索に当たる行だけを並べる。カテゴリの名前が当たれば、その中の資料をすべて出す。
    ///
    /// `reveal` の行が出ていれば、その番号も返す。
    fn rows(
        &self,
        query: &str,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Option<usize>) {
        let mut rows = Vec::new();
        let mut new = None;
        // カテゴリに入れていないものを、先に出す。
        let categories = std::iter::once(SharedString::default()).chain(self.categories(cx));
        for category in categories {
            let whole = fold(&category).contains(query);
            let hits: Vec<_> = self
                .outline
                .read(cx)
                .contents()
                .listed_materials()
                .filter(|m| m.category == category)
                .filter(|m| whole || fold(&m.name()).contains(query))
                .map(|m| (m.entry.id, m.name()))
                .collect();
            if hits.is_empty() {
                continue;
            }
            // 検索している間は、畳んだカテゴリの中も見せる。
            let folded = self.folded.contains(&category) && query.is_empty();
            let indent = !category.is_empty();
            if indent {
                rows.push(self.category_row(category, folded, cx));
            }
            if folded {
                continue;
            }
            for (id, name) in hits {
                if self.reveal == Some(id) {
                    new = Some(rows.len());
                }
                rows.push(self.material_row(id, name, indent, compact, cx));
            }
        }
        (rows, new)
    }
}

impl Render for Materials {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = is_compact(window);
        let typed = self.search.read(cx).value().to_owned();
        let (rows, new) = self.rows(&fold(&typed), compact, cx);
        let empty = rows.is_empty().then(|| match typed.trim() {
            "" => "人物や場所、用語など、何でも自由に書けます。".to_owned(),
            typed => format!("「{typed}」に当たる資料はありません。"),
        });
        self.reveal = None;
        if let Some(new) = new {
            self.scroll.scroll_to_item(new);
        }
        let theme = cx.theme();
        let add = ListRow::new("new-material")
            .text_color(theme.text_primary)
            .child(
                Icon::new(IconName::Plus)
                    .size(px(14.))
                    .color(theme.text_muted),
            )
            .child("新しい資料")
            .on_click(cx.listener(|materials, _, window, cx| {
                materials.add(SharedString::default(), window, cx)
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
            .child(SearchField::new(&self.search).clear_label("検索をやめる"))
            .child(add)
            .child(
                div()
                    .id("material-rows")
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
                    .children(empty.map(PanelNote::new)),
            )
            .child(stop_at_ends(&self.scroll))
            .children(self.menu(compact, cx))
    }
}
