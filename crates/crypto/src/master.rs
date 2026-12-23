//! 主鍵と、作品ごとの鍵。

use crate::{Secret, derive, random, seal};

/// 変更のまとまりは、この長さの倍数にそろえる。
const BATCH_UNIT: usize = 512;
/// 中身の部分は大きいので、もっと粗くそろえる。
const PART_UNIT: usize = 4096;

/// 主鍵。これがあれば、そのアカウントの原稿をすべて読める。
pub struct Master(pub(crate) Secret);

impl Master {
    pub fn new() -> Self {
        Self(Secret::new(random()))
    }

    /// この端末に残すための中身。必ず、端末の鍵の置き場で守る。
    pub fn to_bytes(&self) -> Secret {
        self.0.clone()
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        Some(Self(Secret::new(bytes.try_into().ok()?)))
    }

    /// 文書 `doc` の鍵。ほかの文書の鍵からは分からない。
    pub fn doc(&self, doc: u64) -> DocKey {
        let make = |use_for: &[u8]| derive(&*self.0, &[], &[use_for, &doc.to_be_bytes()]);
        DocKey {
            doc,
            seal: make(b"fuminel doc"),
            name: make(b"fuminel part name"),
        }
    }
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
    name: Secret,
}

impl DocKey {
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
        let open = |about: &[u8]| seal::open(&self.seal, &self.batch(about, device, count), sealed);
        if let Some(opened) = open(b"batch after") {
            let (seen, bytes) = opened.split_first_chunk()?;
            return Some((Some(u64::from_be_bytes(*seen)), bytes.to_vec()));
        }
        Some((None, open(b"batch")?))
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
        let opened = seal::open(&self.seal, &self.part(tag, seq), sealed)?;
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
        seal::open(&self.seal, &self.manifest(seq), sealed)
    }

    /// サーバーに見せる、部分の印。元の名前は分からない。
    pub fn tag(&self, name: &str) -> [u8; 16] {
        *derive(&*self.name, &[], &[name.as_bytes()])
    }

    fn batch(&self, about: &[u8], device: u64, count: u64) -> Vec<u8> {
        let numbers = [self.doc, device, count].map(u64::to_be_bytes);
        [about, numbers.as_flattened()].concat()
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
    fn the_length_does_not_tell_how_much_was_written() {
        let key = Master::new().doc(7);
        let length = |count| key.seal_batch(1, 1, 0, &random::<256>()[..count]).len();
        assert_eq!((length(1), length(256)), (512, 512));
        // 同じ中身でも、毎回違うものになる。
        assert_ne!(key.seal_batch(1, 1, 0, b"a"), key.seal_batch(1, 1, 0, b"a"));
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
