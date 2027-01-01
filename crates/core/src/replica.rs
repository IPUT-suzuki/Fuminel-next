//! 端末の中の、文書の写し。

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::Arc,
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    Batch, Draft, Field, Id, Line, Op, Order, Parent, State, Value, Why,
    draft::Drafts,
    snapshot::{Blob, Snapshot},
    text::join,
};

/// 送って、まだ番号が決まっていないまとまりで書いた段落を指す番号。
const SENT: u64 = Batch::SELF - 1;

/// 送る順番を待っている `at` 番目のまとまりで書いた段落を指す番号。
fn queued(at: usize) -> u64 {
    SENT - 1 - at as u64
}

/// 残した中身の形の番号。読めなくなる変え方をしたら増やす。
const FORMAT: u8 = 3;

/// 画面ごとに、利用者の変更を何個目まで残したかを残す名前の頭。ほかの画面が代わりに残したことも、これで分かる。
pub const MARK: &str = "mark-";
/// 控えの形の番号。
const DRAFT: u8 = 4;

/// すべてを送り直すときの、1つのまとまりの大きさの目安。一度に送れる大きさより、小さくしておく。
const PIECE: usize = if cfg!(test) { 1 << 10 } else { 8 << 20 };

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

/// 消したものの写し。消した直後に元に戻すときに使い、残さない。
#[derive(Clone, Debug)]
pub struct Deleted {
    pub id: Id,
    from: Arc<Snapshot>,
    blobs: Vec<(u64, Arc<Blob>)>,
}

/// 届いた変更の番号が、続きになっていない。間のものを取り直す。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gap;

/// 同じ親の中での、置く所。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    Before(Id),
    After(Id),
    End,
}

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
/// 自分の変更は、送ってあるまとまり1つと、順番を待っているまとまりと、いま書き足しているまとまりに分けて持つ。
#[derive(Clone)]
pub struct Replica {
    /// この端末の番号。
    me: Id,
    confirmed: State,
    /// 確定した中身に当てた、終わりの変更の番号。
    seq: u64,
    sent: Option<Batch>,
    /// 書き足すのを終えて、送る順番を待っているまとまり。
    ///
    /// バージョンを残す、消す、戻すといった、広い所に効く変更のあとで区切る。
    closed: Vec<Batch>,
    open: Batch,
    lasts: BTreeMap<Id, Last>,
    cloud: Cloud,
    /// クラウドから受け取った終わりのまとまりの、番号と照合値。クラウドが前の状態に戻ったことを見分ける。
    trace: (u64, [u8; 8]),
    /// 確定した中身に、自分の変更を重ねたもの。
    view: State,
    /// `view` に自分の変更を重ねた場所。変更をまとめて無くなっても、次に作り直すときに元に戻す。
    laid: BTreeSet<Key>,
    /// `view` に重ねた変更が、書いてある所のほかも変えた。
    wide: bool,
    /// ほかの端末が書いている途中の文。`view` には入れない。
    drafts: Drafts,
    /// 端末にまだ残していない部分の名前。
    dirty: BTreeSet<String>,
    /// いまの時刻（1970年からのミリ秒）。書く前に [`Self::set_now`] で合わせる。
    now: u64,
    /// この画面の番号。
    screen: Id,
    /// 画面ごとに、利用者の変更を何個目まで受け取ったか。端末に残っているものも、`unsaved` にあるものも数える。
    known: BTreeMap<Id, u64>,
    /// 端末にまだ残し終えていない、利用者の変更。ほかの画面の控えから引き取ったものも入る。
    unsaved: Vec<Unsaved>,
    /// `unsaved` の初めから、いま残している途中のものの数。
    saving: usize,
    /// 中身が変わるたびに増える。
    revision: u64,
    /// 話や付箋ごとの、文が変わったときの `revision`。
    texts: BTreeMap<Id, u64>,
    /// この画面が終わりに足した段落。その後ろに足すものは、続きとして並べる。
    added: Option<Id>,
}

/// 端末に残し終えていない変更。同じ端末のほかの画面が先に残したら、その上に重ね直す。
#[derive(Clone, Serialize, Deserialize)]
struct Unsaved {
    /// 書いた画面と、その画面の何個目の変更か。どの画面が残しても、同じ変更を2度重ねない。
    from: (Id, u64),
    op: Op,
    /// 書いたときに見えていた、同じ段落の番号と文。番号は重ね直すと変わるので、文で見分ける。
    /// 書いた字数なら、足す前の字数を番号の所に持つ。重ね直すときは、足した分だけを足す。
    seen: Vec<(u64, Option<Arc<str>>)>,
    /// 控えたか、引き取ったもの。ほかの画面が持っているかもしれないので、もう書き替えない。
    #[serde(skip)]
    fixed: bool,
}

impl Replica {
    pub fn new(me: Id) -> Self {
        Self {
            me,
            confirmed: State::default(),
            seq: 0,
            sent: None,
            closed: Vec::new(),
            open: Batch::default(),
            lasts: BTreeMap::new(),
            trace: Default::default(),
            cloud: Cloud::default(),
            view: State::default(),
            laid: BTreeSet::new(),
            wide: false,
            drafts: Drafts::default(),
            dirty: BTreeSet::new(),
            now: 0,
            screen: crate::new_id(),
            known: BTreeMap::new(),
            unsaved: Vec::new(),
            saving: 0,
            revision: 0,
            texts: BTreeMap::new(),
            added: None,
        }
    }

    /// 見せる中身。
    pub fn state(&self) -> &State {
        &self.view
    }

    pub fn me(&self) -> Id {
        self.me
    }

    /// この画面の番号を決める。書く前に呼ぶ。
    pub fn set_screen(&mut self, screen: Id) {
        self.screen = screen;
    }

