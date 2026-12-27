//! アカウントの、文書ごとの番号と使用量を覚えておく台帳。
//!
//! 同期をするサーバーは1つだけなので、保存のたびにデータベースに尋ねず、変更のまとまりを1行足すだけで済ませる。
//! 書くときは、台帳を部屋から取り出し、書き終えたと分かってから戻す。途中で切れたり、書けたか分からなかったり
//! したら、台帳は無くなり、次に使うときにデータベースから読み直す。もし覚え違えていても、同じ番号のまとまりは
//! 2つ入らないので、上書きにはならず、保存が誤りになる。

use std::collections::HashMap;

use fuminel_protocol::{Doc, Mark, Usage};

/// 中身の無い行もデータベースの場所を使うので、1行をこれだけに数える。
const ROW: u64 = 256;
/// 1つのアカウントで作れる文書の数。消したものも、行が残るので数える。台帳とつなぐときの一覧の大きさを、これで限る。
pub const DOCS: usize = 10_000;

pub struct Ledger {
    pub space: u64,
    used: u64,
    docs: HashMap<Doc, Line>,
}

/// 1つの文書。
#[derive(Default)]
struct Line {
    erased: bool,
    head: u64,
    /// 部分は、この番号までの変更を当てたもの。
    base: u64,
    /// 目録の大きさ。
    manifest: u64,
    /// まとまりを除いた使用量。
    size: u64,
    /// 残したすべてのまとまりの大きさの合計と、そのうち、部分に替えて消したもの。
    total: u64,
    folded: u64,
    /// この文書に入れた画像の大きさ。ほかの文書でも使っていれば、文書を消したあとも残る。変わったら、台帳ごと
    /// 読み直す。
    images: u64,
    /// 端末ごとの、最後に受け取ったまとまりが何番目か。まだ読んでいなければ `None`。
    senders: Option<HashMap<u64, u64>>,
}

/// データベースから読んだ1つの文書。`fuminel.ledger` の行。
pub struct Row {
    pub doc: Doc,
    pub erased: bool,
    pub head: u64,
    pub mark: Option<Mark>,
    pub base: u64,
    pub manifest: u64,
    pub size: u64,
    pub total: u64,
    pub folded: u64,
    pub images: u64,
}

/// 次に足すまとまりの、番号と、足したあとの大きさの合計。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Next {
    pub seq: u64,
    pub total: u64,
}

/// 足せないわけ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Never {
    /// 番号が続きになっていない。
    Stale,
    /// 完全に消した文書。
    Erased,
    /// 文書が多すぎて、新しく作れない。
    Full,
}

impl Line {
    fn used(&self) -> u64 {
        self.size + self.total - self.folded + self.images
    }
}

impl Ledger {
    pub fn new(space: u64, rows: &[Row]) -> Self {
        let line = |row: &Row| match row.erased {
            // 消す前に送られたものが、あとから残っていても、もう読めないので数えない。
            true => Line {
                erased: true,
                size: ROW,
                images: row.images,
                ..Line::default()
            },
            false => Line {
                erased: false,
                head: row.head,
                base: row.base,
                manifest: row.manifest,
                size: row.size,
                total: row.total,
                folded: row.folded,
                images: row.images,
                senders: None,
            },
        };
        let docs: HashMap<_, _> = rows.iter().map(|row| (row.doc, line(row))).collect();
        Self {
            space,
            used: docs.values().map(Line::used).sum(),
            docs,
        }
    }

    pub fn usage(&self) -> Usage {
        Usage {
            used: self.used,
            limit: self.space,
        }
    }

    /// 空いている容量。容量を下げたあとは、負になる。
    pub fn spare(&self) -> i64 {
        self.space.cast_signed() - self.used.cast_signed()
    }

    pub fn has(&self, doc: Doc) -> bool {
        self.docs.get(&doc).is_some_and(|line| !line.erased)
    }

    pub fn is_erased(&self, doc: Doc) -> bool {
        self.docs.get(&doc).is_some_and(|line| line.erased)
    }

    /// `seq` 番より後のものを読むときの、大きさの上限。
    pub fn reading(&self, doc: Doc, seq: u64) -> u64 {
        self.docs.get(&doc).map_or(0, |line| match seq {
            _ if seq >= line.head => line.manifest,
            _ if seq >= line.base => line.manifest + line.total - line.folded,
            _ => line.used() - line.images,
        })
    }

    /// データベースから読んだいちばん新しい番号が、覚えているものと合う。
    pub fn agrees(&self, doc: Doc, head: u64) -> bool {
        self.docs.get(&doc).map_or(0, |line| line.head) == head
    }

    /// 端末ごとの番号を、まだ読んでいない。
    pub fn lacks_senders(&self, doc: Doc) -> bool {
        self.docs
            .get(&doc)
            .is_some_and(|line| !line.erased && line.senders.is_none())
    }

    pub fn learn(&mut self, doc: Doc, senders: HashMap<u64, u64>) {
        if let Some(line) = self.docs.get_mut(&doc) {
            line.senders = Some(senders);
        }
    }

