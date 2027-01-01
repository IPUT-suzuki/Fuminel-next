//! 開いている文書の同期。

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, hash_map::Entry},
    fmt,
};

use fuminel_core::{Batch, Draft, Part, Replica};
use fuminel_crypto::{DocKey, Master, sha256};
use fuminel_protocol::{
    Doc, LARGEST, LIBRARY, LIVE, Mark, Opened, Sealed, Tag, ToClient, ToServer, decode, encode,
};

/// 変更がこれより多くたまったら、クラウドの部分を替える。
const LOG_LIMIT: u64 = 256 << 10;
/// 一度に送る中身の上限。番号などを足しても、サーバーの上限を超えない大きさにする。
const MOST: usize = if cfg!(test) { 1 << 20 } else { LARGEST - 1024 };

/// 同期を続けられない理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// 届いたものの封が開かない。
    Sealed,
    /// 新しい Fuminel が書いたもので、読めない。
    Newer,
    /// クラウドから完全に消されている。
    Erased,
    /// 書いたものが大きすぎて、一度に送れない。小さくなれば、また送れる。
    Large,
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Sealed => "クラウドの中身を開けませんでした",
            Self::Erased => "この作品は、ほかの端末で削除されました",
            Self::Large => "一度に書き足した文が大きすぎて、送れません。減らすと、同期が戻ります",
            Self::Newer => "新しい Fuminel で書かれています。画面を読み直してください",
        })
    }
}

/// クラウドにあるはずの部分の目録：印ごとの、替えたときの番号と、中身があるか。
///
/// 端末で封をしておき、サーバーが部分を抜いたり、消えたことにしたり、古いものに替えたりすると分かるようにする。
#[derive(Default)]
struct Manifest {
    /// この番号までの変更を当てたもの。
    base: u64,
    parts: BTreeMap<Tag, (u64, bool)>,
}

impl Manifest {
    fn open(key: &DocKey, base: u64, sealed: &[u8]) -> Result<Self, Trouble> {
        if base == 0 {
            return Ok(Self::default());
        }
        let bytes = key.open_manifest(base, sealed).ok_or(Trouble::Sealed)?;
        let parts = decode(&bytes).ok_or(Trouble::Newer)?;
        Ok(Self { base, parts })
    }

    /// `seq` 番より後に替わったものが、`parts` にすべてあり、ほかには何も無いか。
    fn matches(&self, seq: u64, parts: &[(Tag, u64, Option<Vec<u8>>)]) -> bool {
        let expected = self.parts.iter().filter(|(_, (at, _))| *at > seq);
        let expected: BTreeSet<_> = expected.map(|(tag, (at, is))| (*tag, *at, *is)).collect();
        let found = parts
            .iter()
            .map(|(tag, at, bytes)| (*tag, *at, bytes.is_some()));
        parts.len() == expected.len() && found.collect::<BTreeSet<_>>() == expected
    }

    /// `parts` を替えたあとの目録に、封をする。
    fn seal_with(&self, key: &DocKey, seq: u64, parts: &[(Tag, Option<Vec<u8>>)]) -> Vec<u8> {
        let mut after = self.parts.clone();
        for (tag, bytes) in parts {
            // 初めから無いものは、サーバーも残さない。
            if bytes.is_some() || after.contains_key(tag) {
                after.insert(*tag, (seq, bytes.is_some()));
            }
        }
        key.seal_manifest(seq, &encode(&after))
    }
}

/// 封をしたまとまりの照合値。サーバーも、同じ計算をする。
fn mark(sealed: &[u8]) -> Mark {
    let digest = sha256(sealed);
    std::array::from_fn(|at| digest[at])
}

/// 1つの文書の、クラウドとのつながり。
struct Link {
    key: DocKey,
    /// 続きを頼んだときの番号と、返事の届いていない頼みの数。
    asked: u64,
    asking: usize,
    /// 続きを受け取り終えて、送れる。
    live: bool,
    /// つながったばかりで、まだ続きを受け取り終えていない。
    returning: bool,
    /// 続きを受け取り終えたときの番号。手元がこれより前に戻ったら、受け取り終える前と同じに扱う。
    caught: u64,
    /// 送れないでいる間にほかの端末が書き進めていたら、手元の分を取り分ける。本棚は、項目ごとに合わせる。
    aside: bool,
    /// 送れないでいる間に、ほかの端末が書き進めた。送れるようになったら、続きをまとめて受け取る。
    behind: bool,
    others: bool,
    /// ほかの端末に見せている、書いている途中の文。
    flowed: Vec<Draft>,
    /// 送って、返事を待っているまとまりと、その大きさと照合値。
    pushing: Option<(Batch, u64, Mark)>,
    compacting: bool,
    /// 容量がいっぱいで、残せなかった。
    full: bool,
    /// 部分ごと替えても残せなかったときの、中身の大きさ。これより小さくなるまで、もう試さない。
    tried: Option<usize>,
    /// 一度に送れなかったまとまりの、封をする前の大きさ。これより小さくなるまで、もう試さない。
    large: Option<usize>,
    log_size: u64,
    manifest: Manifest,
    trouble: Option<Trouble>,
}

/// 開いている文書のすべて。
#[derive(Default)]
pub struct Docs(HashMap<Doc, Link>);

impl Docs {
    /// 文書を開く。つなぎ直したときと、続きがそろわなかったときにも呼ぶ。
    pub fn open(&mut self, doc: Doc, master: &Master, replica: &Replica) -> ToServer {
        let key = master.doc(doc);
        let link = match self.0.entry(doc) {
            Entry::Occupied(link) => {
                let link = link.into_mut();
                link.key = key;
                link
            }
            Entry::Vacant(empty) => empty.insert(Link::new(doc, key)),
        };
        link.ask(doc, replica)
    }

    pub fn close(&mut self, doc: Doc) -> Option<ToServer> {
        self.0.remove(&doc).map(|_| ToServer::Close { doc })
    }

    /// 届いた続きを、当てずに捨てた。あとで開き直す。
    pub fn put_off(&mut self, doc: Doc) {
        if let Some(link) = self.0.get_mut(&doc) {
            link.asking = link.asking.saturating_sub(1);
        }
    }

    /// 接続が切れた。
    pub fn disconnect(&mut self) {
        self.0.clear();
    }