    pub fn set_now(&mut self, now: u64) {
        self.now = self.now.max(now);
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

    /// 話や付箋の、見せる段落。ほかの端末が書いている途中の文も重ねる。
    pub fn lines(&self, of: Id) -> Vec<Line> {
        let locked = self.view.locked(of);
        let mut drafts = match locked || self.view.erased(of) {
            true => BTreeMap::new(),
            false => self.drafts.of(of),
        };
        let paragraphs = self.view.paragraphs(of).filter_map(|(id, paragraph)| {
            let draft = drafts.remove(&id);
            let draft = draft.filter(|(by, draft)| draft.covers(paragraph, *by, self.seq));
            let text = match draft {
                Some((_, draft)) => draft.text.clone()?,
                None => paragraph.text.clone(),
            };
            Some(Line {
                id,
                order: paragraph.order.clone(),
                text,
            })
        });
        let mut lines: Vec<Line> = paragraphs.collect();
        // 残っているのは、この端末にはまだ無い段落。番号の決まった段落が無ければ、消されている。
        let new = drafts.into_values().filter(|(_, draft)| draft.base == 0);
        let new = new.filter_map(|(_, draft)| {
            Some(Line {
                id: draft.id,
                order: draft.order.clone(),
                text: draft.text.clone()?,
            })
        });
        let count = lines.len();
        lines.extend(new);
        if lines.len() > count {
            lines.sort_by(|a, b| (&a.order, a.id).cmp(&(&b.order, b.id)));
        }
        lines
    }

    /// 話や付箋の文。
    pub fn text(&self, of: Id) -> String {
        join(&self.lines(of))
    }

    // --- 仮の文 ---

    /// まだ番号の決まっていない、自分が書いた段落の、いまの文。ほかの端末に、仮の文として見せる。
    pub fn drafts(&self) -> Vec<Draft> {
        let batches = self.sent.iter().chain(&self.closed).chain([&self.open]);
        let mut drafts = BTreeMap::new();
        for op in batches.flat_map(|batch| &batch.ops) {
            let Op::Write {
                id,
                of,
                order,
                base,
                ..
            } = op
            else {
                continue;
            };
            // 初めの変更が指す段落は、番号が決まっている。
            drafts.entry(*id).or_insert_with(|| Draft {
                id: *id,
                of: *of,
                order: order.clone(),
                base: *base,
                text: self.view.paragraph(*id).map(|p| p.text.clone()),
            });
        }
        drafts.into_values().collect()
    }

    /// 端末 `by` が接続 `link` で送ってきた仮の文を、前に届いたものと替える。空なら消す。
    pub fn show_drafts(&mut self, link: u64, by: Id, drafts: Vec<Draft>) {
        let changed = self.drafts.show(link, by, drafts);
        self.redraw(changed);
    }

    /// 仮の文をすべて消す。つながりが切れて、続きが届くか分からないときに呼ぶ。
    pub fn clear_drafts(&mut self) {
        let changed = self.drafts.clear();
        self.redraw(changed);
    }

    /// 見せる文が変わったことにする。
    fn redraw(&mut self, changed: BTreeSet<Id>) {
        if !changed.is_empty() {
            self.revision += 1;
            let changed = changed.into_iter().map(|of| (of, self.revision));
            self.texts.extend(changed);
        }
    }

    // --- 書く ---

    /// 項目を書く。もう同じ値なら、何もしない。
    pub fn set(&mut self, id: Id, field: Field, value: Option<Value>) {
        if !self.view.erased(id) && self.view.field(id, field) != value.as_ref() {
            self.write(Op::Set { id, field, value });
        }
    }

    /// `parent` の中の終わりに、新しいものを足す。
    pub fn add(&mut self, id: Id, parent: Parent) {
        self.put(id, parent, Spot::End);
    }

    /// `parent` の中の `spot` に置く。隣にするものがもう無ければ、終わりに置く。
    pub fn put(&mut self, id: Id, parent: Parent, spot: Spot) {
        let children = self.view.children();
        let before = children.get(&parent).map_or(&[][..], |ids| ids);
        let ids: Vec<Id> = before
            .iter()
            .copied()
            .filter(|other| *other != id)
            .collect();
        let find = |beside: Id| ids.iter().position(|other| *other == beside);
        let at = match spot {
            Spot::Before(beside) => find(beside),
            Spot::After(beside) => find(beside).map(|at| at + 1),
            Spot::End => None,
        };
        let at = at.unwrap_or(ids.len());
        // もうそこにある。
        if before.get(at) == Some(&id) {
            return;
        }
        let order = |id: &Id| self.view.place(*id).map(|(_, order)| order);
        let last = at.checked_sub(1).and_then(|at| order(&ids[at]));
        let order = Order::between(last, ids.get(at).and_then(order));
        self.set(id, Field::Place, Some(Value::Place(parent, order)));
    }

    /// `shown` を見せていた欄で、文が `text` になった。変わった段落だけを書き、欄が見せている段落を返す。
    ///
    /// 見せていたあとにほかの端末が書いた段落は、置き換える。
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
        let last = lines.last();
        let orders = Order::spread(
            last.map(|line| &line.order),
            after.first().map(|line| &line.order),
            new.len() - kept,
            last.is_some_and(|line| self.added == Some(line.id)),
        );
        for (order, text) in orders.into_iter().zip(&new[kept..]) {
            let line = Line {
                id: crate::new_id(),
                order,
                text: (*text).into(),
            };
            let op = Op::Write {
                id: line.id,
                of,
                order: line.order.clone(),
                base: 0,
                text: Some(line.text.clone()),
            };
            // 番号が新しいので、前の変更とまとまることは無い。探さずに足し、長い文を貼っても遅くしない。
            self.keep_unsaved(&op);
            self.stack_new(op);
            self.added = Some(line.id);
            lines.push(line);
        }
        lines.extend_from_slice(after);
        lines
    }

    fn write_line(&mut self, of: Id, line: &Line, text: Option<Arc<str>>) {
        // 見せていたあとに、ほかの端末や同じ端末のほかの画面が書いていれば、それを見ていたことにしない。
        let old = self.view.paragraph(line.id);
        let seen = old.filter(|old| old.text == line.text);
        let mut base = seen.map_or(0, |old| old.seq);
        // 仮の文を消した。残っている文があればそれを消し、まだ無ければ、残るまで見せない。
        if text.is_none() && base == 0 {
            let drafts = self.drafts.of(of);
            let draft = drafts.get(&line.id);
            let draft = draft.filter(|(_, draft)| draft.text.as_ref() == Some(&line.text));
            match (draft, self.view.paragraph(line.id)) {
                (Some(_), None) => return self.drafts.hide(line.id),
                (Some((by, draft)), Some(paragraph)) if draft.covers(paragraph, *by, self.seq) => {
                    base = paragraph.seq;
                }
                _ => {}
            }
        }
        self.write(Op::Write {
            id: line.id,
            of,
            order: line.order.clone(),
            base,
            text,
        });
    }

    // --- バージョン ---

    /// いまの全部を、バージョンとして残す。
    pub fn keep(&mut self) -> Id {
        let id = crate::new_id();
        self.write(Op::Keep {
            id,
            why: Why::Asked,
            at: self.now,
        });
        self.close_wide();
        id
    }

