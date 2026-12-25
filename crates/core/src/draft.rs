//! ほかの端末が書いている途中の、仮の文。
//!
//! 番号が決まるまでは、書いた人が書き直すことも、届かずに終わることもある。確定した中身にも、残すものにも混ぜず、
//! 見せるときにだけ重ねる。

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::{Id, Order, Paragraph};

/// まだ番号の決まっていない段落の、いまの文。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub(crate) id: Id,
    pub(crate) of: Id,
    pub(crate) order: Order,
    /// 書き始めたときに見ていた版の番号。新しい段落なら 0。
    pub(crate) base: u64,
    /// `None` なら、消している。
    pub(crate) text: Option<Arc<str>>,
}

impl Draft {
    /// 端末 `by` が書いた仮の文を、`paragraph` の代わりに見せてよいか。`seq` は、決まっている終わりの番号。
    ///
    /// この端末でも書いているか、ほかの端末が先に書いていれば、見せない。
    pub(crate) fn covers(&self, paragraph: &Paragraph, by: Id, seq: u64) -> bool {
        let [version] = &paragraph.versions[..] else {
            return false;
        };
        // 途中まで番号が決まっても、その続きを見せ続ける。
        let follows = version.by == by && version.seq > self.base;
        version.seq <= seq && (version.seq == self.base || follows)
    }
}

/// 届いている仮の文。
#[derive(Clone, Default)]
pub(crate) struct Drafts {
    /// 送ってくる接続ごとの、書いている端末の番号と文。
    links: BTreeMap<u64, (Id, Vec<Draft>)>,
    /// この端末で消した、まだどこにも残っていない段落。残るまで見せない。
    hidden: BTreeSet<Id>,
}

impl Drafts {
    /// 接続 `link` の仮の文を替える。文の変わる話や付箋を返す。
    pub fn show(&mut self, link: u64, by: Id, drafts: Vec<Draft>) -> BTreeSet<Id> {
        let new = (!drafts.is_empty()).then_some((by, drafts));
        if self.links.get(&link) == new.as_ref() {
            return BTreeSet::new();
        }
        let old = match new.clone() {
            Some(new) => self.links.insert(link, new),
            None => self.links.remove(&link),
        };
        let drafts = self.links.values().flat_map(|(_, drafts)| drafts);
        let left: BTreeSet<Id> = drafts.map(|draft| draft.id).collect();
        self.hidden.retain(|id| left.contains(id));
        let both = old.iter().chain(&new).flat_map(|(_, drafts)| drafts);
        both.map(|draft| draft.of).collect()
    }

    /// すべて消す。文の変わる話や付箋を返す。
    pub fn clear(&mut self) -> BTreeSet<Id> {
        let old = std::mem::take(self);
        let drafts = old.links.values().flat_map(|(_, drafts)| drafts);
        drafts.map(|draft| draft.of).collect()
    }

    /// 段落 `id` を、残るまで見せない。
    pub fn hide(&mut self, id: Id) {
        self.hidden.insert(id);
    }

