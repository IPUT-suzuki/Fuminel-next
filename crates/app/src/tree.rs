//! 目次と資料の、親から子へ続く線と字下げ。

use egpui::ListRow;
use gpui::{Styled, px};

/// 1つ中に入るごとの字下げと、字下げを増やすのをやめる深さ。
pub(crate) const STEP: f32 = 18.;
pub(crate) const DEEPEST: usize = 6;

/// `more` は外側の階層から順に、同じ親の下にまだ行が続くかどうか。
/// 資料の印は、フォルダを開く矢印の分だけ空けてフォルダの印とそろえる。
pub(crate) fn row(mut row: ListRow, more: &[bool], leave_arrow_space: bool) -> ListRow {
    let left = 6. + STEP * (more.len() + usize::from(leave_arrow_space)) as f32;
    for (level, &continues) in more.iter().enumerate() {
        // 親の矢印の真下から、この行の印の少し手前まで。
        let x = 13. + STEP * level as f32;
        if level + 1 == more.len() {
            row = row.tree_line(px(x), px(left - x - 4.), continues);
        } else if continues {
            row = row.tree_line(px(x), px(0.), true);
        }
    }
    row.pl(px(left))
}

/// 表示する行を下からたどり、各階層で下に続く線を覚える。
#[derive(Default)]
pub(crate) struct Branches {
    more: [bool; DEEPEST],
    below: usize,
}

impl Branches {
    pub fn above(&mut self, depth: usize) -> &[bool] {
        let depth = depth.min(DEEPEST);
        // ひとつ下の行が兄弟なら、そこまで線を延ばす。子の階層の線はここで終わる。
        if self.below > 0 {
            self.more[self.below - 1] = true;
        }
        self.more[depth..].fill(false);
        self.below = depth;
        &self.more[..depth]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branches_end_at_the_last_visible_child() {
        let mut lines = Branches::default();
        // 下から、親の最後の資料、その手前のフォルダの中の資料2つ、フォルダ、親。
        assert_eq!(lines.above(1), [false]);
        assert_eq!(lines.above(2), [true, false]);
        assert_eq!(lines.above(2), [true, true]);
        assert_eq!(lines.above(1), [true]);
        assert!(lines.above(0).is_empty());
        assert_eq!(lines.above(2), [false, false]);
        assert_eq!(lines.above(1), [false]);
        assert_eq!(lines.above(DEEPEST + 1).len(), DEEPEST);
    }
}
