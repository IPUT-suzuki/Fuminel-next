//! 開いている文書の同期。

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt,
};

use fuminel_core::{Batch, Part, Replica};
use fuminel_crypto::{DocKey, Master};
use fuminel_protocol::{Doc, Opened, Sealed, Tag, ToClient, ToServer, decode, encode};

/// 変更がこれより多くたまったら、クラウドの部分を替える。
const LOG_LIMIT: u64 = 256 << 10;

/// 同期を続けられない理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// 届いたものの封が開かない。
    Sealed,
    /// 新しい Fuminel が書いたもので、読めない。
    Newer,
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Sealed => "クラウドの中身を開けませんでした",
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

/// 1つの文書の、クラウドとのつながり。
struct Link {
    key: DocKey,
    /// 続きを頼んだときの番号と、返事の届いていない頼みの数。
    asked: u64,
    asking: usize,
    /// 続きを受け取り終えて、送れる。
    live: bool,
    others: bool,
    /// 送って、返事を待っている大きさ。
    pushing: Option<u64>,
    compacting: bool,
    /// 容量がいっぱいで、残せなかった。
    full: bool,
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
        let seq = replica.seq();
        let link = Link {
            key: master.doc(doc),
            asked: seq,
            asking: self.0.get(&doc).map_or(0, |link| link.asking) + 1,
            live: false,
            others: false,
            pushing: None,
            compacting: false,
            full: false,
            log_size: 0,
            manifest: Manifest::default(),
            trouble: None,
        };
        self.0.insert(doc, link);
        ToServer::Open { doc, seq }
    }

    pub fn close(&mut self, doc: Doc) -> Option<ToServer> {
        self.0.remove(&doc).map(|_| ToServer::Close { doc })
    }

    /// 接続が切れた。
    pub fn disconnect(&mut self) {
        self.0.clear();
    }

    /// 続きを受け取り終えて、送るものも残っていない。
    pub fn is_settled(&self, doc: Doc, replica: &Replica) -> bool {
        let link = self.0.get(&doc);
        link.is_some_and(|link| link.live && link.pushing.is_none() && !link.compacting)
            && !replica.is_pending()
    }

    /// 送って、返事を待っている。
    pub fn is_pushing(&self, doc: Doc) -> bool {
        let link = self.0.get(&doc);
        link.is_some_and(|link| link.pushing.is_some())
    }

    /// いま送れる。
    pub fn can_push(&self, doc: Doc) -> bool {
        let link = self.0.get(&doc);
        link.is_some_and(|link| link.live && link.pushing.is_none() && !link.full)
    }

    /// 同じ文書を、ほかの端末も開いている。
    pub fn has_others(&self, doc: Doc) -> bool {
        self.0.get(&doc).is_some_and(|link| link.others)
    }

    pub fn is_full(&self, doc: Doc) -> bool {
        self.0.get(&doc).is_some_and(|link| link.full)
    }

    pub fn trouble(&self, doc: Doc) -> Option<Trouble> {
        self.0.get(&doc)?.trouble
    }

    /// 容量に空きができた。残せなかったものを、もう一度送れるようにする。
    pub fn make_room(&mut self) {
        self.0.values_mut().for_each(|link| link.full = false);
    }

    /// 書いた変更をまとめて送る。前に送ったものの返事を待っている間は、送らずにためる。
    pub fn push(&mut self, doc: Doc, me: u64, replica: &mut Replica) -> Option<ToServer> {
        if !self.can_push(doc) {
            return None;
        }
        let link = self.0.get_mut(&doc)?;
        let (count, batch) = replica.outgoing()?;
        let bytes = link.key.seal_batch(me, count, &batch.to_bytes());
        link.pushing = Some(bytes.len() as u64);
        Some(ToServer::Push { doc, count, bytes })
    }

    /// 変更がたまっていたら、クラウドの部分を替える。
    pub fn compact(&mut self, doc: Doc, replica: &Replica) -> Option<ToServer> {
        let link = self.0.get_mut(&doc)?;
        if !link.live || link.compacting || link.log_size <= LOG_LIMIT {
            return None;
        }
        let (base, seq) = (replica.base(), replica.seq());
        if seq <= base || link.manifest.base != base {
            return None;
        }
        link.compacting = true;
        let parts = replica.snapshot().into_iter().map(|(name, bytes)| {
            let sealed = bytes.map(|bytes| link.key.seal_part(&name, seq, &bytes));
            (link.key.tag(&name), sealed)
        });
        let parts: Vec<_> = parts.collect();
        Some(ToServer::Compact {
            doc,
            base,
            seq,
            manifest: link.manifest.seal_with(&link.key, seq, &parts),
            parts,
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
                link.opened(opened, replica)
            }
            // 続きを受け取る前に届いたものは、続きの中にも入っている。
            ToClient::Batch { .. } if !link.live => return None,
            ToClient::Batch { sealed, .. } => link.batch(&sealed, replica),
            ToClient::Kept { seq, .. } => {
                link.log_size += link.pushing.take().unwrap_or(0);
                match seq <= replica.seq() {
                    // 同じ端末のほかの画面が、先に受け取っていた。
                    true => Ok(()),
                    false => replica.acknowledge(seq).map_err(|_| Problem::Gap),
                }
            }
            ToClient::Stale { .. } => Err(Problem::Gap),
            ToClient::Full { .. } => {
                link.full = true;
                link.pushing = None;
                link.compacting = false;
                Ok(())
            }
            ToClient::Others { others, .. } => {
                link.others = others;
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
            Err(Problem::Gap) => Some(self.open(doc, master, replica)),
            Err(Problem::Trouble(trouble)) => {
                link.live = false;
                link.trouble = Some(trouble);
                None
            }
        }
    }
}

