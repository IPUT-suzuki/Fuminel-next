//! 端末とサーバーの間で送るもの。1本の WebSocket に、postcard の形でそのまま流す。
//!
//! 流れは次のとおり。
//!
//! 1. サーバーが、1回限りの値（[`ToClient::Challenge`]）を送る
//! 2. 端末は、ログインの印と、その値への署名を送る（[`ToServer::Hello`]）
//! 3. 承認済みの端末なら [`ToClient::Welcome`]、まだなら [`ToClient::New`] が返る
//! 4. 端末は、文書を開いて続きを受け取り（[`ToServer::Open`]）、変更を送る（[`ToServer::Push`]）
//! 5. ほかの端末も同じ文書を開いていれば、書いている途中の文も流す（[`ToServer::Live`]）
//!
//! 画像の中身は、この線には流さない。上げ下げするアドレスだけをもらい（[`ToServer::Upload`]、
//! [`ToServer::Download`]）、置き場と直接やり取りする。
//!
//! 中身の封は `fuminel-crypto` がする。サーバーに見えるのは、番号と大きさだけ。

use std::fmt;

use fuminel_crypto::{
    Account, Given, Holder,
    pairing::{Claim, Request},
};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{DeserializeOwned, Error, SeqAccess, Visitor},
};

/// 形を変えたら増やす。サーバーと違えば、画面を読み直してもらう。
pub const VERSION: u16 = 12;
/// 端末から送る1つのかたまりの上限。これより大きいものは分けて送る。
pub const CHUNK: usize = 64 << 10;
/// 端末から送る1つの全体の上限。
pub const LARGEST: usize = 32 << 20;
/// すぐ流す文の上限。これより大きければ流さず、残してから届ける。
pub const LIVE: usize = 32 << 10;
/// サーバーから送る1つのかたまりの上限。これより大きいものは、[`ToClient::Part`] に分けて送る。
pub const PIECE: usize = 256 << 10;
/// 承認の頼みを待つ時間（秒）。
pub const PAIRING_SECONDS: u64 = 600;
/// メールの番号で本人と確かめてから、元に戻せない操作をしてよい長さ（秒）。新しい復元コードを控える間も含む。
pub const PROOF_SECONDS: u64 = 1800;
/// サーバーは、何も送っていなくても、この間隔（秒）で [`ToClient::Alive`] を送る。
pub const ALIVE_SECONDS: u64 = 45;
/// 端末の名前の長さの上限（字）。
pub const LABEL_LENGTH: usize = 60;

/// 1つのアカウントに登録できる端末の数。
pub const DEVICES: usize = 1_000;
/// 部分の目録の大きさの上限。
pub const MANIFEST: usize = 4 << 20;
/// 一度に替えられる部分の数の上限。目録は1つに18バイトより多く使うので、これより多くは目録に載らない。
pub const PARTS: usize = MANIFEST / 18;

/// 封をした画像1枚の大きさの上限。
pub const IMAGE: u64 = 8 << 20;

/// 署名の使い道：つなぐとき。
pub const SIGN_HELLO: &str = "fuminel hello";
/// 署名の使い道：復元コードで入るとき。
pub const SIGN_RECOVER: &str = "fuminel recover";

/// 文書の番号。本棚は 0。
pub type Doc = u64;
/// 本棚の番号。
pub const LIBRARY: Doc = 0;
/// 部分の印。
pub type Tag = [u8; 16];

/// 画像の番号。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Image {
    /// 初めに入れた文書。
    pub doc: Doc,
    pub id: u64,
}

/// 置き場や端末での名前に使う形。
impl fmt::Display for Image {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{:016x}{:016x}", self.doc, self.id)
    }
}

/// 署名する中身。サーバーの1回限りの値に、だれのためのものかを足す。
pub fn signed(nonce: &[u8; 32], account: &Account, device: u64, public: &[u8]) -> Vec<u8> {
    [&nonce[..], account, &device.to_be_bytes(), public].concat()
}

