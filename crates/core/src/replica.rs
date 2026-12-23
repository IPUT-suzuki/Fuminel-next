//! 端末の中の、文書の写し。

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::Arc,
};

use serde::{Serialize, de::DeserializeOwned};

use crate::{Batch, Field, Id, Line, Op, Order, Paragraph, Parent, State, Value, text::join};

/// 送って、まだ番号が決まっていないまとまりで書いた版を指す番号。
const SENT: u64 = Batch::SELF - 1;
/// 残した中身の形の番号。読めなくなる変え方をしたら増やす。
const FORMAT: u8 = 1;

/// 残した中身を読めない。壊れているか、新しい Fuminel が書いた。
#[derive(Debug, PartialEq, Eq)]
pub struct Unreadable(pub String);

impl fmt::Display for Unreadable {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "読めない中身があります（{}）", self.0)
    }
}

impl std::error::Error for Unreadable {}

/// 端末の中の、文書の写し。
///
/// 番号の決まった変更だけを当てた「確定した中身」の上に、まだ番号の無い自分の変更を重ねて見せる。
/// 自分の変更は、送ってあるまとまり1つと、これから送るまとまりに分けて持つ。
pub struct Replica {
    /// この端末の番号。
    me: Id,
    confirmed: State,
    /// 確定した中身に当てた、終わりの変更の番号。
    seq: u64,
    sent: Option<Batch>,
    open: Batch,
    /// 確定した中身に、自分の変更を重ねたもの。
    view: State,
    /// 端末にまだ残していない部分の名前。
    dirty: BTreeSet<String>,
    /// 中身が変わるたびに増える。
    revision: u64,
    /// 話や付箋ごとの、文が変わったときの `revision`。
    texts: BTreeMap<Id, u64>,
}

impl Replica {
    pub fn new(me: Id) -> Self {
        Self {
            me,
            confirmed: State::default(),
            seq: 0,
            sent: None,
            open: Batch::default(),
            view: State::default(),
            dirty: BTreeSet::new(),
            revision: 0,
            texts: BTreeMap::new(),
        }
    }

    /// 見せる中身。
    pub fn state(&self) -> &State {
        &self.view
    }

