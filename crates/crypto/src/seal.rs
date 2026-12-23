//! 封をする：縮めて、長さを隠して、AES-256-GCM で暗号にする。

use aes_gcm::{
    Aes256Gcm,
    aead::{Aead, KeyInit, Payload},
};

use crate::{derive, random};

/// 封の形の番号。形を変えたら増やす。
const VERSION: u8 = 1;
const SALT: usize = 24;
/// 縮めた中身の長さを書く所。
const LENGTH: usize = 4;
/// 開けた中身の大きさの上限。壊れた中身で、メモリを使い切らない。
const LIMIT: usize = 256 << 20;

/// 中身を縮めてから封をする。長さは `unit` の倍数にそろえて、書いた量を隠す。
///
/// `about` は暗号にしないが、開けるときに同じものを渡さないと開かない。
/// 封のたびに新しい乱数から鍵を作るので、同じ鍵と番号の組は2度使わない。
pub fn seal(key: &[u8; 32], about: &[u8], bytes: &[u8], unit: usize) -> Vec<u8> {
    let packed = miniz_oxide::deflate::compress_to_vec(bytes, 6);
    let length = (LENGTH + packed.len()).next_multiple_of(unit);
    let mut padded = Vec::with_capacity(length);
    padded.extend((packed.len() as u32).to_be_bytes());
    padded.extend(packed);
    padded.resize(length, 0);

    let salt: [u8; SALT] = random();
    let (cipher, nonce) = cipher(key, &salt);
    let payload = Payload {
        msg: &padded,
        aad: about,
    };
    let sealed = cipher
        .encrypt(&nonce.into(), payload)
        .expect("AES-GCM の上限より短いので失敗しない");
    [&[VERSION][..], &salt, &sealed].concat()
}

/// 封を開ける。鍵か `about` が違うか、1バイトでも変えられていれば `None`。
pub fn open(key: &[u8; 32], about: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    let (salt, sealed) = sealed.strip_prefix(&[VERSION])?.split_at_checked(SALT)?;
    let (cipher, nonce) = cipher(key, salt);
    let payload = Payload {
        msg: sealed,
        aad: about,
    };
    let padded = cipher.decrypt(&nonce.into(), payload).ok()?;
    let (length, packed) = padded.split_at_checked(LENGTH)?;
    let length = u32::from_be_bytes(length.try_into().ok()?) as usize;
    miniz_oxide::inflate::decompress_to_vec_with_limit(packed.get(..length)?, LIMIT).ok()
}

fn cipher(key: &[u8; 32], salt: &[u8]) -> (Aes256Gcm, [u8; 12]) {
    let made = derive::<44>(key, salt, &[b"fuminel seal"]);
    let (key, nonce) = made.split_at(32);
    let cipher = Aes256Gcm::new_from_slice(key).expect("32バイトなので失敗しない");
    (cipher, nonce.try_into().expect("12バイトある"))
}