/// 端末から送るもの。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToServer {
    Hello {
        version: u16,
        /// Supabase のログインの印（JWT）。
        token: String,
        /// 承認済みの端末なら、番号と署名。
        device: Option<(u64, Vec<u8>)>,
    },
    /// 文書を開く。`seq` 番より後のものが届き、閉じるまで新しいものも届く。
    Open {
        doc: Doc,
        seq: u64,
    },
    Close {
        doc: Doc,
    },
    /// 変更のまとまりを送る。`count` は、この端末がこの文書に送る何番目か。
    Push {
        doc: Doc,
        count: u64,
        bytes: Vec<u8>,
    },
    /// 書いている途中の文を、同じ文書を開いているほかの端末に流す。サーバーは残さない。
    ///
    /// まだ残っていない文のすべてを毎回入れるので、途中のものが抜けても、次のもので正しくなる。
    Live {
        doc: Doc,
        bytes: Vec<u8>,
    },
    /// クラウドの部分を、`seq` 番までの変更を当てたものに替える。
    Compact {
        doc: Doc,
        /// いまの部分の番号。ほかの端末が先に替えていたら断られる。
        base: u64,
        seq: u64,
        #[serde(deserialize_with = "few::<_, _, PARTS>")]
        parts: Vec<(Tag, Option<Vec<u8>>)>,
        /// 替えたあとの、すべての部分の印と番号の一覧に封をしたもの。サーバーが部分を抜くと分かる。
        manifest: Vec<u8>,
    },
    /// 変更のまとまりを残し、同時に、クラウドの部分をそこまでの変更を当てたものに替える。`seq` は、付くはずの番号。
    ///
    /// 容量がいっぱいのときに使う。まとまりをそのまま足す場所が無くても、消した分だけ小さくなれば残せる。
    Fold {
        doc: Doc,
        count: u64,
        bytes: Vec<u8>,
        base: u64,
        seq: u64,
        #[serde(deserialize_with = "few::<_, _, PARTS>")]
        parts: Vec<(Tag, Option<Vec<u8>>)>,
        manifest: Vec<u8>,
    },
    /// 作品を完全に消す。同じ番号では、もう残せない。
    Erase {
        doc: Doc,
    },
    /// 封をした画像を上げるアドレスを頼む。`size` は、その大きさ。
    Upload {
        image: Image,
        size: u64,
    },
    /// 画像を上げ終えた。大きさが合えば、クラウドに残る。
    Uploaded {
        image: Image,
    },
    /// 画像を下ろすアドレスを頼む。
    Download {
        image: Image,
    },
    /// 画像を、初めに入れた文書のほかの、文書 `doc` でも使っている。どちらかがある間は消さない。
    Use {
        doc: Doc,
        image: Image,
    },
    /// メールの番号でログインし直した印（JWT）。この接続で、下の操作をしてよいことを示す。
    Prove {
        token: String,
    },
    /// 端末を外す。自分なら、すぐに外れる。ほかの端末なら、新しい主鍵を渡す相手（[`ToClient::Holders`]）が
    /// 返るので、[`ToServer::Rotate`] で外す。
    RemoveDevice(u64),
    /// 新しい主鍵を渡す相手（[`ToClient::Holders`]）を尋ねる。[`ToServer::SetRecovery`] の前に送る。
    AskHolders,
    /// 端末 `remove` を外し、残りに新しい主鍵を渡す。
    Rotate {
        remove: u64,
        /// いまの主鍵の世代。ほかの端末が先に新しくしていたら断られる。
        generation: u64,
        /// 残りのすべての端末。渡せなかった端末は `None` で、一緒に外れる。
        #[serde(deserialize_with = "few::<_, _, DEVICES>")]
        devices: Vec<(u64, Option<Given>)>,
        recovery: Given,
    },
    /// この端末が、新しい主鍵を受け取る鍵。
    Register(Holder),
    /// 復元コードを作り直した。主鍵も新しくし、すべての端末に渡す。
    SetRecovery {
        public: Vec<u8>,
        /// 新しい主鍵を、新しい復元コードで包んだもの。
        wrapped: Vec<u8>,
        holder: Holder,
        /// いまの主鍵の世代。ほかの端末が先に新しくしていたら断られる。
        generation: u64,
        /// この端末を含む、すべての端末。渡せなかった端末は `None` で、外れる。
        #[serde(deserialize_with = "few::<_, _, DEVICES>")]
        devices: Vec<(u64, Option<Given>)>,
    },
    /// アカウントとクラウドの中身を、すべて消す。
    DeleteAccount,
    /// 承認の頼みに、番号で確かめると返事をする。
    Claim {
        id: u64,
        claim: Claim,
    },
    /// 承認して、主鍵を渡す。
    Approve {
        id: u64,
        claim: Claim,
        wrapped: Vec<u8>,
        /// 包んだ主鍵の世代。
        generation: u64,
    },
    Deny {
        id: u64,
    },

    // --- まだ承認されていない端末が送る ---
    /// 初めての端末として、アカウントを作る。
    Create {
        device: NewDevice,
        recovery: Vec<u8>,
        wrapped: Vec<u8>,
        holder: Holder,
    },
    /// 復元コードで入る。署名は、復元コードから作った鍵でする。
    Recover {
        device: NewDevice,
        signature: Vec<u8>,
    },
    /// ほかの端末に承認を頼む。
    Ask {
        request: Request,
        label: String,
    },
    /// 番号で確かめるための乱数を明かす。
    Reveal {
        nonce: [u8; 32],
    },
}

