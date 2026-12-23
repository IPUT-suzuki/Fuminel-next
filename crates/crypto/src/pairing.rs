//! 新しい端末を、ログイン済みの端末で承認して、主鍵を渡す。
//!
//! サーバーは間を取り次ぐだけで、信用しない。取り次ぐものをすり替えられても気づけるように、
//! 2台の間で、サーバーを通さない確かめを1つ行う。どちらで確かめるかは、新しい端末で先に選ぶ。
//!
//! - QR（[`Route::Scan`]）：新しい端末に出した QR を、承認する端末のカメラで読む。QR には、頼みの照合値と、
//!   サーバーの知らない秘密が入っていて、主鍵はその秘密も混ぜて包む
//! - 番号（[`Route::Number`]）：新しい端末に出た6桁を、承認する端末で入力する。番号は、両方の乱数を出し終えて
//!   からでないと決まらないので、すり替えて同じ番号になるのは100万回に1回しかない。新しい端末の乱数は
//!   先に照合値だけを送り、あとから変えられないようにしておく
//!
//! 番号のときは、承認する端末に「承認しました」と出たのを利用者が見るまで、新しい端末は受け取った主鍵を使わない。
//! サーバーが作った偽の主鍵で、原稿に封をしてしまわないため。

use serde::{Deserialize, Serialize};
use x_wing::{
    Decapsulate, DecapsulationKey, Decapsulator, Encapsulate, EncapsulationKey, KeyExport,
};
use zeroize::Zeroizing;

use crate::{Account, Master, Secret, Signer, derive, hash, random, seal};

/// 番号の桁の数。
pub const DIGITS: usize = 6;
/// 番号を入力し直せる回数。
const TRIES: u8 = 3;

/// 確かめ方。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Route {
    Scan,
    Number,
}

/// 新しい端末の頼み。サーバーを通して、承認する端末に届く。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub route: Route,
    /// 新しい端末の番号と、端末の証明に使う公開の鍵。
    pub device: u64,
    pub public: Vec<u8>,
    /// 主鍵を包んでもらうための公開の鍵。
    seal_to: Vec<u8>,
    /// 新しい端末の乱数の照合値。
    commitment: [u8; 32],
}

impl Request {
    /// 頼みの中身がどれか1つでも違えば変わる値。
    fn digest(&self, account: &Account) -> [u8; 32] {
        let numbers = [self.id, self.device].map(u64::to_be_bytes);
        let parts = [
            &account[..],
            numbers.as_flattened(),
            &[self.route as u8],
            &self.public,
            &self.seal_to,
            &self.commitment,
        ];
        hash("fuminel pairing request", &parts)
    }
}

/// 承認する端末の返事。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    /// 包む鍵を、新しい端末だけが取り出せるようにしたもの。
    sealed_key: Vec<u8>,
    nonce: [u8; 32],
}

/// QR に入れるもの。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scanned {
    pub id: u64,
    digest: [u8; 32],
    secret: [u8; 32],
}

impl Scanned {
    pub fn to_bytes(&self) -> Vec<u8> {
        [&self.id.to_be_bytes()[..], &self.digest, &self.secret].concat()
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (id, rest) = bytes.split_first_chunk()?;
        let (digest, secret) = rest.split_first_chunk()?;
        Some(Self {
            id: u64::from_be_bytes(*id),
            digest: *digest,
            secret: secret.try_into().ok()?,
        })
    }
}

/// 新しい端末の側。
pub struct Newcomer {
    account: Account,
    request: Request,
    secret_key: DecapsulationKey,
    nonce: [u8; 32],
    scan_secret: Secret,
    claim: Option<Claim>,
}

impl Newcomer {
    pub fn new(account: Account, device: u64, signer: &Signer, route: Route) -> Self {
        let secret_key = DecapsulationKey::from(random());
        let nonce = random();
        Self {
            account,
            request: Request {
                id: u64::from_be_bytes(random()),
                route,
                device,
                public: signer.public(),
                seal_to: secret_key.encapsulation_key().to_bytes().to_vec(),
                commitment: commit(&nonce),
            },
            secret_key,
            nonce,
            scan_secret: Secret::new(random()),
            claim: None,
        }
    }

    pub fn request(&self) -> &Request {
        &self.request
    }

    /// QR に入れるもの。番号で確かめるときは出さない。
    pub fn scan(&self) -> Option<Scanned> {
        (self.request.route == Route::Scan).then(|| Scanned {
            id: self.request.id,
            digest: self.request.digest(&self.account),
            secret: *self.scan_secret,
        })
    }

