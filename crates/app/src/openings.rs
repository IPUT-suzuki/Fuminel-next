//! 作品が1つも無い本棚に出す、名作の書き出し。フォルダの紙に、1字ずつ書かれていく。

use std::time::Duration;

use egpui::{ActiveTheme, PaperFolder, PaperFolderTone};
use gpui::{Context, FontWeight, Task, Window, div, prelude::*, px};

/// 題名、作者、書き出し。どれも著作権の切れた作品。
const WORKS: [(&str, &str, &str); 7] = [
    (
        "吾輩は猫である",
        "夏目漱石",
        "吾輩は猫である。\n名前はまだ無い。",
    ),
    (
        "走れメロス",
        "太宰治",
        "メロスは激怒した。必ず、かの邪智暴虐の王を除かなければならぬと決意した。",
    ),
    ("夜明け前", "島崎藤村", "木曾路はすべて山の中である。"),
    (
        "羅生門",
        "芥川龍之介",
        "ある日の暮方の事である。一人の下人が、羅生門の下で雨やみを待っていた。",
    ),
    (
        "枕草子",
        "清少納言",
        "春はあけぼの。やうやう白くなりゆく山ぎは、すこしあかりて、",
    ),
    (
        "檸檬",
        "梶井基次郎",
        "えたいの知れない不吉な塊が私の心を始終圧えつけていた。",
    ),
    (
        "方丈記",
        "鴨長明",
        "ゆく河の流れは絶えずして、しかももとの水にあらず。",
    ),
];

const KEY: Duration = Duration::from_millis(110);
/// 句読点の後の間。
const PAUSE: Duration = Duration::from_millis(420);
const BLINK: Duration = Duration::from_millis(530);
/// 書き終えてから、フォルダを閉じるまでの点滅の数。
const BLINKS: usize = 8;
/// フォルダを閉じている間。次の作品に替える前と後に置く。
const CLOSED: Duration = Duration::from_millis(700);

pub(crate) struct Openings {
    at: usize,
    /// 書いた字数。
    written: usize,
    caret: bool,
    /// 出す場所の幅。描く前に本棚が入れる。
    pub width: f32,
    _writing: Task<()>,
}

impl Openings {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let writing = cx.spawn(async move |this, cx| {
            let mut wait = CLOSED;
            loop {
                cx.background_executor().timer(wait).await;
                match this.update(cx, |this, cx| {
                    cx.notify();
                    this.step()
                }) {
                    Ok(next) => wait = next,
                    Err(_) => return,
                }
            }
        });
        Self {
            at: 0,
            written: 0,
            caret: false,
            width: 0.,
            _writing: writing,
        }
    }

    /// フォルダを開いているか。
    fn open(&self) -> bool {
        (1..=WORKS[self.at].2.chars().count() + BLINKS).contains(&self.written)
    }

    /// 1つ進めて、次までの間を返す。書き終えた後の点滅も `written` で数える。
    fn step(&mut self) -> Duration {
        let text = WORKS[self.at].2;
        let count = text.chars().count();
        self.written += 1;
        if self.written <= count {
            self.caret = true;
            return match text.chars().nth(self.written - 1) {
                Some('。' | '、') => PAUSE,
                _ => KEY,
            };
        }
        if self.written <= count + BLINKS {
            self.caret = !self.caret;
            return BLINK;
        }
        self.caret = false;
        if self.written > count + BLINKS + 1 {
            self.at = (self.at + 1) % WORKS.len();
            self.written = 0;
        }
        CLOSED
    }

    fn folder(&self, at: usize, width: f32, text: String) -> PaperFolder {
        let (title, author, _) = WORKS[at];
        let k = width / f32::from(PaperFolder::WIDTH);
        PaperFolder::new(("opening", at), PaperFolderTone::ALL[at])
            .width(px(width))
            .text(text)
            .child(
                div()
                    .text_size(px(16. * k))
                    .line_height(px(23. * k))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .mt(px(2. * k))
                    .text_size(px(11.5 * k))
                    .opacity(0.75)
                    .child(author),
            )
    }
}

impl Render for Openings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut text: String = WORKS[self.at].2.chars().take(self.written).collect();
        if self.caret {
            text.push('|');
        }
        // 広がった紙が、狭い画面からはみ出さない大きさにする。
        let width = (self.width * 0.7).min(304.);
        let folder = self.folder(self.at, width, text).open(self.open());
        let beside = self.width >= 800.;
        let small = if self.width < 960. { 176. } else { 208. };
        let veil = cx.theme().bg.opacity(0.6);
        let side = |step: usize| {
            let at = (self.at + step) % WORKS.len();
            let folder = self.folder(at, small, WORKS[at].2.into());
            // 透かすと重なった所が見えるので、面と同じ色を上に掛けて薄くする。
            let veil = div().absolute().inset(px(-28.)).bg(veil).occlude();
            div().flex_none().relative().child(folder).child(veil)
        };
        div()
            .flex()
            .items_end()
            .justify_center()
            .relative()
            .gap(px(44.))
            .when(beside, |row| row.child(side(WORKS.len() - 1)))
            .child(
                div()
                    .flex_none()
                    .w(px(width))
                    .h(PaperFolder::height(px(width))),
            )
            .when(beside, |row| row.child(side(1)))
            // 広がった紙が左右のフォルダに隠れないように、最後に描く。
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_end()
                    .justify_center()
                    .child(folder),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_work_has_a_tone() {
        assert!(WORKS.len() <= PaperFolderTone::ALL.len());
    }
}