/// 加わる端末。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewDevice {
    pub id: u64,
    pub public: Vec<u8>,
    pub label: String,
}

/// 主鍵の、いまの様子。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keys {
    pub generation: u64,
    /// この端末に宛てて包まれた、いまの主鍵。加わってから新しくされていなければ `None`。
    pub wrapped: Option<Vec<u8>>,
    /// この端末と復元コードの、受け取る鍵があるか。
    pub registered: bool,
    pub recoverable: bool,
}

/// 番号の付いた、変更のまとまり。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sealed {
    pub seq: u64,
    pub device: u64,
    pub count: u64,
    pub bytes: Vec<u8>,
}

/// クラウドの使用量。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub used: u64,
    pub limit: u64,
}

/// 承認済みの端末。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: u64,
    pub label: String,
    /// 最後につないだ時刻（1970年からの秒）。外れた端末なら、外れた時刻。
    pub seen: u64,
    /// 復元コードで加わり、もう外れた。だれも承認していないので、いたことを伝える。
    pub gone: bool,
}

/// 封をしたまとまりの照合値。
pub type Mark = [u8; 8];

/// 開いた文書の、`seq` 番より後のもの。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Opened {
    /// いちばん新しい番号。まだ何も無ければ 0。
    pub head: u64,
    /// クラウドの部分の番号。
    pub base: u64,
    /// 頼まれた番号の、`base` のほうが新しければ `base` の、まとまりの照合値（SHA-256 の初めの8バイト）。
    ///
    /// 端末が覚えているものと違えば、クラウドは控えから戻されている。
    pub mark: Option<Mark>,
    /// 端末の番号が `base` より前のときだけ入る。変わった部分だけを、替わったときの番号と一緒に送る。
    pub parts: Vec<(Tag, u64, Option<Vec<u8>>)>,
    /// `base` のときの、部分の目録。`base` が 0 なら空。
    pub manifest: Vec<u8>,
    pub log: Vec<Sealed>,
    /// `base` より後の変更の大きさ。大きくなったら、部分を替える。
    pub log_size: u64,
}