    /// 送れないでいる間にほかの端末が書き進めていたら、オンラインの中身に合わせる。`before` は、続きを受け取る前の
    /// 写し。
    ///
    /// 合わせる前の中身は、丸ごとバージョンに残す。同じなら残さない。自分で残したか消したバージョンは、そのままに
    /// する。
    pub fn set_aside(&mut self, before: &Self) {
        let sent = before.sent.as_ref().map(digest);
        let is_led = self.lasts.iter().any(|(by, last)| {
            let count = before.lasts.get(by).map_or(0, |last| last.count);
            // 加わり直す前の番号で送ったものが、いま届いた。
            let own = *by == self.me || Some(last.digest) == sent && last.count == count + 1;
            last.count > count && !own
        });
        if !is_led || !self.is_pending() {
            return;
        }
        let batches = self.sent.take().into_iter();
        let batches = batches.chain(std::mem::take(&mut self.closed));
        let batches = batches.chain([std::mem::take(&mut self.open)]);
        let mine: Vec<Op> = batches.flat_map(|batch| batch.ops).collect();
        // 残している途中の分は、残し終えたときに外す。
        self.unsaved.truncate(self.saving);
        self.dirty.extend(LOCAL.map(String::from));
        self.revision += 1;
        self.show_all();
        let of = before.view.lines.keys().chain(self.view.lines.keys());
        let of = of.map(|of| (*of, self.revision));
        self.texts.extend(of);
        let shown = &before.view;
        let changed = mine.iter().any(|op| !op.is_version());
        for op in mine {
            match op {
                Op::Keep { id, .. } | Op::Carry(id, ..) => self.carry(id, shown),
                Op::Forget(id) if self.view.snapshots.contains_key(&id) => {
                    self.write(Op::Forget(id));
                }
                _ => {}
            }
        }
        if changed && !shown.is_same(&self.view) {
            let copy = shown.copy(self.me, Why::Offline, self.now);
            let id = copy.snapshots().map(|(id, _)| id).next();
            self.carry(id.expect("いま入れた"), &copy);
        }
        self.close_wide();
    }

    /// `from` のバージョンを、そのまま入れる。
    fn carry(&mut self, id: Id, from: &State) {
        let found = from.snapshots.get(&id);
        let found = found.filter(|_| !self.view.snapshots.contains_key(&id));
        if let Some(snapshot) = found {
            let blobs = from.blobs_of(snapshot);
            self.write(Op::Carry(id, snapshot.clone(), blobs));
        }
    }

    /// 中にあるものごと消す。元に戻すときに [`Self::undelete`] に渡す写しを返す。
    pub fn delete(&mut self, id: Id) -> Option<Deleted> {
        self.view.place(id)?;
        let part = self.view.part_with(id);
        let mut copy = part.copy(self.me, Why::Asked, self.now);
        let (_, from) = copy.snapshots.pop_first()?;
        self.write(Op::Delete(id));
        self.close_wide();
        Some(Deleted {
            id,
            blobs: copy.blobs.into_iter().collect(),
            from,
        })
    }

    /// 消したものを、元に戻す。ほかの端末がもう戻していれば、何もしない。
    pub fn undelete(&mut self, deleted: Deleted) {
        let Deleted { id, from, blobs } = deleted;
        if self.view.place(id).is_none() {
            self.write(Op::Undelete { id, from, blobs });
            self.close_wide();
        }
    }

    /// バージョンの中身に戻す。`only` があれば、その1つだけを戻す。
    pub fn restore_version(&mut self, version: Id, only: Option<Id>) {
        if self.view.snapshots.contains_key(&version) {
            self.write(Op::Restore { version, only });
            self.close_wide();
        }
    }

    /// バージョンを消す。元に戻せない。
    pub fn forget(&mut self, version: Id) {
        self.write(Op::Forget(version));
        self.close_wide();
    }

    fn write(&mut self, op: Op) {
        self.keep_unsaved(&op);
        self.stack(op);
    }

