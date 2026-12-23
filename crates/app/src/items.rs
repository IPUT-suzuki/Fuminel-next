//! プラグインが作品ごとに残すものを、作品の文書に入れる。

use std::{ops::Range, rc::Rc, sync::Arc};

use fuminel_core::{Field, Id, Mirror, Order, Parent, Value};
use fuminel_plugin::{Item, ItemText, Items};
use gpui::{App, Entity, Subscription};

use crate::document::Document;

#[derive(Clone)]
pub(crate) struct WorkItems {
    pub document: Entity<Document>,
    /// プラグインの id。
    pub plugin: Arc<str>,
}

impl WorkItems {
    fn parent(&self) -> Parent {
        Parent::Plugin(self.plugin.clone())
    }

    fn ids(&self, cx: &App) -> Vec<Id> {
        let mut children = self.document.read(cx).state().children();
        children.remove(&self.parent()).unwrap_or_default()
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

    fn add(&self, data: &str, cx: &mut App) -> Id {
        self.document.update(cx, |document, cx| {
            let id = document.add(self.parent(), cx);
            document.set(id, Field::Data, Some(Value::Text(data.into())), cx);
            id
        })
    }

    fn set_data(&self, id: Id, data: &str, cx: &mut App) {
        self.document.update(cx, |document, cx| {
            document.set(id, Field::Data, Some(Value::Text(data.into())), cx)
        });
    }

    fn set_trashed(&self, id: Id, trashed: bool, cx: &mut App) {
        let value = trashed.then(|| Value::Text("".into()));
        self.document.update(cx, |document, cx| {
            document.set(id, Field::Trashed, value, cx)
        });
    }

    fn erase(&self, id: Id, cx: &mut App) {
        self.document.update(cx, |document, cx| {
            document.change(cx, |replica| replica.erase(id))
        });
    }

    fn raise(&self, id: Id, cx: &mut App) {
        let last = self.ids(cx).last().copied();
        if last.is_some_and(|last| last != id) {
            self.document.update(cx, |document, cx| {
                let last = last.and_then(|last| document.state().place(last));
                let order = Order::between(last.map(|(_, order)| order), None);
                let place = Value::Place(self.parent(), order);
                document.set(id, Field::Place, Some(place), cx)
            });
        }
    }

    fn text(&self, id: Id, cx: &App) -> Box<dyn ItemText> {
        Box::new(ItemField {
            document: self.document.clone(),
            mirror: Mirror::new(id, self.document.read(cx).replica()),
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
    document: Entity<Document>,
    mirror: Mirror,
}

impl ItemText for ItemField {
    fn write(&mut self, text: &str, cx: &mut App) {
        let mirror = &mut self.mirror;
        self.document
            .update(cx, |document, cx| document.write(mirror, text, cx));
    }

    fn follow(&mut self, cx: &App) -> Vec<(Range<usize>, String)> {
        let edits = self.mirror.follow(self.document.read(cx).replica());
        edits
            .into_iter()
            .map(|edit| (edit.range, edit.new))
            .collect()
    }
}