/// サーバーから送るもの。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToClient {
    Challenge([u8; 32]),
    /// 承認済みの端末がつながった。
    Welcome {
        /// 文書ごとの、いちばん新しい番号と、その番号のまとまりの照合値。照合値は、分からなければ `None`。
        docs: Vec<(Doc, u64, Option<Mark>)>,
        usage: Usage,
        devices: Vec<Device>,
        /// 承認を待っている端末。
        asks: Vec<(Request, String)>,
        /// 復元コードの公開の鍵の照合値。控えが正しいかを、端末の中で確かめられる。
        recovery: [u8; 32],
        keys: Keys,
        /// 画像の置き場がある。
        images: bool,
        /// サーバーの時刻（1970年からのミリ秒）。端末の時計がずれていても、ゴミ箱の期限を正しく数えられる。
        now: u64,
    },
    /// この端末はまだ承認されていない。
    New {
        /// アカウントがある。無ければ、この端末が初めての端末になる。
        exists: bool,
    },
    Refused(Refusal),
    Alive,

    Opened {
        doc: Doc,
        opened: Opened,
    },
    /// ほかの端末の変更が届いた。
    Batch {
        doc: Doc,
        sealed: Sealed,
    },
    /// ほかの端末が書いている途中の文。同じ接続から前に届いたものと替える。
    Live {
        doc: Doc,
        /// 送ってきた接続の番号と、その端末。
        link: u64,
        device: u64,
        /// 空なら、その接続は切れたか、文書を閉じた。
        bytes: Vec<u8>,
    },
    /// 送ったまとまりに番号が付き、クラウドに残った。
    Kept {
        doc: Doc,
        count: u64,
        seq: u64,
        /// 残したあとの、クラウドの使用量。
        used: u64,
    },
    /// 送ったまとまりの番号が合わない。開き直して続きを受け取る。
    Stale {
        doc: Doc,
    },
    /// 容量がいっぱいで、残せなかった。
    Full {
        doc: Doc,
    },
    /// 完全に消した文書なので、開くことも残すこともできない。
    Erased {
        doc: Doc,
    },
    /// 同じ文書を、ほかの端末も開いているか。
    Others {
        doc: Doc,
        others: bool,
    },
    /// クラウドの部分が `seq` 番のものに替わった。
    Compacted {
        doc: Doc,
        seq: u64,
        manifest: Vec<u8>,
    },
    /// 画像について頼まれたことの返事。
    Image {
        image: Image,
        answer: ImageAnswer,
    },
    Usage(Usage),
    Devices(Vec<Device>),
    /// 復元コードが替わった。
    Recovery([u8; 32]),
    /// 端末を外すか復元コードを替えるときに、新しい主鍵を渡す相手。
    Holders {
        generation: u64,
        devices: Vec<(u64, Option<Holder>)>,
        recovery: Option<Holder>,
    },
    /// 端末が外れるか復元コードが替わり、主鍵が新しくなった。この端末に宛てて包まれている。このあとに届くものは、新しい主鍵で読む。
    Rekeyed {
        wrapped: Vec<u8>,
    },
    /// 本人と確かめていないので、頼まれたことをしなかった。
    Unproven,

    /// 新しい端末が承認を待っている。
    Asked {
        request: Request,
        label: String,
    },
    Revealed {
        id: u64,
        nonce: [u8; 32],
    },
    /// 頼みが終わった。`approved` なら、この端末かほかの端末が承認した。
    AskEnded {
        id: u64,
        approved: bool,
    },
    /// 承認したが、同じ番号で鍵の違う端末がもうあるので、加えなかった。
    AskTaken {
        id: u64,
    },

    // --- まだ承認されていない端末に送る ---
    /// アカウントができたか、復元コードが合った。包んだ主鍵が入っている。つなぎ直すと使える。
    Joined {
        wrapped: Vec<u8>,
        /// 復元コードを作ったあとで新しくされた主鍵。
        given: Option<Vec<u8>>,
    },
    Claimed(Claim),
    /// 承認された。つなぎ直すと使える。
    Approved {
        claim: Claim,
        wrapped: Vec<u8>,
    },
    Denied,
    /// 大きなものの一部。`more` なら続きがある。
    Part {
        more: bool,
        bytes: Vec<u8>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImageAnswer {
    /// ここに PUT で上げる。
    Put(String),
    /// ここから GET で下ろす。
    Get(String),
    /// クラウドに残っている。
    Kept,
    /// 容量がいっぱいで、残せない。
    Full,
    /// クラウドに無い。
    Missing,
    /// いまはできない。しばらくしてから、もう一度頼む。
    Later,
}

impl ToClient {
    /// どの文書のことか。
    pub fn doc(&self) -> Option<Doc> {
        match self {
            Self::Opened { doc, .. }
            | Self::Batch { doc, .. }
            | Self::Live { doc, .. }
            | Self::Kept { doc, .. }
            | Self::Stale { doc }
            | Self::Full { doc }
            | Self::Erased { doc }
            | Self::Others { doc, .. }
            | Self::Compacted { doc, .. } => Some(*doc),
            _ => None,
        }
    }
}

/// サーバーが断った理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refusal {
    /// 画面が古い。
    Version,
    /// ログインの印が切れているか、正しくない。
    Login,
    /// この端末は外された。
    Removed,
    /// 復元コードが違う。
    Recovery,
    /// もうアカウントがある。
    Exists,
    /// 短い間に頼みすぎている。
    TooMany,
    /// 形が違う。
    Broken,
    /// アカウントが削除された。
    Deleted,
    /// この端末の登録が無い。外した記録も無いので、クラウドが前の状態に戻ったのかもしれない。
    Unknown,
    /// 同じ番号で鍵の違う端末が、もうある。
    Taken,
}

