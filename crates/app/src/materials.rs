//! 資料：自由に書けるものの一覧。フォルダでまとめられる。中身は作品の文書に持ち、執筆面のタブに開く。

use std::{cell::RefCell, collections::HashSet, rc::Rc};

use egpui::{
    ActiveTheme, DropHighlight, Icon, IconButton, IconName, InlineField, ListRow, PanelNote,
    PopupMenu, PopupMenuItem, SearchField, TextInput, TextInputEvent,
};
use fuminel_core::Id;
use fuminel_plugin::fold;
use gpui::{
    AnyElement, Bounds, ClickEvent, Context, Entity, FontWeight, MouseDownEvent, Pixels, Point,
    ScrollHandle, SharedString, Subscription, Window, canvas, div, prelude::*, px,
};

use crate::{
    assets::{NOTEBOOK, PENCIL},
    contents::Material,
    frame::is_compact,
    outline::{Carried, Grabbed, Outline, Sent, grab_by_touch, row_name},
    rename::Rename,
    scroll::stop_at_ends,
};

/// 1つ中に入るごとの字下げと、字下げを増やすのをやめる深さ。
pub(crate) const STEP: f32 = 18.;
pub(crate) const DEEPEST: usize = 6;

type Spots = Rc<RefCell<Vec<(Option<Id>, Bounds<Pixels>)>>>;

pub(crate) struct Materials {
    outline: Entity<Outline>,
    /// 畳んでいるフォルダ。
    folded: HashSet<Id>,
    search: Entity<TextInput>,
    rename: Option<Rename<Id>>,
    /// 開いているメニュー。開く場所は、窓の左上から測る。
    menu: Option<(Id, Point<Pixels>)>,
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
            materials.menu.take_if(|(id, _)| !outline.shows(*id));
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
    fn add(
        &mut self,
        within: Option<Id>,
        folder: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search.update(cx, |search, cx| search.clear(cx));
        // 入れる所が、外側のフォルダごと畳まれていることがある。
        let contents = self.outline.read(cx).contents();
        let shut = self.folded.iter().copied();
        let shut = shut.filter(|id| within.is_none_or(|within| !contents.is_under(within, *id)));
        self.folded = shut.collect();
        let id = self.outline.update(cx, |outline, cx| {
            let id = outline.add_material(within, folder, cx);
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

    fn open_menu(&mut self, id: Id, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = Some((id, at));
        cx.notify();
    }

    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        cx.notify();
    }

    fn menu(&self, compact: bool, cx: &mut Context<Self>) -> Option<PopupMenu> {
        let (id, at) = self.menu?;
        let materials = cx.entity();
        let contents = self.outline.read(cx).contents();
        let material = contents.material(id)?;
        let mut menu = PopupMenu::new("materials-menu", at);
        if material.folder {
            let add = |label: &str, icon: IconName, folder: bool| {
                let materials = materials.clone();
                PopupMenuItem::new(label.to_owned())
                    .icon(Icon::new(icon))
                    .on_select(move |window, cx| {
                        materials.update(cx, |materials, cx| {
                            materials.add(Some(id), folder, window, cx)
                        })
                    })
            };
            menu = menu
                .item(add("資料を追加", IconName::Plus, false))
                .item(add("フォルダを追加", IconName::FolderPlus, true))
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
        Some(
            menu.item(
                PopupMenuItem::new("名前を変更")
                    .icon(Icon::path(PENCIL))
                    .on_select(move |window, cx| {
                        rename.update(cx, |materials, cx| materials.start_rename(id, window, cx))
                    }),
            )
            .item(
                PopupMenuItem::new("フォルダへ移動")
                    .icon(Icon::new(IconName::FolderInput))
                    .submenu(places),
            )
            .separator()
            .item(
                PopupMenuItem::new("削除")
                    .icon(Icon::new(IconName::Trash2))
                    .on_select(move |_, cx| {
                        delete.update(cx, |outline, cx| outline.ask_delete(id, cx))
                    }),
            )
            .on_close(move |_, cx| materials.update(cx, |materials, cx| materials.close_menu(cx))),
        )
    }

    /// `folded` は、フォルダを畳んでいるか。資料なら `None`。
    fn row(
        &self,
        material: &Material,
        folded: Option<bool>,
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
        // 資料の印は、フォルダの矢印の分だけ右に置き、フォルダの印とそろえる。
        let arrow_width = if material.folder { 0. } else { STEP };
        let left = 6. + arrow_width + STEP * material.depth.min(DEEPEST) as f32;
        let spots = self.spots.clone();
        let arrow = folded.map(|folded| {
            let arrow = match folded {
                true => IconName::ChevronRight,
                false => IconName::ChevronDown,
            };
            Icon::new(arrow).size(px(14.)).color(theme.text_muted)
        });
        let icon = match material.folder {
            true => Icon::new(IconName::Folder),
            false => Icon::path(NOTEBOOK),
        };
        let row = ListRow::new(("material", id))
            .selected(selected)
            .pl(px(left))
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
                    materials.open_menu(id, event.position, cx)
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
            materials.open_menu(id, event.position(), cx)
        }));
        // 指では重ねて出すことができないので、選んでいる資料と狭い窓では、いつも出す。
        let open = self.menu.is_some_and(|(menu, _)| menu == id);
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
        let rows = shown.iter().map(|material| {
            let folded = self.folded.contains(&material.entry.id) && query.is_empty();
            self.row(material, material.folder.then_some(folded), compact, cx)
        });
        (rows.collect(), new)
    }
}

impl Render for Materials {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = is_compact(window);
        self.spots.borrow_mut().clear();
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
        let theme = cx.theme().clone();
        let add = |id: &'static str, icon: IconName, label: &'static str, folder: bool| {
            ListRow::new(id)
                .text_color(theme.text_primary)
                .child(Icon::new(icon).size(px(14.)).color(theme.text_muted))
                .child(label)
                .on_click(cx.listener(move |materials, _, window, cx| {
                    materials.add(None, folder, window, cx)
                }))
        };
        let add = div()
            .flex()
            .flex_col()
            .child(add("new-material", IconName::Plus, "新しい資料", false))
            .child(add(
                "new-folder",
                IconName::FolderPlus,
                "新しいフォルダ",
                true,
            ));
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
            .child(add)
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
                        .children(empty.map(PanelNote::new)),
                ),
            )
            .child(stop_at_ends(&self.scroll))
            .children(self.menu(compact, cx))
    }
}
