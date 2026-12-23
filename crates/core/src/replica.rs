//! 端末の中の、文書の写し。

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::Arc,
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{Batch, Field, Id, Line, Op, Order, Paragraph, Parent, State, Value, text::join};

/// 送って、まだ番号が決まっていないまとまりで書いた版を指す番号。
const SENT: u64 = Batch::SELF - 1;
/// 残した中身の形の番号。読めなくなる変え方をしたら増やす。
const FORMAT: u8 = 1;

/// 残す部分の、名前と中身。`None` は消す。
pub type Part = (String, Option<Vec<u8>>);

/// 端末ごとの、最後に当てた変更のまとまり。同じまとまりを2度当てないために使う。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Last {
    /// その端末で何番目のまとまりか。
    count: u64,
    seq: u64,
    /// 中身の照合値。端末の中身が前の状態に戻ると、同じ番号で違うまとまりができる。
    digest: u64,
}

/// クラウドに置いてある、中身の部分との違い。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Cloud {
    /// クラウドの部分は、この番号までの変更を当てたもの。
    base: u64,
    /// `base` のあとで変わった部分の名前と、最後に変えた変更の番号。
    changed: BTreeMap<String, u64>,
}

/// 届いた変更の番号が、続きになっていない。間のものを取り直す。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gap;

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
    lasts: BTreeMap<Id, Last>,
    cloud: Cloud,
    /// 確定した中身に、自分の変更を重ねたもの。
    view: State,
    /// 端末にまだ残していない部分の名前。
    dirty: BTreeSet<String>,
    /// 端末にまだ残し終えていない、利用者の変更。
    unsaved: Vec<Unsaved>,
    /// `unsaved` の初めから、いま残している途中のものの数。
    saving: usize,
    /// 中身が変わるたびに増える。
    revision: u64,
    /// 話や付箋ごとの、文が変わったときの `revision`。
    texts: BTreeMap<Id, u64>,
}

/// 端末に残し終えていない変更。同じ端末のほかの画面が先に残したら、その上に重ね直す。
#[derive(Clone)]
struct Unsaved {
    op: Op,
    /// 書いたときに見えていた、同じ段落の版の番号と文。番号は重ね直すと変わるので、文で見分ける。
    seen: Vec<(u64, Option<Arc<str>>)>,
}

