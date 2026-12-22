//! 端末ごとの入口（`apps/*`）に任せること。

use std::{pin::Pin, rc::Rc};

use gpui::{App, Global};

/// 読み込んでいるフォント。
pub type FontRequest = Pin<Box<dyn Future<Output = Result<Vec<u8>, String>>>>;

/// 端末ごとに違う、覚えておく場所とフォントの置き場所。
pub trait Host {
    /// [`Host::save`] で残した値。
    fn load(&self, key: &str) -> Option<String>;
    /// この端末に値を残す。
    fn save(&self, key: &str, value: &str);
    /// `crates/app/assets/fonts/` のフォントを読む。大きいので、使うときにだけ呼ぶ。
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
