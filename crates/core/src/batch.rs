//! 変更と、そのまとまり。

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{
    Field, Id, Order, Value,
    replica::{pack, unpack},
};

/// 1つの変更。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Op {
    /// 項目を書く。`None` なら消す。
    Set(Id, Field, Option<Value>),
    /// 段落を書く。消されていても元に戻せるように、置く場所も持つ。
    Write {
        id: Id,
        of: Id,
        order: Order,
        /// 書いた人が見ていた版の番号。新しい段落なら 0。
        base: u64,
        /// `None` なら消す。
        text: Option<Arc<str>>,
    },
    /// ぶつかった段落の版から、`keep` を選ぶ。`seen` は、選んだ人に見えていた版。
    Choose { id: Id, keep: u64, seen: Vec<u64> },
    /// 段落 `id` の、選ばれなかった版のうち、文の照合値が `digest` のものを完全に消す。
    Drop { id: Id, digest: u64 },
}

impl Op {
    /// 段落の当て方は、この変更の前と後で変わる。順番を入れ替えられない。
    pub(crate) fn bars(&self) -> bool {
        match self {
            Self::Set(_, field, _) => {
                matches!(field, Field::Locked | Field::Place | Field::Erased)
            }
            Self::Choose { .. } | Self::Drop { .. } => true,
            Self::Write { .. } => false,
        }
    }

    /// 話や付箋などを、完全に消す。
    pub(crate) fn erases(&self) -> bool {
        matches!(self, Self::Set(_, Field::Erased, _))
    }
}

/// まとめて当てる変更。当てる順番も、番号も、これを1つとして数える。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Batch {
    pub(crate) ops: Vec<Op>,
}

impl Batch {
    /// 同じまとまりの中で書いた版を指す番号。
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
    pub(crate) fn push(&mut self, op: Op) {
        let writes = |op: &Op| !matches!(op, Op::Set(..));
        // 消すものに書いた文は、送っても捨てられるだけになる。
        if let Op::Set(id, Field::Erased, _) = &op {
            self.ops
                .retain(|op| !matches!(op, Op::Write { of, .. } if of == id));
        }
        let since = |stop: &dyn Fn(&Op) -> bool| {
            let last = self.ops.iter().rposition(stop);
            last.map_or(0, |at| at + 1)
        };
        let found = match &op {
            Op::Set(id, field, _) => {
                let since = match op.bars() {
                    true => since(&|op| writes(op) || op.erases()),
                    false => since(&Op::erases),
                };
                let same = |old: &Op| matches!(old, Op::Set(a, b, _) if a == id && b == field);
                (since..self.ops.len()).find(|at| same(&self.ops[*at]))
            }
            Op::Write { id, .. } => {
                let same = |old: &Op| matches!(old, Op::Write { id: old, .. } if old == id);
                (since(&Op::bars)..self.ops.len()).rfind(|at| same(&self.ops[*at]))
            }
            Op::Choose { .. } | Op::Drop { .. } => None,
        };
        match (found.map(|at| (at, &mut self.ops[at])), op) {
            (
                Some((at, Op::Write { base, text, .. })),
                Op::Write {
                    base: new_base,
                    text: new_text,
                    ..
                },
            ) if new_base == Self::SELF => {
                // このまとまりで足した段落を、このまとまりで消した。
                if *base == 0 && new_text.is_none() {
                    self.ops.remove(at);
                } else {
                    *text = new_text;
                }
            }
            // 項目は、あとから書いた順番に当てる。
            (Some((at, Op::Set(..))), op @ Op::Set(..)) => {
                self.ops.remove(at);
                self.ops.push(op);
            }
            (_, op) => self.ops.push(op),
        }
    }

    /// 版の番号 `from` を指す所を、`to` に替える。
    pub(crate) fn renumber(&mut self, from: u64, to: u64) {
        for op in &mut self.ops {
            match op {
                Op::Set(..) | Op::Drop { .. } => {}
                Op::Write { base, .. } => replace(base, from, to),
                Op::Choose { keep, seen, .. } => {
                    replace(keep, from, to);
                    seen.iter_mut().for_each(|seen| replace(seen, from, to));
                }
            }
        }
    }
}

fn replace(seq: &mut u64, from: u64, to: u64) {
    if *seq == from {
        *seq = to;
    }
}