    /// 主鍵が新しくなった。前の鍵で封をしたものも、そのまま読める。
    pub fn rekey(&mut self, master: &Master) {
        for (doc, link) in &mut self.0 {
            link.key = master.doc(*doc);
        }
    }

    /// 続きを受け取り終えて、送るものも残っていない。
    pub fn is_settled(&self, doc: Doc, replica: &Replica) -> bool {
        let link = self.0.get(&doc);
        link.is_some_and(|link| link.live && !link.waits() && !link.behind) && !replica.is_pending()
    }

    /// 送って、返事を待っている。
    pub fn is_pushing(&self, doc: Doc) -> bool {
        self.0.get(&doc).is_some_and(Link::waits)
    }

    /// いま送れる。
    pub fn can_push(&self, doc: Doc) -> bool {
        let link = self.0.get(&doc);
        link.is_some_and(|link| link.live && !link.waits())
    }

    /// 同じ文書を、ほかの端末も開いている。
    pub fn has_others(&self, doc: Doc) -> bool {
        self.0.get(&doc).is_some_and(|link| link.others)
    }

    pub fn is_full(&self, doc: Doc) -> bool {
        self.0.get(&doc).is_some_and(|link| link.full)
    }

    pub fn trouble(&self, doc: Doc) -> Option<Trouble> {
        let link = self.0.get(&doc)?;
        link.trouble.or(link.large.map(|_| Trouble::Large))
    }

    /// 容量に空きができた。残せなかったものを、もう一度送れるようにする。
    pub fn make_room(&mut self) {
        for link in self.0.values_mut() {
            (link.full, link.tried) = (false, None);
        }
    }

    /// 書いた変更をまとめて送る。前に送ったものの返事を待っている間は、送らずにためる。
    ///
    /// 容量がいっぱいなら、変更を当てた部分と替えてもらう。
    pub fn push(&mut self, doc: Doc, me: u64, replica: &mut Replica) -> Option<ToServer> {
        if !self.can_push(doc) {
            return None;
        }
        let link = self.0.get_mut(&doc)?;
        if link.behind {
            return link.fits(replica).then(|| link.ask(doc, replica));
        }
        if link.full {
            return link.fold(doc, me, replica);
        }
        let seen = replica.seq();
        let (count, batch) = replica.outgoing()?;
        let whole = batch.to_bytes();
        if link.large.is_some_and(|large| whole.len() >= large) {
            return None;
        }
        let bytes = link.key.seal_batch(me, count, seen, &whole);
        if bytes.len() > MOST {
            link.large = Some(whole.len());
            return None;
        }
        link.large = None;
        link.pushing = Some((batch.clone(), bytes.len() as u64, mark(&bytes)));
        Some(ToServer::Push { doc, count, bytes })
    }

    /// 書いている途中の文を、ほかの端末にすぐ見せる。見せているものと同じなら `None`。
    pub fn flow(&mut self, doc: Doc, me: u64, replica: &Replica) -> Option<ToServer> {
        let link = self.0.get_mut(&doc)?;
        if !link.live || !link.others {
            return None;
        }
        let count = replica.next_count(me);
        let mut drafts = replica.drafts();
        let mut bytes = encode(&(count, &drafts));
        // 封をして足される分を空けておく。大きすぎれば、前に見せたものも消し、残してから届ける。
        if bytes.len() > LIVE - 1024 {
            drafts.clear();
            bytes = encode(&(count, &drafts));
        }
        if drafts == link.flowed {
            return None;
        }
        let bytes = link.key.seal_live(me, &bytes);
        link.flowed = drafts;
        Some(ToServer::Live { doc, bytes })
    }

    /// 書いている途中の文を、ほかの端末に見せている。
    pub fn is_flowing(&self, doc: Doc) -> bool {
        self.0.get(&doc).is_some_and(|link| !link.flowed.is_empty())
    }

    /// 変更がたまっているか、完全に消したものがあれば、クラウドの部分を替える。
    pub fn compact(&mut self, doc: Doc, replica: &Replica) -> Option<ToServer> {
        let link = self.0.get_mut(&doc)?;
        if replica.sent().is_none() {
            // 送れなかったものを、すべて消した。
            link.large = None;
        }
        if link.behind {
            // 送るものが無くなったので、続きを受け取れる。
            return (!replica.is_pending()).then(|| link.ask(doc, replica));
        }
        if !link.live || link.full || link.waits() {
            return None;
        }
        if link.log_size <= LOG_LIMIT && !replica.has_erased() {
            return None;
        }
        let (base, seq) = (replica.base(), replica.seq());
        if seq <= base || link.manifest.base != base {
            return None;
        }
        let parts = link.seal(replica, seq);
        let manifest = link.manifest.seal_with(&link.key, seq, &parts);
        let sizes = parts
            .iter()
            .map(|(_, bytes)| bytes.as_ref().map_or(0, Vec::len) + 32);
        if manifest.len() + sizes.sum::<usize>() > MOST {
            // 大きすぎて、一度に替えられない。変更がまたたまるまで、試さない。
            link.log_size = 0;
            return None;
        }
        link.compacting = true;
        Some(ToServer::Compact {
            doc,
            base,
            seq,
            parts,
            manifest,
        })
    }

