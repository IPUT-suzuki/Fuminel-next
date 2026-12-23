//! 端末の証明：Ed25519 と ML-DSA-65 の、両方の署名。

use ed25519_dalek::Signer as _;
use ml_dsa::{EncodedSignature, EncodedVerifyingKey, KeyInit, MlDsa65, Signature, VerifyingKey};
use zeroize::Zeroizing;

use crate::random;

const ED: usize = 32;
const ED_SIGNATURE: usize = 64;
/// 公開する鍵の長さ。
pub const PUBLIC_SIZE: usize = ED + 1952;
pub const SIGNATURE_SIZE: usize = ED_SIGNATURE + 3309;

/// 署名する鍵。端末ごとに作り、端末の外に出さない。
pub struct Signer {
    seed: Zeroizing<[u8; 64]>,
    ed: ed25519_dalek::SigningKey,
    ml: ml_dsa::SigningKey<MlDsa65>,
}

impl Signer {
    pub fn new() -> Self {
        Self::from_seed(&Zeroizing::new(random()))
    }

    /// 同じ `seed` からは、同じ鍵ができる。
    pub fn from_seed(seed: &Zeroizing<[u8; 64]>) -> Self {
        let (ed, ml) = seed.split_at(ED);
        Self {
            seed: seed.clone(),
            ed: ed25519_dalek::SigningKey::from_bytes(ed.try_into().expect("32バイトある")),
            ml: ml_dsa::SigningKey::from_seed(ml.try_into().expect("32バイトある")),
        }
    }

    /// この端末に残すための中身。必ず、端末の鍵の置き場で守る。
    pub fn seed(&self) -> &Zeroizing<[u8; 64]> {
        &self.seed
    }

    pub fn public(&self) -> Vec<u8> {
        let ml = self.ml.expanded_key().verifying_key().encode();
        [&self.ed.verifying_key().to_bytes()[..], &ml].concat()
    }

    /// `use_for` のために `message` に署名する。ほかの使い道の署名としては通らない。
    pub fn sign(&self, use_for: &str, message: &[u8]) -> Vec<u8> {
        let ed = self.ed.sign(&with_use(use_for, message)).to_bytes();
        let ml = self
            .ml
            .expanded_key()
            .sign_deterministic(message, use_for.as_bytes())
            .expect("使い道は255バイトより短い");
        [&ed[..], &ml.encode()].concat()
    }
}

impl Default for Signer {
    fn default() -> Self {
        Self::new()
    }
}

/// `public` の持ち主の署名か。2つの方式の両方が合わなければ、認めない。
pub fn verify(public: &[u8], use_for: &str, message: &[u8], signature: &[u8]) -> bool {
    check(public, use_for, message, signature).unwrap_or(false)
}

fn check(public: &[u8], use_for: &str, message: &[u8], signature: &[u8]) -> Option<bool> {
    let (ed, ml) = public.split_at_checked(ED)?;
    let (ed_signature, ml_signature) = signature.split_at_checked(ED_SIGNATURE)?;
    let ed = ed25519_dalek::VerifyingKey::from_bytes(ed.try_into().ok()?).ok()?;
    let ed_signature = ed25519_dalek::Signature::from_bytes(ed_signature.try_into().ok()?);
    let ml: &EncodedVerifyingKey<MlDsa65> = ml.try_into().ok()?;
    let ml_signature: &EncodedSignature<MlDsa65> = ml_signature.try_into().ok()?;
    let ml_signature = Signature::decode(ml_signature)?;
    let ed = ed.verify_strict(&with_use(use_for, message), &ed_signature);
    let ml = VerifyingKey::<MlDsa65>::new(ml);
    Some(ed.is_ok() && ml.verify_with_context(message, use_for.as_bytes(), &ml_signature))
}

fn with_use(use_for: &str, message: &[u8]) -> Vec<u8> {
    [&[use_for.len() as u8], use_for.as_bytes(), message].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_signatures_must_match() {
        let (signer, other) = (Signer::new(), Signer::new());
        let public = signer.public();
        assert_eq!(public.len(), PUBLIC_SIZE);
        let signature = signer.sign("hello", b"message");
        assert_eq!(signature.len(), SIGNATURE_SIZE);
        assert!(verify(&public, "hello", b"message", &signature));
        assert!(!verify(&public, "other", b"message", &signature));
        assert!(!verify(&public, "hello", b"massage", &signature));
        assert!(!verify(&other.public(), "hello", b"message", &signature));
        assert!(!verify(&public, "hello", b"message", &signature[1..]));
        assert!(!verify(&[], "hello", b"message", &[]));
        // 片方だけ本物でも通さない。
        let fake = other.sign("hello", b"message");
        let (ed, ml) = (ED_SIGNATURE, SIGNATURE_SIZE);
        let half = [&signature[..ed], &fake[ed..ml]].concat();
        assert!(!verify(&public, "hello", b"message", &half));
        let half = [&fake[..ed], &signature[ed..ml]].concat();
        assert!(!verify(&public, "hello", b"message", &half));
    }

    #[test]
    fn a_kept_key_makes_the_same_device() {
        let signer = Signer::new();
        let again = Signer::from_seed(signer.seed());
        assert_eq!(again.public(), signer.public());
    }
}
