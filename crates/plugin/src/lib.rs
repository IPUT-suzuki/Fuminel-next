//! プラグインと画面の枠の間の約束。
//!
//! プラグインは公式だけで、アプリに同梱し、端末ごとにオン・オフする。
//! プラグインはこの crate だけに依存し、ほかのプラグインには依存しない。

use std::rc::Rc;

use egpui::IconName;
use gpui::{AnyView, App, SharedString, Window};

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
    pub fn covers(self, tier: Tier) -> bool {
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
    pub tier: Tier,
}

pub trait Plugin {
    fn manifest(&self) -> &'static Manifest;

    /// 画面に差し込むものを作る。オンになったときと、許されることが変わったときに呼ばれる。
    /// `access` が [`Access::Off`] のときは呼ばれない。
    ///
    /// オフになると、返したものは捨てられる。利用者が書いた中身はプラグインの側に残す。
    fn activate(&self, access: Access, window: &mut Window, cx: &mut App) -> Contributions;
}

/// プラグインが画面に差し込むもの。
#[derive(Default)]
pub struct Contributions {
    /// 左の帯に並べるボタン。
    pub rail: Vec<RailItem>,
    /// 作品の画面の上に重ねる層。何も無い所を押すと、下の画面に届くようにする。
    pub overlay: Option<AnyView>,
}

/// ボタンを押したときの処理。
pub type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// 左の帯のボタン。
#[derive(Clone)]
pub struct RailItem {
    /// プラグインの中で重ならない名前。
    pub id: &'static str,
    /// 押すと何が起こるか。
    pub label: SharedString,
    pub icon: IconName,
    pub on_click: Handler,
}
