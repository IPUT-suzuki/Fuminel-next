//! 端末を外したあとに、新しい主鍵を、残りの端末と復元コードに渡す。
//!
//! 受け取る側は、公開の鍵をクラウドに置いておく。端末がつながっていなくても、復元コードの24語が手元に
//! 無くても、その鍵に宛てて包んで預けられる。
//!
//! サーバーは信用しない。偽の公開の鍵を混ぜても、主鍵から作った印が合わないので渡さない。偽の主鍵を包んで
//! 渡しても、前の主鍵が入っていないので使わない（[`Master::follows`]）。

use serde::{Deserialize, Serialize};
use x_wing::{
    Decapsulate, DecapsulationKey, Decapsulator, Encapsulate, EncapsulationKey, KeyExport,
};
use zeroize::Zeroizing;

use crate::{Account, Master, Secret, Signer, derive, hash, seal};

/// X-Wing で包んだ鍵の長さ。
const SEALED_KEY: usize = 1120;

/// 主鍵を受け取る公開の鍵。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Holder {
    pub public: Vec<u8>,
    /// 主鍵を持つ端末が置いたことを示す印。
    pub tag: [u8; 32],
}

/// 包んだ新しい主鍵と、新しい主鍵で作り直した印。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Given {
    pub wrapped: Vec<u8>,
    pub tag: [u8; 32],
}

/// 主鍵を受け取る側。端末か復元コードの秘密から、いつも同じものを作る。
pub struct Receiver {
    /// 端末の番号。復元コードなら `None`。
    who: Option<u64>,
    key: DecapsulationKey,
}

impl Receiver {
    pub fn device(device: u64, signer: &Signer) -> Self {
        Self::new(Some(device), &**signer.seed())
    }

    pub(crate) fn new(who: Option<u64>, secret: &[u8]) -> Self {
        let seed: Secret = derive(secret, &[], &[b"fuminel holder"]);
        Self {
            who,
            key: DecapsulationKey::from(*seed),
        }
    }

    /// クラウドに置く公開の鍵。
    pub fn holder(&self, account: &Account, master: &Master) -> Holder {
        let public = self.key.encapsulation_key().to_bytes().to_vec();
        let tag = tag(master, account, self.who, &public);
        Holder { public, tag }
    }

    pub fn open(&self, account: &Account, wrapped: &[u8]) -> Option<Master> {
        let (sealed_key, sealed) = wrapped.split_at_checked(SEALED_KEY)?;
        let shared = self.key.decapsulate(sealed_key.try_into().ok()?);
        let public = self.key.encapsulation_key().to_bytes();
        let key = wrap_key(&shared, account, self.who, &public, sealed_key);
        let bytes = Zeroizing::new(seal::open(&key, b"holder", sealed)?);
        Master::from_bytes(&bytes)
    }
}

impl Master {
    /// 新しくした主鍵 `next` を、端末 `who`（復元コードなら `None`）に渡す。印が合わなければ渡さない。
    pub fn give(
        &self,
        next: &Self,
        account: &Account,
        who: Option<u64>,
        holder: &Holder,
    ) -> Option<Given> {
        let Holder { public, tag: kept } = holder;
        if tag(self, account, who, public) != *kept {
            return None;
        }
        let to = EncapsulationKey::try_from(&public[..]).ok()?;
        let (sealed_key, shared) = to.encapsulate();
        let shared = Secret::new(shared.into());
        let key = wrap_key(&*shared, account, who, public, &sealed_key);
        let sealed = seal::seal(&key, b"holder", &next.to_bytes(), 1);
        Some(Given {
            wrapped: [&sealed_key[..], &sealed].concat(),
            tag: tag(next, account, who, public),
        })
    }
}

fn name(who: Option<u64>) -> Vec<u8> {
    who.map_or_else(Vec::new, |device| device.to_be_bytes().to_vec())
}

fn tag(master: &Master, account: &Account, who: Option<u64>, public: &[u8]) -> [u8; 32] {
    let about = hash("fuminel holder", &[account, &name(who), public]);
    *derive(&*master.now, &[], &[b"fuminel holder tag", &about])
}

fn wrap_key(
    shared: &[u8],
    account: &Account,
    who: Option<u64>,
    public: &[u8],
    sealed_key: &[u8],
) -> Secret {
    let parts = [account, &name(who)[..], public, sealed_key];
    let about = hash("fuminel holder wrap", &parts);
    derive(shared, &[], &[b"fuminel holder wrap", &about])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Recovery;

    #[test]
    fn only_the_holder_opens_the_new_master() {
        let (master, account) = (Master::new(), [1; 16]);
        let next = master.next();
        let (one, two) = (Signer::new(), Signer::new());
        let holder = Receiver::device(1, &one).holder(&account, &master);
        let given = master.give(&next, &account, Some(1), &holder).unwrap();
        let opened = Receiver::device(1, &one).open(&account, &given.wrapped);
        assert!(opened.is_some_and(|opened| opened.follows(&next)));
        for (other, account) in [
            (Receiver::device(1, &two), account),
            (Receiver::device(2, &one), account),
            (Receiver::device(1, &one), [2; 16]),
        ] {
            assert!(other.open(&account, &given.wrapped).is_none());
        }
        // 次に新しくするときも、同じ公開の鍵に渡せる。
        let holder = Holder {
            tag: given.tag,
            ..holder
        };
        assert!(master.give(&next, &account, Some(1), &holder).is_none());
        assert!(
            next.give(&next.next(), &account, Some(1), &holder)
                .is_some()
        );
    }

    #[test]
    fn a_key_the_server_made_up_gets_nothing() {
        let (master, account) = (Master::new(), [1; 16]);
        let give = |who, holder: &Holder| master.give(&master.next(), &account, who, holder);
        let receiver = Receiver::device(1, &Signer::new());
        let made_up = receiver.holder(&account, &Master::new());
        assert!(give(Some(1), &made_up).is_none());
        // ほかの端末や復元コードの鍵として、入れ替えたもの。
        let moved = receiver.holder(&account, &master);
        assert!(give(Some(2), &moved).is_none() && give(None, &moved).is_none());
    }

    #[test]
    fn the_same_words_open_the_new_master() {
        let (words, master, account) = (Recovery::new(), Master::new(), [1; 16]);
        let kept = words.wrap(&account, &master);
        let give = |master: &Master| {
            let holder = words.receiver().holder(&account, master);
            let next = master.next();
            let given = master.give(&next, &account, None, &holder).unwrap();
            (next, given.wrapped)
        };
        let (next, given) = give(&master);
        let opened = words.unwrap(&account, &kept, Some(&given)).unwrap();
        assert!(opened.follows(&next));
        assert!(
            Recovery::new()
                .unwrap(&account, &kept, Some(&given))
                .is_none()
        );
        // サーバーが作った主鍵を、復元コードの公開の鍵に宛てたもの。
        let (_, made_up) = give(&Master::new());
        assert!(words.unwrap(&account, &kept, Some(&made_up)).is_none());
    }
}