    /// 番号で確かめるときの、承認する端末の返事が届いた。送り返す乱数と、画面に出す番号を返す。
    ///
    /// 返事は1度しか受け取らない。乱数を明かしたあとで返事を替えられると、番号を合わせられてしまう。
    pub fn claimed(&mut self, claim: Claim) -> Option<([u8; 32], String)> {
        if self.request.route != Route::Number || self.claim.is_some() {
            return None;
        }
        let digest = self.request.digest(&self.account);
        let code = code(&digest, &claim, &self.nonce);
        self.claim = Some(claim);
        Some((self.nonce, code))
    }

    /// QR で確かめたときの、包まれた主鍵を開ける。
    pub fn open_scanned(&self, claim: &Claim, wrapped: &[u8]) -> Option<Master> {
        let secret = (self.request.route == Route::Scan).then_some(&*self.scan_secret)?;
        self.open(claim, secret, wrapped)
    }

    /// 番号で確かめたときの、包まれた主鍵を開ける。承認する端末に「承認しました」と出たのを、利用者が見てから呼ぶ。
    pub fn open_confirmed(&self, wrapped: &[u8]) -> Option<Master> {
        self.open(self.claim.as_ref()?, &[], wrapped)
    }

    fn open(&self, claim: &Claim, secret: &[u8], wrapped: &[u8]) -> Option<Master> {
        let sealed_key = claim.sealed_key.as_slice().try_into().ok()?;
        let shared = self.secret_key.decapsulate(sealed_key);
        let digest = self.request.digest(&self.account);
        let key = wrap_key(&shared, secret, &digest, claim);
        let bytes = Zeroizing::new(seal::open(&key, b"pairing", wrapped)?);
        Master::from_bytes(&bytes)
    }
}

/// 承認する端末の側。
pub struct Approver {
    request: Request,
    digest: [u8; 32],
    claim: Claim,
    shared: Secret,
    /// QR で受け取った秘密。
    scanned: Option<Secret>,
    code: Option<String>,
    tries: u8,
}

/// 入力した番号の答え。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Match,
    /// 違う。あと何回入力できるか。
    Wrong(u8),
}

impl Approver {
    /// 頼みに答える準備をする。鍵の形が違えば `None`。
    pub fn new(account: &Account, request: Request) -> Option<Self> {
        let seal_to = EncapsulationKey::try_from(&request.seal_to[..]).ok()?;
        let (sealed_key, shared) = seal_to.encapsulate();
        Some(Self {
            digest: request.digest(account),
            request,
            claim: Claim {
                sealed_key: sealed_key.to_vec(),
                nonce: random(),
            },
            shared: Secret::new(shared.into()),
            scanned: None,
            code: None,
            tries: TRIES,
        })
    }

    pub fn request(&self) -> &Request {
        &self.request
    }

    /// 新しい端末に送る返事。
    pub fn claim(&self) -> &Claim {
        &self.claim
    }

    /// QR を読んだ。頼みが QR を出した端末のものなら `true`。
    pub fn scanned(&mut self, scanned: &Scanned) -> bool {
        let same = self.request.route == Route::Scan
            && scanned.id == self.request.id
            && scanned.digest == self.digest;
        if same {
            self.scanned = Some(Secret::new(scanned.secret));
        }
        same
    }

    /// 新しい端末の乱数が届いた。初めに送った照合値と合わなければ `false`。
    pub fn revealed(&mut self, nonce: &[u8; 32]) -> bool {
        let same = self.request.route == Route::Number && commit(nonce) == self.request.commitment;
        if same {
            self.code = Some(code(&self.digest, &self.claim, nonce));
        }
        same
    }

    /// 利用者が、新しい端末に出ている番号を入力した。
    pub fn enter(&mut self, entered: &str) -> Answer {
        self.tries = self.tries.saturating_sub(1);
        match self.code.as_deref() == Some(entered) {
            true => Answer::Match,
            false => {
                if self.tries == 0 {
                    self.code = None;
                }
                Answer::Wrong(self.tries)
            }
        }
    }

    /// 主鍵を包む。QR を読んだか、`entered` が番号と合うときだけ包む。
    pub fn wrap(&self, master: &Master, entered: Option<&str>) -> Option<Vec<u8>> {
        let secret = match (self.request.route, &self.scanned) {
            (Route::Scan, Some(secret)) => &secret[..],
            (Route::Number, _) if entered.is_some() && entered == self.code.as_deref() => &[],
            _ => return None,
        };
        let key = wrap_key(&*self.shared, secret, &self.digest, &self.claim);
        Some(seal::seal(&key, b"pairing", &*master.to_bytes(), 1))
    }
}

fn commit(nonce: &[u8; 32]) -> [u8; 32] {
    hash("fuminel pairing nonce", &[nonce])
}

fn code(digest: &[u8; 32], claim: &Claim, nonce: &[u8; 32]) -> String {
    let parts = [&digest[..], &claim.sealed_key, &claim.nonce, nonce];
    let hash = hash("fuminel pairing code", &parts);
    let (number, _) = hash.split_first_chunk().expect("32バイトある");
    let number = u64::from_be_bytes(*number) % 10_u64.pow(DIGITS as u32);
    format!("{number:0DIGITS$}")
}

