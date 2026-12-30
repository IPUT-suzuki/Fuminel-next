//! 資料：自由に書けるものの一覧。フォルダでまとめられる。中身は作品の文書に持ち、執筆面のタブに開く。

mod starter;

use starter::{STARTERS, Starter};
use std::{cell::RefCell, collections::HashSet, rc::Rc};

use egpui::{
    ActiveTheme, DropHighlight, Icon, IconButton, IconName, InlineField, ListRow, PanelHeading,
    PanelNote, PopupMenu, PopupMenuItem, SearchField, TextInput, TextInputEvent,
};
use fuminel_core::Id;
use fuminel_plugin::fold;
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Entity, FontWeight, MouseDownEvent, Pixels,
    Point, ScrollHandle, SharedString, Subscription, Window, canvas, div, prelude::*, px,
};

use crate::{
    assets::{NOTEBOOK, PENCIL, TEMPLATE},
    contents::Material,
    desk::icon,
    frame::is_compact,
    outline::{Carried, Grabbed, Outline, Sent, grab_by_touch, row_name},
    page,
    rename::Rename,
    scroll::stop_at_ends,
    tree,
};

/// 開いているメニュー。
#[derive(Clone, Copy, PartialEq)]
enum Menu {
    /// 資料かフォルダかテンプレート。
    Item(Id),
    /// 「資料を追加」。何から始めるかを選ぶ。
    New,
    NewTemplate,
}

