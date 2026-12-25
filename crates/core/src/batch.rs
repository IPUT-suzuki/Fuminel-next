//! 変更と、そのまとまり。

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{
    Field, Id, Order, Value,
    replica::{pack, unpack},
    snapshot::{Blob, Snapshot, Why},
};

/// 1つの変更。同じ所を別々に書いたら、あとから番号の決まったほうが残る。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Op {
    /// 項目を書く。`None` なら消す。
    Set {
        id: Id,
        field: Field,
        value: Option<Value>,
    },
    /// 段落を書く。消されていても元に戻せるように、置く場所も持つ。
    Write {
        id: Id,
        of: Id,
        order: Order,
        /// 書いた人が見ていた段落の番号。新しい段落なら 0。
        base: u64,
        /// `None` なら消す。
        text: Option<Arc<str>>,
    },
    /// 中にあるものごと消す。
    Delete(Id),
    /// いまの全部を、バージョン `id` として残す。もうあれば、わけだけを替える。
    Keep { id: Id, why: Why, at: u64 },
    /// バージョンの中身に戻す。`only` があれば、その1つだけ。
    Restore { version: Id, only: Option<Id> },
    /// 消したばかりのものを、手元の写しから元に戻す。
    Undelete {
        id: Id,
        from: Arc<Snapshot>,
        blobs: Vec<(u64, Arc<Blob>)>,
    },
    /// バージョンを消す。
    Forget(Id),
    /// 手元で作ったバージョンを、そのまま入れる。
    Carry(Id, Arc<Snapshot>, Vec<(u64, Arc<Blob>)>),
}

impl Op {
    /// 前後の変更と、順番を入れ替えられない。
    fn fences(&self) -> bool {
        !matches!(self, Self::Set { .. } | Self::Write { .. })
    }

    /// 段落の当て方は、この変更の前と後で変わる。
    pub(crate) fn bars(&self) -> bool {
        match self {
            Self::Set { field, .. } => matches!(field, Field::Locked | Field::Place),
            _ => self.fences(),
        }
    }

    /// 消したものが、クラウドからも早く消えるようにする。
    pub(crate) fn erases(&self) -> bool {
        matches!(self, Self::Delete(_) | Self::Forget(_))
    }

    /// バージョンだけを変える。作品の中身は変わらない。
    pub(crate) fn is_version(&self) -> bool {
        matches!(self, Self::Keep { .. } | Self::Carry(..) | Self::Forget(_))
    }
}

/// まとめて当てる変更。当てる順番も、番号も、これを1つとして数える。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Batch {
    pub(crate) ops: Vec<Op>,
}

impl Batch {
    /// 同じまとまりの中で書いた段落を指す番号。
    pub(crate) const SELF: u64 = u64::MAX;

    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.ops.len()
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        pack(self)
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        unpack(bytes)
    }

    /// 変更を足す。同じ所を続けて書いたときは、あとのものだけを残す。
    ///
    /// `known` は、書いた段落が、このまとまりのほかにもあること。
    pub(crate) fn push(&mut self, op: Op, known: bool) {
        let since = |stop: &dyn Fn(&Op) -> bool| {
            let last = self.ops.iter().rposition(stop);
            last.map_or(0, |at| at + 1)
        };
        let found = match &op {
            Op::Set { id, field, .. } => {
                let since = match op.bars() {
                    true => since(&|op| !matches!(op, Op::Set { .. })),
                    false => since(&Op::fences),
                };
                let same = |old: &Op| matches!(old, Op::Set { id: a, field: b, .. } if a == id && b == field);
                (since..self.ops.len()).find(|at| same(&self.ops[*at]))
            }
            Op::Write { id, .. } => {
                let same = |old: &Op| matches!(old, Op::Write { id: old, .. } if old == id);
                (since(&Op::bars)..self.ops.len()).rfind(|at| same(&self.ops[*at]))
            }
            _ => None,
        };
        // 同じ段落を前にも書いていれば、終わりの変更だけを除いても、前の文が出てくる。
        let known = known
            || matches!(&op, Op::Write { id, .. } if self.ops[..found.unwrap_or_default()]
                .iter()
                .any(|old| matches!(old, Op::Write { id: old, .. } if old == id)));
        match (found.map(|at| (at, &mut self.ops[at])), op) {
            (
                Some((
                    found,
                    Op::Write {
                        base,
                        text: Some(text),
                        ..
                    },
                )),
                op @ Op::Write {
                    base: Self::SELF,
                    text: None,
                    ..
                },
            ) => {
                // このまとまりで足した段落を、このまとまりで消した。
                if *base == 0 && !known {
                    self.ops.remove(found);
                } else {
                    // ほかの端末の文に勝ったあとで消したなら、その文を戻さない。
                    *text = "".into();
                    self.ops.push(op);
                }
            }
            (
                Some((
                    _,
                    Op::Write {
                        text: Some(text), ..
                    },
                )),
                Op::Write {
                    base: Self::SELF,
                    text: Some(new_text),
                    ..
                },
            ) => *text = new_text,
            // 項目は、あとから書いた順番に当てる。
            (Some((at, Op::Set { .. })), op @ Op::Set { .. }) => {
                self.ops.remove(at);
                self.ops.push(op);
            }
            (_, op) => self.ops.push(op),
        }
    }

    /// 段落の番号 `from` を指す所を、`to` に替える。
    pub(crate) fn renumber(&mut self, from: u64, to: u64) {
        for op in &mut self.ops {
            if let Op::Write { base, .. } = op
                && *base == from
            {
                *base = to;
            }
        }
    }
}