enum Problem {
    /// 番号が続いていない。開き直して、続きを受け取る。
    Gap,
    Trouble(Trouble),
}

impl From<Trouble> for Problem {
    fn from(trouble: Trouble) -> Self {
        Self::Trouble(trouble)
    }
}

impl Link {
    fn opened(&mut self, opened: Opened, replica: &mut Replica) -> Result<(), Problem> {
        // クラウドが前の状態に戻っていたら、端末にあるものをすべて送り直す。
        if opened.head < self.asked {
            replica.restart();
            return Err(Problem::Gap);
        }
        self.manifest = Manifest::open(&self.key, opened.base, &opened.manifest)?;
        if opened.base > replica.seq() {
            if !self.manifest.matches(self.asked, &opened.parts) {
                return Err(Trouble::Sealed.into());
            }
            let parts = self.parts(opened.parts, replica)?;
            // 前の状態に戻ったあとで、ほかの端末が書き進めている。
            if replica.is_forked(&parts) {
                replica.restart();
                return Err(Problem::Gap);
            }
            let adopted = replica.adopt(opened.base, parts);
            adopted.map_err(|_| Trouble::Newer)?;
        }
        for sealed in &opened.log {
            match self.batch(sealed, replica) {
                // 続きのはずなのに合わない。前の状態に戻ったあとで、ほかの端末が書いている。
                Err(Problem::Gap) if replica.seq() > 0 => {
                    replica.restart();
                    return Err(Problem::Gap);
                }
                Err(Problem::Gap) => return Err(Trouble::Sealed.into()),
                result => result?,
            }
        }
        replica.rebased(opened.base);
        self.log_size = opened.log_size;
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
        let batch = Batch::from_bytes(&opened.ok_or(Trouble::Sealed)?).ok_or(Trouble::Newer)?;
        self.log_size += bytes.len() as u64;
        if *seq <= replica.seq() {
            // 同じ端末のほかの画面が、先に受け取っていた。
            return Ok(());
        }
        let received = replica.receive(&batch, *device, *count, *seq);
        received.map_err(|_| Problem::Gap)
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

#[cfg(test)]
mod tests {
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
            let kept = ToClient::Kept { doc, count, seq };
            self.docs.receive(DOC, kept, master, &mut self.replica);
        }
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
        let text = forgotten.replica.text(EPISODE);
        assert!(text.contains('海') && text.contains('空'), "{text}");
        assert!(forgotten.replica.is_pending());
    }
}
