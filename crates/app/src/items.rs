//! プラグインが作品ごとに残すものを、作品の文書に入れる。

use std::{ops::Range, rc::Rc, sync::Arc};

use fuminel_core::{Field, Id, Mirror, Order, Parent, Value};
use fuminel_plugin::{Access, Item, ItemText, Items};
use gpui::{App, Entity, EventEmitter, Subscription};

use crate::document::Document;

/// 利用者が、プラグインのものを消した。[`crate::notices`] が、すぐ元に戻せる札を出す。
pub(crate) struct Thrown {
    pub id: Id,
    /// プラグインの id。
    pub plugin: Arc<str>,
}

impl EventEmitter<Thrown> for Document {}

#[derive(Clone)]
pub(crate) struct WorkItems {
    pub document: Entity<Document>,
    /// プラグインの id。
    pub plugin: Arc<str>,
    pub access: Access,
}

impl WorkItems {
    fn parent(&self) -> Parent {
        Parent::Plugin(self.plugin.clone())
    }

    fn ids(&self, cx: &App) -> Vec<Id> {
        let mut children = self.document.read(cx).state().children();
        children.remove(&self.parent()).unwrap_or_default()
    }

    /// 書いてよいか。このプラグインのものでなければ、書かせない。
    fn may_write(&self, id: Id, cx: &App) -> bool {
        let place = self.document.read(cx).state().place(id);
        let own = place.is_some_and(|(parent, _)| *parent == self.parent());
        own && self.access == Access::Full
    }

    fn set(&self, id: Id, field: Field, value: Option<Value>, cx: &mut App) {
        if self.may_write(id, cx) {
            self.document
                .update(cx, |document, cx| document.set(id, field, value, cx));
        }
    }
}

impl Items for WorkItems {
    fn list(&self, cx: &App) -> Vec<Item> {
        let document = self.document.read(cx);
        let state = document.state();
        let data = |id| state.text(id, Field::Data).map(|data| data.to_string());
        self.ids(cx)
            .into_iter()
            .map(|id| Item {
                id,
                text: document.replica().text(id),
                data: data(id).unwrap_or_default(),
                trashed: state.text(id, Field::Trashed).is_some(),
            })
            .collect()
    }

    fn add(&self, data: &str, cx: &mut App) -> Option<Id> {
        if self.access != Access::Full {
            return None;
        }
        let parent = self.parent();
        let id = self
            .document
            .update(cx, |document, cx| document.add(parent, cx));
        self.set_data(id, data, cx);
        Some(id)
    }

    fn set_data(&self, id: Id, data: &str, cx: &mut App) {
        self.set(id, Field::Data, Some(Value::Text(data.into())), cx);
    }

    fn set_trashed(&self, id: Id, trashed: bool, cx: &mut App) {
        let value = trashed.then(|| Value::Text("".into()));
        self.set(id, Field::Trashed, value, cx);
        if trashed && self.may_write(id, cx) {
            let plugin = self.plugin.clone();
            self.document
                .update(cx, |_, cx| cx.emit(Thrown { id, plugin }));
        }
    }

    fn erase(&self, id: Id, cx: &mut App) {
        if self.may_write(id, cx) {
            self.document.update(cx, |document, cx| {
                document.change(cx, |replica| drop(replica.delete(id)))
            });
        }
    }

    fn raise(&self, id: Id, cx: &mut App) {
        let last = self.ids(cx).last().copied();
        if last.is_some_and(|last| last != id) {
            let state = self.document.read(cx).state();
            let last = last.and_then(|last| state.place(last));
            let order = Order::between(last.map(|(_, order)| order), None);
            let place = Value::Place(self.parent(), order);
            self.set(id, Field::Place, Some(place), cx);
        }
    }

    fn text(&self, id: Id, cx: &App) -> Box<dyn ItemText> {
        Box::new(ItemField {
            items: self.clone(),
            id,
            mirror: Mirror::new(id, self.document.read(cx).replica()),
            composing: None,
        })
    }

    fn watch(&self, changed: Rc<dyn Fn(&mut App)>, cx: &mut App) -> Subscription {
        // 本文だけが変わったときは、知らせない。
        let look = |items: &Self, cx: &App| -> Vec<_> {
            let document = items.document.read(cx);
            let (replica, state) = (document.replica(), document.state());
            let look = |id| {
                let data = state.text(id, Field::Data).cloned();
                let trashed = state.text(id, Field::Trashed).is_some();
                (id, replica.text_revision(id), data, trashed)
            };
            items.ids(cx).into_iter().map(look).collect()
        };
        let items = self.clone();
        let mut seen = look(self, cx);
        cx.observe(&self.document, move |_, cx| {
            let now = look(&items, cx);
            if now != seen {
                seen = now;
                changed(cx);
            }
        })
    }
}

/// 付箋などの、文を書く欄。
struct ItemField {
    items: WorkItems,
    id: Id,
    mirror: Mirror,
    /// 変換の途中の間だけ持つ、文書の印。
    composing: Option<Rc<()>>,
}

impl ItemText for ItemField {
    fn write(&mut self, text: &str, cx: &mut App) {
        if self.items.may_write(self.id, cx) {
            let mirror = &mut self.mirror;
            let document = &self.items.document;
            document.update(cx, |document, cx| document.write(mirror, text, cx));
        }
    }

    fn compose(&mut self, composing: bool, cx: &mut App) {
        if !composing {
            self.composing = None;
        } else if self.composing.is_none() {
            let document = &self.items.document;
            self.composing = Some(document.update(cx, |document, _| document.compose()));
        }
    }

    fn follow(&mut self, cx: &App) -> Vec<(Range<usize>, String)> {
        let edits = self.mirror.follow(self.items.document.read(cx).replica());
        edits
            .into_iter()
            .map(|edit| (edit.range, edit.new))
            .collect()
    }
}
