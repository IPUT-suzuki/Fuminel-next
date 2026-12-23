//! 端末ごとの入口（`apps/*`）に任せること。

use std::{pin::Pin, rc::Rc};

use gpui::{App, Global};

/// 読み込んでいるフォント。
pub type FontRequest = Pin<Box<dyn Future<Output = Result<Vec<u8>, String>>>>;

/// 残してある中身の、名前と中身。
pub type ReadRequest = Pin<Box<dyn Future<Output = Result<Vec<(String, Vec<u8>)>, String>>>>;
pub type WriteRequest = Pin<Box<dyn Future<Output = Result<(), String>>>>;

/// 端末ごとに違う、覚えておく場所とフォントの置き場所。
pub trait Host {
    /// 作品などの中身のうち、名前が `prefix` で始まるものを、すべて読む。
    fn read(&self, prefix: &str) -> ReadRequest;
    /// 作品などの中身を残す。`None` は消す。全部を残すか、1つも残さないかのどちらかにする。
    ///
    /// 画面を閉じる直前にも呼ぶので、返したものを待たなくても始める。先に呼んだものを先に残す。
    fn write(&self, parts: Vec<(String, Option<Vec<u8>>)>) -> WriteRequest;
    /// [`Host::save`] で残した設定。
    fn load(&self, key: &str) -> Option<String>;
    /// この端末に設定を残す。
    fn save(&self, key: &str, value: &str);
    /// 同梱の日本語フォントを読む。大きいので、画面を開くのと並べて読むか、使うときに読む。
    fn font(&self, file: &'static str) -> FontRequest;
}

/// どこからでも使えるように、起動するときに置く。
struct Shared(Rc<dyn Host>);

impl Global for Shared {}

pub(crate) fn set(host: Rc<dyn Host>, cx: &mut App) {
    cx.set_global(Shared(host));
}

pub(crate) fn get(cx: &App) -> Rc<dyn Host> {
    cx.global::<Shared>().0.clone()
}