    pub fn me(&self) -> Id {
        self.me
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// 中身が変わったかを見分ける番号。
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 話や付箋の文が変わったかを見分ける番号。
    pub fn text_revision(&self, of: Id) -> u64 {
        self.texts.get(&of).copied().unwrap_or_default()
    }

    // --- 読む ---

    /// 話や付箋の、見せる段落。
    pub fn lines(&self, of: Id) -> Vec<Line> {
        let locked = self.view.locked(of);
        self.view
            .paragraphs(of)
            .filter_map(|(id, paragraph)| {
                Some(Line {
                    id,
                    order: paragraph.order.clone(),
                    text: paragraph.shown(self.me, locked).text.clone()?,
                })
            })
            .collect()
    }

    /// 話や付箋の文。
    pub fn text(&self, of: Id) -> String {
        join(&self.lines(of))
    }

    /// どの版を残すか選んでいない段落のある、話や付箋。
    pub fn split(&self) -> impl Iterator<Item = (Id, &Paragraph)> {
        let paragraphs = self.view.paragraphs.iter();
        paragraphs
            .filter(|(_, paragraph)| paragraph.is_split())
            .map(|(id, paragraph)| (*id, paragraph))
    }

    // --- 書く ---

    /// 項目を書く。もう同じ値なら、何もしない。
    pub fn set(&mut self, id: Id, field: Field, value: Option<Value>) {
        if self.view.field(id, field) != value.as_ref() {
            self.write(Op::Set(id, field, value));
        }
    }

    /// `parent` の中の終わりに、新しいものを足す。
    pub fn add(&mut self, id: Id, parent: Parent) {
        let children = self.view.children();
        let last = children.get(&parent).and_then(|ids| ids.last());
        let last = last
            .and_then(|id| self.view.place(*id))
            .map(|(_, order)| order);
        let order = Order::between(last, None);
        self.set(id, Field::Place, Some(Value::Place(parent, order)));
    }

    /// `shown` を見せていた欄で、文が `text` になった。変わった段落だけを書き、欄が見せている段落を返す。
    ///
    /// 見せていたあとにほかの端末が書いた段落は、置き換えずに両方を残す。
    pub fn edit(&mut self, of: Id, shown: &[Line], text: &str) -> Vec<Line> {
        let texts: Vec<&str> = text.split('\n').collect();
        let same = |(line, text): &(&Line, &&str)| *line.text == ***text;
        let head = shown.iter().zip(&texts).take_while(same).count();
        let (old, new) = (&shown[head..], &texts[head..]);
        let tail = old
            .iter()
            .rev()
            .zip(new.iter().rev())
            .take_while(same)
            .count();
        let (old, after) = old.split_at(old.len() - tail);
        let new = &new[..new.len() - tail];

        let kept = old.len().min(new.len());
        let mut lines = shown[..head].to_vec();
        for (line, text) in old.iter().zip(new) {
            let mut line = line.clone();
            if *line.text != **text {
                let text: Arc<str> = (*text).into();
                self.write_line(of, &line, Some(text.clone()));
                line.text = text;
            }
            lines.push(line);
        }
        for line in &old[kept..] {
            self.write_line(of, line, None);
        }
        let orders = Order::spread(
            lines.last().map(|line| &line.order),
            after.first().map(|line| &line.order),
            new.len() - kept,
        );
        for (order, text) in orders.into_iter().zip(&new[kept..]) {
            let line = Line {
                id: crate::new_id(),
                order,
                text: (*text).into(),
            };
            self.write(Op::Write {
                id: line.id,
                of,
                order: line.order.clone(),
                base: 0,
                text: Some(line.text.clone()),
            });
            lines.push(line);
        }
        lines.extend_from_slice(after);
        lines
    }

    fn write_line(&mut self, of: Id, line: &Line, text: Option<Arc<str>>) {
        let locked = self.view.locked(of);
        let version = self
            .view
            .paragraph(line.id)
            .map(|paragraph| paragraph.shown(self.me, locked));
        // 見せていたあとに、ほかの端末が書いていれば、その版を見ていたことにしない。
        let base = version
            .filter(|version| version.by == self.me || version.text.as_ref() == Some(&line.text))
            .map_or(0, |version| version.seq);
        self.write(Op::Write {
            id: line.id,
            of,
            order: line.order.clone(),
            base,
            text,
        });
    }

    /// ぶつかった段落の版から、`keep` 番を選ぶ。いま見えているほかの版は、ゴミ箱に移す。
    pub fn choose(&mut self, id: Id, keep: u64) {
        if let Some(paragraph) = self.view.paragraph(id) {
            let seen = paragraph
                .versions
                .iter()
                .map(|version| version.seq)
                .collect();
            self.write(Op::Choose { id, keep, seen });
        }
    }

    fn write(&mut self, op: Op) {
        self.view.apply_op(&op, self.me, Batch::SELF);
        self.touch(&op);
        self.open.push(op);
        self.dirty.insert("open".into());
        // 選んだあとの書き込みは、選べたかどうかで結果が変わる。まとめたあとの変更で作り直す。
        if self.open.chooses() {
            self.replay(&BTreeSet::new());
        }
    }

    fn touch(&mut self, op: &Op) {
        self.revision += 1;
        let of = match op {
            Op::Write { of, .. } => Some(*of),
            Op::Choose { id, .. } => self.view.paragraph(*id).map(|paragraph| paragraph.of),
            // ロックすると、見せる版が変わる。
            Op::Set(id, Field::Locked, _) => {
                self.texts.values_mut().for_each(|at| *at = self.revision);
                Some(*id)
            }
            Op::Set(..) => None,
        };
        if let Some(of) = of {
            self.texts.insert(of, self.revision);
        }
    }

    // --- 番号を決める ---

    /// 送るまとまり。もう送ってあれば、番号が決まるまで同じものを返す。
    pub fn outgoing(&mut self) -> Option<&Batch> {
        if self.sent.is_none() && !self.open.is_empty() {
            self.sent = Some(std::mem::take(&mut self.open));
            self.dirty.extend(["sent".into(), "open".into()]);
            self.replay(&BTreeSet::new());
        }
        self.sent.as_ref()
    }

    /// 送ったまとまりが `seq` 番に決まった。
    pub fn acknowledge(&mut self, seq: u64) {
        let Some(sent) = self.sent.take() else { return };
        self.open.renumber(SENT, seq);
        self.dirty.extend(["sent".into(), "open".into()]);
        self.confirm(&sent, self.me, seq);
    }

    /// ほかの端末 `by` の変更が、`seq` 番として届いた。
    pub fn receive(&mut self, batch: &Batch, by: Id, seq: u64) {
        self.confirm(batch, by, seq);
    }

    /// クラウドにつながずに使うときに、自分の変更へ自分で番号を振る。
    pub fn settle(&mut self) {
        if self.outgoing().is_some() {
            self.acknowledge(self.seq + 1);
        }
    }

    fn confirm(&mut self, batch: &Batch, by: Id, seq: u64) {
        // 当てる前と後の、どちらの場所も残し直す。
        for op in &batch.ops {
            self.mark(op);
        }
        self.confirmed.apply(batch, by, seq);
        self.seq = seq;
        self.dirty.insert("meta".into());
        for op in &batch.ops {
            self.mark(op);
            self.touch(op);
        }
        let keys = batch.ops.iter().map(key).collect();
        self.replay(&keys);
    }

    /// 変更が当たる部分を、残し直すことにする。
    fn mark(&mut self, op: &Op) {
        let part = match op {
            Op::Set(_, Field::Wrote(hour), _) => wrote_part(*hour),
            Op::Set(..) => "fields".into(),
            Op::Write { of, .. } => text_part(*of),
            Op::Choose { id, .. } => {
                self.dirty.insert("scraps".into());
                match self.confirmed.paragraph(*id) {
                    Some(paragraph) => text_part(paragraph.of),
                    None => return,
                }
            }
        };
        self.dirty.insert(part);
    }

    /// `keys` と、自分の変更のある所の、見せる中身を作り直す。
    fn replay(&mut self, keys: &BTreeSet<Key>) {
        let mine = self
            .sent
            .iter()
            .chain([&self.open])
            .flat_map(|batch| &batch.ops);
        let mut keys = keys.clone();
        keys.extend(mine.map(key));
        for key in keys {
            match key {
                Key::Field(id, field) => match self.confirmed.field(id, field) {
                    Some(value) => {
                        self.view.fields.insert((id, field), value.clone());
                    }
                    None => {
                        self.view.fields.remove(&(id, field));
                    }
                },
                Key::Paragraph(id) => {
                    match self.confirmed.paragraph(id) {
                        Some(paragraph) => self.view.put(id, paragraph.clone()),
                        None => self.view.take(id),
                    }
                    let range = (id, 0)..=(id, u64::MAX);
                    self.view.scraps.retain(|key, _| !range.contains(key));
                    let scraps = self.confirmed.scraps.range(range);
                    self.view
                        .scraps
                        .extend(scraps.map(|(key, scrap)| (*key, scrap.clone())));
                }
            }
        }
        if let Some(sent) = &self.sent {
            self.view.apply(sent, self.me, SENT);
        }
        self.view.apply(&self.open, self.me, Batch::SELF);
    }

    // --- 端末に残す ---

    /// まだ端末に残していない変更がある。
    pub fn is_dirty(&self) -> bool {
        !self.dirty.is_empty()
    }

    /// 前に呼んでから変わった部分の、名前と中身。`None` は消す。残せなかったら [`Self::mark_dirty`] で戻す。
    pub fn take_dirty(&mut self) -> Vec<(String, Option<Vec<u8>>)> {
        let names = std::mem::take(&mut self.dirty);
        names
            .into_iter()
            .map(|name| {
                let bytes = self.part(&name);
                (name, bytes)
            })
            .collect()
    }

    pub fn mark_dirty(&mut self, names: impl IntoIterator<Item = String>) {
        self.dirty.extend(names);
    }

    fn part(&self, name: &str) -> Option<Vec<u8>> {
        let state = &self.confirmed;
        match name.split_at_checked(1)? {
            _ if name == "meta" => Some(pack(&self.seq)),
            _ if name == "sent" => self.sent.as_ref().map(pack),
            _ if name == "open" => (!self.open.is_empty()).then(|| pack(&self.open)),
            _ if name == "fields" => {
                let fields = state.fields.iter();
                let fields = fields.filter(|((_, field), _)| !matches!(field, Field::Wrote(_)));
                Some(pack(&fields.collect::<Vec<_>>()))
            }
            _ if name == "scraps" => Some(pack(&state.scraps)),
            ("w", _) => {
                let wrote = state.fields.iter().filter(|((_, field), _)| {
                    matches!(field, Field::Wrote(hour) if wrote_part(*hour) == name)
                });
                Some(pack(&wrote.collect::<Vec<_>>()))
            }
            ("p", of) => {
                let of = Id::from_str_radix(of, 16).ok()?;
                let paragraphs: Vec<_> = state.paragraphs(of).collect();
                (!paragraphs.is_empty()).then(|| pack(&paragraphs))
            }
            _ => None,
        }
    }

    /// 残しておいた部分から作る。何も無ければ空になる。
    pub fn load(
        me: Id,
        parts: impl IntoIterator<Item = (String, Vec<u8>)>,
    ) -> Result<Self, Unreadable> {
        let mut replica = Self::new(me);
        for (name, bytes) in parts {
            replica.read(&name, &bytes).ok_or(Unreadable(name))?;
        }
        replica.confirmed.index();
        replica.view = replica.confirmed.clone();
        replica.replay(&BTreeSet::new());
        Ok(replica)
    }

    fn read(&mut self, name: &str, bytes: &[u8]) -> Option<()> {
        let state = &mut self.confirmed;
        match name.split_at_checked(1)? {
            _ if name == "meta" => self.seq = unpack(bytes)?,
            _ if name == "sent" => self.sent = Some(unpack(bytes)?),
            _ if name == "open" => self.open = unpack(bytes)?,
            _ if name == "scraps" => state.scraps = unpack(bytes)?,
            _ if name == "fields" => state.fields.extend(unpack::<Vec<_>>(bytes)?),
            ("w", _) => state.fields.extend(unpack::<Vec<_>>(bytes)?),
            ("p", _) => {
                let paragraphs: Vec<(Id, Paragraph)> = unpack(bytes)?;
                // 版の無い段落は作らないので、あれば壊れている。
                if paragraphs.iter().any(|(_, p)| p.versions.is_empty()) {
                    return None;
                }
                state.paragraphs.extend(paragraphs);
            }
            _ => return None,
        }
        Some(())
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Field(Id, Field),
    Paragraph(Id),
}

fn key(op: &Op) -> Key {
    match op {
        Op::Set(id, field, _) => Key::Field(*id, *field),
        Op::Write { id, .. } | Op::Choose { id, .. } => Key::Paragraph(*id),
    }
}

fn text_part(of: Id) -> String {
    format!("p{of:016x}")
}

/// 書いた字数は、月ごとに分けて残す。
fn wrote_part(hour: u32) -> String {
    format!("w{:06}", hour / 10_000)
}

pub(crate) fn pack(value: &impl Serialize) -> Vec<u8> {
    postcard::to_extend(value, vec![FORMAT]).expect("メモリに書くだけなので失敗しない")
}

pub(crate) fn unpack<T: DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    let bytes = bytes.strip_prefix(&[FORMAT])?;
    postcard::from_bytes(bytes).ok()
}

#[cfg(test)]
mod tests;
