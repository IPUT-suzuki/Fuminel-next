//! この端末の鍵。

use fuminel_crypto::{Account, Master, Signer};
use fuminel_protocol::{Doc, NewDevice, SIGN_HELLO, SIGN_RECOVER, ToServer, VERSION, signed};
use serde::{Deserialize, Serialize};

/// 本棚の文書。
pub const LIBRARY: Doc = 0;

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
    recovery: &fuminel_crypto::Recovery,
    nonce: &[u8; 32],
    account: &Account,
    device: NewDevice,
) -> ToServer {
    let message = signed(nonce, account, device.id, &device.public);
    let signature = recovery.signer().sign(SIGN_RECOVER, &message);
    ToServer::Recover { device, signature }
}