    /// 残し終えるまで、変更を覚えておく。打ち続けているときは、1つにまとめる。
    fn keep_unsaved(&mut self, op: &Op) {
        let seen: Vec<_> = match op {
            Op::Write { id, .. } => {
                let old = self.view.paragraph(*id);
                old.map(|p| (p.seq, Some(p.text.clone())))
                    .into_iter()
                    .collect()
            }
            Op::Set {
                id,
                field: field @ Field::Wrote(_),
                ..
            } => vec![(self.wrote(*id, *field), None)],
            _ => Vec::new(),
        };
        let last = self.unsaved[self.saving..].last_mut();
        let last = last.filter(|last| !last.fixed);
        match (last.map(|last| &mut last.op), op) {
            (
                Some(Op::Set { id, field, value }),
                Op::Set {
                    id: new_id,
                    field: new_field,
                    value: new,
                },
            ) if (*id, *field) == (*new_id, *new_field) => {
                let mut new = new.clone();
                if let (Some(Value::Number(sum)), Some(Value::Number(new)), [(before, _)]) =
                    (&*value, &mut new, &seen[..])
                {
                    *new = sum + new.saturating_sub(*before);
                }
                *value = new;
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
            _ => {
                let from = self.number();
                self.unsaved.push(Unsaved {
                    from,
                    op: op.clone(),
                    seen,
                    fixed: false,
                });
            }
        }
    }

    /// この画面の、次の変更の番号。
    fn number(&mut self) -> (Id, u64) {
        let count = self.known.entry(self.screen).or_default();
        *count += 1;
        (self.screen, *count)
    }

    /// 端末に残っていると分かった変更を、残していないものから外す。
    fn drop_saved(&mut self, marks: &BTreeMap<Id, u64>) {
        let is_saved = |(screen, count)| marks.get(&screen).is_some_and(|saved| count <= *saved);
        self.unsaved.retain(|unsaved| !is_saved(unsaved.from));
        self.see_marks(marks);
    }

    /// 印を覚える。遅れて届いた古い印で、番号を戻さない。
    fn see_marks(&mut self, marks: &BTreeMap<Id, u64>) {
        for (screen, saved) in marks {
            let known = self.known.entry(*screen).or_default();
            *known = saved.max(known).to_owned();
        }
    }

    fn wrote(&self, id: Id, field: Field) -> u64 {
        self.view.number(id, field).unwrap_or_default()
    }

    /// 同じ段落の変更がまだ無いときに、送る前の変更に加える。
    fn stack_new(&mut self, op: Op) {
        self.lay(&op);
        self.open.ops.push(op);
        self.dirty.insert("open".into());
    }

    /// 見せる中身に、変更を1つ重ねる。
    fn lay(&mut self, op: &Op) {
        self.wide |= self.is_broad(op);
        self.laid.insert(key(op));
        self.view.apply_op(op, self.me, Batch::SELF);
        self.touch(op);
    }

    /// 送る前の変更に加える。
    fn stack(&mut self, op: Op) {
        self.lay(&op);
        let key = key(&op);
        let moves = matches!(&op, Op::Set { field, .. } if *field == Field::Place);
        let before = self.open.len();
        let known = match key {
            Key::Paragraph(id) => {
                let earlier = self.sent.iter().chain(&self.closed);
                let mut earlier = earlier.flat_map(|batch| &batch.ops);
                self.confirmed.paragraph(id).is_some() || earlier.any(|op| self::key(op) == key)
            }
            _ => false,
        };
        if let Op::Write { id, text: None, .. } = &op {
            agree(&mut self.open, *id, &self.confirmed);
        }
        self.open.push(op, known);
        self.dirty.insert("open".into());
        // まとめて無くなった変更の跡を残さない。無い章に入れて章を戻してから、ほかの章に入れたときも同じ。
        let undone = self.open.len() < before || moves && self.wide && self.open.len() == before;
        // 同じ段落に変更がいくつもあると、前の変更が当たったかどうかで結果が変わる。
        // まとめたあとの変更で作り直す。
        let same = |op: &&Op| self::key(op) == key;
        if undone || self.open.ops.iter().filter(same).count() > 1 {
            self.replay(&BTreeSet::new());
        }
    }

    /// 全部に効く変更は、当て直すのに時間がかかる。区切っておき、書くたびに当て直さないようにする。
    fn close_wide(&mut self) {
        if self.open.ops.iter().any(|op| key(op) == Key::All) {
            self.close();
        }
    }

    /// 書き足しているまとまりを区切り、送る順番を待たせる。
    fn close(&mut self) {
        self.closed.push(std::mem::take(&mut self.open));
        self.dirty.extend(["closed".into(), "open".into()]);
        self.replay(&BTreeSet::new());
    }

    /// まだ送っていない変更が段落の番号 `from` を指す所を、`to` に替える。
    fn renumber(&mut self, from: u64, to: u64) {
        self.open.renumber(from, to);
        self.dirty.insert("open".into());
        for batch in &mut self.closed {
            batch.renumber(from, to);
            self.dirty.insert("closed".into());
        }
    }

    fn touch(&mut self, op: &Op) {
        self.revision += 1;
        let of = match op {
            Op::Write { of, .. } => Some(*of),
            // ロックすると、仮の文を見せなくなる。
            Op::Set {
                id,
                field: Field::Locked,
                ..
            } => {
                self.touch_all();
                Some(*id)
            }
            Op::Delete(_) | Op::Restore { .. } | Op::Undelete { .. } => {
                self.touch_all();
                None
            }
            _ => None,
        };
        if let Some(of) = of {
            self.texts.insert(of, self.revision);
        }
    }

    /// どの文も、変わったかもしれない。
    fn touch_all(&mut self) {
        let of = self.view.lines.keys().chain(self.texts.keys());
        let of: BTreeSet<Id> = of.copied().collect();
        self.texts = of.into_iter().map(|of| (of, self.revision)).collect();
    }

    // --- 番号を決める ---

    /// 送るまとまりと、それがこの端末の何番目か。もう送ってあれば、番号が決まるまで同じものを返す。
    pub fn outgoing(&mut self) -> Option<(u64, &Batch)> {
        if self.sent.is_none() && self.is_pending() {
            if self.closed.is_empty() {
                self.closed.push(std::mem::take(&mut self.open));
            }
            self.sent = Some(self.closed.remove(0));
            self.dirty.extend(["sent".into(), "closed".into()]);
            // 残りの順番を、1つずつ前に詰める。
            self.renumber(queued(0), SENT);
            for at in 0..self.closed.len() {
                self.renumber(queued(at + 1), queued(at));
            }
            self.replay(&BTreeSet::new());
        }
        let count = self.next_count(self.me);
        self.sent.as_ref().map(|sent| (count, sent))
    }

    /// 送ると決めたまとまりを、書き足しているまとまりに戻す。クラウドが断ったときに呼ぶ。
    ///
    /// 容量がいっぱいで断られたなら `full`。順番を待っているまとまりも1つにまとめ、空きを作る変更を一緒に送る。
    /// 大きすぎて断られたなら、まとめない。
    pub fn unsend(&mut self, full: bool) {
        if self.sent.is_none() {
            return;
        }
        if self.has_queue() {
            self.shrink();
            if !full {
                return;
            }
        }
        for from in (0..self.closed.len()).map(queued).chain([SENT]) {
            self.renumber(from, Batch::SELF);
        }
        let sent = self.sent.take().into_iter();
        let batches = sent.chain(std::mem::take(&mut self.closed));
        let batches: Vec<Batch> = batches.chain([std::mem::take(&mut self.open)]).collect();
        let mut whole = Batch::default();
        for op in batches.into_iter().flat_map(|batch| batch.ops) {
            let known =
                matches!(&op, Op::Write { id, .. } if self.confirmed.paragraph(*id).is_some());
            if let Op::Write { id, text: None, .. } = &op {
                agree(&mut whole, *id, &self.confirmed);
            }
            whole.push(op, known);
        }
        self.open = whole;
        self.dirty
            .extend(["sent".into(), "closed".into(), "open".into()]);
        self.replay(&BTreeSet::new());
        self.close_wide();
    }

    /// 送ると決めたまとまりから、あとで消したか、短く書き直した文を除く。
    fn shrink(&mut self) {
        self.drop_deleted();
        let Some(mut sent) = self.sent.take() else {
            return;
        };
        let later = || self.closed.iter().chain([&self.open]);
        let later = later().flat_map(|batch| &batch.ops);
        let written = later.filter_map(|op| match op {
            Op::Write { id, .. } => Some(*id),
            _ => None,
        });
        let written: BTreeSet<Id> = written.collect();
        for id in written {
            self.rewrite(&mut sent, id);
        }
        self.sent = Some(sent).filter(|sent| !sent.is_empty());
        self.dirty
            .extend(["sent".into(), "closed".into(), "open".into()]);
        self.replay(&BTreeSet::new());
    }

    /// まだ送っていない変更から、あとで消した話の文と、あとで消したバージョンを除く。
    ///
    /// 残すバージョンに入る文は除かない。
    fn drop_deleted(&mut self) {
        let confirmed = &self.confirmed.snapshots;
        let batches = || self.sent.iter().chain(&self.closed).chain([&self.open]);
        let ops = || batches().flat_map(|batch| &batch.ops);
        let restored = |version: &Id| {
            let is_same =
                |op: &Op| matches!(op, Op::Restore { version: each, .. } if each == version);
            ops().any(is_same)
        };
        let gone: BTreeSet<Id> = ops()
            .filter_map(|op| match op {
                Op::Forget(id) if !confirmed.contains_key(id) && !restored(id) => Some(*id),
                _ => None,
            })
            .collect();
        let is_gone = |op: &Op| match op {
            Op::Keep { id, .. } | Op::Carry(id, ..) | Op::Forget(id) => gone.contains(id),
            _ => false,
        };
        let copies = |op: &Op| {
            let copies = matches!(op, Op::Keep { .. } | Op::Carry(..) | Op::Restore { .. });
            copies && !is_gone(op)
        };
        // ここまでの文は、バージョンに入る。
        let last = ops().enumerate().filter(|(_, op)| copies(op)).last();
        let last = last.map_or(0, |(at, _)| at + 1);
        let view = &self.view;
        let mut at = 0;
        let batches = self.sent.iter_mut().chain(&mut self.closed);
        for batch in batches.chain([&mut self.open]) {
            batch.ops.retain(|op| {
                at += 1;
                let written = matches!(op, Op::Write { of, .. } if view.erased(*of));
                !(is_gone(op) || written && at > last)
            });
        }
    }

    /// 段落 `id` をあとで書き直した変更が、`sent` で書いたものの続きだけなら、初めからその文を書いたことにする。
    fn rewrite(&mut self, sent: &mut Batch, id: Id) {
        let is_same = |op: &Op| key(op) == Key::Paragraph(id);
        let mut found = (0..sent.ops.len()).filter(|at| is_same(&sent.ops[*at]));
        let (Some(first), None) = (found.next(), found.next()) else {
            return;
        };
        // 間に、ロックや並べ替えなど、当て方の変わるものがあれば、順番を替えない。
        if sent.ops[first..].iter().any(Op::bars) {
            return;
        }
        let (mut last, mut end, mut barred) = (SENT, None, false);
        for (index, batch) in self.closed.iter().chain([&self.open]).enumerate() {
            let me = match index < self.closed.len() {
                true => queued(index),
                false => Batch::SELF,
            };
            for op in &batch.ops {
                barred |= op.bars();
                match op {
                    Op::Write {
                        id: each,
                        base,
                        text,
                        ..
                    } if *each == id => {
                        let base = if *base == Batch::SELF { me } else { *base };
                        if barred || base != last {
                            return;
                        }
                        (last, end) = (me, Some(text.clone()));
                    }
                    op if is_same(op) => return,
                    _ => {}
                }
            }
        }
        agree(sent, id, &self.confirmed);
        let op = sent.ops[first].clone();
        let Op::Write { base, text, .. } = &mut sent.ops[first] else {
            return;
        };
        let length = |text: &Option<Arc<str>>| text.as_ref().map_or(0, |text| text.len());
        let Some(end) = end.filter(|end| length(end) < length(text)) else {
            return;
        };
        match end {
            Some(end) => *text = Some(end),
            None if *base == 0 && self.confirmed.paragraph(id).is_none() => {
                sent.ops.remove(first);
            }
            // まとめて消すときと同じく、ほかの端末の文に勝ってから消す。
            None => {
                *text = Some("".into());
                let mut op = op;
                if let Op::Write { base, text, .. } = &mut op {
                    (*base, *text) = (Batch::SELF, None);
                }
                sent.ops.push(op);
            }
        }
        for batch in self.closed.iter_mut().chain([&mut self.open]) {
            batch.ops.retain(|op| !is_same(op));
        }
    }

    /// 送ったか、これから送ると決めたまとまりがある。
    pub fn sent(&self) -> Option<&Batch> {
        self.sent.as_ref()
    }

    /// まだ番号の決まっていない、自分の変更がある。
    pub fn is_pending(&self) -> bool {
        self.sent.is_some() || self.has_queue() || !self.open.is_empty()
    }

    /// 送る順番を待っているまとまりがある。前のものの番号が決まったら、すぐに送ってよい。
    pub fn has_queue(&self) -> bool {
        !self.closed.is_empty()
    }

    /// これから送るまとまりにある変更の数。
    pub fn open_len(&self) -> usize {
        self.open.len()
    }

    /// 端末 `by` が次に送るまとまりの番号。
    pub fn next_count(&self, by: Id) -> u64 {
        self.lasts.get(&by).map_or(0, |last| last.count) + 1
    }

    /// 送ったまとまりが `seq` 番に決まった。
    pub fn acknowledge(&mut self, seq: u64) -> Result<(), Gap> {
        if seq != self.seq + 1 {
            return Err(Gap);
        }
        let sent = self.sent.clone().ok_or(Gap)?;
        self.settle_sent(seq);
        self.confirm(&sent, self.me, seq);
        Ok(())
    }

    /// 送ったまとまりは、`seq` 番に決まっていた。
    fn settle_sent(&mut self, seq: u64) {
        self.renumber(SENT, seq);
        self.sent = None;
        self.dirty.insert("sent".into());
    }

    /// 端末 `by` の `count` 番目の変更が、`seq` 番として届いた。
    pub fn receive(&mut self, batch: &Batch, by: Id, count: u64, seq: u64) -> Result<(), Gap> {
        if seq != self.seq + 1 || count != self.next_count(by) {
            return Err(Gap);
        }
        // 番号が決まったという返事を、受け取れていなかった。加わり直すと端末の番号が替わるので、前の番号で送った
        // ものも、中身で見分ける。
        if self.sent.as_ref() == Some(batch) {
            self.settle_sent(seq);
        }
        self.confirm(batch, by, seq);
        Ok(())
    }

    fn confirm(&mut self, batch: &Batch, by: Id, seq: u64) {
        let mut parts: BTreeSet<String> = batch.ops.iter().flat_map(parts_of).collect();
        if batch.ops.iter().any(Op::erases) {
            parts.insert(ERASED.into());
        }
        let broad = batch.ops.iter().any(|op| self.is_broad(op));
        let before = broad.then(|| self.confirmed.clone());
        let versions = self.confirmed.snapshots.clone();
        let blobs: BTreeSet<u64> = self.confirmed.blobs.keys().copied().collect();
        self.confirmed.apply(batch, by, seq);
        if let Some(before) = before {
            parts.insert("fields".into());
            let of = before.lines.keys().chain(self.confirmed.lines.keys());
            let same = |of: &&Id| {
                let look = |state: &State| -> Vec<_> {
                    let paragraphs = state.paragraphs(**of);
                    paragraphs.map(|(id, p)| (id, p.seq)).collect()
                };
                look(&before) == look(&self.confirmed)
            };
            parts.extend(of.filter(|of| !same(of)).map(|of| text_part(*of)));
        }
        let state = &self.confirmed;
        let ids = versions.keys().chain(state.snapshots.keys());
        let changed = ids.filter(|id| versions.get(id) != state.snapshots.get(id));
        parts.extend(changed.map(|id| version_part(*id)));
        let gone = blobs.iter().filter(|key| !state.blobs.contains_key(key));
        let new = state.blobs.keys().filter(|key| !blobs.contains(key));
        parts.extend(gone.chain(new).map(|key| blob_part(*key)));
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
        if broad {
            return self.show_all();
        }
        let keys = batch.ops.iter().map(key).collect();
        self.replay(&keys);
    }

    /// 変更の書いてある所のほかも変わる。
    fn is_broad(&self, op: &Op) -> bool {
        let gone = |parent: &Parent| {
            let holder = parent.holder();
            holder.is_some_and(|id| self.confirmed.place(id).is_none())
        };
        match op {
            Op::Delete(_) | Op::Restore { .. } | Op::Undelete { .. } => true,
            Op::Set {
                value: Some(Value::Place(parent, _)),
                ..
            } => gone(parent),
            _ => false,
        }
    }

    // --- クラウドの部分 ---

    /// `seq` 番のまとまりの照合値。分からなければ `None`。
    pub fn trace(&self, seq: u64) -> Option<[u8; 8]> {
        (seq > 0 && self.trace.0 == seq).then_some(self.trace.1)
    }

    /// いまの番号のまとまりの照合値を覚える。
    pub fn set_trace(&mut self, trace: [u8; 8]) {
        self.trace = (self.seq, trace);
        self.dirty.insert("trace".into());
    }

    /// クラウドの部分が、何番までの変更を当てたものか。
    pub fn base(&self) -> u64 {
        self.cloud.base
    }

    /// クラウドの部分をいまの確定した中身に替えるときに、送る部分。`None` は消す。
    pub fn snapshot(&self) -> Vec<Part> {
        let names = self.cloud.changed.keys();
        names.map(|name| (name.clone(), self.part(name))).collect()
    }

    /// 消したものが、クラウドにまだ残っている。部分を替えると消える。
    pub fn has_erased(&self) -> bool {
        self.cloud.changed.contains_key(ERASED)
    }

    /// 確定した中身の大きさ。
    pub fn size(&self) -> usize {
        let names = self.part_names();
        let parts = names.iter().filter_map(|name| self.part(name));
        parts.map(|part| part.len()).sum()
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
        // 送ったまとまりが、もう入っていることがある。前の番号で送ったものも探す。
        let sent = self.sent.as_ref().map(digest);
        let mut lasts = self.lasts.iter();
        let found = lasts.find(|(by, last)| {
            let count = before.1.get(by).map_or(0, |last| last.count);
            Some(last.digest) == sent && last.count == count + 1
        });
        if let Some((_, last)) = found {
            self.settle_sent(last.seq);
        }
        self.show_all();
        Ok(())
    }

    /// クラウドの部分 `parts` が、手元の中身の続きではない。
    ///
    /// クラウドが前の状態に戻ったあとで、ほかの端末が書き進めると起きる。そのまま合わせると、手元の文が消える。
    pub fn is_forked(&self, parts: &[Part]) -> Result<bool, Unreadable> {
        let found = parts.iter().find(|(name, _)| name == "lasts");
        let theirs: BTreeMap<Id, Last> = match found.and_then(|(_, bytes)| bytes.as_deref()) {
            Some(bytes) => unpack(bytes).ok_or_else(|| Unreadable("lasts".into()))?,
            None => BTreeMap::new(),
        };
        let lost = self.lasts.iter().any(|(by, mine)| {
            theirs.get(by).is_none_or(|theirs| {
                theirs.count < mine.count
                    || theirs.count == mine.count && theirs.digest != mine.digest
            })
        });
        // 手元の番号までの変更は、すべて当ててある。知らない変更がその中にあれば、別の続き。
        let strange = theirs.iter().any(|(by, theirs)| {
            let mine = self.lasts.get(by).map_or(0, |mine| mine.count);
            theirs.count > mine && theirs.seq <= self.seq
        });
        Ok(lost || strange)
    }

    /// 部分 `name` にあるものを、確定した中身から外す。
    fn clear(&mut self, name: &str) {
        let state = &mut self.confirmed;
        match name.split_at_checked(1) {
            _ if name == "fields" => state
                .fields
                .retain(|(_, field), _| matches!(field, Field::Wrote(_))),
            _ if name == "lasts" => self.lasts.clear(),
            _ if name == "trace" => self.trace = Default::default(),
            _ if name == "sent" => self.sent = None,
            _ if name == "closed" => self.closed.clear(),
            _ if name == "open" => self.open = Batch::default(),
            Some(("w", _)) => state.fields.retain(
                |(_, field), _| !matches!(field, Field::Wrote(hour) if wrote_part(*hour) == name),
            ),
            Some(("p", of)) => {
                let of = Id::from_str_radix(of, 16).unwrap_or_default();
                state.paragraphs.retain(|_, paragraph| paragraph.of != of);
            }
            Some(("v", id)) => {
                let id = Id::from_str_radix(id, 16).unwrap_or_default();
                state.snapshots.remove(&id);
            }
            Some(("b", key)) => {
                let key = u64::from_str_radix(key, 16).unwrap_or_default();
                state.blobs.remove(&key);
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
            .chain(&self.closed)
            .chain([&self.open])
            .flat_map(|batch| &batch.ops);
        let laid: BTreeSet<Key> = mine.clone().map(key).collect();
        let wide = mine.clone().any(|op| self.is_broad(op));
        let mut keys = keys.clone();
        keys.extend(std::mem::replace(&mut self.laid, laid.clone()));
        keys.extend(laid);
        if std::mem::replace(&mut self.wide, wide) || wide {
            self.view = self.confirmed.clone();
        } else {
            self.view.snapshots = self.confirmed.snapshots.clone();
            self.view.blobs = self.confirmed.blobs.clone();
        }
        for key in keys {
            match key {
                Key::All => {}
                Key::Field(id, field) => {
                    match self.confirmed.field(id, field) {
                        Some(value) => self.view.fields.insert((id, field), value.clone()),
                        None => self.view.fields.remove(&(id, field)),
                    };
                }
                Key::Paragraph(id) => match self.confirmed.paragraph(id) {
                    Some(paragraph) => self.view.put(id, paragraph.clone()),
                    None => self.view.take(id),
                },
            }
        }
        if let Some(sent) = &self.sent {
            self.view.apply(sent, self.me, SENT);
        }
        for (at, batch) in self.closed.iter().enumerate() {
            self.view.apply(batch, self.me, queued(at));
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
        let mut parts: Vec<Part> = parts.collect();
        let marks: BTreeMap<Id, u64> = self.unsaved.iter().map(|unsaved| unsaved.from).collect();
        let mark = |(screen, count): (Id, u64)| {
            let name = format!("{MARK}{screen:016x}");
            (name, Some(count.to_be_bytes().to_vec()))
        };
        parts.extend(marks.into_iter().map(mark));
        let count = self.unsaved.len() - self.saving;
        self.saving = self.unsaved.len();
        (parts, count)
    }

    /// 端末にまだ残し終えていない利用者の変更。残し終える前に画面が閉じそうなときに控えておき、次に開いたときに
    /// [`Self::restore`] で戻す。
    pub fn draft(&mut self) -> Option<Vec<u8>> {
        if self.unsaved.is_empty() {
            return None;
        }
        for unsaved in &mut self.unsaved {
            unsaved.fixed = true;
        }
        let draft = postcard::to_extend(&self.unsaved, vec![DRAFT]);
        Some(draft.expect("メモリに書くだけなので失敗しない"))
    }

    /// ほかの画面が控えておいた変更のうち、まだ無いものを重ねる。`marks` は、いま端末に残っている印。
    ///
    /// 控えにあった変更のうち、まだ端末に残っていないものの数と、重ねたものがあるかを返す。読めなければ `None`。
    pub fn restore(
        &mut self,
        draft: &[u8],
        marks: impl IntoIterator<Item = (String, Vec<u8>)>,
    ) -> Option<(usize, bool)> {
        let marks = marks.into_iter();
        let marks = marks.filter_map(|(name, bytes)| read_mark(&name, &bytes));
        let marks: BTreeMap<Id, u64> = marks.collect();
        let known = |known: &BTreeMap<Id, u64>, (screen, count)| {
            let known = known.get(&screen).max(marks.get(&screen));
            known.is_some_and(|known| count <= *known)
        };
        let before = self.known.clone();
        let draft = draft.strip_prefix(&[DRAFT])?;
        let mut drafted: Vec<Unsaved> = postcard::from_bytes(draft).ok()?;
        drafted.iter_mut().for_each(|unsaved| unsaved.fixed = true);
        let from: BTreeSet<_> = drafted.iter().map(|unsaved| unsaved.from).collect();
        let new = drafted.into_iter();
        let new: Vec<_> = new.filter(|each| !known(&before, each.from)).collect();
        let found = !new.is_empty();
        let mut keys = self.open_keys();
        for unsaved in new {
            let (screen, count) = unsaved.from;
            self.known.insert(screen, count);
            self.unsaved.push(unsaved.clone());
            self.stack_unsaved(unsaved, &mut keys);
        }
        self.close_wide();
        let left = self.unsaved.iter();
        let left = left.filter(|unsaved| from.contains(&unsaved.from)).count();
        Some((left, found))
    }

    pub fn saved(&mut self, count: usize) {
        self.unsaved.drain(..count);
        self.saving -= count;
    }

    pub fn mark_dirty(&mut self, names: impl IntoIterator<Item = String>) {
        self.dirty
            .extend(names.into_iter().filter(|name| !name.starts_with(MARK)));
        self.saving = 0;
    }

    /// 端末に残したものが、すべて無くなった。初めから残し直す。
    pub fn mark_all_dirty(&mut self) {
        self.dirty.extend(self.part_names());
        self.dirty.extend(LOCAL.map(String::from));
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
        // 1つでも読めなければ、どこも変えない。
        let mut trial = Self::new(self.me);
        let mut all = parts.iter();
        if !all.all(|(name, bytes)| {
            let bytes = bytes.as_ref();
            bytes.is_none_or(|bytes| trial.read(name, bytes).is_some())
        }) {
            return false;
        }
        let before: Vec<Id> = self.view.lines.keys().copied().collect();
        for (name, bytes) in parts {
            self.clear(name);
            if let Some(bytes) = bytes {
                self.read(name, bytes);
            }
        }
        self.confirmed.index();
        let marks = parts.iter().filter_map(|(name, bytes)| {
            let bytes = bytes.as_deref()?;
            read_mark(name, bytes)
        });
        self.drop_saved(&marks.collect());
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
        let marks = std::mem::replace(&mut self.known, old.known);
        (self.screen, self.unsaved) = (old.screen, old.unsaved);
        self.drop_saved(&marks);
        self.revision = old.revision;
        self.texts = old.texts;
        self.added = old.added;
        self.drafts = old.drafts;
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
        let mut keys = self.open_keys();
        for unsaved in self.unsaved.clone() {
            self.stack_unsaved(unsaved, &mut keys);
        }
        self.close_wide();
    }

    /// 書き足しているまとまりにある変更の、場所。
    fn open_keys(&self) -> BTreeSet<Key> {
        self.open.ops.iter().map(key).collect()
    }

    /// `keys` には [`Self::open_keys`] を渡し、続けて重ねるときは使い回す。
    fn stack_unsaved(&mut self, unsaved: Unsaved, keys: &mut BTreeSet<Key>) {
        let Unsaved { mut op, seen, .. } = unsaved;
        match &mut op {
            Op::Set {
                id,
                field: field @ Field::Wrote(_),
                value: Some(Value::Number(count)),
                ..
            } => {
                if let Some((before, _)) = seen.first() {
                    *count = self.wrote(*id, *field) + count.saturating_sub(*before);
                }
            }
            // 書いたときに見えていた段落の、いまの番号。ほかの画面が書き替えていれば、もう無い。
            Op::Write { id, base, .. } => {
                let seen = seen.iter().find(|(at, _)| at == base);
                let now = self.view.paragraph(*id);
                let now =
                    now.filter(|now| seen.is_some_and(|(_, text)| *text == Some(now.text.clone())));
                *base = now.map_or(0, |now| now.seq);
            }
            _ => {}
        }
        // 同じ場所の変更が無ければ、まとめる相手を探さない。段落が多くても遅くしない。
        let written = matches!(op, Op::Write { .. });
        match keys.insert(key(&op)) && written {
            true => self.stack_new(op),
            false => self.stack(op),
        }
    }

    fn part(&self, name: &str) -> Option<Vec<u8>> {
        let state = &self.confirmed;
        match name.split_at_checked(1)? {
            _ if name == "meta" => Some(pack(&self.seq)),
            _ if name == "cloud" => Some(pack(&self.cloud)),
            _ if name == "lasts" => Some(pack(&self.lasts)),
            _ if name == "trace" => (self.trace.0 > 0).then(|| pack(&self.trace)),
            _ if name == "sent" => self.sent.as_ref().map(pack),
            _ if name == "closed" => self.has_queue().then(|| pack(&self.closed)),
            _ if name == "open" => (!self.open.is_empty()).then(|| pack(&self.open)),
            _ if name == "fields" => {
                let fields = state.fields.iter();
                let fields = fields.filter(|((_, field), _)| !matches!(field, Field::Wrote(_)));
                Some(pack(&fields.collect::<Vec<_>>()))
            }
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
            ("v", id) => {
                let id = Id::from_str_radix(id, 16).ok()?;
                state.snapshots.get(&id).map(pack)
            }
            ("b", key) => {
                let key = u64::from_str_radix(key, 16).ok()?;
                state.blobs.get(&key).map(pack)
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
        let state = std::mem::take(&mut self.view);
        self.confirmed = State::default();
        self.lasts.clear();
        self.cloud = Cloud::default();
        self.trace = Default::default();
        // 初めからロックしてあると、本文を足せない。
        let (locks, fields): (Vec<_>, Vec<_>) = state
            .fields
            .iter()
            .filter(|((_, field), _)| *field != Field::Erased)
            .map(|(key, value)| Op::Set {
                id: key.0,
                field: key.1,
                value: Some(value.clone()),
            })
            .partition(|op| {
                matches!(
                    op,
                    Op::Set {
                        field: Field::Locked,
                        ..
                    }
                )
            });
        let texts = state.paragraphs.iter().map(|(id, paragraph)| Op::Write {
            id: *id,
            of: paragraph.of,
            order: paragraph.order.clone(),
            base: 0,
            text: Some(paragraph.text.clone()),
        });
        let versions = state
            .snapshots
            .iter()
            .map(|(id, version): (_, &Arc<Snapshot>)| {
                Op::Carry(*id, version.clone(), state.blobs_of(version))
            });
        let erased = state.fields.keys();
        let erased = erased.filter(|(_, field)| *field == Field::Erased);
        // ほかの端末が書いたものが消えないように、バージョンを先に入れる。
        let ops = versions.chain(fields).chain(texts).chain(locks);
        let ops = ops.chain(erased.map(|(id, _)| Op::Delete(*id)));
        // 1つにまとめると、大きな作品は一度に送れない。
        let mut size = 0;
        self.open = Batch::default();
        self.closed = Vec::new();
        for op in ops {
            size += pack(&op).len();
            if size > PIECE && !self.open.is_empty() {
                self.closed.push(std::mem::take(&mut self.open));
                size = pack(&op).len();
            }
            self.open.ops.push(op);
        }
        self.seq = 0;
        self.dirty.extend(LOCAL.map(String::from));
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
        let versions = state.snapshots.keys().map(|id| version_part(*id));
        let blobs = state.blobs.keys().map(|key| blob_part(*key));
        let others = ["fields", "lasts"].map(String::from);
        let names = fields.chain(texts).chain(versions).chain(blobs);
        names.chain(others).collect()
    }

    fn read(&mut self, name: &str, bytes: &[u8]) -> Option<()> {
        let state = &mut self.confirmed;
        match name.split_at_checked(1)? {
            _ if name == "meta" => self.seq = unpack(bytes)?,
            _ if name == "cloud" => self.cloud = unpack(bytes)?,
            _ if name == "lasts" => self.lasts = unpack(bytes)?,
            _ if name == "trace" => self.trace = unpack(bytes)?,
            _ if name == "sent" => self.sent = Some(unpack(bytes)?),
            _ if name == "closed" => self.closed = unpack(bytes)?,
            _ if name == "open" => self.open = unpack(bytes)?,
            _ if name == "fields" => state.fields.extend(unpack::<Vec<_>>(bytes)?),
            _ if name.starts_with(MARK) => {
                let mark = read_mark(name, bytes).into_iter().collect();
                self.see_marks(&mark);
            }
            ("w", _) => state.fields.extend(unpack::<Vec<_>>(bytes)?),
            ("p", _) => state.paragraphs.extend(unpack::<Vec<_>>(bytes)?),
            ("v", id) => {
                let id = Id::from_str_radix(id, 16).ok()?;
                state.snapshots.insert(id, unpack(bytes)?);
            }
            ("b", key) => {
                let key = u64::from_str_radix(key, 16).ok()?;
                state.blobs.insert(key, unpack(bytes)?);
            }
            _ => return None,
        }
        Some(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Field(Id, Field),
    Paragraph(Id),
    /// 全部に効くか、バージョンだけのもの。
    All,
}

/// 段落 `id` に、確定したものと同じ文を書いていれば、それを見て書いたことにする。あとで消したときに残らない。
fn agree(batch: &mut Batch, id: Id, confirmed: &State) {
    let Some(now) = confirmed.paragraph(id) else {
        return;
    };
    for op in &mut batch.ops {
        if let Op::Write {
            id: each,
            base,
            text: Some(text),
            ..
        } = op
            && *each == id
            && *text == now.text
        {
            *base = now.seq;
        }
    }
}

fn key(op: &Op) -> Key {
    match op {
        Op::Set { id, field, .. } => Key::Field(*id, *field),
        Op::Write { id, .. } => Key::Paragraph(*id),
        _ => Key::All,
    }
}

/// 変更が当たる部分の名前。広い所に効くものは、当てる前後を比べて探す。
fn parts_of(op: &Op) -> Vec<String> {
    match op {
        Op::Set {
            field: Field::Wrote(hour),
            ..
        } => vec![wrote_part(*hour)],
        Op::Set { .. } => vec!["fields".into()],
        Op::Write { of, .. } => vec![text_part(*of)],
        _ => Vec::new(),
    }
}

/// 消したものがあることを、替える部分の一覧に残しておく名前。中身は無い。
const ERASED: &str = "erased";

/// 端末にだけ残す部分。
const LOCAL: [&str; 6] = ["meta", "cloud", "trace", "sent", "closed", "open"];

fn is_local(name: &str) -> bool {
    LOCAL.contains(&name) || name.starts_with(MARK)
}

/// 印の画面と、残した変更の数。
fn read_mark(name: &str, bytes: &[u8]) -> Option<(Id, u64)> {
    let screen = Id::from_str_radix(name.strip_prefix(MARK)?, 16).ok()?;
    let count = u64::from_be_bytes(bytes.try_into().ok()?);
    Some((screen, count))
}

/// まとまりの中身の照合値（FNV-1a）。偽物を見つけるのは暗号の仕事で、ここでは取り違えだけを見つける。
fn digest(batch: &Batch) -> u64 {
    hash(&pack(batch))
}

pub(crate) fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn text_part(of: Id) -> String {
    format!("p{of:016x}")
}

fn version_part(id: Id) -> String {
    format!("v{id:016x}")
}

fn blob_part(key: u64) -> String {
    format!("b{key:016x}")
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
