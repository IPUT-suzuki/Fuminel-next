//! 文書の中身と、変更を当てる決まり。

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::{
    Batch, Id, Op, Order,
    snapshot::{Blob, Snapshot},
};

/// 項目の種類。
///
/// 保存した中身を読めるように、足すときは終わりに足し、並べ替えたり消したりしない。[`Value`] と
/// [`Parent`] と [`Op`] も同じ。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Field {
    /// どこの何番目にあるか。これがあるものだけを、一覧に出す。
    Place,
    Title,
    /// 本文を書き換えられない。章かフォルダに掛けると、中のものすべてに効く。
    Locked,
    Hidden,
    Pinned,
    /// 消してあるが、お知らせの一覧から戻せる。付箋のような小さいものに使う。
    Trashed,
    /// 作品が完結している。
    Done,
    /// 作品を最後に開いた時刻（1970年からのミリ秒）。
    Opened,
    /// 作品を最後に変えた時刻（1970年からのミリ秒）。
    Edited,
    /// プラグインが決める中身。
    Data,
    /// その端末で、その1時間に書いた字数。時間は `年月日時` を並べた10桁の数で表し、番号には端末のものを使う。
    Wrote(u32),
    /// 消した。ほかの端末から遅れて届いた変更で戻らないように、これだけを残す。
    Erased,
    /// 資料を入れるフォルダ。
    Folder,
    /// 章の外に置いた話。作品のいちばん上にあるもののうち、これが無いものは章。
    Episode,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Value {
    Flag(bool),
    Text(Arc<str>),
    Number(u64),
    Place(Parent, Order),
}

/// 何の中にあるか。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Parent {
    /// 文書のいちばん上。本棚では作品、作品では章と、章の外の話。
    Root,
    /// 章の中の話。
    Node(Id),
    /// プラグインのもの。中身はプラグインの id。
    Plugin(Arc<str>),
    /// 作品の資料とフォルダ。
    Materials,
    /// フォルダの中の資料とフォルダ。
    Folder(Id),
}

impl Parent {
    /// 入っている章かフォルダ。
    pub fn holder(&self) -> Option<Id> {
        match self {
            Parent::Node(id) | Parent::Folder(id) => Some(*id),
            _ => None,
        }
    }
}

/// 段落。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paragraph {
    /// この段落のある話、資料、付箋。
    pub of: Id,
    pub order: Order,
    /// 最後に書いた端末と、その変更の番号。
    pub by: Id,
    pub seq: u64,
    pub text: Arc<str>,
}

impl Default for Paragraph {
    fn default() -> Self {
        Self {
            of: 0,
            order: Order::default(),
            by: 0,
            seq: 0,
            text: "".into(),
        }
    }
}

/// 文書の中身。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub(crate) fields: BTreeMap<(Id, Field), Value>,
    pub(crate) paragraphs: BTreeMap<Id, Paragraph>,
    pub(crate) snapshots: BTreeMap<Id, Arc<Snapshot>>,
    /// バージョンの中の文。
    pub(crate) blobs: BTreeMap<u64, Arc<Blob>>,
    /// 話ごとの段落の並び。`paragraphs` から作る。
    #[serde(skip)]
    pub(crate) lines: BTreeMap<Id, BTreeSet<(Order, Id)>>,
}

impl State {
    pub fn field(&self, id: Id, field: Field) -> Option<&Value> {
        self.fields.get(&(id, field))
    }

    pub fn flag(&self, id: Id, field: Field) -> bool {
        matches!(self.field(id, field), Some(Value::Flag(true)))
    }

    pub fn text(&self, id: Id, field: Field) -> Option<&Arc<str>> {
        match self.field(id, field)? {
            Value::Text(text) => Some(text),
            _ => None,
        }
    }

    pub fn number(&self, id: Id, field: Field) -> Option<u64> {
        match self.field(id, field)? {
            Value::Number(number) => Some(*number),
            _ => None,
        }
    }

    pub fn place(&self, id: Id) -> Option<(&Parent, &Order)> {
        match self.field(id, Field::Place)? {
            Value::Place(parent, order) => Some((parent, order)),
            _ => None,
        }
    }

    /// 消したもの。
    pub fn erased(&self, id: Id) -> bool {
        self.flag(id, Field::Erased)
    }