/// `MOST` より多ければ、残りを読み解かずに断る。小さく詰めたものでも、読み解くと何十倍ものメモリを使う。
fn few<'de, D, T, const MOST: usize>(from: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Few<T, const MOST: usize>(std::marker::PhantomData<T>);

    impl<'de, T: Deserialize<'de>, const MOST: usize> Visitor<'de> for Few<T, MOST> {
        type Value = Vec<T>;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "{MOST}個までの並び")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            let mut all = Vec::new();
            while let Some(each) = seq.next_element()? {
                if all.len() == MOST {
                    return Err(A::Error::custom("多すぎる"));
                }
                all.push(each);
            }
            Ok(all)
        }
    }

    from.deserialize_seq(Few::<T, MOST>(std::marker::PhantomData))
}

pub fn encode(message: &impl Serialize) -> Vec<u8> {
    postcard::to_allocvec(message).expect("メモリに書くだけなので失敗しない")
}

pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    postcard::from_bytes(bytes).ok()
}

/// 大きなものを、分けて送る形にする。初めの1バイトは、続きがあるか。
pub fn split(message: &ToServer) -> Vec<Vec<u8>> {
    let bytes = encode(message);
    let count = bytes.len().div_ceil(CHUNK);
    let chunks = bytes.chunks(CHUNK).enumerate();
    chunks
        .map(|(at, chunk)| [&[u8::from(at + 1 < count)], chunk].concat())
        .collect()
}

/// 分けて送られたものを、つなぎ直す。
#[derive(Default)]
pub struct Joiner(Vec<u8>);

impl Joiner {
    /// 全部そろえば、中身を返す。`limit` より大きいか、形が違えば `Err`。
    pub fn join(&mut self, chunk: &[u8], limit: usize) -> Result<Option<ToServer>, Refusal> {
        let (more, chunk) = chunk.split_first().ok_or(Refusal::Broken)?;
        if self.0.len() + chunk.len() > limit {
            return Err(Refusal::Broken);
        }
        self.0.extend_from_slice(chunk);
        if *more == 1 {
            return Ok(None);
        }
        let whole = std::mem::take(&mut self.0);
        decode(&whole).map(Some).ok_or(Refusal::Broken)
    }
}