    /// 話や付箋 `of` の仮の文を、段落の番号ごとに返す。書いている端末の番号も付ける。
    pub fn of(&self, of: Id) -> BTreeMap<Id, (Id, &Draft)> {
        let all = self.links.values();
        let all = all.flat_map(|(by, drafts)| drafts.iter().map(|draft| (*by, draft)));
        all.filter(|(_, draft)| draft.of == of && !self.hidden.contains(&draft.id))
            .map(|(by, draft)| (draft.id, (by, draft)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::{Batch, Mirror, Parent, Replica};

    const EPISODE: u64 = 10;

    /// 同じ文を持つ2台。端末2には、まだ何も流していない。
    fn two(text: &str) -> (Replica, Replica) {
        let (mut a, mut b) = (Replica::new(1), Replica::new(2));
        a.add(EPISODE, Parent::Root);
        write(&mut a, text);
        settle(&mut a, &mut b);
        (a, b)
    }

    fn write(replica: &mut Replica, text: &str) {
        let shown = replica.lines(EPISODE);
        replica.edit(EPISODE, &shown, text);
    }

    /// `from` の変更に番号を付け、`to` にも届ける。
    fn settle(from: &mut Replica, to: &mut Replica) {
        let (count, batch) = from.outgoing().unwrap();
        let batch: Batch = batch.clone();
        let seq = from.seq() + 1;
        from.acknowledge(seq).unwrap();
        to.receive(&batch, from.me(), count, seq).unwrap();
    }

    fn flow(from: &Replica, to: &mut Replica) {
        to.show_drafts(from.me(), from.me(), from.drafts());
    }

    #[test]
    fn a_draft_is_shown_but_never_kept() {
        let (mut a, mut b) = two("海\n空");
        let before = b.state().clone();
        write(&mut a, "青い海\n雲\n空");
        flow(&a, &mut b);
        assert_eq!(b.text(EPISODE), "青い海\n雲\n空");
        assert!(*b.state() == before && !b.is_pending() && b.split().count() == 0);

        write(&mut a, "空");
        flow(&a, &mut b);
        assert_eq!(b.text(EPISODE), "空");

        b.clear_drafts();
        assert_eq!(b.text(EPISODE), "海\n空");
    }

    #[test]
    fn a_draft_goes_on_while_it_is_kept() {
        let (mut a, mut b) = two("海");
        write(&mut a, "海が\n光");
        flow(&a, &mut b);
        let (count, batch) = a.outgoing().unwrap();
        let batch = batch.clone();
        write(&mut a, "海が光る\n光の");
        flow(&a, &mut b);
        // 途中まで残っても、文は戻らない。
        a.acknowledge(2).unwrap();
        b.receive(&batch, 1, count, 2).unwrap();
        assert_eq!(b.text(EPISODE), "海が光る\n光の");
        flow(&a, &mut b);
        assert_eq!(b.text(EPISODE), "海が光る\n光の");
        settle(&mut a, &mut b);
        assert!(a.drafts().is_empty());
        flow(&a, &mut b);
        assert_eq!(b.text(EPISODE), "海が光る\n光の");
        assert!(a.state() == b.state());
    }

    #[test]
    fn writing_over_a_draft_keeps_both() {
        let (mut a, mut b) = two("海\n空");
        let mut mirror = Mirror::new(EPISODE, &b);
        write(&mut a, "青い海\n空");
        flow(&a, &mut b);
        mirror.follow(&b);
        // ほかの段落に書いても、仮の文を自分の文にしない。
        mirror.write("青い海\n空と雲", &mut b);
        assert_eq!(b.drafts().len(), 1);
        mirror.write("青い海だ\n空と雲", &mut b);
        // 書き始めたら、相手の続きで置き換えない。
        write(&mut a, "青い海へ\n空");
        flow(&a, &mut b);
        assert_eq!(b.text(EPISODE), "青い海だ\n空と雲");

        settle(&mut a, &mut b);
        settle(&mut b, &mut a);
        assert!(a.state() == b.state());
        let (_, paragraph) = a.split().next().unwrap();
        let texts: Vec<_> = paragraph.versions.iter().map(|v| v.text.clone()).collect();
        assert_eq!(texts, [Some("青い海へ".into()), Some("青い海だ".into())]);
    }

    #[test]
    fn a_draft_can_be_removed_before_it_is_kept() {
        let (mut a, mut b) = two("海\n空");
        let mut mirror = Mirror::new(EPISODE, &b);
        write(&mut a, "海\n青い空\n雲");
        flow(&a, &mut b);
        mirror.follow(&b);
        // 前の段落につなげても、同じ文が増え続けない。
        mirror.write("海青い空\n雲", &mut b);
        assert_eq!(mirror.follow(&b), []);
        mirror.write("海青い空雲", &mut b);
        assert_eq!(mirror.follow(&b), []);
        write(&mut a, "海\n青い空\n雲だ");
        flow(&a, &mut b);
        assert_eq!(b.text(EPISODE), "海青い空雲");
        // 残ったら、どちらで書いたものも消さない。
        settle(&mut a, &mut b);
        settle(&mut b, &mut a);
        assert_eq!(b.text(EPISODE), "海青い空雲\n青い空\n雲だ");
        assert!(a.state() == b.state());
    }

    #[test]
    fn a_late_draft_does_not_hide_what_came_after() {
        let (mut a, mut b) = two("海");
        write(&mut a, "青い海");
        flow(&a, &mut b);
        settle(&mut a, &mut b);
        // 流した文を消す知らせが届く前に、書き足した。
        write(&mut b, "青い海だ");
        assert_eq!(b.text(EPISODE), "青い海だ");
        settle(&mut b, &mut a);
        assert_eq!(b.text(EPISODE), "青い海だ");
        assert_eq!(b.split().count(), 0);
    }
}