    /// 項目を1つでも持つもの。
    pub(crate) fn ids(&self) -> impl Iterator<Item = Id> {
        let mut last = None;
        self.fields.keys().filter_map(move |(id, _)| {
            let new = last != Some(*id);
            last = Some(*id);
            new.then_some(*id)
        })
    }

    pub(crate) fn fields_of(&self, id: Id) -> impl Iterator<Item = Field> {
        let fields = self.fields.range((id, Field::Place)..);
        let own = fields.take_while(move |((each, _), _)| *each == id);
        own.map(|((_, field), _)| *field)
    }

    /// 中にあるものすべて。並び順に返す。
    pub fn children(&self) -> BTreeMap<Parent, Vec<Id>> {
        let mut children: BTreeMap<Parent, Vec<(&Order, Id)>> = BTreeMap::new();
        for id in self.ids() {
            if let Some((parent, order)) = self.place(id) {
                children
                    .entry(parent.clone())
                    .or_default()
                    .push((order, id));
            }
        }
        children
            .into_iter()
            .map(|(parent, mut ids)| {
                ids.sort();
                (parent, ids.into_iter().map(|(_, id)| id).collect())
            })
            .collect()
    }

    /// `id` の中にあるものすべて。フォルダなら、その中のフォルダの中も。`id` は入れない。
    pub(crate) fn inside(&self, id: Id) -> Vec<Id> {
        let children = self.children();
        // 2台が互いの中に移すと、輪になる。
        let mut found = vec![id];
        let mut at = 0;
        while let Some(id) = found.get(at).copied() {
            for parent in [Parent::Node(id), Parent::Folder(id)] {
                let ids = children.get(&parent).into_iter().flatten();
                let new: Vec<Id> = ids.filter(|id| !found.contains(id)).copied().collect();
                found.extend(new);
            }
            at += 1;
        }
        found.remove(0);
        found
    }

    /// 端末ごとの、1時間に書いた字数。
    pub fn wrote(&self) -> impl Iterator<Item = (u32, u64)> {
        self.fields
            .iter()
            .filter_map(|((_, field), value)| match (field, value) {
                (Field::Wrote(hour), Value::Number(count)) => Some((*hour, *count)),
                _ => None,
            })
    }

    /// 入っている章かフォルダを、内側から順に。
    pub(crate) fn holders(&self, id: Id) -> Vec<Id> {
        let mut found = vec![id];
        let up = |id: &Id| self.place(*id)?.0.holder();
        // 2台が互いの中に移すと、輪になる。
        while let Some(holder) = found.last().and_then(up).filter(|id| !found.contains(id)) {
            found.push(holder);
        }
        found.remove(0);
        found
    }

    /// 話や資料そのものか、入っている章かフォルダがロックされている。
    pub fn locked(&self, id: Id) -> bool {
        let mut each = std::iter::once(id).chain(self.holders(id));
        each.any(|id| self.flag(id, Field::Locked))
    }

    pub fn paragraph(&self, id: Id) -> Option<&Paragraph> {
        self.paragraphs.get(&id)
    }

    /// 項目と段落の、すべての文。バージョンの中は含まない。
    pub fn texts(&self) -> impl Iterator<Item = &str> {
        let fields = self.fields.values().filter_map(|value| match value {
            Value::Text(text) => Some(&**text),
            _ => None,
        });
        fields.chain(self.paragraphs.values().map(|paragraph| &*paragraph.text))
    }

    /// 話か付箋の段落を、並び順に返す。
    pub fn paragraphs(&self, of: Id) -> impl Iterator<Item = (Id, &Paragraph)> {
        self.lines
            .get(&of)
            .into_iter()
            .flatten()
            .map(|(_, id)| (*id, &self.paragraphs[id]))
    }

    /// 端末 `by` の変更を、`seq` 番として当てる。
    pub(crate) fn apply(&mut self, batch: &Batch, by: Id, seq: u64) {
        for op in &batch.ops {
            self.apply_op(op, by, seq);
        }
    }