/// サーバーから送るものを、大きければ分ける。
pub fn pieces(bytes: &[u8]) -> impl Iterator<Item = Vec<u8>> {
    let count = bytes.len().div_ceil(PIECE);
    bytes.chunks(PIECE).enumerate().map(move |(at, piece)| {
        let more = at + 1 < count;
        let bytes = piece.to_vec();
        match count {
            1 => bytes,
            _ => encode(&ToClient::Part { more, bytes }),
        }
    })
}

/// [`pieces`] で分けたものを、つなぎ直す。
#[derive(Default)]
pub struct Gatherer(Vec<u8>);

impl Gatherer {
    /// 全部そろえば、中身を返す。形が違えば `Err`。
    pub fn gather(&mut self, bytes: &[u8]) -> Result<Option<ToClient>, Refusal> {
        match decode(bytes).ok_or(Refusal::Broken)? {
            ToClient::Part { more, bytes } => {
                self.0.extend(bytes);
                if more {
                    return Ok(None);
                }
                let whole = std::mem::take(&mut self.0);
                decode(&whole).map(Some).ok_or(Refusal::Broken)
            }
            message => Ok(Some(message)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_message_is_split_and_joined() {
        for size in [0, 10, CHUNK, 3 * CHUNK + 7] {
            let message = ToServer::Push {
                doc: 1,
                count: 2,
                bytes: vec![7; size],
            };
            let (mut joiner, mut joined) = (Joiner::default(), None);
            for chunk in split(&message) {
                assert!(joined.is_none() && chunk.len() <= CHUNK + 1);
                joined = joiner.join(&chunk, LARGEST).unwrap();
            }
            assert_eq!(joined, Some(message));
        }
    }

    #[test]
    fn a_large_answer_is_split_and_gathered() {
        for size in [0, 10, PIECE, 3 * PIECE + 7] {
            let message = ToClient::Compacted {
                doc: 1,
                seq: 2,
                manifest: vec![7; size],
            };
            let (mut gatherer, mut gathered) = (Gatherer::default(), None);
            for piece in pieces(&encode(&message)) {
                assert!(gathered.is_none() && piece.len() <= PIECE + 8);
                gathered = gatherer.gather(&piece).unwrap();
            }
            assert_eq!(gathered, Some(message));
        }
    }

    #[test]
    fn a_long_list_is_refused() {
        let recovery = Given {
            wrapped: Vec::new(),
            tag: [0; 32],
        };
        let rotate = |count| ToServer::Rotate {
            remove: 1,
            generation: 0,
            devices: vec![(0, None); count],
            recovery: recovery.clone(),
        };
        let compact = |count| ToServer::Compact {
            doc: 1,
            base: 0,
            seq: 1,
            parts: vec![([0; 16], None); count],
            manifest: Vec::new(),
        };
        let fold = |count| ToServer::Fold {
            doc: 1,
            count: 1,
            bytes: Vec::new(),
            base: 0,
            seq: 1,
            parts: vec![([0; 16], None); count],
            manifest: Vec::new(),
        };
        for (most, more) in [
            (rotate(DEVICES), rotate(DEVICES + 1)),
            (compact(PARTS), compact(PARTS + 1)),
            (fold(PARTS), fold(PARTS + 1)),
        ] {
            assert_eq!(decode(&encode(&most)), Some(most));
            assert_eq!(decode::<ToServer>(&encode(&more)), None);
        }
    }

    #[test]
    fn what_is_too_large_or_broken_is_refused() {
        let mut joiner = Joiner::default();
        assert_eq!(joiner.join(&[1, 0, 0], 4), Ok(None));
        assert_eq!(joiner.join(&[1, 0, 0, 0], 4), Err(Refusal::Broken));
        assert!(Joiner::default().join(&[], 4).is_err());
        assert!(Joiner::default().join(&[0, 255, 255], 4).is_err());
    }
}
