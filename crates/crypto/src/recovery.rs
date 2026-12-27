//! 復元コード：承認できる端末がもう無いときに使う、24の英単語。
//!
//! 単語の一覧と、鍵との変換は BIP-0039（英語、256ビット）に合わせる。

use std::fmt;

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{Account, Master, Receiver, Secret, Signer, derive, random, seal};

/// 復元コードの単語の数。
const COUNT: usize = 24;
/// 1語が表すビットの数。
const BITS: usize = 11;

/// 復元コード。
#[derive(Clone)]
pub struct Recovery(Secret);

/// 復元コードとして読めない。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadWords {
    /// 語の数が24でない。いまの数。
    Count(usize),
    /// 一覧に無い語がある。前から数えた場所（0から）。
    Unknown(usize),
    /// どれかの語か、順番が違う。
    Mismatch,
}

impl fmt::Display for BadWords {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Count(count) => write!(f, "24個の単語を入力してください（いまは{count}個です）"),
            Self::Unknown(at) => write!(f, "{}番目の単語が正しくありません", at + 1),
            Self::Mismatch => write!(f, "単語か、その順番が違います"),
        }
    }
}

impl std::error::Error for BadWords {}

fn list() -> Vec<&'static str> {
    include_str!("words.txt").lines().collect()
}

impl Recovery {
    pub fn new() -> Self {
        Self(Secret::new(random()))
    }

    /// 24の単語。
    pub fn words(&self) -> [&'static str; COUNT] {
        let list = list();
        let mut bytes = Zeroizing::new([0; 33]);
        bytes[..32].copy_from_slice(&*self.0);
        bytes[32] = check(&self.0);
        std::array::from_fn(|at| {
            let bits = at * BITS..(at + 1) * BITS;
            let index = bits.fold(0, |index, bit| {
                index << 1 | usize::from(bytes[bit / 8] >> (7 - bit % 8) & 1)
            });
            list[index]
        })
    }

    /// 単語から読む。大文字と小文字、間の空白や改行や番号は気にしない。
    pub fn parse(text: &str) -> Result<Self, BadWords> {
        let list = list();
        let text = Zeroizing::new(text.to_lowercase());
        let words = || {
            text.split(|c: char| !c.is_ascii_alphabetic())
                .filter(|word| !word.is_empty())
        };
        let count = words().count();
        if count != COUNT {
            return Err(BadWords::Count(count));
        }
        let mut bytes = Zeroizing::new([0_u8; 33]);
        for (at, word) in words().enumerate() {
            let index = list
                .iter()
                .position(|known| *known == word)
                .ok_or(BadWords::Unknown(at))?;
            for bit in 0..BITS {
                let to = at * BITS + bit;
                let on = (index >> (BITS - 1 - bit) & 1) as u8;
                bytes[to / 8] |= on << (7 - to % 8);
            }
        }
        let secret = Secret::new(bytes[..32].try_into().expect("32バイトある"));
        match bytes[32] == check(&secret) {
            true => Ok(Self(secret)),
            false => Err(BadWords::Mismatch),
        }
    }

    /// クラウドに預けるために、主鍵を包む。
    pub fn wrap(&self, account: &Account, master: &Master) -> Vec<u8> {
        seal::seal(&self.key(), &about(account), &master.to_bytes(), 1)
    }

    /// 預けた主鍵を開ける。`given` は、そのあとで新しくされて [`Receiver`] に渡された主鍵。
    ///
    /// `given` はサーバーにも作れるので、預けた主鍵の続きでなければ `None`。
    pub fn unwrap(
        &self,
        account: &Account,
        wrapped: &[u8],
        given: Option<&[u8]>,
    ) -> Option<Master> {
        let bytes = Zeroizing::new(seal::open(&self.key(), &about(account), wrapped)?);
        let first = Master::from_bytes(&bytes)?;
        let Some(given) = given else {
            return Some(first);
        };
        let master = self.receiver().open(account, given)?;
        master.follows(&first).then_some(master)
    }

    /// 端末を外したときに、新しい主鍵を受け取る鍵。
    pub fn receiver(&self) -> Receiver {
        Receiver::new(None, &*self.0)
    }

    /// 復元コードを知っていることを、サーバーに示す鍵。コードそのものは送らない。
    pub fn signer(&self) -> Signer {
        Signer::from_seed(&derive(&*self.0, &[], &[b"fuminel recovery signer"]))
    }

    fn key(&self) -> Secret {
        derive(&*self.0, &[], &[b"fuminel recovery wrap"])
    }
}

impl Default for Recovery {
    fn default() -> Self {
        Self::new()
    }
}

fn check(secret: &Secret) -> u8 {
    Sha256::digest(**secret)[0]
}

fn about(account: &Account) -> Vec<u8> {
    [b"recovery", &account[..]].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BIP-0039 の試験の値。
    #[test]
    fn words_match_the_standard() {
        let zero = Recovery(Secret::new([0; 32])).words();
        assert_eq!(zero[..23], ["abandon"; 23]);
        assert_eq!(zero[23], "art");
        let ones = Recovery(Secret::new([0xff; 32])).words();
        assert_eq!((ones[0], ones[23]), ("zoo", "vote"));
        let words = "hamster diagram private dutch cause delay private meat slide toddler razor \
                     book happy fancy gospel tennis maple dilemma loan word shrug inflict delay length";
        let key = Recovery::parse(words).unwrap();
        assert_eq!(key.0[..4], [0x68, 0xa7, 0x9e, 0xac]);
        assert_eq!(key.words().join(" "), words);
    }

    #[test]
    fn words_are_read_as_people_write_them() {
        let made = Recovery::new();
        let written: Vec<String> = made
            .words()
            .iter()
            .enumerate()
            .map(|(at, word)| format!("{}. {}", at + 1, word.to_uppercase()))
            .collect();
        assert_eq!(*Recovery::parse(&written.join("\n")).unwrap().0, *made.0);
        assert_eq!(Recovery::parse("sea").err(), Some(BadWords::Count(1)));
        let mut words = made.words();
        words[3] = "aban";
        assert_eq!(
            Recovery::parse(&words.join(" ")).err(),
            Some(BadWords::Unknown(3))
        );
    }

    #[test]
    fn only_the_same_words_unwrap_the_master() {
        let (made, master, account) = (Recovery::new(), Master::new(), [1; 16]);
        let wrapped = made.wrap(&account, &master);
        let again = Recovery::parse(&made.words().join(" ")).unwrap();
        assert_eq!(
            *again.unwrap(&account, &wrapped, None).unwrap().now,
            *master.now
        );
        assert!(again.unwrap(&[2; 16], &wrapped, None).is_none());
        assert!(Recovery::new().unwrap(&account, &wrapped, None).is_none());
        assert_eq!(again.signer().public(), made.signer().public());
    }
}
