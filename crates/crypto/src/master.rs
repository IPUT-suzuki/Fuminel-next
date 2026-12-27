//! 主鍵と、作品ごとの鍵。

use zeroize::Zeroizing;

use crate::{Secret, derive, random, seal};

/// 変更のまとまりは、この長さの倍数にそろえる。
const BATCH_UNIT: usize = 512;
/// 中身の部分は大きいので、もっと粗くそろえる。
const PART_UNIT: usize = 4096;

/// 主鍵。これがあれば、そのアカウントの原稿をすべて読める。
///
/// 端末を外すと新しくする。前の鍵で封をしたものも読めるように、前の鍵も一緒に持つ。
pub struct Master {
    pub(crate) now: Secret,
    /// 前の鍵。古い順。
    before: Vec<Secret>,
}

impl Master {
    pub fn new() -> Self {
        Self {
            now: Secret::new(random()),
            before: Vec::new(),
        }
    }

    /// 新しくした主鍵。いまの鍵からは分からない。
    pub fn next(&self) -> Self {
        Self {
            now: Secret::new(random()),
            before: self.all().cloned().collect(),
        }
    }

    /// 何回新しくしたか。
    pub fn generation(&self) -> u64 {
        self.before.len() as u64
    }

    /// `other` か、それを新しくしたものか。
    ///
    /// `other` の鍵をすべて知っていないと作れないので、サーバーの作った偽の主鍵は通らない。
    pub fn follows(&self, other: &Self) -> bool {
        self.generation() >= other.generation() && self.all().zip(other.all()).all(|(a, b)| a == b)
    }

    /// すべての鍵。古い順で、終わりがいまの鍵。
    fn all(&self) -> impl Iterator<Item = &Secret> {
        self.before.iter().chain([&self.now])
    }

    /// すべての鍵を並べたもの。端末に残すときは鍵の置き場で守り、渡すときは包む。
    pub fn to_bytes(&self) -> Zeroizing<Vec<u8>> {
        // 途中で広げると、前の場所に鍵が残る。
        let mut bytes = Zeroizing::new(Vec::with_capacity((self.before.len() + 1) * 32));
        self.all().for_each(|key| bytes.extend(**key));
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (keys, []) = bytes.as_chunks::<32>() else {
            return None;
        };
        let (now, before) = keys.split_last()?;
        Some(Self {
            now: Secret::new(*now),
            before: before.iter().copied().map(Secret::new).collect(),
        })
    }

    /// 文書 `doc` の鍵。ほかの文書の鍵からは分からない。
    pub fn doc(&self, doc: u64) -> DocKey {
        let make =
            |key: &Secret, use_for: &[u8]| derive(&**key, &[], &[use_for, &doc.to_be_bytes()]);
        DocKey {
            doc,
            seal: make(&self.now, b"fuminel doc"),
            before: self
                .before
                .iter()
                .rev()
                .map(|key| make(key, b"fuminel doc"))
                .collect(),
            // 印が替わると、同じ部分がクラウドに2つできるので、いちばん初めの鍵から作り続ける。
            name: make(
                self.before.first().unwrap_or(&self.now),
                b"fuminel part name",
            ),
        }
    }

    /// 画像 `name` に封をする。どの文書からも同じ画像を見られるように、文書の鍵は使わない。
    pub fn seal_image(&self, name: &str, bytes: &[u8]) -> Vec<u8> {
        seal::seal(&image_key(&self.now), name.as_bytes(), bytes, PART_UNIT)
    }

    pub fn open_image(&self, name: &str, sealed: &[u8]) -> Option<Vec<u8>> {
        let mut keys = [&self.now].into_iter().chain(self.before.iter().rev());
        keys.find_map(|key| seal::open(&image_key(key), name.as_bytes(), sealed))
    }
}

fn image_key(master: &Secret) -> Secret {
    derive(&**master, &[], &[b"fuminel image"])
}

impl Default for Master {
    fn default() -> Self {
        Self::new()
    }
}

/// 1つの文書の鍵。
///
/// どの文書の、どの端末の、何番目のものかも確かめるので、サーバーが入れ替えたものは開かない。
pub struct DocKey {
    doc: u64,
    seal: Secret,
    /// 前の主鍵の封の鍵。新しい順。開けるのにだけ使う。
    before: Vec<Secret>,
    name: Secret,
}

