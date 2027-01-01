//! 資料：自由に書けるものの一覧。フォルダでまとめられる。中身は作品の文書に持ち、執筆面のタブに開く。
//! 見た目と操作は [`tree`] が決める。

use egpui::{Icon, IconButton, IconName, PopupMenu, PopupMenuItem};
use fuminel_core::{Id, Spot};
use gpui::{App, ClickEvent, Context, Entity, SharedString, Subscription, Window, prelude::*};

use crate::{
    assets::{MATERIAL, TEMPLATE},
    contents::Material,
    frame::is_compact,
    outline::{Carried, Outline, Shown},
    tree::{self, Item, List, Menu, Section, Tree, TreeView},
};

/// 足すもの。
#[derive(Clone, Copy)]
enum New {
    Material {
        within: Option<Id>,
        /// 写すテンプレート。
        from: Option<Id>,
    },
    Folder {
        within: Option<Id>,
    },
    Template {
        /// 写す資料。
        from: Option<Id>,
    },
}

pub(crate) struct Materials {
    outline: Entity<Outline>,
    tree: Tree,
    _events: [Subscription; 3],
}

impl Materials {
    pub fn new(outline: Entity<Outline>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let changed = cx.observe(&outline, |materials, outline, cx| {
            let outline = outline.read(cx);
            materials.tree.close_gone(|id| outline.shows(id));
            cx.notify();
        });
        let shown = cx.subscribe(&outline, |materials, _, _: &Shown, cx| {
            materials.tree.forget_pressed();
            cx.notify();
        });
        let carried = cx.subscribe(&outline, |materials, _, carried: &Carried, cx| {
            tree::carry(materials, carried, cx)
        });
        Self {
            outline,
            tree: Tree::new(window, cx),
            _events: [changed, shown, carried],
        }
    }

    /// 新しい資料やフォルダを足すフォルダ。無ければ、フォルダの外に足す。
    fn folder_to_fill(&self, cx: &App) -> Option<Id> {
        let outline = self.outline.read(cx);
        let holder = self.tree.holder(outline);
        holder.filter(|id| outline.contents().is_folder(*id))
    }

    fn add(&mut self, new: New, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.outline.update(cx, |outline, cx| match new {
            New::Template { from } => outline.add_template(from, cx),
            New::Folder { within } => outline.add_material(within, true, cx),
            New::Material { within, from: None } => outline.add_material(within, false, cx),
            New::Material {
                within,
                from: Some(from),
            } => {
                // ロックしたフォルダの中では書けないので、写してから入れる。
                let id = outline.add_material(None, false, cx);
                outline.copy_text(from, id, cx);
                outline.move_to(id, within, Spot::End, cx);
                id
            }
        });
        tree::name_added(self, id, window, cx);
    }

    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.tree.close_menu();
        cx.notify();
    }

    fn menu(&self, compact: bool, cx: &mut Context<Self>) -> Option<PopupMenu> {
        let (menu, at) = self.tree.menu()?;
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
        // 空の資料と、テンプレート。
        let starts = |within: Option<Id>| {
            let start = |label, from: Option<Id>| {
                let icon = if from.is_some() { TEMPLATE } else { MATERIAL };
                add(label, Icon::path(icon), New::Material { within, from })
            };
            let templates = contents.templates.iter();
            let templates = templates.map(|each| (each.name(), Some(each.entry.id)));
            let starts = std::iter::once(("空の資料".into(), None)).chain(templates);
            starts
                .map(|(label, from)| start(label, from))
                .collect::<Vec<_>>()
        };
        let (id, place) = match menu {
            Menu::Item(id, place) => (id, place),
            Menu::New => {
                let menu = PopupMenu::new("new-menu", at).items(starts(self.folder_to_fill(cx)));
                return Some(tree::closing(menu, cx));
            }
        };
        let material = contents.material(id)?;
        let template = contents.is_template(id);
        let mut before = Vec::new();
        if material.folder {
            let within = Some(id);
            let icon = Icon::new(IconName::FilePlus);
            let new = match contents.templates.is_empty() {
                true => add(
                    "資料を追加".into(),
                    icon,
                    New::Material { within, from: None },
                ),
                false => PopupMenuItem::new("資料を追加")
                    .icon(icon)
                    .submenu(starts(within)),
            };
            let icon = Icon::new(IconName::FolderPlus);
            let table = self.outline.clone();
            let table = PopupMenuItem::new("一覧表で見る")
                .icon(Icon::new(IconName::Table))
                .on_select(move |_, cx| {
                    table.update(cx, |outline, cx| outline.select(id, false, cx))
                });
            before.push(vec![table]);
            before.push(vec![
                new,
                add("フォルダを追加".into(), icon, New::Folder { within }),
            ]);
        } else if template {
            let new = New::Material {
                within: self.folder_to_fill(cx),
                from: Some(id),
            };
            let icon = Icon::new(IconName::FilePlus);
            before.push(vec![add("これで資料を作る".into(), icon, new)]);
        }
        let mut after = Vec::new();
        if !template && !material.folder {
            let icon = Icon::path(TEMPLATE);
            let new = New::Template { from: Some(id) };
            after.push(add("テンプレートにする".into(), icon, new));
        }
        let own = (before, after);
        Some(tree::item_menu(self, (id, place), at, own, compact, cx))
    }
}

