//! バージョン：その時の作品の全部の写し。

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::{
    Field, Id, Order, Paragraph, Parent, State, Value,
    replica::{hash, pack},
};

/// オフラインで書いた分のバージョンを、残しておく数。
const MOST: usize = 20;

/// 1つの話や付箋の文。変わっていなければ、いくつものバージョンで同じものを使う。
pub type Blob = Vec<(Id, Order, Arc<str>)>;

/// バージョンを残したわけ。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Why {
    /// 利用者が残した。
    Asked,
    /// オフラインで書いている間に、オンラインのほうが進んでいた。
    Offline,
}

/// 1つのバージョン。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// 残した時刻（1970年からのミリ秒）。
    pub at: u64,
    /// 残した端末。
    pub by: Id,
    pub why: Why,
    fields: BTreeMap<(Id, Field), Value>,
    /// 話や付箋ごとの、文の番号。
    texts: BTreeMap<Id, u64>,
}

impl Snapshot {
    /// 中身。`blob` には、文を番号から探すものを渡す。
    pub(crate) fn open<'a>(&self, blob: impl Fn(u64) -> Option<&'a Arc<Blob>>) -> State {
        let mut state = State {
            fields: self.fields.clone(),
            ..State::default()
        };
        for (of, key) in &self.texts {
            for (id, order, text) in blob(*key).into_iter().flat_map(|blob| &**blob) {
                let paragraph = Paragraph {
                    of: *of,
                    order: order.clone(),
                    text: text.clone(),
                    ..Paragraph::default()
                };
                state.put(*id, paragraph);
            }
        }
        state
    }
}

/// 書いた字数と、消した印は、戻さない。
fn is_kept(field: Field) -> bool {
    !matches!(field, Field::Wrote(_) | Field::Erased)
}

impl State {
    /// 残してあるバージョン。
    pub fn snapshots(&self) -> impl Iterator<Item = (Id, &Snapshot)> {
        self.snapshots.iter().map(|(id, each)| (*id, &**each))
    }

    /// バージョンの中身。
    pub fn at_version(&self, version: Id) -> Option<State> {
        let snapshot = self.snapshots.get(&version)?;
        Some(snapshot.open(|key| self.blobs.get(&key)))
    }

    /// `id` と、その中にあるものと、入っている章かフォルダだけを写す。
    pub(crate) fn part_with(&self, id: Id) -> State {
        let ids: BTreeSet<Id> = self.inside(id).into_iter().chain([id]).collect();
        let mut holders = Vec::new();
        let mut at = id;
        while let Some(holder) = self.place(at).and_then(|(parent, _)| parent.holder())
            && !holders.contains(&holder)
        {
            holders.push(holder);
            at = holder;
        }
        let mut part = State::default();
        for of in ids.iter().copied().chain(holders) {
            for field in self.fields_of(of) {
                let value = self.fields[&(of, field)].clone();
                part.fields.insert((of, field), value);
            }
        }
        for of in ids {
            for (paragraph, new) in self.paragraphs(of) {
                part.put(paragraph, new.clone());
            }
        }
        part
    }

    /// これだけをバージョンとして入れたもの。同じ端末のほかの画面も同じ中身を残したら1つになるように、番号は中身で
    /// 決める。
    pub(crate) fn copy(&self, by: Id, why: Why, at: u64) -> State {
        let mut copy = State::default();
        copy.keep(0, self, by, why, at);
        if let Some(snapshot) = copy.snapshots.remove(&0) {
            let id = hash(&pack(&(by, &snapshot.fields, &snapshot.texts)));
            copy.snapshots.insert(id, snapshot);
        }
        copy
    }

    /// `from` の全部を、バージョン `id` として残す。
    pub(crate) fn keep(&mut self, id: Id, from: &State, by: Id, why: Why, at: u64) {
        let fields = from.fields.iter().filter(|((_, field), _)| is_kept(*field));
        let mut texts = BTreeMap::new();
        for of in from.lines.keys() {
            let blob: Blob = from
                .paragraphs(*of)
                .map(|(id, p)| (id, p.order.clone(), p.text.clone()))
                .collect();
            let mut key = hash(&pack(&blob));
            // 番号が重なっても、違う文を同じものとして扱わない。
            while self.blobs.get(&key).is_some_and(|old| **old != blob) {
                key = key.wrapping_add(1);
            }
            self.blobs.entry(key).or_insert_with(|| Arc::new(blob));
            texts.insert(*of, key);
        }
        let snapshot = Snapshot {
            at,
            by,
            why,
            fields: fields.map(|(key, value)| (*key, value.clone())).collect(),
            texts,
        };
        self.snapshots.insert(id, Arc::new(snapshot));
    }

    pub(crate) fn forget(&mut self, id: Id) {
        if self.snapshots.remove(&id).is_some() {
            self.sweep();
        }
    }

    /// どのバージョンも使っていない文を捨てる。
    fn sweep(&mut self) {
        let used = self.snapshots.values().flat_map(|each| each.texts.values());
        let used: BTreeSet<u64> = used.copied().collect();
        self.blobs.retain(|key, _| used.contains(key));
    }