impl Replica {
    pub fn new(me: Id) -> Self {
        Self {
            me,
            confirmed: State::default(),
            seq: 0,
            sent: None,
            open: Batch::default(),
            lasts: BTreeMap::new(),
            cloud: Cloud::default(),
            view: State::default(),
            dirty: BTreeSet::new(),
            unsaved: Vec::new(),
            saving: 0,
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
        self.keep_unsaved(&op);
        self.stack(op);
    }

    /// 残し終えるまで、変更を覚えておく。打ち続けているときは、1つにまとめる。
    fn keep_unsaved(&mut self, op: &Op) {
        let seen: Vec<_> = match op {
            Op::Write { id, .. } | Op::Choose { id, .. } => {
                let versions = self.view.paragraph(*id).map(|p| &p.versions);
                let versions = versions.into_iter().flatten();
                versions.map(|v| (v.seq, v.text.clone())).collect()
            }
            Op::Set(..) => Vec::new(),
        };
        let last = self.unsaved[self.saving..].last_mut();
        match (last.map(|last| &mut last.op), op) {
            (Some(Op::Set(id, field, value)), Op::Set(new_id, new_field, new))
                if (*id, *field) == (*new_id, *new_field) =>
            {
                value.clone_from(new);
            }
            (
                Some(Op::Write { id, text, .. }),
                Op::Write {
                    id: new_id,
                    base,
                    text: new,
                    ..
                },
            ) if id == new_id && text.is_some() && seen.contains(&(*base, text.clone())) => {
                text.clone_from(new);
            }
            _ => self.unsaved.push(Unsaved {
                op: op.clone(),
                seen,
            }),
        }
    }

    /// 送る前の変更に加える。
    fn stack(&mut self, op: Op) {
        self.view.apply_op(&op, self.me, Batch::SELF);
        self.touch(&op);
        let key = key(&op);
        self.open.push(op);
        self.dirty.insert("open".into());
        // 選んだあとに書いたときなど、同じ段落に変更がいくつもあると、前の変更が当たったかどうかで結果が変わる。
        // まとめたあとの変更で作り直す。
        if self
            .open
            .ops
            .iter()
            .filter(|op| self::key(op) == key)
            .count()
            > 1
        {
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

    /// 送るまとまりと、それがこの端末の何番目か。もう送ってあれば、番号が決まるまで同じものを返す。
    pub fn outgoing(&mut self) -> Option<(u64, &Batch)> {
        if self.sent.is_none() && !self.open.is_empty() {
            self.sent = Some(std::mem::take(&mut self.open));
            self.dirty.extend(["sent".into(), "open".into()]);
            self.replay(&BTreeSet::new());
        }
        let count = self.next_count(self.me);
        self.sent.as_ref().map(|sent| (count, sent))
    }

    /// 送ったか、これから送ると決めたまとまりがある。
    pub fn sent(&self) -> Option<&Batch> {
        self.sent.as_ref()
    }

    /// まだ番号の決まっていない、自分の変更がある。
    pub fn is_pending(&self) -> bool {
        self.sent.is_some() || !self.open.is_empty()
    }

    /// これから送るまとまりにある変更の数。
    pub fn open_len(&self) -> usize {
        self.open.len()
    }

    /// 端末 `by` が次に送るまとまりの番号。
    fn next_count(&self, by: Id) -> u64 {
        self.lasts.get(&by).map_or(0, |last| last.count) + 1
    }

    /// 送ったまとまりが `seq` 番に決まった。
    pub fn acknowledge(&mut self, seq: u64) -> Result<(), Gap> {
        if seq != self.seq + 1 {
            return Err(Gap);
        }
        let sent = self.sent.take().ok_or(Gap)?;
        self.open.renumber(SENT, seq);
        self.dirty.extend(["sent".into(), "open".into()]);
        self.confirm(&sent, self.me, seq);
        Ok(())
    }

    /// 端末 `by` の `count` 番目の変更が、`seq` 番として届いた。
    pub fn receive(&mut self, batch: &Batch, by: Id, count: u64, seq: u64) -> Result<(), Gap> {
        if seq != self.seq + 1 || count != self.next_count(by) {
            return Err(Gap);
        }
        // 番号が決まったという返事を、受け取れていなかった。
        if by == self.me && self.sent.as_ref() == Some(batch) {
            return self.acknowledge(seq);
        }
        self.confirm(batch, by, seq);
        Ok(())
    }

    fn confirm(&mut self, batch: &Batch, by: Id, seq: u64) {
        // 当てる前と後の、どちらの場所も残し直す。
        let mut parts: BTreeSet<String> =
            batch.ops.iter().filter_map(|op| self.part_of(op)).collect();
        // 捨てたものは増えるだけなので、長さで分かる。
        let scrapped = |state: &State| state.scraps().map(|(_, s)| s.text.len()).sum::<usize>();
        let before = scrapped(&self.confirmed);
        self.confirmed.apply(batch, by, seq);
        parts.extend(batch.ops.iter().filter_map(|op| self.part_of(op)));
        if scrapped(&self.confirmed) != before {
            parts.insert("scraps".into());
        }
        let last = Last {
            count: self.next_count(by),
            seq,
            digest: digest(batch),
        };
        self.lasts.insert(by, last);
        parts.insert("lasts".into());
        self.seq = seq;
        if seq > self.cloud.base {
            let changed = parts.iter().map(|part| (part.clone(), seq));
            self.cloud.changed.extend(changed);
        }
        self.dirty.extend(parts);
        self.dirty.extend(["meta".into(), "cloud".into()]);
        for op in &batch.ops {
            self.touch(op);
        }
        let keys = batch.ops.iter().map(key).collect();
        self.replay(&keys);
    }

    /// 変更が当たる部分の名前。
    fn part_of(&self, op: &Op) -> Option<String> {
        Some(match op {
            Op::Set(_, Field::Wrote(hour), _) => wrote_part(*hour),
            Op::Set(..) => "fields".into(),
            Op::Write { of, .. } => text_part(*of),
            Op::Choose { id, .. } => text_part(self.confirmed.paragraph(*id)?.of),
        })
    }

    // --- クラウドの部分 ---

    /// クラウドの部分が、何番までの変更を当てたものか。
    pub fn base(&self) -> u64 {
        self.cloud.base
    }

    /// クラウドの部分をいまの確定した中身に替えるときに、送る部分。`None` は消す。
    pub fn snapshot(&self) -> Vec<Part> {
        let names = self.cloud.changed.keys();
        names.map(|name| (name.clone(), self.part(name))).collect()
    }

    /// クラウドの部分が、`seq` 番までの変更を当てたものに替わった。
    pub fn rebased(&mut self, seq: u64) {
        if seq > self.cloud.base {
            self.cloud.base = seq;
            self.cloud.changed.retain(|_, changed| *changed > seq);
            self.dirty.insert("cloud".into());
        }
    }

    /// 長く離れていて、変更の続きがもう無いときに、クラウドの部分に合わせる。
    ///
    /// `parts` は、いまの番号より後で変わった部分のすべて。まだ送っていない自分の変更は、その上に重ねる。
    pub fn adopt(
        &mut self,
        seq: u64,
        parts: impl IntoIterator<Item = Part>,
    ) -> Result<(), Unreadable> {
        if seq <= self.seq {
            return Ok(());
        }
        let before = (self.confirmed.clone(), self.lasts.clone());
        self.revision += 1;
        for (name, bytes) in parts {
            self.clear(&name);
            if let Some(bytes) = bytes
                && (is_local(&name) || self.read(&name, &bytes).is_none())
            {
                (self.confirmed, self.lasts) = before;
                return Err(Unreadable(name));
            }
            if let Some(of) = name.strip_prefix('p') {
                let of = Id::from_str_radix(of, 16).unwrap_or_default();
                self.texts.insert(of, self.revision);
            }
            self.dirty.insert(name);
        }
        self.confirmed.index();
        self.seq = seq;
        self.cloud = Cloud {
            base: seq,
            changed: BTreeMap::new(),
        };
        self.dirty.extend(["meta".into(), "cloud".into()]);
        // 送ったまとまりが、もう入っていることがある。
        if let (Some(sent), Some(last)) = (&self.sent, self.lasts.get(&self.me))
            && last.digest == digest(sent)
            && before.1.get(&self.me).map_or(0, |last| last.count) + 1 == last.count
        {
            self.open.renumber(SENT, last.seq);
            self.sent = None;
            self.dirty.extend(["sent".into(), "open".into()]);
        }
        self.show_all();
        Ok(())
    }

    /// クラウドの部分 `parts` が、手元の中身の続きではない。
    ///
    /// クラウドが前の状態に戻ったあとで、ほかの端末が書き進めると起きる。そのまま合わせると、手元の文が消える。
    pub fn is_forked(&self, parts: &[Part]) -> bool {
        let found = parts.iter().find(|(name, _)| name == "lasts");
        let lasts = found.and_then(|(_, bytes)| unpack(bytes.as_deref()?));
        let theirs: BTreeMap<Id, Last> = lasts.unwrap_or_default();
        self.lasts.iter().any(|(by, mine)| {
            theirs.get(by).is_none_or(|theirs| {
                theirs.count < mine.count
                    || theirs.count == mine.count && theirs.digest != mine.digest
            })
        })
    }

    /// 部分 `name` にあるものを、確定した中身から外す。
    fn clear(&mut self, name: &str) {
        let state = &mut self.confirmed;
        match name.split_at_checked(1) {
            _ if name == "fields" => state
                .fields
                .retain(|(_, field), _| matches!(field, Field::Wrote(_))),
            _ if name == "scraps" => state.scraps.clear(),
            _ if name == "lasts" => self.lasts.clear(),
            _ if name == "sent" => self.sent = None,
            _ if name == "open" => self.open = Batch::default(),
            Some(("w", _)) => state.fields.retain(
                |(_, field), _| !matches!(field, Field::Wrote(hour) if wrote_part(*hour) == name),
            ),
            Some(("p", of)) => {
                let of = Id::from_str_radix(of, 16).unwrap_or_default();
                state.paragraphs.retain(|_, paragraph| paragraph.of != of);
            }
            _ => {}
        }
    }

    /// 見せる中身を、すべて作り直す。
    fn show_all(&mut self) {
        self.view = self.confirmed.clone();
        self.replay(&BTreeSet::new());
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

    /// 前に呼んでから変わった部分の名前と中身と、そこに入れた利用者の変更の数。中身が `None` なら消す。
    ///
    /// 残せたら [`Self::saved`] に数を渡し、残せなかったら [`Self::mark_dirty`] で戻す。
    pub fn take_dirty(&mut self) -> (Vec<Part>, usize) {
        let names = std::mem::take(&mut self.dirty);
        let parts = names.into_iter().map(|name| {
            let bytes = self.part(&name);
            (name, bytes)
        });
        let parts = parts.collect();
        let count = self.unsaved.len() - self.saving;
        self.saving = self.unsaved.len();
        (parts, count)
    }

    pub fn saved(&mut self, count: usize) {
        self.unsaved.drain(..count);
        self.saving -= count;
    }

    pub fn mark_dirty(&mut self, names: impl IntoIterator<Item = String>) {
        self.dirty.extend(names);
        self.saving = 0;
    }

    /// 同じ端末のほかの画面が、部分 `parts` を残した。それに合わせ、まだ残していない利用者の変更を重ね直す。
    ///
    /// 手元で進めた部分がほかにもあると、これだけでは合わせられない。`false` を返すので、残してあるものを
    /// すべて読んで [`Self::reload`] に渡す。
    pub fn follow(&mut self, parts: &[Part]) -> bool {
        let is_told = |name: &String| parts.iter().any(|(told, _)| told == name);
        if !self.dirty.iter().all(is_told) {
            return false;
        }
        let before: Vec<Id> = self.view.lines.keys().copied().collect();
        for (name, bytes) in parts {
            self.clear(name);
            if let Some(bytes) = bytes
                && self.read(name, bytes).is_none()
            {
                return false;
            }
        }
        self.confirmed.index();
        self.stack_again(before);
        true
    }

    /// 端末に残してある部分のすべてに合わせ、まだ残していない利用者の変更を重ね直す。
    ///
    /// クラウドとのやり取りで進めた分は、残していなければ戻る。続きをもう一度受け取ればよい。
    pub fn reload(
        &mut self,
        parts: impl IntoIterator<Item = (String, Vec<u8>)>,
    ) -> Result<(), Unreadable> {
        let before = self.view.lines.keys().copied().collect();
        let new = Self::load(self.me, parts)?;
        let old = std::mem::replace(self, new);
        self.unsaved = old.unsaved;
        self.revision = old.revision;
        self.texts = old.texts;
        self.stack_again(before);
        Ok(())
    }

    /// 残っていたものの上に、残していない利用者の変更を重ねる。`before` は、前に文のあった話や付箋。
    fn stack_again(&mut self, before: Vec<Id>) {
        self.dirty.clear();
        self.saving = 0;
        self.show_all();
        self.revision += 1;
        let of = before.iter().chain(self.view.lines.keys());
        let texts: BTreeSet<Id> = of.chain(self.texts.keys()).copied().collect();
        self.texts = texts.into_iter().map(|of| (of, self.revision)).collect();
        for Unsaved { mut op, seen } in self.unsaved.clone() {
            // 書いたときに見えていた版の、いまの番号。ほかの画面が書き替えていれば、もう無い。
            let versions = match &op {
                Op::Write { id, .. } | Op::Choose { id, .. } => self.view.paragraph(*id),
                Op::Set(..) => None,
            };
            let versions = versions.map(|paragraph| &paragraph.versions);
            let now = |seq: u64| {
                let (_, text) = seen.iter().find(|(at, _)| *at == seq)?;
                let mut versions = versions?.iter().rev();
                Some(versions.find(|version| version.text == *text)?.seq)
            };
            match &mut op {
                Op::Set(..) => {}
                Op::Write { base, .. } => *base = now(*base).unwrap_or(0),
                Op::Choose { keep, seen, .. } => {
                    // 残すと決めた版が書き替えられていたら、もう一度選んでもらう。
                    let Some(kept) = now(*keep) else { continue };
                    *keep = kept;
                    *seen = seen.iter().filter_map(|seq| now(*seq)).collect();
                }
            }
            self.stack(op);
        }
    }

    fn part(&self, name: &str) -> Option<Vec<u8>> {
        let state = &self.confirmed;
        match name.split_at_checked(1)? {
            _ if name == "meta" => Some(pack(&self.seq)),
            _ if name == "cloud" => Some(pack(&self.cloud)),
            _ if name == "lasts" => Some(pack(&self.lasts)),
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
        replica.show_all();
        // クラウドにつなぐ前に残したもの。
        if replica.seq > 0 && replica.lasts.is_empty() {
            replica.restart();
        }
        Ok(replica)
    }

    /// すべてを、これから送る変更に直す。クラウドには、まだ何も無いものとして扱う。
    ///
    /// クラウドにつなぐ前の Fuminel が残したものと、クラウドの中身が前の状態に戻っていたときに使う。
    /// クラウドに同じものがあれば、重ねても増えない。
    pub fn restart(&mut self) {
        // まだ送っていない変更も、見せている中身に入っている。
        self.dirty.extend(self.part_names());
        self.sent = None;
        self.open = Batch::default();
        let state = std::mem::take(&mut self.view);
        self.confirmed = State::default();
        self.lasts.clear();
        self.cloud = Cloud::default();
        for ((id, field), value) in &state.fields {
            // 初めからロックしてあると、本文を足せない。
            if *field != Field::Locked {
                self.open.push(Op::Set(*id, *field, Some(value.clone())));
            }
        }
        for (id, paragraph) in &state.paragraphs {
            for version in paragraph.versions.iter().filter(|v| v.text.is_some()) {
                self.open.push(Op::Write {
                    id: *id,
                    of: paragraph.of,
                    order: paragraph.order.clone(),
                    base: 0,
                    text: version.text.clone(),
                });
            }
        }
        for ((id, field), value) in &state.fields {
            if *field == Field::Locked {
                self.open.push(Op::Set(*id, *field, Some(value.clone())));
            }
        }
        // 捨てたものは、同じ段落に2度書いて、もう一度捨てる。
        for scrap in state.scraps.values() {
            let id = crate::new_id();
            for (base, text) in [
                (0, Some(scrap.text.clone())),
                (0, Some("".into())),
                (Batch::SELF, None),
            ] {
                self.open.ops.push(Op::Write {
                    id,
                    of: scrap.of,
                    order: Order::default(),
                    base,
                    text,
                });
            }
        }
        self.seq = 0;
        let local = ["meta", "cloud", "sent", "open"];
        self.dirty.extend(local.map(String::from));
        self.revision += 1;
        let revision = self.revision;
        let texts = state.paragraphs.values().map(|p| (p.of, revision));
        self.texts.extend(texts);
        self.show_all();
    }

    /// クラウドにも置く部分のうち、いまあるものの名前。
    pub fn part_names(&self) -> BTreeSet<String> {
        let state = &self.confirmed;
        let fields = state.fields.keys().map(|(_, field)| match field {
            Field::Wrote(hour) => wrote_part(*hour),
            _ => "fields".into(),
        });
        let texts = state.lines.keys().map(|of| text_part(*of));
        let others = ["fields", "scraps", "lasts"].map(String::from);
        fields.chain(texts).chain(others).collect()
    }

    fn read(&mut self, name: &str, bytes: &[u8]) -> Option<()> {
        let state = &mut self.confirmed;
        match name.split_at_checked(1)? {
            _ if name == "meta" => self.seq = unpack(bytes)?,
            _ if name == "cloud" => self.cloud = unpack(bytes)?,
            _ if name == "lasts" => self.lasts = unpack(bytes)?,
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

/// 端末にだけ残す部分か。
fn is_local(name: &str) -> bool {
    matches!(name, "meta" | "cloud" | "sent" | "open")
}

/// まとまりの中身の照合値（FNV-1a）。偽物を見つけるのは暗号の仕事で、ここでは取り違えだけを見つける。
fn digest(batch: &Batch) -> u64 {
    pack(batch)
        .iter()
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
        })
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