fn item(material: &Material, icon: &'static str) -> Item {
    Item {
        entry: material.entry.clone(),
        name: material.name(),
        within: material.within,
        depth: material.depth,
        icon: (!material.folder).then(|| Icon::path(icon)),
    }
}

impl TreeView for Materials {
    fn tree(&self) -> &Tree {
        &self.tree
    }

    fn tree_mut(&mut self) -> &mut Tree {
        &mut self.tree
    }

    fn outline<'a>(&'a self, cx: &'a App) -> &'a Outline {
        self.outline.read(cx)
    }

    fn change<R>(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Outline, &mut Context<Outline>) -> R,
    ) -> R {
        self.outline.update(cx, change)
    }

    fn lists(&self, id: Id, cx: &App) -> bool {
        let contents = self.outline.read(cx).contents();
        contents.materials.iter().any(|m| m.entry.id == id)
    }
}

impl Render for Materials {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let folder = IconButton::new(
            "new-folder",
            Icon::new(IconName::FolderPlus),
            "フォルダを追加",
        )
        .on_click(cx.listener(|materials, _: &ClickEvent, window, cx| {
            let within = materials.folder_to_fill(cx);
            materials.add(New::Folder { within }, window, cx)
        }));
        let material = IconButton::new("new-material", Icon::new(IconName::FilePlus), "資料を追加")
            .on_click(cx.listener(|materials, event: &ClickEvent, window, cx| {
                let outline = materials.outline.read(cx);
                if outline.contents().templates.is_empty() {
                    let within = materials.folder_to_fill(cx);
                    materials.add(New::Material { within, from: None }, window, cx)
                } else {
                    materials.tree.open_menu(Menu::New, event.position());
                    cx.notify();
                }
            }));
        let template = IconButton::new(
            "new-template",
            Icon::new(IconName::Plus),
            "テンプレートを作る",
        )
        .on_click(cx.listener(|materials, _: &ClickEvent, window, cx| {
            materials.add(New::Template { from: None }, window, cx)
        }));
        let menu = self.menu(is_compact(window), cx);
        let contents = self.outline.read(cx).contents();
        let items = |materials: &[Material], icon| {
            let items = materials.iter().map(|material| item(material, icon));
            items.collect::<Vec<_>>()
        };
        let list = List {
            title: "資料",
            add: [folder, material],
            items: items(&contents.materials, MATERIAL),
            templates: Some(Section {
                title: "テンプレート",
                add: Some(template),
                items: items(&contents.templates, TEMPLATE),
            }),
            none: "人物や場所、用語など、何でも自由に書けます。",
            kind: "資料",
            menu,
        };
        tree::render(self, list, window, cx)
    }
}