impl DocKey {
    fn open(&self, about: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
        let mut keys = [&self.seal].into_iter().chain(&self.before);
        keys.find_map(|key| seal::open(key, about, sealed))
    }

    /// 端末 `device` の `count` 番目の、変更のまとまりに封をする。`seen` は、その端末が最後に見た番号。
    pub fn seal_batch(&self, device: u64, count: u64, seen: u64, bytes: &[u8]) -> Vec<u8> {
        seal::seal(
            &self.seal,
            &self.batch(b"batch after", device, count),
            &[&seen.to_be_bytes(), bytes].concat(),
            BATCH_UNIT - 41,
        )
    }

    /// 送った端末が最後に見た番号と、中身を返す。番号を入れる前の形なら、番号は `None`。
    pub fn open_batch(
        &self,
        device: u64,
        count: u64,
        sealed: &[u8],
    ) -> Option<(Option<u64>, Vec<u8>)> {
        let open = |about: &[u8]| self.open(&self.batch(about, device, count), sealed);
        if let Some(opened) = open(b"batch after") {
            let (seen, bytes) = opened.split_first_chunk()?;
            return Some((Some(u64::from_be_bytes(*seen)), bytes.to_vec()));
        }
        Some((None, open(b"batch")?))
    }

    /// 端末 `device` が書いている途中の文に封をする。残さずに、ほかの端末に流すだけのもの。
    pub fn seal_live(&self, device: u64, bytes: &[u8]) -> Vec<u8> {
        seal::seal(&self.seal, &self.live(device), bytes, BATCH_UNIT - 41)
    }

    pub fn open_live(&self, device: u64, sealed: &[u8]) -> Option<Vec<u8>> {
        self.open(&self.live(device), sealed)
    }

    /// `seq` 番までの変更を当てた、中身の部分 `name` に封をする。
    pub fn seal_part(&self, name: &str, seq: u64, bytes: &[u8]) -> Vec<u8> {
        seal::seal(
            &self.seal,
            &self.part(self.tag(name), seq),
            &[&[name.len() as u8], name.as_bytes(), bytes].concat(),
            PART_UNIT,
        )
    }

    /// 名前と中身を返す。
    pub fn open_part(&self, tag: [u8; 16], seq: u64, sealed: &[u8]) -> Option<(String, Vec<u8>)> {
        let opened = self.open(&self.part(tag, seq), sealed)?;
        let (length, rest) = opened.split_first()?;
        let (name, bytes) = rest.split_at_checked(usize::from(*length))?;
        let name = String::from_utf8(name.to_vec()).ok()?;
        (self.tag(&name) == tag).then(|| (name, bytes.to_vec()))
    }

    /// `seq` 番までの変更を当てたときの、部分の目録に封をする。
    pub fn seal_manifest(&self, seq: u64, bytes: &[u8]) -> Vec<u8> {
        seal::seal(&self.seal, &self.manifest(seq), bytes, BATCH_UNIT - 41)
    }

    pub fn open_manifest(&self, seq: u64, sealed: &[u8]) -> Option<Vec<u8>> {
        self.open(&self.manifest(seq), sealed)
    }

    /// サーバーに見せる、部分の印。元の名前は分からない。
    pub fn tag(&self, name: &str) -> [u8; 16] {
        *derive(&*self.name, &[], &[name.as_bytes()])
    }

    fn batch(&self, about: &[u8], device: u64, count: u64) -> Vec<u8> {
        let numbers = [self.doc, device, count].map(u64::to_be_bytes);
        [about, numbers.as_flattened()].concat()
    }

    fn live(&self, device: u64) -> Vec<u8> {
        let numbers = [self.doc, device].map(u64::to_be_bytes);
        [b"live", numbers.as_flattened()].concat()
    }

    fn manifest(&self, seq: u64) -> Vec<u8> {
        let numbers = [self.doc, seq].map(u64::to_be_bytes);
        [b"manifest", numbers.as_flattened()].concat()
    }

