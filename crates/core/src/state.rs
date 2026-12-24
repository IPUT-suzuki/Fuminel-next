//! 文書の中身と、変更を当てる決まり。

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::{Batch, Id, Op, Order};

/// 項目の種類。
///
/// 保存した中身を読めるように、足すときは終わりに足し、並べ替えたり消したりしない。[`Value`] と
/// [`Parent`] と [`Op`] も同じ。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Field {
    /// どこの何番目にあるか。これがあるものだけを、一覧に出す。
    Place,
    Title,
    /// 本文を書き換えられない。章に掛けると、中の話すべてに効く。
    Locked,
    Hidden,
    Pinned,
    /// ゴミ箱に入っている。値は、入れたときに出ていた名前。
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
    /// 完全に消した。ほかの端末から遅れて届いた変更で戻らないように、これだけを残す。
    Erased,
    /// 資料をまとめるカテゴリの名前。無ければ、どこにも入っていない。
    Category,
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
    /// 文書のいちばん上。本棚では作品、作品では章。
    Root,
    /// 章の中の話。
    Node(Id),
    /// プラグインのもの。中身はプラグインの id。
    Plugin(Arc<str>),
    /// 作品の資料。
    Materials,
}

/// 段落。同じ段落を2か所で書いて、まだどちらを残すか選んでいなければ、版がいくつもある。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paragraph {
    /// この段落のある話、資料、付箋。
    pub of: Id,
    pub order: Order,
    /// 初めのものが元からあった版で、後ろがぶつかって足された版。空にはしない。
    pub versions: Vec<Version>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    /// 最後に書いた端末。
    pub by: Id,
    /// 最後に書いた変更の番号。版を見分けるのにも使う。
    pub seq: u64,
    /// `None` は「段落が無い」という版。ロックした話に、あとから段落が届いたときにだけできる。
    pub text: Option<Arc<str>>,
}

impl Paragraph {
    /// 端末 `me` に見せる版。自分が書いた版があれば、それを見せ続ける。ロックしていれば、元の版を守る。
    pub fn shown(&self, me: Id, locked: bool) -> &Version {
        let mine = self.versions.iter().rfind(|version| version.by == me);
        mine.filter(|_| !locked).unwrap_or(&self.versions[0])
    }

    /// どれを残すか、まだ選んでいない。
    pub fn is_split(&self) -> bool {
        self.versions.len() > 1
    }
}

/// 選ばれなかった版。ゴミ箱に出す。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scrap {
    pub of: Id,
    pub text: Arc<str>,
}

fn scrap(scraps: &mut BTreeMap<(Id, u64), Scrap>, id: Id, of: Id, version: Version) {
    let Some(text) = version.text.filter(|text| !text.is_empty()) else {
        return;
    };
    // 同じ段落の同じ文を何度捨てても、1つだけ残す。
    let mut same = scraps.range((id, 0)..=(id, u64::MAX));
    if same.any(|(_, scrap)| scrap.of == of && scrap.text == text) {
        return;
    }
    let scrap = scraps.entry((id, version.seq));
    // 同じまとまりの中で2度捨てたら、どちらも残す。
    scrap
        .and_modify(|scrap| scrap.text = format!("{}\n{text}", scrap.text).into())
        .or_insert(Scrap { of, text });
}

