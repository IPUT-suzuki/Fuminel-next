//! 下のバーに出す、保存と同期の状態。

use egpui::{ActiveTheme, Badge, StatusDot};
use gpui::{App, Global, Hsla, IntoElement, rgb};

/// 端末がネットワークにつながっているか。端末ごとの入口が [`crate::set_online`] で知らせる。
pub(crate) struct Online(pub bool);

impl Global for Online {}

/// 後ろのものほど、先に知らせる。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Status {
    Saved,
    Offline,
    Syncing,
    Saving,
    /// ログインが切れたなど、直してもらうまで同期できない。
    Halted,
    /// この端末に残せない。
    Failed,
}

const GREEN: u32 = 0x34a853;
const GRAY: u32 = 0x9aa0a6;
const ORANGE: u32 = 0xf97316;
const RED: u32 = 0xef4444;

impl Status {
    fn label(self) -> &'static str {
        match self {
            Status::Saving => "保存中",
            Status::Syncing => "同期中",
            Status::Saved => "保存済み",
            Status::Offline => "オフライン",
            Status::Halted => "同期できません",
            Status::Failed => "保存できません",
        }
    }

    /// 丸の色。2つあれば、その間を行き来させる。
    fn colors(self) -> (Hsla, Option<Hsla>) {
        let color = |hex: u32| -> Hsla { rgb(hex).into() };
        match self {
            Status::Saving => (color(GREEN), Some(color(GRAY))),
            Status::Syncing => (color(ORANGE), Some(color(ORANGE).opacity(0.25))),
            Status::Saved => (color(GREEN), None),
            Status::Offline => (color(GRAY), None),
            Status::Halted | Status::Failed => (color(RED), None),
        }
    }

    pub fn badge(self, cx: &App) -> impl IntoElement + use<> {
        let (color, other) = self.colors();
        let dot = StatusDot::new(self.label(), color);
        let dot = match other {
            None => dot,
            Some(other) => dot.beat(other),
        };
        let text = cx.theme().text_secondary;
        Badge::new("status")
            .dot_element(dot)
            .text(self.label())
            // 細いバーに置くので、地は付けない。
            .colors(move |colors| {
                colors.background = None;
                colors.text = text;
            })
    }
}
