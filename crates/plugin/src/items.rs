//! プラグインが作品ごとに残すもの。

use std::{ops::Range, rc::Rc};

use gpui::{App, Subscription};

/// 残すもの1つ。付箋なら1枚。
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: u64,
    pub text: String,
    /// 位置や色など、文のほかの中身。形はプラグインが決める。前の版で残したものも読めるようにする。
    pub data: String,
}

/// 作品ごとに、プラグインのものを残す場所。端末に残り、つながっていれば、ほかの端末にも届く。
///
/// 書けるのは、自分のものだけ。[`crate::Access::Full`] でなければ、何も書かない。
pub trait Items {
    /// 残してあるもの。ゴミ箱の中のものは入らない。[`Items::add`] か [`Items::raise`] したのが新しいものほど、後ろに並ぶ。
    fn list(&self, cx: &App) -> Vec<Item>;
    /// 終わりに足し、その番号を返す。書けなければ `None`。
    fn add(&self, data: &str, cx: &mut App) -> Option<u64>;
    fn set_data(&self, id: u64, data: &str, cx: &mut App);
    /// ゴミ箱に移すように頼む。画面の枠が、利用者に確かめてから移すことがある。中を見るのも、元に戻すのも、画面の
    /// 枠のゴミ箱で行う。
    fn trash(&self, id: u64, cx: &mut App);
    /// 並びの終わりに移す。
    fn raise(&self, id: u64, cx: &mut App);
    /// 文を書く欄につなぐ。
    fn text(&self, id: u64, cx: &App) -> Box<dyn ItemText>;
    /// 変わるたびに呼ぶ。自分で変えたときも呼ばれる。
    fn watch(&self, changed: Rc<dyn Fn(&mut App)>, cx: &mut App) -> Subscription;
}

/// 文を書く欄と、残してある文のつなぎ目。欄ごとに1つ持つ。
pub trait ItemText {
    /// 欄で文が `text` になった。変換の途中では呼ばない。
    fn write(&mut self, text: &str, cx: &mut App);
    /// 欄で、日本語入力の変換が始まったか、終わったか。途中の間は、つなぎ直しても、書いた分を移すのを待つ。
    fn compose(&mut self, composing: bool, cx: &mut App);
    /// ほかの端末などで変わった所。欄の文に、前から順に当てる。変換の途中では呼ばない。
    fn follow(&mut self, cx: &App) -> Vec<(Range<usize>, String)>;
}