fn wrap_key(shared: &[u8], secret: &[u8], digest: &[u8; 32], claim: &Claim) -> Secret {
    let claim = hash("fuminel pairing claim", &[&claim.sealed_key, &claim.nonce]);
    let secret = Zeroizing::new([shared, secret].concat());
    derive(&secret, &[], &[b"fuminel pairing wrap", digest, &claim])
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCOUNT: Account = [7; 16];

    fn newcomer(route: Route) -> Newcomer {
        Newcomer::new(ACCOUNT, 1, &Signer::new(), route)
    }

    #[test]
    fn a_scanned_device_gets_the_master() {
        let (new, master) = (newcomer(Route::Scan), Master::new());
        let mut approver = Approver::new(&ACCOUNT, new.request().clone()).unwrap();
        assert!(approver.wrap(&master, None).is_none());
        let scanned = Scanned::from_bytes(&new.scan().unwrap().to_bytes()).unwrap();
        assert!(approver.scanned(&scanned));
        let wrapped = approver.wrap(&master, None).unwrap();
        let got = new.open_scanned(approver.claim(), &wrapped).unwrap();
        assert_eq!(*got.to_bytes(), *master.to_bytes());
    }

    #[test]
    fn a_device_confirmed_by_number_gets_the_master() {
        let (mut new, master) = (newcomer(Route::Number), Master::new());
        assert!(new.scan().is_none());
        let mut approver = Approver::new(&ACCOUNT, new.request().clone()).unwrap();
        let (nonce, code) = new.claimed(approver.claim().clone()).unwrap();
        assert_eq!(code.len(), DIGITS);
        assert!(approver.revealed(&nonce));
        let wrong = if code == "000000" { "000001" } else { "000000" };
        assert_eq!(approver.enter(wrong), Answer::Wrong(2));
        assert!(approver.wrap(&master, Some(wrong)).is_none());
        assert_eq!(approver.enter(&code), Answer::Match);
        let wrapped = approver.wrap(&master, Some(&code)).unwrap();
        let got = new.open_confirmed(&wrapped).unwrap();
        assert_eq!(*got.to_bytes(), *master.to_bytes());
        // 返事を替えることはできない。
        assert!(new.claimed(approver.claim().clone()).is_none());
    }

    #[test]
    fn the_number_cannot_be_tried_forever() {
        let mut new = newcomer(Route::Number);
        let mut approver = Approver::new(&ACCOUNT, new.request().clone()).unwrap();
        let (nonce, code) = new.claimed(approver.claim().clone()).unwrap();
        approver.revealed(&nonce);
        for left in [2, 1, 0] {
            assert_eq!(approver.enter("x"), Answer::Wrong(left));
        }
        assert_eq!(approver.enter(&code), Answer::Wrong(0));
        assert!(approver.wrap(&Master::new(), Some(&code)).is_none());
    }

    /// サーバーが頼みをすり替えて、自分の鍵で主鍵を受け取ろうとする。
    #[test]
    fn a_swapped_request_is_found() {
        let (mut new, fake) = (newcomer(Route::Number), newcomer(Route::Number));
        let mut approver = Approver::new(&ACCOUNT, fake.request().clone()).unwrap();
        let mut server = Approver::new(&ACCOUNT, new.request().clone()).unwrap();
        let (nonce, shown) = new.claimed(server.claim().clone()).unwrap();
        assert!(!approver.revealed(&nonce));
        assert!(approver.revealed(&fake.nonce));
        assert!(server.revealed(&nonce));
        // 100万回に1回は偶然に合う。
        assert_ne!(approver.code.as_deref(), Some(&*shown));

        let (new, fake) = (newcomer(Route::Scan), newcomer(Route::Scan));
        let mut approver = Approver::new(&ACCOUNT, fake.request().clone()).unwrap();
        assert!(!approver.scanned(&new.scan().unwrap()));
        let mut changed = new.request().clone();
        changed.public[0] ^= 1;
        let mut approver = Approver::new(&ACCOUNT, changed).unwrap();
        assert!(!approver.scanned(&new.scan().unwrap()));
    }

    /// サーバーが、自分で作った主鍵を渡そうとする。QR の秘密を知らないので、開かない。
    #[test]
    fn a_master_made_by_the_server_does_not_open() {
        let new = newcomer(Route::Scan);
        let mut server = Approver::new(&ACCOUNT, new.request().clone()).unwrap();
        server.scanned = Some(Secret::new([0; 32]));
        let wrapped = server.wrap(&Master::new(), None).unwrap();
        assert!(new.open_scanned(server.claim(), &wrapped).is_none());
        assert!(new.open_confirmed(&wrapped).is_none());
    }
}