    fn part(&self, tag: [u8; 16], seq: u64) -> Vec<u8> {
        let numbers = [self.doc, seq].map(u64::to_be_bytes);
        [b"part", numbers.as_flattened(), &tag].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batch_opens_only_where_it_belongs() {
        let master = Master::new();
        let key = master.doc(7);
        let sealed = key.seal_batch(1, 2, 5, "海".as_bytes());
        let opened = key.open_batch(1, 2, &sealed).unwrap();
        assert_eq!(opened, (Some(5), "海".as_bytes().to_vec()));
        assert!(key.open_batch(2, 2, &sealed).is_none());
        assert!(key.open_batch(1, 3, &sealed).is_none());
        assert!(master.doc(8).open_batch(1, 2, &sealed).is_none());
        assert!(Master::new().doc(7).open_batch(1, 2, &sealed).is_none());
        for at in 0..sealed.len() {
            let mut changed = sealed.clone();
            changed[at] ^= 1;
            assert!(key.open_batch(1, 2, &changed).is_none());
        }
        assert!(key.open_batch(1, 2, &sealed[..10]).is_none());
    }

    #[test]
    fn a_batch_sealed_before_still_opens() {
        let key = Master::new().doc(7);
        let about = key.batch(b"batch", 1, 2);
        let sealed = seal::seal(&key.seal, &about, b"a", BATCH_UNIT - 41);
        assert_eq!(key.open_batch(1, 2, &sealed), Some((None, b"a".to_vec())));
        assert!(key.open_batch(1, 3, &sealed).is_none());
    }

    #[test]
    fn a_new_master_reads_the_old_but_not_the_other_way() {
        let old = Master::new();
        let new = old.next().next();
        let (before, after) = (old.doc(7), new.doc(7));
        let sealed = before.seal_part("p01", 9, b"text");
        let opened = after.open_part(after.tag("p01"), 9, &sealed).unwrap();
        assert_eq!(opened.1, b"text");
        assert_eq!(before.tag("p01"), after.tag("p01"));
        let sealed = after.seal_batch(1, 2, 5, b"a");
        assert!(before.open_batch(1, 2, &sealed).is_none());
        assert!(old.next().doc(7).open_batch(1, 2, &sealed).is_none());

        let kept = Master::from_bytes(&new.to_bytes()).unwrap();
        assert!(kept.doc(7).open_batch(1, 2, &sealed).is_some());
        assert_eq!(kept.generation(), 2);
        assert!(kept.follows(&old) && kept.follows(&new) && !old.follows(&new));
        assert!(!Master::new().next().next().follows(&old));
        assert!(Master::from_bytes(&[]).is_none() && Master::from_bytes(&[1; 33]).is_none());
    }

    #[test]
    fn the_length_does_not_tell_how_much_was_written() {
        let key = Master::new().doc(7);
        let length = |count| key.seal_batch(1, 1, 0, &random::<256>()[..count]).len();
        assert_eq!((length(1), length(256)), (512, 512));
        // 同じ中身でも、毎回違うものになる。
        assert_ne!(key.seal_batch(1, 1, 0, b"a"), key.seal_batch(1, 1, 0, b"a"));
    }

    #[test]
    fn an_image_opens_only_under_its_name_and_after_a_new_master() {
        let old = Master::new();
        let sealed = old.seal_image("a", b"picture");
        assert_eq!(old.open_image("a", &sealed).unwrap(), b"picture");
        assert_eq!(old.next().open_image("a", &sealed).unwrap(), b"picture");
        assert!(old.open_image("b", &sealed).is_none());
        assert!(Master::new().open_image("a", &sealed).is_none());
        assert!(
            old.open_image("a", &old.next().seal_image("a", b"x"))
                .is_none()
        );
    }

    #[test]
    fn a_part_keeps_its_name_secret() {
        let key = Master::new().doc(7);
        let sealed = key.seal_part("p01", 9, b"text");
        let opened = key.open_part(key.tag("p01"), 9, &sealed).unwrap();
        assert_eq!(opened, ("p01".to_owned(), b"text".to_vec()));
        assert!(key.open_part(key.tag("p02"), 9, &sealed).is_none());
        assert!(key.open_part(key.tag("p01"), 8, &sealed).is_none());
        assert_ne!(key.tag("p01"), Master::new().doc(7).tag("p01"));
    }
}