    /// 文書に届いたものを当てる。開き直すことになれば、送るものを返す。
    pub fn receive(
        &mut self,
        doc: Doc,
        message: ToClient,
        master: &Master,
        replica: &mut Replica,
    ) -> Option<ToServer> {
        let link = self.0.get_mut(&doc)?;
        if link.trouble.is_some() {
            return None;
        }
        let result = match message {
            ToClient::Opened { opened, .. } => {
                link.asking = link.asking.saturating_sub(1);
                if link.asking > 0 {
                    // 前の頼みへの返事。いまの番号からの続きではない。
                    return None;
                }
                replica.clear_drafts();
                link.opened(opened, replica)
            }
            ToClient::Live { .. } if !link.live || link.behind => return None,
            ToClient::Live {
                link: from,
                device,
                bytes,
                ..
            } => {
                let opened = link.key.open_live(device, &bytes);
                let opened = opened.and_then(|opened| decode::<(u64, Vec<Draft>)>(&opened));
                // もう残っているまとまりの、途中の文は見せない。サーバーが、古いものを送り直せないようにする。
                let new = opened.filter(|(count, _)| *count >= replica.next_count(device));
                // 残すものではないので、開けられなくても同期は止めない。
                match new {
                    Some((_, drafts)) => replica.show_drafts(from, device, drafts),
                    None if bytes.is_empty() => replica.show_drafts(from, device, Vec::new()),
                    None => {}
                }
                return None;
            }
            // 続きを受け取る前に届いたものは、続きの中にも入っている。
            ToClient::Batch { .. } | ToClient::Compacted { .. } if link.behind => return None,
            ToClient::Batch { .. } if !link.live => return None,
            ToClient::Batch { sealed, .. } => {
                // つながっていても、残せないでいる間は、オフラインと同じに扱う。1つ届くたびに手元の分を取り分けると、
                // 作品のコピーがいくつもできる。
                let stuck = link.aside && (link.full || link.large.is_some());
                if stuck && replica.is_pending() {
                    link.behind = true;
                    (link.pushing, link.compacting) = (None, false);
                    replica.clear_drafts();
                    return None;
                }
                link.batch(&sealed, replica)
            }
            ToClient::Kept { seq, .. } => {
                let pushed = link.pushing.take();
                link.log_size += pushed.as_ref().map_or(0, |(_, size, _)| *size);
                if seq <= replica.seq() {
                    // 同じ端末のほかの画面が、先に受け取っていた。
                    Ok(())
                } else if let Some((batch, _, mark)) = pushed
                    && replica.sent() == Some(&batch)
                {
                    (link.full, link.tried) = (false, None);
                    let kept = replica.acknowledge(seq).map_err(|_| Problem::Gap);
                    kept.map(|()| replica.set_trace(mark))
                } else {
                    // 返事を待つ間にほかの画面に合わせ、送ったものとは別のまとまりに替わっている。
                    Err(Problem::Gap)
                }
            }
            ToClient::Stale { .. } => Err(Problem::Gap),
            ToClient::Erased { .. } => Err(Trouble::Erased.into()),
            // 開き直す前に送ったものへの返事。
            ToClient::Full { .. } if !link.live => return None,
            ToClient::Full { .. } => {
                link.full = true;
                link.pushing = None;
                link.compacting = false;
                Ok(())
            }
            ToClient::Others { others, .. } => {
                link.others = others;
                if !others {
                    link.flowed.clear();
                    replica.clear_drafts();
                }
                Ok(())
            }
            ToClient::Compacted { seq, manifest, .. } => Manifest::open(&link.key, seq, &manifest)
                .map(|manifest| {
                    link.manifest = manifest;
                    replica.rebased(seq);
                    link.compacting = false;
                    link.log_size = 0;
                })
                .map_err(Problem::Trouble),
            _ => Ok(()),
        };
        match result {
            Ok(()) => None,
            Err(Problem::Gap | Problem::Behind | Problem::Forked) => {
                Some(self.open(doc, master, replica))
            }
            Err(Problem::Trouble(trouble)) => {
                link.live = false;
                link.trouble = Some(trouble);
                replica.clear_drafts();
                None
            }
        }
    }
}

enum Problem {
    /// 番号が続いていない。開き直して、続きを受け取る。
    Gap,
    /// クラウドが、手元より前の状態に戻っている。端末にあるものを、すべて送り直す。
    Behind,
    /// 番号はそろっていても、中身が違う。前の状態に戻ったあとで、ほかの端末が書いている。
    Forked,
    Trouble(Trouble),
}

impl From<Trouble> for Problem {
    fn from(trouble: Trouble) -> Self {
        Self::Trouble(trouble)
    }
}

impl Link {
    fn new(doc: Doc, key: DocKey) -> Self {
        Self {
            key,
            asked: 0,
            asking: 0,
            live: false,
            returning: true,
            caught: 0,
            aside: doc != LIBRARY,
            behind: false,
            others: false,
            flowed: Vec::new(),
            pushing: None,
            compacting: false,
            full: false,
            tried: None,
            large: None,
            log_size: 0,
            manifest: Manifest::default(),
            trouble: None,
        }
    }

    /// いまの番号からの続きを頼む。サーバーでは開いたままなので、ほかの端末のことは、変わるまで伝えてこない。
    fn ask(&mut self, doc: Doc, replica: &Replica) -> ToServer {
        let seq = replica.seq();
        self.returning |= self.behind || seq < self.caught;
        self.asked = seq;
        self.asking += 1;
        (self.live, self.behind) = (false, false);
        (self.pushing, self.compacting) = (None, false);
        (self.full, self.tried, self.large) = (false, None, None);
        self.log_size = 0;
        self.manifest = Manifest::default();
        self.trouble = None;
        ToServer::Open { doc, seq }
    }

    /// 送れなかったものが、断られたときより小さくなったか、空きができた。
    fn fits(&self, replica: &mut Replica) -> bool {
        if self.full {
            let after = after(replica);
            return after.is_some_and(|after| self.tried.is_none_or(|tried| after.size() < tried));
        }
        let whole = replica.outgoing().map(|(_, batch)| batch.to_bytes());
        whole.is_none_or(|whole| self.large.is_none_or(|large| whole.len() < large))
    }

    /// 返事を待っている。返事がどれへのものか分かるように、送るのは1つずつにする。
    fn waits(&self) -> bool {
        self.pushing.is_some() || self.compacting
    }

    /// 替える部分に、封をする。
    fn seal(&self, replica: &Replica, seq: u64) -> Vec<(Tag, Option<Vec<u8>>)> {
        let seal = |(name, bytes): Part| {
            let sealed = bytes.map(|bytes| self.key.seal_part(&name, seq, &bytes));
            (self.key.tag(&name), sealed)
        };
        replica.snapshot().into_iter().map(seal).collect()
    }

