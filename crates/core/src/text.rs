//! 1つの文と、段落の並びの間の行き来。

use std::{ops::Range, sync::Arc};

use crate::{Id, Order, Replica};

/// 見せている段落。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub id: Id,
    pub order: Order,
    pub text: Arc<str>,
}

/// 文の `range`（バイト）を `new` に替える。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub range: Range<usize>,
    pub new: String,
}

/// 書いている欄が見せている文。欄の側で持つ。
///
/// 変換の途中など、ほかの端末の変更をすぐには見せられないことがある。見せていた文からの変更だけを書くので、
/// まだ見せていない変更を消さない。
pub struct Mirror {
    of: Id,
    lines: Vec<Line>,
    text: String,
    /// 最後に合わせたときの [`Replica::text_revision`]。
    seen: u64,
}

impl Mirror {
    /// 話や付箋 `of` の、いまの文を見せる。
    pub fn new(of: Id, replica: &Replica) -> Self {
        let lines = replica.lines(of);
        let text = join(&lines);
        let seen = replica.text_revision(of);
        Self {
            of,
            lines,
            text,
            seen,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// 欄で文が `text` になったので、変わった段落を書く。変わっていなければ `false`。
    pub fn write(&mut self, text: &str, replica: &mut Replica) -> bool {
        if text == self.text {
            return false;
        }
        self.lines = replica.edit(self.of, &self.lines, text);
        self.text = text.to_owned();
        true
    }

    /// 欄の文をいまの文に合わせる手順。前から順に当てる。
    pub fn follow(&mut self, replica: &Replica) -> Vec<Edit> {
        let now = replica.text_revision(self.of);
        if self.seen == now {
            return Vec::new();
        }
        self.seen = now;
        let lines = replica.lines(self.of);
        let edits = edits(&self.lines, &lines);
        for edit in &edits {
            self.text.replace_range(edit.range.clone(), &edit.new);
        }
        self.lines = lines;
        edits
    }
}

pub(crate) fn join(lines: &[Line]) -> String {
    let texts: Vec<&str> = lines.iter().map(|line| &*line.text).collect();
    texts.join("\n")
}

/// `before` の並びの文を `after` の並びの文に替える手順。前から順に当てる。
///
/// 変わった段落だけを替えるので、ほかの段落に置いたカーソルは動かない。
pub fn edits(before: &[Line], after: &[Line]) -> Vec<Edit> {
    let key = |line: &Line| (line.order.clone(), line.id);
    let mut edits = Vec::new();
    // 替えたあとの文の中の、いまの場所。
    let mut at = 0;
    let (mut old, mut new) = (0, 0);
    // どちらかの段落が1つも無くても、空の段落が1つあるのと同じ文になる。
    let (mut left, mut placed) = (before.len(), 0);
    while old < before.len() || new < after.len() {
        let order = match (before.get(old), after.get(new)) {
            (Some(a), Some(b)) => key(a).cmp(&key(b)),
            (Some(_), None) => std::cmp::Ordering::Less,
            _ => std::cmp::Ordering::Greater,
        };
        if order.is_eq() {
            let (a, b) = (&before[old].text, &after[new].text);
            if a != b {
                let edit = trim(a, b);
                edits.push(Edit {
                    range: at + edit.range.start..at + edit.range.end,
                    new: edit.new,
                });
            }
            at += b.len() + 1;
            placed += 1;
            left -= 1;
            old += 1;
            new += 1;
        } else if order.is_lt() {
            let length = before[old].text.len();
            // 前に段落が残っていて後ろに無ければ、前の改行ごと消す。
            let range = match (left > 1, placed > 0) {
                (true, _) => at..at + length + 1,
                (false, true) => at - 1..at + length,
                (false, false) => at..at + length,
            };
            if !range.is_empty() {
                edits.push(Edit {
                    range,
                    new: String::new(),
                });
            }
            left -= 1;
            old += 1;
        } else {
            let text = &after[new].text;
            let (at_edit, new_text) = match (left > 0, placed > 0) {
                (true, _) => (at, format!("{text}\n")),
                (false, true) => (at - 1, format!("\n{text}")),
                (false, false) => (at, text.to_string()),
            };
            if !new_text.is_empty() {
                edits.push(Edit {
                    range: at_edit..at_edit,
                    new: new_text,
                });
            }
            at += text.len() + 1;
            placed += 1;
            new += 1;
        }
    }
    edits
}

/// 前と後ろの同じ部分を除いた替え方。
fn trim(before: &str, after: &str) -> Edit {
    let same = |pairs: &mut dyn Iterator<Item = (char, char)>| -> usize {
        pairs
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum()
    };
    let head = same(&mut before.chars().zip(after.chars()));
    let (old, new) = (&before[head..], &after[head..]);
    let tail = same(&mut old.chars().rev().zip(new.chars().rev()));
    Edit {
        range: head..before.len() - tail,
        new: new[..new.len() - tail].to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(place: u64, text: &str) -> Line {
        let order = postcard::from_bytes(&[1, place as u8 + 1]).unwrap();
        Line {
            id: place,
            order,
            text: text.into(),
        }
    }

    #[test]
    fn edits_turn_one_text_into_the_other() {
        // 段落ごとに、無い・空・文のどれかにして、すべての組み合わせを試す。
        let kinds = [None, Some(""), Some("海"), Some("光る海")];
        let every = |mut code: usize| -> Vec<Line> {
            (0..4)
                .filter_map(|place| {
                    let kind = kinds[code % 4];
                    code /= 4;
                    Some(line(place, kind?))
                })
                .collect()
        };
        for before in 0..256 {
            for after in 0..256 {
                let (before, after) = (every(before), every(after));
                let mut text = join(&before);
                for edit in edits(&before, &after) {
                    text.replace_range(edit.range, &edit.new);
                }
                assert_eq!(text, join(&after), "{before:?} → {after:?}");
            }
        }
    }

    #[test]
    fn only_the_changed_part_is_replaced() {
        let before = [line(0, "海が光る。"), line(1, "空は青い。")];
        let after = [line(0, "海が光る。"), line(1, "空は赤い。")];
        let edit = Edit {
            range: 22..25,
            new: "赤".into(),
        };
        assert_eq!(edits(&before, &after), [edit]);
    }
}