    /// 端末 `device` の `count` 番目のまとまりを足す場所。
    pub fn next(&self, doc: Doc, device: u64, count: u64, size: usize) -> Result<Next, Never> {
        let line = self.docs.get(&doc);
        if line.is_some_and(|line| line.erased) {
            return Err(Never::Erased);
        }
        if line.is_none() && self.docs.len() >= DOCS {
            return Err(Never::Full);
        }
        let senders = line.and_then(|line| line.senders.as_ref());
        let last = senders.and_then(|senders| senders.get(&device));
        if last.copied().unwrap_or(0).checked_add(1) != Some(count) {
            return Err(Never::Stale);
        }
        let (head, total) = line.map_or((0, 0), |line| (line.head, line.total));
        Ok(Next {
            seq: head + 1,
            total: total + size as u64 + ROW,
        })
    }

    /// `next` を足しても、容量に収まる。
    pub fn fits(&self, doc: Doc, next: Next) -> bool {
        let line = self.docs.get(&doc);
        let grown = line.map_or(next.total + ROW, |line| next.total - line.total);
        self.used + grown <= self.space
    }

    /// まとまりを足した。
    pub fn keep(&mut self, doc: Doc, device: u64, count: u64, next: Next) {
        self.change(doc, |line| {
            (line.head, line.total) = (next.seq, next.total);
            if let Some(senders) = &mut line.senders {
                senders.insert(device, count);
            }
        });
    }

    /// 部分を `base` 番までのものに替えた。
    pub fn replace(&mut self, doc: Doc, base: u64, manifest: usize, (size, folded): (u64, u64)) {
        self.change(doc, |line| {
            line.base = base;
            line.manifest = manifest as u64;
            (line.size, line.folded) = (size, folded);
        });
    }

    fn change(&mut self, doc: Doc, act: impl FnOnce(&mut Line)) {
        // 初めての文書なら、その行の分も、ここで増える。
        let before = self.docs.get(&doc).map_or(0, Line::used);
        let line = self.docs.entry(doc).or_insert_with(|| Line {
            size: ROW,
            senders: Some(HashMap::new()),
            ..Line::default()
        });
        act(line);
        self.used = self.used - before + line.used();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_kept_is_counted_and_numbered() {
        let mut ledger = Ledger::new(5_000, &[]);
        let next = ledger.next(7, 1, 1, 600).unwrap();
        assert!(next == Next { seq: 1, total: 856 } && ledger.fits(7, next));
        ledger.keep(7, 1, 1, next);
        assert_eq!(ledger.usage().used, 856 + 256);
        // 同じものは2度足せない。ほかの端末は、1から数える。
        assert_eq!(ledger.next(7, 1, 1, 600), Err(Never::Stale));
        assert_eq!(ledger.next(7, 1, 3, 600), Err(Never::Stale));
        let next = ledger.next(7, 2, 1, 600).unwrap();
        ledger.keep(7, 2, 1, next);
        assert_eq!((next.seq, ledger.usage().used), (2, 2 * 856 + 256));
        let large = ledger.next(7, 1, 2, 4_000).unwrap();
        assert!(!ledger.fits(7, large));

        // 1番までを部分に替えると、残るのは2番だけになる。
        assert_eq!(ledger.reading(7, 0), 2 * 856);
        ledger.replace(7, 1, 100, (1_000, 856));
        assert_eq!(ledger.usage().used, 1_000 + 856);
        assert_eq!(ledger.reading(7, 0), 1_000 + 856);
        assert_eq!((ledger.reading(7, 1), ledger.reading(7, 2)), (956, 100));
    }

    fn erased(doc: Doc, images: u64) -> Row {
        Row {
            doc,
            erased: true,
            head: 3,
            mark: None,
            base: 0,
            manifest: 0,
            size: 256,
            total: 900,
            folded: 0,
            images,
        }
    }

    #[test]
    fn an_erased_document_counts_only_the_images_used_elsewhere() {
        let ledger = Ledger::new(5_000, &[erased(7, 1_000)]);
        assert!(ledger.is_erased(7) && !ledger.has(7));
        assert_eq!(ledger.usage().used, 1_256);
        assert_eq!(ledger.next(7, 1, 1, 600), Err(Never::Erased));
    }

    #[test]
    fn erased_documents_count_towards_how_many_can_be_made() {
        let rows: Vec<_> = (0..DOCS as Doc).map(|doc| erased(doc, 0)).collect();
        let ledger = Ledger::new(100_000_000, &rows);
        assert_eq!(ledger.next(DOCS as Doc, 1, 1, 600), Err(Never::Full));
        assert_eq!(ledger.next(0, 1, 1, 600), Err(Never::Erased));
    }

    #[test]
    fn numbers_not_read_yet_are_asked_for() {
        let row = Row {
            doc: 7,
            erased: false,
            head: 5,
            mark: None,
            base: 3,
            manifest: 100,
            size: 1_000,
            total: 4_000,
            folded: 2_500,
            images: 700,
        };
        let mut ledger = Ledger::new(5_000, &[row]);
        assert_eq!((ledger.usage().used, ledger.spare()), (3_200, 1_800));
        // 画像は、文書と一緒には読まない。
        assert_eq!(ledger.reading(7, 0), 2_500);
        assert!(ledger.lacks_senders(7) && !ledger.lacks_senders(8));
        assert!(ledger.agrees(7, 5) && ledger.agrees(8, 0) && !ledger.agrees(7, 4));
        ledger.learn(7, HashMap::from([(1, 4)]));
        assert_eq!(ledger.next(7, 1, 5, 600).unwrap().seq, 6);
    }
}