    /// 送るまとまりと、それを当てた部分を一緒に送る。前に断られたときより小さくなっていなければ、送らない。
    fn fold(&mut self, doc: Doc, me: u64, replica: &mut Replica) -> Option<ToServer> {
        let base = replica.base();
        if self.manifest.base != base {
            return None;
        }
        let (count, batch) = replica.outgoing()?;
        let batch = batch.clone();
        let seen = replica.seq();
        let seq = seen + 1;
        let after = after(replica)?;
        let size = after.size();
        if self.tried.is_some_and(|tried| size >= tried) {
            return None;
        }
        self.tried = Some(size);
        let parts = self.seal(&after, seq);
        let bytes = self.key.seal_batch(me, count, seen, &batch.to_bytes());
        let large = parts.iter().filter_map(|(_, bytes)| bytes.as_ref());
        if large.map(Vec::len).sum::<usize>() + bytes.len() > LARGEST / 2 {
            return None;
        }
        self.pushing = Some((batch, bytes.len() as u64, mark(&bytes)));
        self.compacting = true;
        Some(ToServer::Fold {
            doc,
            count,
            bytes,
            base,
            seq,
            manifest: self.manifest.seal_with(&self.key, seq, &parts),
            parts,
        })
    }

    /// 続きを受け取る。オンラインのほうが進んでいたら、手元でまだ送っていないものを取り分ける。
    fn opened(&mut self, opened: Opened, replica: &mut Replica) -> Result<(), Problem> {
        let before = (self.aside && self.returning).then(|| replica.clone());
        let result = self.catch_up(opened, replica);
        match (&result, before) {
            (Ok(()), Some(before)) => replica.set_aside(&before),
            // 途中まで合わせたものを混ぜない。
            (Err(_), Some(before)) => *replica = before,
            _ => {}
        }
        match result {
            Ok(()) => (self.returning, self.caught) = (false, replica.seq()),
            Err(Problem::Behind | Problem::Forked) => {
                self.returning = matches!(result, Err(Problem::Forked));
                self.caught = 0;
                replica.restart();
                return Err(Problem::Gap);
            }
            Err(_) => {}
        }
        result
    }

    fn catch_up(&mut self, opened: Opened, replica: &mut Replica) -> Result<(), Problem> {
        if opened.head < self.asked {
            return Err(Problem::Behind);
        }
        let known = replica.trace(self.asked);
        if opened.base <= self.asked
            && known.is_some()
            && opened.mark.is_some_and(|mark| known != Some(mark))
        {
            return Err(Problem::Forked);
        }
        // 照合値を覚えていなければ、ここから覚える。
        if let (None, Some(mark)) = (known, opened.mark)
            && opened.base <= self.asked
            && self.asked == replica.seq()
        {
            replica.set_trace(mark);
        }
        self.manifest = Manifest::open(&self.key, opened.base, &opened.manifest)?;
        if opened.base > replica.seq() {
            if !self.manifest.matches(self.asked, &opened.parts) {
                return Err(Trouble::Sealed.into());
            }
            let parts = self.parts(opened.parts, replica)?;
            if replica.is_forked(&parts).map_err(|_| Trouble::Newer)? {
                return Err(Problem::Forked);
            }
            let adopted = replica.adopt(opened.base, parts);
            adopted.map_err(|_| Trouble::Newer)?;
            if let Some(mark) = opened.mark {
                replica.set_trace(mark);
            }
        }
        for sealed in &opened.log {
            match self.batch(sealed, replica) {
                // 続きのはずなのに合わない。
                Err(Problem::Gap) if replica.seq() > 0 => return Err(Problem::Forked),
                Err(Problem::Gap) => return Err(Trouble::Sealed.into()),
                result => result?,
            }
        }
        replica.rebased(opened.base);
        self.log_size = self.log_size.max(opened.log_size);
        self.live = true;
        Ok(())
    }

    fn batch(&mut self, sealed: &Sealed, replica: &mut Replica) -> Result<(), Problem> {
        let Sealed {
            seq,
            device,
            count,
            bytes,
        } = sealed;
        let opened = self.key.open_batch(*device, *count, bytes);
        let (seen, opened) = opened.ok_or(Trouble::Sealed)?;
        let batch = Batch::from_bytes(&opened).ok_or(Trouble::Newer)?;
        self.log_size += bytes.len() as u64;
        if *seq <= replica.seq() {
            // 同じ端末のほかの画面が、先に受け取っていた。
            return Ok(());
        }
        // 送った端末が先に見ていたはずのものが、後ろに並んでいる。
        if seen.is_some_and(|seen| seen >= *seq) {
            if self.live || self.asked > 0 {
                return Err(Problem::Gap);
            }
            if !replica.is_pending() {
                return Err(Trouble::Sealed.into());
            }
            // 端末にあるものをすべて送り直すので、このまま当てても消えない。部分を替えて、この並びを残さない。
            self.log_size += LOG_LIMIT;
        }
        let received = replica.receive(&batch, *device, *count, *seq);
        received.map_err(|_| Problem::Gap)?;
        replica.set_trace(mark(bytes));
        Ok(())
    }

    /// 部分の封を開ける。消えた部分は、手元にある名前から探す。
    fn parts(
        &self,
        parts: Vec<(Tag, u64, Option<Vec<u8>>)>,
        replica: &Replica,
    ) -> Result<Vec<Part>, Trouble> {
        let known: HashMap<Tag, String> = replica
            .part_names()
            .into_iter()
            .map(|name| (self.key.tag(&name), name))
            .collect();
        let mut opened = Vec::with_capacity(parts.len());
        for (tag, seq, bytes) in parts {
            match bytes {
                Some(bytes) => {
                    let part = self.key.open_part(tag, seq, &bytes);
                    let (name, bytes) = part.ok_or(Trouble::Sealed)?;
                    opened.push((name, Some(bytes)));
                }
                None => opened.extend(known.get(&tag).map(|name| (name.clone(), None))),
            }
        }
        Ok(opened)
    }
}