#[derive(Clone, Copy)]
enum Source {
    Empty,
    Copy(Id),
    Starter(&'static Starter),
}

/// 足すもの。
#[derive(Clone, Copy)]
enum New {
    Material { within: Option<Id>, from: Source },
    Folder { within: Option<Id> },
    Template { from: Source },
}

type Spots = Rc<RefCell<Vec<(Option<Id>, Bounds<Pixels>)>>>;

pub(crate) struct Materials {
    outline: Entity<Outline>,
    /// 畳んでいるフォルダ。
    folded: HashSet<Id>,
    search: Entity<TextInput>,
    rename: Option<Rename<Id>>,
    /// 開いているメニュー。開く場所は、窓の左上から測る。
    menu: Option<(Menu, Point<Pixels>)>,
    scroll: ScrollHandle,
    /// 次に描くとき、足した資料の行が見える所まで送る。
    reveal: Option<Id>,
    /// 引いているものを離すと入る所。
    landing: Option<Option<Id>>,
    /// 描いた行の、離すと入る所と場所。
    spots: Spots,
    _events: [Subscription; 3],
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
            // ほかの画面で消されたら、メニューを閉じる。
            let outline = outline.read(cx);
            let gone = |menu: Menu| matches!(menu, Menu::Item(id) if !outline.shows(id));
            materials.menu.take_if(|(menu, _)| gone(*menu));
            cx.notify();
        });
        let carried = cx.subscribe(&outline, |materials, _, carried: &Carried, cx| {
            materials.carry(carried, cx)
        });
        Self {
            outline,
            folded: HashSet::new(),
            search,
            rename: None,
            menu: None,
            scroll: ScrollHandle::new(),
            reveal: None,
            landing: None,
            spots: Spots::default(),
            _events: [events, changed, carried],
        }
    }

    /// 引いているものを、離すと入る所を示す。離したら、そこへ移す。
    fn carry(&mut self, carried: &Carried, cx: &mut Context<Self>) {
        let at = carried.at.filter(|at| self.scroll.bounds().contains(at));
        let landing = at.map(|at| {
            let spots = self.spots.borrow();
            let spot = spots.iter().find(|(_, bounds)| bounds.contains(&at));
            // 行の無い所は、いちばん上。
            spot.and_then(|(to, _)| *to)
        });
        let outline = self.outline.read(cx);
        let landing = landing.filter(|to| outline.may_move(carried.id, *to));
        if let (true, Some(to)) = (carried.released, landing) {
            self.folded.retain(|id| Some(*id) != to);
            let id = carried.id;
            self.outline
                .update(cx, |outline, cx| outline.move_material(id, to, cx));
        }
        let landing = landing.filter(|_| !carried.released);
        if self.landing != landing {
            self.landing = landing;
            cx.notify();
        }
    }

    /// 資料を足して開くか、フォルダを足し、名前を付けられるようにする。資料は、名前を決めると本文を書き始められる。
    fn add(&mut self, new: New, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| search.clear(cx));
        let (within, folder) = match new {
            New::Material { within, .. } => (within, false),
            New::Folder { within } => (within, true),
            New::Template { .. } => (None, false),
        };
        // 入れる所が、外側のフォルダごと畳まれていることがある。
        let contents = self.outline.read(cx).contents();
        let shut = self.folded.iter().copied();
        let shut = shut.filter(|id| within.is_none_or(|within| !contents.is_under(within, *id)));
        self.folded = shut.collect();
        let id = self.outline.update(cx, |outline, cx| {
            let id = match new {
                New::Folder { .. } => outline.add_material(within, true, cx),
                New::Material { from, .. } => {
                    let id = outline.add_material(within, false, cx);
                    let template = match from {
                        Source::Empty => None,
                        Source::Copy(source) => Some(outline.template_text(source, cx)),
                        Source::Starter(starter) => Some(starter.text()),
                    };
                    if let Some(text) = template {
                        outline.fill_new_page(id, &page::from_template(&text), cx);
                    }
                    id
                }
                New::Template { from } => match from {
                    Source::Empty => outline.add_template(None, cx),
                    Source::Copy(source) => outline.add_template(Some(source), cx),
                    Source::Starter(starter) => {
                        let id = outline.add_template(None, cx);
                        outline.fill_new_page(id, &starter.text(), cx);
                        id
                    }
                },
            };
            if !folder {
                outline.select(id, true, cx);
            }
            id
        });
        self.reveal = Some(id);
        // 狭い窓では、開いた資料が一覧を隠す。
        if folder || !is_compact(window) {
            cx.on_next_frame(window, move |materials, window, cx| {
                materials.start_rename(id, window, cx)
            });
        }
        cx.notify();
    }

    fn start_rename(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let outline = self.outline.read(cx);
        let Some(entry) = outline.contents().entry(id) else {
            return;
        };
        let (title, shown) = (entry.title.to_string(), outline.name(id));
        self.rename = Some(Rename::start(
            id,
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
            self.outline.update(cx, |outline, cx| {
                outline.set_title(rename.target, title, cx)
            });
        }
        if back {
            rename.give_back(window, cx);
        }
        cx.notify();
    }

    /// 名前を付けている行なら、その下に欄を出す。
    fn with_field(&self, id: Id, row: ListRow) -> AnyElement {
        let rename = self.rename.as_ref().filter(|rename| rename.target == id);
        let landing = self.landing == Some(Some(id));
        div()
            .relative()
            .flex_none()
            .child(row)
            .children(landing.then(|| DropHighlight::new().absolute().inset_0()))
            .children(rename.map(|rename| InlineField::new(&rename.input).floating()))
            .into_any_element()
    }

    fn open_menu(&mut self, menu: Menu, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = Some((menu, at));
        cx.notify();
    }

    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        cx.notify();
    }

    fn menu(&self, compact: bool, cx: &mut Context<Self>) -> Option<PopupMenu> {
        let (menu, at) = self.menu?;
        let materials = cx.entity();
        let contents = self.outline.read(cx).contents();
        let add = |label: SharedString, icon: Icon, new: New| {
            let materials = materials.clone();
            PopupMenuItem::new(label)
                .icon(icon)
                .on_select(move |window, cx| {
                    materials.update(cx, |materials, cx| materials.add(new, window, cx))
                })
        };
        let starts = |within: Option<Id>| {
            let template = menu == Menu::NewTemplate;
            let new = |from| {
                if template {
                    New::Template { from }
                } else {
                    New::Material { within, from }
                }
            };
            let blank = if template {
                "空のテンプレート"
            } else {
                "空の資料"
            };
            let mut items = vec![add(blank.into(), Icon::path(NOTEBOOK), new(Source::Empty))];
            if !template {
                items.extend(contents.templates.iter().map(|each| {
                    add(
                        each.name(),
                        Icon::path(TEMPLATE),
                        new(Source::Copy(each.entry.id)),
                    )
                }));
            }
            let presets = STARTERS
                .iter()
                .map(|starter| {
                    add(
                        starter.name.into(),
                        Icon::new(starter.icon),
                        new(Source::Starter(starter)),
                    )
                })
                .collect::<Vec<_>>();
            (items, presets)
        };
        let close = {
            let materials = materials.clone();
            move |_: &mut Window, cx: &mut App| {
                materials.update(cx, |materials, cx| materials.close_menu(cx))
            }
        };
        let popup = PopupMenu::new("materials-menu", at);
        let id = match menu {
            Menu::Item(id) => id,
            Menu::New | Menu::NewTemplate => {
                let (items, presets) = starts(None);
                return Some(
                    popup
                        .items(items)
                        .separator()
                        .heading("基本のテンプレート")
                        .items(presets)
                        .on_close(close),
                );
            }
        };
        let material = contents.material(id)?;
        let template = contents.is_template(id);
        let mut menu = popup;
        if material.folder {
            let within = Some(id);
            let (items, presets) = starts(within);
            let new = PopupMenuItem::new("資料を追加")
                .icon(Icon::new(IconName::Plus))
                .submenu(items.into_iter().chain(presets));
            let icon = Icon::new(IconName::FolderPlus);
            let table = self.outline.clone();
            let table = PopupMenuItem::new("一覧表で見る")
                .icon(Icon::new(IconName::Table))
                .on_select(move |_, cx| {
                    table.update(cx, |outline, cx| outline.select(id, false, cx))
                });
            menu = menu
                .item(table)
                .separator()
                .item(new)
                .item(add("フォルダを追加".into(), icon, New::Folder { within }))
                .separator();
        } else if template {
            let new = New::Material {
                within: None,
                from: Source::Copy(id),
            };
            menu = menu
                .item(add(
                    "これで資料を作る".into(),
                    Icon::new(IconName::Plus),
                    new,
                ))
                .separator();
        } else if !compact {
            // 狭い窓には、面を1つしか出せない。
            let send = |label: &str, icon: IconName, left: bool| {
                let outline = self.outline.clone();
                PopupMenuItem::new(label.to_owned())
                    .icon(Icon::new(icon))
                    .on_select(move |_, cx| outline.update(cx, |_, cx| cx.emit(Sent { id, left })))
            };
            menu = menu
                .item(
                    PopupMenuItem::new("分割して移動")
                        .icon(Icon::new(IconName::Columns2))
                        .submenu([
                            send("左", IconName::ArrowLeft, true),
                            send("右", IconName::ArrowRight, false),
                        ]),
                )
                .separator();
        }
        let put = |label: SharedString, to: Option<Id>| {
            let outline = self.outline.clone();
            PopupMenuItem::new(label)
                .checked(material.within == to)
                .on_select(move |_, cx| {
                    outline.update(cx, |outline, cx| outline.move_material(id, to, cx))
                })
        };
        let folders = contents.materials.iter().filter(|m| m.folder);
        // フォルダは、自分の中には入れられない。
        let folders = folders.filter(|folder| !contents.is_under(folder.entry.id, id));
        let mut places = vec![put("いちばん上".into(), None)];
        places.extend(folders.map(|folder| {
            let label = format!("{}{}", "　".repeat(folder.depth), folder.name());
            put(label.into(), Some(folder.entry.id))
        }));
        let delete = self.outline.clone();
        let rename = materials.clone();
        menu = menu.item(
            PopupMenuItem::new("名前を変更")
                .icon(Icon::path(PENCIL))
                .on_select(move |window, cx| {
                    rename.update(cx, |materials, cx| materials.start_rename(id, window, cx))
                }),
        );
        if !template {
            menu = menu.item(
                PopupMenuItem::new("フォルダへ移動")
                    .icon(Icon::new(IconName::FolderInput))
                    .submenu(places),
            );
        }
        if !template && !material.folder {
            let icon = Icon::path(TEMPLATE);
            let new = New::Template {
                from: Source::Copy(id),
            };
            menu = menu.item(add("テンプレートにする".into(), icon, new));
        }
        Some(
            menu.separator()
                .item(
                    PopupMenuItem::new("削除")
                        .icon(Icon::new(IconName::Trash2))
                        .on_select(move |_, cx| {
                            delete.update(cx, |outline, cx| outline.ask_delete(id, cx))
                        }),
                )
                .on_close(close),
        )
    }

    /// `folded` は、フォルダを畳んでいるか。資料なら `None`。
    fn row(
        &self,
        material: &Material,
        folded: Option<bool>,
        more: &[bool],
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let (id, to) = (
            material.entry.id,
            match material.folder {
                true => Some(material.entry.id),
                false => material.within,
            },
        );
        let selected = self.outline.read(cx).selected() == Some(id);
        let spots = self.spots.clone();
        let arrow = folded.map(|folded| {
            let arrow = match folded {
                true => IconName::ChevronRight,
                false => IconName::ChevronDown,
            };
            Icon::new(arrow).size(px(14.)).color(theme.text_muted)
        });
        let icon = icon(id, self.outline.read(cx));
        let row = ListRow::new(("material", id));
        let row = tree::row(row, more)
            .selected(selected)
            .when(material.folder, |row| {
                row.gap(px(4.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_primary)
            })
            .on_click(
                cx.listener(move |materials, event: &ClickEvent, window, cx| {
                    // ダブルクリックでは、1回目で変えた開け閉めを元に戻す。
                    if folded.is_some() && !materials.folded.remove(&id) {
                        materials.folded.insert(id);
                    }
                    if event.click_count() == 2 {
                        materials.start_rename(id, window, cx);
                    } else if folded.is_none() {
                        materials
                            .outline
                            .update(cx, |outline, cx| outline.select(id, false, cx));
                    }
                    cx.notify();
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
                    materials.open_menu(Menu::Item(id), event.position, cx)
                }),
            )
            .child(
                canvas(
                    move |bounds, _, _| spots.borrow_mut().push((to, bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .children((!material.folder).then(|| grab_by_touch(id, self.outline.clone())))
            .children(arrow)
            .child(icon.size(px(14.)).color(theme.text_muted))
            .child(row_name(material.name()));
        let button = IconButton::new(
            ("material-menu", id),
            Icon::new(IconName::Ellipsis),
            "メニュー",
        )
        .on_click(cx.listener(move |materials, event: &ClickEvent, _, cx| {
            materials.open_menu(Menu::Item(id), event.position(), cx)
        }));
        // 指では重ねて出すことができないので、選んでいる資料と狭い窓では、いつも出す。
        let open = self.menu.is_some_and(|(menu, _)| menu == Menu::Item(id));
        let row = if compact || selected || open {
            row.trailing(button)
        } else {
            row.trailing_on_hover(button)
        };
        self.with_field(id, row)
    }

    /// 検索に当たる行と、それが入っているフォルダだけを並べる。フォルダの名前が当たれば、その中もすべて出す。
    ///
    /// `reveal` の行が出ていれば、その番号も返す。
    fn rows(
        &self,
        query: &str,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Option<usize>) {
        let outline = self.outline.clone();
        let contents = outline.read(cx).contents();
        let all = &contents.materials;
        let ids: Vec<usize> = match query.is_empty() {
            // 畳んだフォルダの中は、飛ばす。
            true => {
                let mut shut = None;
                let open = all.iter().enumerate().filter(|(_, material)| {
                    if shut.is_some_and(|depth| material.depth > depth) {
                        return false;
                    }
                    let folded = self.folded.contains(&material.entry.id);
                    shut = folded.then_some(material.depth);
                    true
                });
                open.map(|(at, _)| at).collect()
            }
            false => {
                let hits = all.iter().filter(|m| fold(&m.name()).contains(query));
                let hits: Vec<Id> = hits.map(|material| material.entry.id).collect();
                let near = |id: Id| {
                    let mut hits = hits.iter();
                    hits.any(|hit| contents.is_under(id, *hit) || contents.is_under(*hit, id))
                };
                let shown = all.iter().enumerate().filter(|(_, m)| near(m.entry.id));
                shown.map(|(at, _)| at).collect()
            }
        };
        let new = self.reveal.and_then(|id| {
            let mut ids = ids.iter();
            ids.position(|at| all[*at].entry.id == id)
        });
        let shown: Vec<Material> = ids.iter().map(|at| all[*at].clone()).collect();
        let mut lines = tree::Branches::default();
        let mut rows = Vec::with_capacity(shown.len());
        for material in shown.iter().rev() {
            let folded = self.folded.contains(&material.entry.id) && query.is_empty();
            let more = lines.above(material.depth);
            rows.push(self.row(
                material,
                material.folder.then_some(folded),
                more,
                compact,
                cx,
            ));
        }
        rows.reverse();
        (rows, new)
    }

    /// 検索に当たるテンプレートの行。
    fn templates(&self, query: &str, compact: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let templates = self.outline.read(cx).contents().templates.iter();
        let shown: Vec<Material> = templates
            .filter(|template| fold(&template.name()).contains(query))
            .cloned()
            .collect();
        let rows = shown.iter();
        rows.map(|template| self.row(template, None, &[], compact, cx))
            .collect()
    }
}

impl Render for Materials {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = is_compact(window);
        self.spots.borrow_mut().clear();
        let typed = self.search.read(cx).value().to_owned();
        let query = fold(&typed);
        let (rows, new) = self.rows(&query, compact, cx);
        let templates = self.templates(&query, compact, cx);
        let empty = (rows.is_empty() && (query.is_empty() || templates.is_empty())).then_some(());
        let empty = empty.map(|()| match typed.trim() {
            "" => "人物や場所、用語など、何でも自由に書けます。".to_owned(),
            typed => format!("「{typed}」に当たる資料はありません。"),
        });
        self.reveal = None;
        if let Some(new) = new {
            self.scroll.scroll_to_item(new);
        }
        let folder = IconButton::new(
            "new-folder",
            Icon::new(IconName::FolderPlus),
            "フォルダを追加",
        )
        .on_click(cx.listener(|materials, _, window, cx| {
            materials.add(New::Folder { within: None }, window, cx)
        }));
        let material = IconButton::new("new-material", Icon::new(IconName::FilePlus), "資料を追加")
            .on_click(cx.listener(|materials, event: &ClickEvent, _, cx| {
                materials.open_menu(Menu::New, event.position(), cx)
            }));
        // 検索している間は、当たったときだけ出す。
        let shelf = (query.is_empty() || !templates.is_empty()).then(|| {
            let new = Icon::new(IconName::Plus);
            let new = IconButton::new("new-template", new, "テンプレートを作る").on_click(
                cx.listener(|materials, event: &ClickEvent, _, cx| {
                    materials.open_menu(Menu::NewTemplate, event.position(), cx)
                }),
            );
            div()
                .flex_none()
                .pt(px(12.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(PanelHeading::new("テンプレート").trailing(new))
                .children(templates)
        });
        let top = (self.landing == Some(None)).then(|| DropHighlight::new().absolute().inset_0());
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
                PanelHeading::new("資料")
                    .trailing(folder)
                    .trailing(material),
            )
            .child(
                div().relative().flex_1().min_h_0().children(top).child(
                    div()
                        .id("material-rows")
                        .size_full()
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
                        .children(empty.map(PanelNote::new))
                        .children(shelf),
                ),
            )
            .child(stop_at_ends(&self.scroll))
            .children(self.menu(compact, cx))
    }
}