/// 文書の中身。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub(crate) fields: BTreeMap<(Id, Field), Value>,
    pub(crate) paragraphs: BTreeMap<Id, Paragraph>,
    /// 段落の番号と、選ばれなかった版の番号ごと。
    pub(crate) scraps: BTreeMap<(Id, u64), Scrap>,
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

    /// 完全に消したもの。
    pub fn erased(&self, id: Id) -> bool {
        self.flag(id, Field::Erased)
    }

    /// 自分か、入っている章が、ゴミ箱にある。
    pub fn trashed(&self, id: Id) -> bool {
        let trashed = |id| self.text(id, Field::Trashed).is_some();
        let chapter = match self.place(id) {
            Some((Parent::Node(chapter), _)) => trashed(*chapter),
            _ => false,
        };
        chapter || trashed(id)
    }

    /// 項目を1つでも持つもの。
    fn ids(&self) -> impl Iterator<Item = Id> {
        let mut last = None;
        self.fields.keys().filter_map(move |(id, _)| {
            let new = last != Some(*id);
            last = Some(*id);
            new.then_some(*id)
        })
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

    /// 端末ごとの、1時間に書いた字数。
    pub fn wrote(&self) -> impl Iterator<Item = (u32, u64)> {
        self.fields
            .iter()
            .filter_map(|((_, field), value)| match (field, value) {
                (Field::Wrote(hour), Value::Number(count)) => Some((*hour, *count)),
                _ => None,
            })
    }

    /// 話そのものか、その章がロックされている。
    pub fn locked(&self, id: Id) -> bool {
        let chapter = match self.place(id) {
            Some((Parent::Node(chapter), _)) => self.flag(*chapter, Field::Locked),
            _ => false,
        };
        chapter || self.flag(id, Field::Locked)
    }

    pub fn paragraph(&self, id: Id) -> Option<&Paragraph> {
        self.paragraphs.get(&id)
    }

    /// 話か付箋の段落を、並び順に返す。
    pub fn paragraphs(&self, of: Id) -> impl Iterator<Item = (Id, &Paragraph)> {
        self.lines
            .get(&of)
            .into_iter()
            .flatten()
            .map(|(_, id)| (*id, &self.paragraphs[id]))
    }

    pub fn scraps(&self) -> impl Iterator<Item = ((Id, u64), &Scrap)> {
        self.scraps.iter().map(|(id, scrap)| (*id, scrap))
    }

    /// 端末 `by` の変更を、`seq` 番として当てる。
    pub fn apply(&mut self, batch: &Batch, by: Id, seq: u64) {
        for op in &batch.ops {
            self.apply_op(op, by, seq);
        }
    }

    pub(crate) fn apply_op(&mut self, op: &Op, by: Id, seq: u64) {
        // 同じまとまりの中で先に書いた版を指していれば、その番号に直す。
        let at = |base: u64| if base == Batch::SELF { seq } else { base };
        match op {
            Op::Set(id, Field::Erased, _) => self.erase(*id),
            Op::Set(id, ..) if self.erased(*id) => {}
            Op::Write { of, .. } if self.erased(*of) => {}
            Op::Drop { id, digest } => self.scraps.retain(|(paragraph, _), scrap| {
                paragraph != id || crate::replica::hash(scrap.text.as_bytes()) != *digest
            }),
            Op::Set(id, field, Some(value)) => {
                if let Value::Place(Parent::Node(chapter), _) = value {
                    self.revive(*chapter);
                }
                self.fields.insert((*id, *field), value.clone());
            }
            Op::Set(id, field, None) => {
                self.fields.remove(&(*id, *field));
            }
            Op::Write {
                id,
                of,
                order,
                base,
                text,
            } => self.write(*id, (*of, order), at(*base), text.as_ref(), by, seq),
            Op::Choose { id, keep, seen } => {
                let seen: Vec<_> = seen.iter().map(|seen| at(*seen)).collect();
                self.choose(*id, at(*keep), &seen);
            }
        }
    }

    /// 完全に消す。中身の順番によらず同じ結果になるように、消してよいかは当てるときに決める。
    ///
    /// ほかの端末がゴミ箱から戻していたり、ほかの端末が足した話が章に残っていたりすれば、消さない。
    fn erase(&mut self, id: Id) {
        let holds = |state: &Self, child| matches!(state.place(child), Some((Parent::Node(chapter), _)) if *chapter == id);
        if !self.trashed(id) || self.ids().any(|child| holds(self, child)) {
            return;
        }
        self.fields.retain(|(each, _), _| *each != id);
        for (_, paragraph) in self.lines.remove(&id).into_iter().flatten() {
            self.paragraphs.remove(&paragraph);
        }
        self.scraps.retain(|_, scrap| scrap.of != id);
        self.fields.insert((id, Field::Erased), Value::Flag(true));
    }

    /// 消した章に、ほかの端末が話を入れていた。話が見えなくならないように、章を戻す。
    fn revive(&mut self, chapter: Id) {
        if self.fields.remove(&(chapter, Field::Erased)).is_some() {
            let place = Value::Place(Parent::Root, Order::default());
            self.fields.insert((chapter, Field::Place), place);
        }
    }

    fn write(
        &mut self,
        id: Id,
        (of, order): (Id, &Order),
        base: u64,
        text: Option<&Arc<str>>,
        by: Id,
        seq: u64,
    ) {
        let new = |text: &Arc<str>| Version {
            by,
            seq,
            text: Some(text.clone()),
        };
        let locked = self.locked(of);
        let Some(paragraph) = self.paragraphs.get_mut(&id) else {
            // 消されていても、書いたほうを残す。
            let Some(text) = text else { return };
            let mut versions = vec![new(text)];
            if locked {
                let absent = Version {
                    by: 0,
                    seq: 0,
                    text: None,
                };
                versions.insert(0, absent);
            }
            self.put(
                id,
                Paragraph {
                    of,
                    order: order.clone(),
                    versions,
                },
            );
            return;
        };
        let versions = &mut paragraph.versions;
        // 書いた人が見ていた版。そのあとでほかの端末が書いていれば、もう無い。
        let mut seen = versions.iter().position(|version| version.seq == base);
        if locked {
            // ロックしたときの本文は変えない。自分が足した版だけは、書き続けられる。
            seen = seen.filter(|at| *at > 0 && versions[*at].by == by);
        }
        match (seen, text) {
            (Some(at), Some(text)) => {
                versions[at] = new(text);
                self.supersede(id, at);
            }
            (Some(at), None) => {
                versions.remove(at);
                if versions.iter().all(|version| version.text.is_none()) {
                    self.take(id);
                }
            }
            (None, Some(text)) => {
                if versions.iter().all(|v| v.text.as_ref() != Some(text)) {
                    versions.push(new(text));
                    let at = versions.len() - 1;
                    self.supersede(id, at);
                }
            }
            // 消すのと書くのがぶつかったら、書いたほうを残す。
            (None, None) => {}
        }
    }

    /// 版は番号で見分けるので、`at` 番目と同じまとまりで先に書いた版は、ゴミ箱に移す。
    ///
    /// 選んだあとで書き直したが、その間にほかの端末も書いていて選べなかった、というときにだけ起こる。
    fn supersede(&mut self, id: Id, at: usize) {
        let Some(paragraph) = self.paragraphs.get_mut(&id) else {
            return;
        };
        let seq = paragraph.versions[at].seq;
        let mut index = 0..;
        let old = paragraph
            .versions
            .extract_if(.., |version| index.next() != Some(at) && version.seq == seq);
        for version in old {
            scrap(&mut self.scraps, id, paragraph.of, version);
        }
    }

    /// `seen` の版のうち `keep` だけを残し、ほかはゴミ箱に移す。選んだ人が見ていない版は残す。
    ///
    /// `keep` がそのあとで書き換えられていたら、書き換えた版が残る。消されていたら、終わりの1つは残す。
    fn choose(&mut self, id: Id, keep: u64, seen: &[u64]) {
        let Some(paragraph) = self.paragraphs.get_mut(&id) else {
            return;
        };
        let gone = |version: &Version| version.seq != keep && seen.contains(&version.seq);
        if paragraph.versions.iter().all(gone) {
            return;
        }
        for version in paragraph.versions.extract_if(.., |version| gone(version)) {
            scrap(&mut self.scraps, id, paragraph.of, version);
        }
        if paragraph.versions.iter().all(|v| v.text.is_none()) {
            self.take(id);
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