    pub(crate) fn carry(&mut self, id: Id, snapshot: &Arc<Snapshot>, blobs: &[(u64, Arc<Blob>)]) {
        if self.snapshots.contains_key(&id) {
            return;
        }
        // 番号が重なる違う文は、まず無い。あれば、付け直す。
        let mut snapshot = Snapshot::clone(snapshot);
        for (old, blob) in blobs {
            let mut key = *old;
            while self.blobs.get(&key).is_some_and(|each| each != blob) {
                key = key.wrapping_add(1);
            }
            self.blobs.entry(key).or_insert_with(|| blob.clone());
            for text in snapshot.texts.values_mut().filter(|text| *text == old) {
                *text = key;
            }
        }
        self.snapshots.insert(id, Arc::new(snapshot));
        self.drop_old(id);
    }

    /// オフラインで書いた分は、新しいものだけを残す。いま入れた `new` は、端末の時計が遅れていても残す。
    fn drop_old(&mut self, new: Id) {
        let offline = self
            .snapshots()
            .filter(|(_, each)| each.why == Why::Offline);
        let mut old: Vec<_> = offline.map(|(id, each)| (id == new, each.at, id)).collect();
        old.sort();
        for (.., id) in old.iter().rev().skip(MOST) {
            self.forget(*id);
        }
    }

    /// 作品の中身が同じか。バージョンは比べない。
    pub(crate) fn is_same(&self, other: &State) -> bool {
        let texts = |state: &State| -> Vec<_> {
            let all = state.paragraphs.iter();
            all.map(|(id, p)| (*id, p.of, p.order.clone(), p.text.clone()))
                .collect()
        };
        let fields = |state: &State| -> Vec<_> {
            let kept = state
                .fields
                .iter()
                .filter(|((_, field), _)| is_kept(*field));
            kept.map(|(key, value)| (*key, value.clone())).collect()
        };
        fields(self) == fields(other) && texts(self) == texts(other)
    }

    /// 送り直すときに、バージョンと一緒に送る文。
    pub(crate) fn blobs_of(&self, snapshot: &Snapshot) -> Vec<(u64, Arc<Blob>)> {
        let keys: BTreeSet<u64> = snapshot.texts.values().copied().collect();
        let blobs = keys
            .into_iter()
            .filter_map(|key| Some((key, self.blobs.get(&key)?.clone())));
        blobs.collect()
    }

    // --- 戻す ---

    /// `from` にあるもの `id` を、文も含めて写す。入っている章かフォルダが無ければ、それも写す。
    ///
    /// `only` なら、いまもあるものは、題名と文だけを替える。
    fn bring(&mut self, id: Id, from: &State, only: bool, (by, seq): (Id, u64)) {
        let lives = self.place(id).is_some();
        let stays = |field: Field| only && lives && !matches!(field, Field::Title | Field::Data);
        let old: Vec<_> = self.fields_of(id).filter(|f| is_kept(*f)).collect();
        for field in old.into_iter().filter(|field| !stays(*field)) {
            self.fields.remove(&(id, field));
        }
        self.fields.remove(&(id, Field::Erased));
        for field in from.fields_of(id).filter(|field| !stays(*field)) {
            let value = from.fields[&(id, field)].clone();
            self.fields.insert((id, field), value);
        }
        self.clear(id);
        for (paragraph, new) in from.paragraphs(id) {
            let new = Paragraph {
                by,
                seq,
                ..new.clone()
            };
            self.put(paragraph, new);
        }
        let parent = self.place(id).map(|(parent, _)| parent.clone());
        if let Some((parent, holder)) = parent.and_then(|p| Some((p.clone(), p.holder()?))) {
            if self.place(holder).is_none() && from.place(holder).is_some() {
                self.bring(holder, from, false, (by, seq));
            }
            self.revive(&parent);
        }
    }

    pub(crate) fn restore(&mut self, from: &State, only: Option<Id>, at: (Id, u64)) {
        if let Some(id) = only {
            if from.place(id).is_some() && !self.locked(id) {
                self.bring(id, from, true, at);
                // 章かフォルダなら、いまは無い中のものも戻す。
                for id in from.inside(id) {
                    if self.place(id).is_none() {
                        self.bring(id, from, true, at);
                    }
                }
            }
            return;
        }
        // ロックしたものと、それが入っている章は、いまのまま残す。
        let ids: Vec<Id> = self.ids().filter(|id| self.place(*id).is_some()).collect();
        let mut stays: BTreeSet<Id> = ids.iter().copied().filter(|id| self.locked(*id)).collect();
        let chapters = stays.iter().filter_map(|id| match self.place(*id) {
            Some((Parent::Node(chapter), _)) => Some(*chapter),
            _ => None,
        });
        let chapters: Vec<Id> = chapters.collect();
        for id in ids {
            if !stays.contains(&id) && !chapters.contains(&id) && from.place(id).is_none() {
                self.erase(id);
            }
        }
        stays.retain(|id| self.place(*id).is_some());
        for id in from.ids().filter(|id| !stays.contains(id)) {
            self.bring(id, from, false, at);
        }
    }
}
