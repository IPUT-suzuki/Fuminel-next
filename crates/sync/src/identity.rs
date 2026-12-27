//! この端末の鍵。

use fuminel_crypto::{Account, Given, Holder, Master, Receiver, Recovery, Signer};
use fuminel_protocol::{Doc, NewDevice, SIGN_HELLO, SIGN_RECOVER, ToServer, VERSION, signed};
use serde::{Deserialize, Serialize};

pub use fuminel_protocol::LIBRARY;

/// 端末に残すときの名前から、文書の番号を求める。
pub fn doc_of(name: &str) -> Option<Doc> {
    match name.strip_prefix("work-") {
        Some(id) => Doc::from_str_radix(id, 16).ok(),
        None => (name == "library").then_some(LIBRARY),
    }
}

/// 承認された端末の鍵。端末の鍵の置き場で守る。
pub struct Identity {
    pub account: Account,
    /// 端末の番号。文書の中で、だれが書いたかを見分けるのにも使う。
    pub device: u64,
    pub signer: Signer,
    pub master: Master,
}

#[derive(Serialize, Deserialize)]
struct Kept {
    account: Account,
    device: u64,
    signer: Vec<u8>,
    master: Vec<u8>,
}

impl Identity {
    pub fn to_bytes(&self) -> Vec<u8> {
        fuminel_protocol::encode(&Kept {
            account: self.account,
            device: self.device,
            signer: self.signer.seed().to_vec(),
            master: self.master.to_bytes().to_vec(),
        })
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let kept: Kept = fuminel_protocol::decode(bytes)?;
        let seed: [u8; 64] = kept.signer.try_into().ok()?;
        Some(Self {
            account: kept.account,
            device: kept.device,
            signer: Signer::from_seed(&seed.into()),
            master: Master::from_bytes(&kept.master)?,
        })
    }

    /// つなぐときの証明。
    pub fn hello(&self, nonce: &[u8; 32], token: String) -> ToServer {
        let message = signed(nonce, &self.account, self.device, &self.signer.public());
        ToServer::Hello {
            version: VERSION,
            token,
            device: Some((self.device, self.signer.sign(SIGN_HELLO, &message))),
        }
    }

    fn receiver(&self) -> Receiver {
        Receiver::device(self.device, &self.signer)
    }

    /// この端末が、新しい主鍵を受け取る鍵を届ける。
    pub fn register(&self) -> ToServer {
        ToServer::Register(self.receiver().holder(&self.account, &self.master))
    }

    /// この端末に渡された、新しい主鍵に替える。いまの主鍵の続きでなければ `false`。
    pub fn rekey(&mut self, wrapped: &[u8]) -> bool {
        let master = self.receiver().open(&self.account, wrapped);
        let master = master.filter(|master| master.follows(&self.master));
        master.map(|master| self.master = master).is_some()
    }

    /// 主鍵を新しくして残りに渡し、端末 `remove` を外す。復元コードに渡せなければ、24語で戻せなくなるので `None`。
    pub fn rotate(
        &self,
        remove: u64,
        generation: u64,
        devices: Vec<(u64, Option<Holder>)>,
        recovery: &Holder,
    ) -> Option<ToServer> {
        if generation != self.master.generation() {
            return None;
        }
        let next = self.master.next();
        let recovery = self.master.give(&next, &self.account, None, recovery)?;
        let left = devices.into_iter().filter(|(device, _)| *device != remove);
        Some(ToServer::Rotate {
            remove,
            generation,
            devices: self.give(&next, left),
            recovery,
        })
    }

    /// 復元コードを替える。前の24語で開けるものからは、このあとのものを読めないように、主鍵も新しくして、すべての
    /// 端末に渡す。
    pub fn set_recovery(
        &self,
        recovery: &Recovery,
        generation: u64,
        devices: Vec<(u64, Option<Holder>)>,
    ) -> Option<ToServer> {
        if generation != self.master.generation() {
            return None;
        }
        let next = self.master.next();
        Some(ToServer::SetRecovery {
            public: recovery.signer().public(),
            wrapped: recovery.wrap(&self.account, &next),
            holder: recovery.receiver().holder(&self.account, &next),
            generation,
            devices: self.give(&next, devices.into_iter()),
        })
    }

    /// 新しい主鍵 `next` を、端末ごとに包む。
    fn give(
        &self,
        next: &Master,
        devices: impl Iterator<Item = (u64, Option<Holder>)>,
    ) -> Vec<(u64, Option<Given>)> {
        let give = |(device, holder): (u64, Option<Holder>)| {
            let given = holder
                .and_then(|holder| self.master.give(next, &self.account, Some(device), &holder));
            (device, given)
        };
        devices.map(give).collect()
    }

    /// この端末を初めての端末として、アカウントを作る。
    pub fn create(&self, label: String, recovery: &Recovery) -> ToServer {
        ToServer::Create {
            device: new_device(self.device, &self.signer, label),
            recovery: recovery.signer().public(),
            wrapped: recovery.wrap(&self.account, &self.master),
            holder: recovery.receiver().holder(&self.account, &self.master),
        }
    }
}

/// 加わる端末として送るもの。
pub fn new_device(device: u64, signer: &Signer, label: String) -> NewDevice {
    NewDevice {
        id: device,
        public: signer.public(),
        label,
    }
}

/// 復元コードで入る。
pub fn recover(
    recovery: &Recovery,
    nonce: &[u8; 32],
    account: &Account,
    device: NewDevice,
) -> ToServer {
    let message = signed(nonce, account, device.id, &device.public);
    let signature = recovery.signer().sign(SIGN_RECOVER, &message);
    ToServer::Recover { device, signature }
}