    pub(crate) fn apply_op(&mut self, op: &Op, by: Id, seq: u64) {
        // 同じまとまりの中で先に書いた段落を指していれば、その番号に直す。
        let number = |base: u64| if base == Batch::SELF { seq } else { base };
        match op {
            Op::Set { id, .. } if self.erased(*id) => {}
            Op::Set { id, field, value } => {
                if let Some(Value::Place(parent, _)) = value {
                    self.revive(parent);
                }
                match value {
                    Some(value) => self.fields.insert((*id, *field), value.clone()),
                    None => self.fields.remove(&(*id, *field)),
                };
            }
            Op::Write {
                id,
                of,
                order,
                base,
                text,
            } => {
                let new = text.clone().map(|text| Paragraph {
                    of: *of,
                    order: order.clone(),
                    by,
                    seq,
                    text,
                });
                self.write(*id, *of, number(*base), new);
            }
            Op::Delete(id) => self.delete(*id),
            Op::Keep { id, why, at } => {
                if !self.snapshots.contains_key(id) {
                    let now = self.clone();
                    self.keep(*id, &now, by, *why, *at);
                }
            }
            Op::Restore { version, only } => {
                if let Some(from) = self.at_version(*version) {
                    self.restore(&from, *only, (by, seq));
                }
            }
            Op::Undelete { id, from, blobs } => {
                let blob = |key| blobs.iter().find(|(each, _)| *each == key);
                let from = from.open(|key| blob(key).map(|(_, blob)| blob));
                self.restore(&from, Some(*id), (by, seq));
            }
            Op::Forget(id) => self.forget(*id),
            Op::Carry(id, snapshot, blobs) => self.carry(*id, snapshot, blobs),
        }
    }

    /// 中にあるものごと消す。
    fn delete(&mut self, id: Id) {
        for id in self.inside(id).into_iter().chain([id]) {
            self.erase(id);
        }
    }

    pub(crate) fn erase(&mut self, id: Id) {
        self.fields.retain(|(each, _), _| *each != id);
        self.clear(id);
        self.fields.insert((id, Field::Erased), Value::Flag(true));
    }

    /// 話や付箋の文を、すべて消す。
    pub(crate) fn clear(&mut self, of: Id) {
        for (_, paragraph) in self.lines.remove(&of).into_iter().flatten() {
            self.paragraphs.remove(&paragraph);
        }
    }

    /// 無い章に話を、無いフォルダに資料を入れる。入れたものが見えなくならないように、章かフォルダを戻す。
    pub(crate) fn revive(&mut self, parent: &Parent) {
        let (id, place) = match parent {
            Parent::Node(chapter) => (*chapter, Parent::Root),
            Parent::Folder(folder) => (*folder, Parent::Materials),
            _ => return,
        };
        if self.place(id).is_none() {
            self.fields.remove(&(id, Field::Erased));
            if place == Parent::Materials {
                self.fields.insert((id, Field::Folder), Value::Flag(true));
            }
            let place = Value::Place(place, Order::default());
            self.fields.insert((id, Field::Place), place);
        }
    }

    /// 段落を書く。`base` は、書いた人が見ていた段落の番号。
    fn write(&mut self, id: Id, of: Id, base: u64, new: Option<Paragraph>) {
        // ロックしたときの本文は変えない。
        if self.erased(of) || self.locked(of) {
            return;
        }
        match (self.paragraphs.get_mut(&id), new) {
            (Some(old), Some(new)) => {
                let order = old.order.clone();
                *old = Paragraph { order, ..new };
            }
            // 消すのと書くのがぶつかったら、書いたほうを残す。
            (Some(old), None) if old.seq != base => {}
            (Some(_), None) => self.take(id),
            (None, Some(new)) => self.put(id, new),
            (None, None) => {}
        }
    }

    pub(crate) fn put(&mut self, id: Id, paragraph: Paragraph) {
        self.take(id);
        self.lines
            .entry(paragraph.of)
            .or_default()
            .insert((paragraph.order.clone(), id));
        self.paragraphs.insert(id, paragraph);
    }

    pub(crate) fn take(&mut self, id: Id) {
        if let Some(paragraph) = self.paragraphs.remove(&id)
            && let Some(lines) = self.lines.get_mut(&paragraph.of)
        {
            lines.remove(&(paragraph.order, id));
            if lines.is_empty() {
                self.lines.remove(&paragraph.of);
            }
        }
    }

    /// 読み込んだあとに、並びを作り直す。
    pub(crate) fn index(&mut self) {
        self.lines.clear();
        for (id, paragraph) in &self.paragraphs {
            self.lines
                .entry(paragraph.of)
                .or_default()
                .insert((paragraph.order.clone(), *id));
        }
    }
}
