//! 原稿の暗号、端末の証明、復元コード、端末の承認。画面にも、通信にも依存しない。
//!
//! 守る約束は次の3つ。
//!
//! - クラウドに置いた原稿は、運営にもデータベースを見た人にも読めない
//! - 鍵の受け渡しと証明には、量子計算機に強い方式を必ず入れ、古くからの方式と組にする
//! - 承認された端末のほかは、何もできない
//!
//! 鍵は次のようにつながっている。
//!
//! - 主鍵（[`Master`]）：アカウントに1つ。作品ごとの鍵（[`DocKey`]）を、ここから作る
//! - 復元コード（[`Recovery`]）：24語。主鍵を包み、クラウドに預ける
//! - 端末の鍵（[`Signer`]）：端末ごとに1つ。サーバーにつなぐときの証明に使う
//! - 新しい端末には、承認する端末が主鍵を包んで渡す（[`pairing`]）
//! - 端末を外すと、主鍵を新しくし、残りの端末と復元コードだけに渡す（[`Receiver`]）。外した端末の鍵では、
//!   そのあとに書いたものを読めない

mod holder;
mod master;
pub mod pairing;
mod recovery;
mod seal;
mod sign;

pub use holder::{Given, Holder, Receiver};
pub use master::{DocKey, Master};
pub use recovery::{BadWords, Recovery};
pub use sign::{PUBLIC_SIZE, SIGNATURE_SIZE, Signer, verify};

use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// ほかの人に見せてはいけない32バイト。使い終わったら、メモリから消える。
pub(crate) type Secret = Zeroizing<[u8; 32]>;

/// アカウントの番号（Supabase の利用者の UUID）。
pub type Account = [u8; 16];

/// 推測できない乱数。
pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    // 乱数の無いところで鍵を作ると、鍵を当てられてしまう。
    getrandom::fill(&mut bytes).expect("この端末では乱数を作れません");
    bytes
}

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// `secret` から、`use_for` のための鍵を作る。使い道が違えば、別の鍵になる。
pub(crate) fn derive<const N: usize>(
    secret: &[u8],
    salt: &[u8],
    use_for: &[&[u8]],
) -> Zeroizing<[u8; N]> {
    let mut key = Zeroizing::new([0; N]);
    Hkdf::<Sha256>::new(Some(salt), secret)
        .expand_multi_info(use_for, &mut *key)
        .expect("長さは決まっているので失敗しない");
    key
}

/// 部分ごとに長さを付けて、つなぎ目をずらした別の並びが同じ値にならないようにする。
pub(crate) fn hash(use_for: &str, parts: &[&[u8]]) -> [u8; 32] {
    let mut hash = Sha256::new();
    for part in [use_for.as_bytes()].iter().chain(parts) {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part);
    }
    hash.finalize().into()
}