/// 送ると決めたまとまりが、残ったあとの中身。
fn after(replica: &mut Replica) -> Option<Replica> {
    replica.outgoing()?;
    let mut after = replica.clone();
    after.acknowledge(replica.seq() + 1).ok()?;
    Some(after)
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use fuminel_core::Parent;
    use fuminel_crypto::random;

    use super::*;

    const DOC: Doc = 7;
    const EPISODE: u64 = 10;

    struct Device {
        docs: Docs,
        replica: Replica,
    }

    impl Device {
        fn new(me: u64, master: &Master) -> Self {
            let mut device = Self {
                docs: Docs::default(),
                replica: Replica::new(me),
            };
            device.docs.open(DOC, master, &device.replica);
            device
        }

        fn hear(&mut self, opened: Opened, master: &Master) -> Option<ToServer> {
            let message = ToClient::Opened { doc: DOC, opened };
            self.docs.receive(DOC, message, master, &mut self.replica)
        }

        /// `text` を書き、`seq` 番として残してもらう。
        fn write(&mut self, text: &str, seq: u64, master: &Master) {
            let shown = self.replica.lines(EPISODE);
            self.replica.edit(EPISODE, &shown, text);
            let me = self.replica.me();
            let push = self.docs.push(DOC, me, &mut self.replica).unwrap();
            let ToServer::Push { doc, count, .. } = push else {
                panic!("{push:?}");
            };
            let kept = ToClient::Kept {
                doc,
                count,
                seq,
                used: 0,
            };
            self.docs.receive(DOC, kept, master, &mut self.replica);
        }
    }

    /// いまの文と、取り分けた文。
    fn all_text(replica: &Replica) -> String {
        let aside = replica.clone().take_aside();
        let aside = aside.map(|aside| Replica::copy(9, aside.state).text(EPISODE));
        let all = aside.into_iter().chain([replica.text(EPISODE)]);
        all.collect::<Vec<_>>().join("\n")
    }

    /// 端末2が2度書いて、部分を替えたあとのクラウド。
    fn cloud(master: &Master) -> Opened {
        let mut writer = Device::new(2, master);
        writer.hear(Opened::default(), master);
        writer.replica.add(EPISODE, Parent::Root);
        let long: Vec<String> = (0..20_000)
            .map(|_| u128::from_be_bytes(random()).to_string())
            .collect();
        writer.write(&long.concat(), 1, master);
        writer.write("海", 2, master);
        let compact = writer.docs.compact(DOC, &writer.replica).unwrap();
        let ToServer::Compact {
            seq,
            parts,
            manifest,
            ..
        } = compact
        else {
            panic!("{compact:?}");
        };
        let parts = parts.into_iter().filter(|(_, bytes)| bytes.is_some());
        Opened {
            head: seq,
            base: seq,
            parts: parts.map(|(tag, bytes)| (tag, seq, bytes)).collect(),
            manifest,
            ..Opened::default()
        }
    }

    #[test]
    fn a_server_cannot_take_parts_away() {
        let master = Master::new();
        let opened = cloud(&master);
        let mut reader = Device::new(1, &master);
        assert_eq!(reader.hear(opened.clone(), &master), None);
        assert_eq!(reader.replica.text(EPISODE), "海");

        for at in 0..opened.parts.len() {
            let mut missing = opened.clone();
            missing.parts.remove(at);
            let mut emptied = opened.clone();
            emptied.parts[at].2 = None;
            let mut older = opened.clone();
            older.parts[at].1 -= 1;
            for changed in [missing, emptied, older] {
                let mut reader = Device::new(1, &master);
                reader.hear(changed, &master);
                assert_eq!(reader.docs.trouble(DOC), Some(Trouble::Sealed));
                assert_eq!(reader.replica.seq(), 0);
            }
        }
        let mut unknown = opened;
        unknown.manifest.clear();
        let mut reader = Device::new(1, &master);
        reader.hear(unknown, &master);
        assert_eq!(reader.docs.trouble(DOC), Some(Trouble::Sealed));
    }

    #[test]
    fn what_is_being_written_is_never_shown_over_what_is_kept() {
        let master = Master::new();
        let mut writer = Device::new(1, &master);
        let mut reader = Device::new(2, &master);
        let others = ToClient::Others {
            doc: DOC,
            others: true,
        };
        for device in [&mut writer, &mut reader] {
            device.hear(Opened::default(), &master);
            let replica = &mut device.replica;
            device.docs.receive(DOC, others.clone(), &master, replica);
        }
        let write = |writer: &mut Device, text: &str| {
            let shown = writer.replica.lines(EPISODE);
            writer.replica.edit(EPISODE, &shown, text);
        };
        let show = |reader: &mut Device, live: &ToServer| {
            let ToServer::Live { bytes, .. } = live.clone() else {
                panic!("{live:?}");
            };
            let live = ToClient::Live {
                doc: DOC,
                link: 5,
                device: 1,
                bytes,
            };
            let replica = &mut reader.replica;
            reader.docs.receive(DOC, live, &master, replica);
        };
        writer.replica.add(EPISODE, Parent::Root);
        write(&mut writer, "海");
        let live = writer.docs.flow(DOC, 1, &writer.replica).unwrap();
        assert_eq!(writer.docs.flow(DOC, 1, &writer.replica), None);
        show(&mut reader, &live);
        assert_eq!(reader.replica.text(EPISODE), "海");

        // 開き直しても、ほかの端末がいることと、見せているものを忘れない。
        writer.docs.open(DOC, &master, &writer.replica);
        writer.hear(Opened::default(), &master);
        // 大きすぎるものは流さず、前に見せたものを消す。
        write(&mut writer, &"波".repeat(LIVE));
        show(
            &mut reader,
            &writer.docs.flow(DOC, 1, &writer.replica).unwrap(),
        );
        assert_eq!(reader.replica.text(EPISODE), "");
        assert_eq!(writer.docs.flow(DOC, 1, &writer.replica), None);

        // 残ったあとで、古いものを送り直しても見せない。
        write(&mut writer, "空");
        let push = writer.docs.push(DOC, 1, &mut writer.replica).unwrap();
        let ToServer::Push { count, bytes, .. } = push else {
            panic!("{push:?}");
        };
        let sealed = Sealed {
            seq: 1,
            device: 1,
            count,
            bytes,
        };
        let batch = ToClient::Batch { doc: DOC, sealed };
        reader
            .docs
            .receive(DOC, batch, &master, &mut reader.replica);
        show(&mut reader, &live);
        assert_eq!(reader.replica.text(EPISODE), "空");
    }

    #[test]
    fn a_restored_cloud_is_noticed_even_when_the_numbers_agree() {
        let master = Master::new();
        let mut device = Device::new(1, &master);
        device.hear(Opened::default(), &master);
        device.replica.add(EPISODE, Parent::Root);
        device.write("空", 1, &master);
        let known = device.replica.trace(1);
        assert!(known.is_some());

        let mut opened = Opened {
            head: 1,
            mark: known,
            ..Opened::default()
        };
        device.docs.open(DOC, &master, &device.replica);
        assert_eq!(device.hear(opened.clone(), &master), None);
        opened.mark = Some([0; 8]);
        device.docs.open(DOC, &master, &device.replica);
        let again = device.hear(opened, &master);
        assert_eq!(again, Some(ToServer::Open { doc: DOC, seq: 0 }));
        assert_eq!(device.replica.text(EPISODE), "空");
        assert!(device.replica.is_pending());
    }

    #[test]
    fn what_a_restored_cloud_forgot_is_sent_again() {
        let master = Master::new();
        // 端末1が書いたあとで、クラウドが前の状態に戻り、端末2が書き進めた。
        let mut forgotten = Device::new(1, &master);
        forgotten.hear(Opened::default(), &master);
        forgotten.replica.add(EPISODE, Parent::Root);
        forgotten.write("空", 1, &master);
        let opened = cloud(&master);

        forgotten.docs.open(DOC, &master, &forgotten.replica);
        let again = forgotten.hear(opened.clone(), &master);
        assert_eq!(again, Some(ToServer::Open { doc: DOC, seq: 0 }));
        assert_eq!(forgotten.hear(opened, &master), None);
        assert_eq!(forgotten.replica.text(EPISODE), "海");
        assert!(all_text(&forgotten.replica).contains('空'));
    }

    /// サーバーの代わり。届いた順に番号を付ける。
    #[derive(Clone, Default)]
    struct Cloud {
        log: Vec<Sealed>,
        head: u64,
        base: u64,
        base_mark: Option<Mark>,
        parts: BTreeMap<Tag, (u64, Option<Vec<u8>>)>,
        manifest: Vec<u8>,
        counts: HashMap<u64, u64>,
        full: bool,
    }

    impl Cloud {
        fn read(&self, seq: u64) -> Opened {
            let sealed = self.log.iter().find(|sealed| sealed.seq == seq);
            let parts = self.parts.iter();
            let parts = parts.filter(|(_, (at, _))| self.base > seq && *at > seq);
            let log = self.log.iter().filter(|sealed| sealed.seq > seq);
            Opened {
                head: self.head,
                base: self.base,
                mark: match self.base >= seq {
                    true => self.base_mark,
                    false => sealed.map(|sealed| mark(&sealed.bytes)),
                },
                parts: parts
                    .map(|(tag, (at, bytes))| (*tag, *at, bytes.clone()))
                    .collect(),
                manifest: self.manifest.clone(),
                log: log.cloned().collect(),
                log_size: self
                    .log
                    .iter()
                    .map(|sealed| sealed.bytes.len() as u64)
                    .sum(),
            }
        }

        fn keep(&mut self, device: u64, count: u64, bytes: Vec<u8>) -> Option<Sealed> {
            let last = self.counts.entry(device).or_default();
            if count != *last + 1 {
                return None;
            }
            *last = count;
            self.head += 1;
            let sealed = Sealed {
                seq: self.head,
                device,
                count,
                bytes,
            };
            self.log.push(sealed.clone());
            Some(sealed)
        }

        fn compact(&mut self, seq: u64, parts: Vec<(Tag, Option<Vec<u8>>)>, manifest: Vec<u8>) {
            for (tag, bytes) in parts {
                if bytes.is_some() || self.parts.contains_key(&tag) {
                    self.parts.insert(tag, (seq, bytes));
                }
            }
            let last = self.log.iter().find(|sealed| sealed.seq == seq);
            self.base_mark = last.map(|sealed| mark(&sealed.bytes));
            self.log.retain(|sealed| sealed.seq > seq);
            (self.base, self.manifest) = (seq, manifest);
        }

        /// 送った端末への返事と、ほかの端末に配るもの。
        fn take(&mut self, me: u64, message: ToServer) -> (Vec<ToClient>, Vec<ToClient>) {
            let doc = DOC;
            let stale = (vec![ToClient::Stale { doc }], Vec::new());
            match message {
                ToServer::Open { seq, .. } => {
                    let opened = self.read(seq);
                    (vec![ToClient::Opened { doc, opened }], Vec::new())
                }
                ToServer::Push { .. } if self.full => (vec![ToClient::Full { doc }], Vec::new()),
                ToServer::Push { count, bytes, .. } => match self.keep(me, count, bytes) {
                    Some(sealed) => {
                        let seq = sealed.seq;
                        let kept = ToClient::Kept {
                            doc,
                            count,
                            seq,
                            used: 0,
                        };
                        (vec![kept], vec![ToClient::Batch { doc, sealed }])
                    }
                    None => stale,
                },
                ToServer::Compact {
                    base,
                    seq,
                    parts,
                    manifest,
                    ..
                } => {
                    if base != self.base || seq > self.head {
                        return Default::default();
                    }
                    self.compact(seq, parts, manifest.clone());
                    let told = ToClient::Compacted { doc, seq, manifest };
                    (vec![told.clone()], vec![told])
                }
                ToServer::Fold {
                    count,
                    bytes,
                    base,
                    seq,
                    parts,
                    manifest,
                    ..
                } => {
                    if base != self.base || seq != self.head + 1 {
                        return stale;
                    }
                    let Some(sealed) = self.keep(me, count, bytes) else {
                        return stale;
                    };
                    self.compact(seq, parts, manifest.clone());
                    let told = ToClient::Compacted { doc, seq, manifest };
                    let kept = ToClient::Kept {
                        doc,
                        count,
                        seq,
                        used: 0,
                    };
                    let batch = ToClient::Batch { doc, sealed };
                    (vec![kept, told.clone()], vec![batch, told])
                }
                other => panic!("{other:?}"),
            }
        }
    }

    /// 種から決まる乱数。
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, below: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) as usize % below
        }
    }

    /// 端末と、行き来している途中のもの。
    struct Peer {
        device: Device,
        online: bool,
        sent: VecDeque<ToServer>,
        coming: VecDeque<ToClient>,
        /// 取り分けた文。
        aside: Vec<String>,
    }

    impl Peer {
        fn connect(&mut self, master: &Master) {
            self.cut();
            self.online = true;
            let open = self.device.docs.open(DOC, master, &self.device.replica);
            self.sent.push_back(open);
        }

        fn cut(&mut self) {
            self.device.docs.disconnect();
            self.online = false;
            self.sent.clear();
            self.coming.clear();
        }

        /// 届いたものを1つ扱う。中身をすべて送り直すことになったら `true`。
        fn hear(&mut self, master: &Master) -> bool {
            let Some(message) = self.coming.pop_front() else {
                return false;
            };
            let Device { docs, replica } = &mut self.device;
            let before = replica.seq();
            let answer = docs.receive(DOC, message, master, replica);
            self.sent.extend(answer);
            assert_eq!(docs.trouble(DOC), None);
            if let Some(aside) = replica.take_aside() {
                self.aside.push(Replica::copy(9, aside.state).text(EPISODE));
            }
            before > 0 && replica.seq() == 0
        }

        fn push(&mut self, dice: &mut Dice) {
            let Device { docs, replica } = &mut self.device;
            if docs.is_full(DOC) {
                replica.unsend(true);
            }
            let me = replica.me();
            self.sent.extend(docs.push(DOC, me, replica));
            // 部分を替えるのは、変更がたまったとき。
            if let Some(link) = docs.0.get_mut(&DOC)
                && dice.roll(256) < 40
            {
                link.log_size += LOG_LIMIT;
            }
            self.sent.extend(docs.compact(DOC, replica));
        }
    }

    /// サーバーが1つ受け取り、返事とほかの端末への知らせを送る。
    fn serve(cloud: &mut Cloud, peers: &mut [Peer], at: usize) {
        let Some(message) = peers[at].sent.pop_front() else {
            return;
        };
        let (answers, news) = cloud.take(peers[at].device.replica.me(), message);
        peers[at].coming.extend(answers);
        for (other, peer) in peers.iter_mut().enumerate() {
            if other != at && peer.online {
                peer.coming.extend(news.iter().cloned());
            }
        }
    }

    /// 同時に書いても、切れても、容量がいっぱいでも、控えから戻しても、同期は止まらず、書いた文は消えない。
    #[test]
    fn honest_clouds_never_look_wrong() {
        for round in 0..100 {
            // 落ちたら、終わりに出た種の回だけを流すと、同じ順番で起こせる。
            println!("種 {round}");
            let mut dice = Dice(round);
            let master = Master::new();
            let mut cloud = Cloud::default();
            let mut peers: Vec<Peer> = (1..4)
                .map(|me| Peer {
                    device: Device::new(me, &master),
                    online: false,
                    sent: VecDeque::new(),
                    coming: VecDeque::new(),
                    aside: Vec::new(),
                })
                .collect();
            let mut backup = None;
            let mut restored = false;
            let mut written = Vec::new();
            for step in 0..300 {
                let (at, what) = (dice.roll(peers.len()), dice.roll(256));
                let peer = &mut peers[at];
                match what % 32 {
                    0 => peer.connect(&master),
                    1 => peer.cut(),
                    2 => cloud.full = !cloud.full,
                    3 if step < 200 => backup = Some(cloud.clone()),
                    // 控えから戻す。サーバーを止めて行うので、どの端末も切れる。
                    4 if round % 3 == 0 && step > 200 && !restored => {
                        if let Some(backup) = backup.take() {
                            cloud = backup;
                            restored = true;
                            peers.iter_mut().for_each(Peer::cut);
                        }
                    }
                    5..10 => {
                        let text = format!("{at}の{step}番目");
                        let shown = peer.device.replica.lines(EPISODE);
                        let mut lines: Vec<&str> = shown.iter().map(|line| &*line.text).collect();
                        lines.insert(what % (lines.len() + 1), &text);
                        let whole = lines.join("\n");
                        peer.device.replica.edit(EPISODE, &shown, &whole);
                        written.push(text);
                    }
                    10..15 => peer.push(&mut dice),
                    15..23 => {
                        let again = peer.hear(&master);
                        assert!(restored || !again);
                    }
                    _ => serve(&mut cloud, &mut peers, at),
                }
            }
            // つながって、落ち着くまで続ける。
            cloud.full = false;
            peers.iter_mut().for_each(|peer| peer.connect(&master));
            for turn in 0..200 {
                for at in 0..peers.len() {
                    if turn % 20 == 0 {
                        peers[at].connect(&master);
                    }
                    peers[at].push(&mut dice);
                    while !peers[at].sent.is_empty() {
                        serve(&mut cloud, &mut peers, at);
                    }
                    while !peers[at].coming.is_empty() {
                        peers[at].hear(&master);
                    }
                }
            }
            // 取り分けた文は、その端末だけにある。
            let aside: Vec<&str> = peers
                .iter()
                .flat_map(|peer| &peer.aside)
                .map(|text| &**text)
                .collect();
            for peer in &peers {
                let Device { docs, replica } = &peer.device;
                assert!(docs.is_settled(DOC, replica));
                assert_eq!(replica.seq(), cloud.head);
                let text = [&aside[..], &[&replica.text(EPISODE)]].concat().join("\n");
                for each in &written {
                    assert!(text.lines().any(|line| line == each), "{each}\n{text}");
                }
            }
        }
    }

    /// 端末2が書いて、`cloud` に残す。
    fn write_elsewhere(cloud: &mut Cloud, other: &mut Device, text: &str, master: &Master) {
        other.docs.disconnect();
        other.docs.open(DOC, master, &other.replica);
        other.hear(cloud.read(other.replica.seq()), master);
        let shown = other.replica.lines(EPISODE);
        other.replica.edit(EPISODE, &shown, text);
        let push = other.docs.push(DOC, 2, &mut other.replica).unwrap();
        cloud.take(2, push);
    }

    #[test]
    fn a_tab_that_goes_back_still_gives_way_to_the_cloud() {
        let master = Master::new();
        let (mut cloud, mut other) = (Cloud::default(), Device::new(2, &master));
        write_elsewhere(&mut cloud, &mut other, "海", &master);
        let mut device = Device::new(1, &master);
        device.hear(cloud.read(0), &master);
        device.docs.disconnect();
        let shown = device.replica.lines(EPISODE);
        device.replica.edit(EPISODE, &shown, "赤い海");
        write_elsewhere(&mut cloud, &mut other, "青い海", &master);

        // もう1つのタブが、つなぎ直す前の中身を残していて、それに合わせ直した。
        let kept = device.replica.clone();
        device.docs.open(DOC, &master, &device.replica);
        device.hear(cloud.read(1), &master);
        assert_eq!(device.replica.text(EPISODE), "青い海");
        device.replica = kept;
        device.docs.open(DOC, &master, &device.replica);
        device.hear(cloud.read(1), &master);
        assert_eq!(device.replica.text(EPISODE), "青い海");
        assert!(all_text(&device.replica).contains("赤い海"));
    }

    #[test]
    fn what_cannot_be_sent_is_set_aside_once_when_it_can() {
        let master = Master::new();
        let (mut cloud, mut other) = (Cloud::default(), Device::new(2, &master));
        write_elsewhere(&mut cloud, &mut other, "海", &master);
        let mut device = Device::new(1, &master);
        device.hear(cloud.read(0), &master);
        let write = |device: &mut Device, text: &str| {
            let shown = device.replica.lines(EPISODE);
            device.replica.edit(EPISODE, &shown, text);
            // アプリと同じに、断られたものはまとめ直してから送る。
            if device.docs.is_full(DOC) {
                device.replica.unsend(true);
            }
            device.docs.push(DOC, 1, &mut device.replica)
        };
        let full = ToClient::Full { doc: DOC };
        assert!(write(&mut device, "海\n空").is_some());
        for _ in 0..2 {
            let Device { docs, replica } = &mut device;
            docs.receive(DOC, full.clone(), &master, replica);
            replica.unsend(true);
            docs.push(DOC, 1, replica);
        }
        for turn in 0..30 {
            write_elsewhere(&mut cloud, &mut other, &format!("青い海{turn}"), &master);
            let sealed = cloud.log.last().unwrap().clone();
            let batch = ToClient::Batch { doc: DOC, sealed };
            let Device { docs, replica } = &mut device;
            assert_eq!(docs.receive(DOC, batch, &master, replica), None);
            assert_eq!(
                write(&mut device, &format!("海\n空{turn}\n長くした文")),
                None
            );
        }
        assert!(device.replica.take_aside().is_none());
        assert_eq!(device.replica.text(EPISODE), "海\n空29\n長くした文");

        device.docs.make_room();
        let open = device.docs.push(DOC, 1, &mut device.replica);
        assert_eq!(open, Some(ToServer::Open { doc: DOC, seq: 1 }));
        device.hear(cloud.read(1), &master);
        assert_eq!(device.replica.text(EPISODE), "青い海29");
        assert!(all_text(&device.replica).contains("海\n空29\n長くした文"));
    }

    /// 端末1が書き、端末2がそれを見てから書いた、2つのまとまり。
    fn answered(master: &Master) -> (Cloud, Vec<Sealed>) {
        let mut cloud = Cloud::default();
        for me in [1, 2] {
            let mut device = Device::new(me, master);
            device.hear(cloud.read(0), master);
            let shown = device.replica.lines(EPISODE);
            device
                .replica
                .edit(EPISODE, &shown, &format!("{me}が書いた"));
            let push = device.docs.push(DOC, me, &mut device.replica).unwrap();
            cloud.take(me, push);
        }
        let log = cloud.log.clone();
        (cloud, log)
    }

    #[test]
    fn a_changed_order_is_noticed_and_own_text_is_kept() {
        let master = Master::new();
        let (mut cloud, mut log) = answered(&master);
        assert_eq!(Device::new(3, &master).hear(cloud.read(0), &master), None);

        log.swap(0, 1);
        (log[0].seq, log[1].seq) = (1, 2);
        cloud.log = log.clone();
        // 初めて開く端末は、合わせずに止まる。
        let mut new = Device::new(3, &master);
        assert_eq!(new.hear(cloud.read(0), &master), None);
        assert_eq!(new.docs.trouble(DOC), Some(Trouble::Sealed));

        // もう中身のある端末は、オンラインに合わせ、手元の分を取り分ける。
        let mut known = Device::new(4, &master);
        let mut other = Cloud::default();
        known.hear(Opened::default(), &master);
        let shown = known.replica.lines(EPISODE);
        known.replica.edit(EPISODE, &shown, "4が書いた");
        let push = known.docs.push(DOC, 4, &mut known.replica).unwrap();
        for answer in other.take(4, push).0 {
            known.docs.receive(DOC, answer, &master, &mut known.replica);
        }
        for (at, sealed) in log.iter_mut().enumerate() {
            sealed.seq = at as u64 + 2;
        }
        // 端末2は1番まで見ているので、2番なら合う。もっと後ろを見ていたことにする。
        let key = master.doc(DOC);
        let (_, bytes) = key.open_batch(2, 1, &log[0].bytes).unwrap();
        log[0].bytes = key.seal_batch(2, 1, 2, &bytes);
        other.log.extend(log.clone());
        other.head = 3;
        let batch = ToClient::Batch {
            doc: DOC,
            sealed: log[0].clone(),
        };
        let mut answer = known.docs.receive(DOC, batch, &master, &mut known.replica);
        let mut asked = Vec::new();
        while let Some(ToServer::Open { seq, .. }) = answer {
            asked.push(seq);
            answer = known.hear(other.read(seq), &master);
        }
        assert_eq!((asked, answer), (vec![1, 0], None));
        assert_eq!(known.docs.trouble(DOC), None);
        assert!(all_text(&known.replica).contains("4が書いた"));
    }

    #[test]
    fn what_is_too_large_waits_until_it_is_smaller() {
        let master = Master::new();
        let mut device = Device::new(1, &master);
        device.hear(Opened::default(), &master);
        let bytes: Vec<u128> = (0..80_000).map(|_| u128::from_be_bytes(random())).collect();
        let long: String = bytes.iter().map(|number| number.to_string()).collect();
        let Device { docs, replica } = &mut device;
        replica.edit(EPISODE, &[], &format!("海\n{long}"));
        for _ in 0..2 {
            assert_eq!(docs.push(DOC, 1, replica), None);
            assert_eq!(docs.trouble(DOC), Some(Trouble::Large));
            replica.unsend(true);
        }
        let shown = replica.lines(EPISODE);
        replica.edit(EPISODE, &shown, "海");
        assert!(docs.push(DOC, 1, replica).is_some());
        assert_eq!(docs.trouble(DOC), None);
        assert_eq!(replica.text(EPISODE), "海");
    }
}
