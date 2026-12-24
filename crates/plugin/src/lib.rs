//! プラグインと画面の枠の間の約束。
//!
//! プラグインは公式だけで、アプリに同梱し、端末ごとにオン・オフする。
//! プラグインはこの crate だけに依存し、ほかのプラグインには依存しない。

mod items;

use std::{ops::Range, rc::Rc};

use egpui::IconName;
pub use items::{Item, ItemText, Items};

use gpui::{AnyElement, AnyView, App, Global, Pixels, SharedString, Window, actions};

/// プラグインを使うのに要る料金プラン。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Free,
    Plus,
}

/// 利用者の料金プラン。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    Free,
    Plus,
}

impl Plan {
    /// この料金プランで `tier` のプラグインを使えるか。
    fn covers(self, tier: Tier) -> bool {
        tier == Tier::Free || self == Plan::Plus
    }
}

/// プラグインに、いま許されていること。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Off,
    /// 契約が切れたあと。読むことと書き出すことだけできる。
    ReadOnly,
    Full,
}

/// プラグインに何を許すかを決める、ただ1つの場所。プラグインの側では料金を調べない。
///
/// 画面の出し分けのためのもので、同梱のコードは書き換えられる。確実に守る分はサーバーで確かめる。
pub fn access(enabled: bool, tier: Tier, plan: Plan) -> Access {
    match (enabled, plan.covers(tier)) {
        (false, _) => Access::Off,
        (true, false) => Access::ReadOnly,
        (true, true) => Access::Full,
    }
}

pub struct Manifest {
    /// 端末の設定やデータの保存に使う。公開したあとは変えない。
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub icon: IconName,
    /// 設定の一覧に出す小さな絵。72×48 の枠に入る。
    pub cover: fn() -> AnyElement,
    pub tier: Tier,
}

/// 作品の番号。
pub type WorkId = u64;

pub trait Plugin {
    fn manifest(&self) -> &'static Manifest;

    /// 作品の執筆画面に差し込むものを作る。作品を初めて開いたときと、オンになったとき、
    /// 許されることが変わったときに、作品ごとに呼ばれる。
    /// `access` が [`Access::Off`] のときは呼ばれない。
    ///
    /// オフになると、返したものは捨てられる。利用者が書いた中身は `items` に残し、オンに戻すとまた使える。
    /// `items` は作品ごとに分かれている。
    fn activate(
        &self,
        items: Rc<dyn Items>,
        access: Access,
        window: &mut Window,
        cx: &mut App,
    ) -> Contributions;
}

/// プラグインが画面に差し込むもの。
#[derive(Default)]
pub struct Contributions {
    /// 左の帯に並べるボタン。
    pub rail: Vec<RailItem>,
    /// 窓の全体に重ねる層。何も無い所を押すと、下の画面に届くようにする。
    pub overlay: Option<AnyView>,
    /// お知らせの一覧の終わりに出す、消したものの一覧。見出しも付ける。無ければ、何も出さない。
    pub removed: Option<AnyView>,
}

/// 重ねる層の下にあるものの場所。窓の左上から測る。
///
/// 変わったときだけ書き換える。描くときに読む層は、`observe_global` で知らせを受けて描き直す。
#[derive(Clone, Default, PartialEq)]
pub struct Frame {
    /// 左の帯の幅。設定などを開くボタンが並ぶので、隠したままにしない。
    pub rail_width: Pixels,
    /// 窓の左端と右端の、ボタンが無い高さ。
    pub left_edge: Range<Pixels>,
    pub right_edge: Range<Pixels>,
}

impl Global for Frame {}

actions!(
    fuminel,
    [
        /// 狭い窓で執筆面を隠している面を閉じて、重ねる層を見せる。
        ShowDesk
    ]
);

/// 左の帯のボタン。押すと、帯の右隣に面を開く。もう一度押すと閉じる。
#[derive(Clone)]
pub struct RailItem {
    /// プラグインの中で重ならない名前。
    pub id: &'static str,
    /// 吹き出しに使う。
    pub label: SharedString,
    pub icon: IconName,
    pub panel: AnyView,
}

/// 検索で、大文字と小文字、英数字と記号の全角と半角を区別しない。
pub fn fold(text: &str) -> String {
    text.trim()
        .chars()
        .map(|c| match c {
            '\u{3000}' => ' ',
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
            _ => c,
        })
        .flat_map(char::to_lowercase)
        .collect()
}
