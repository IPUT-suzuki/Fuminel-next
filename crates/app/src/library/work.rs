//! 本棚に出す作品と、その絞り込みと並べ方。

use egpui::PaperFolderTone;
use fuminel_core::Id;
use fuminel_plugin::WorkId;
use gpui::{Entity, SharedString, Subscription};
use jiff::{Timestamp, ToSpan, Zoned, tz::TimeZone};

use crate::{contents::Contents, outline::Outline};

/// 手前の紙に渡す字数。見えるのは初めの数行だけ。
const OPENING: usize = 120;

/// 題名を付けていない作品の呼び名。
pub(super) const UNTITLED: &str = "無題の作品";

pub(super) struct Work {
    pub id: WorkId,
    pub title: SharedString,
    pub done: bool,
    pub trashed: bool,
    /// 最後に開いた時刻と、最後に変えた時刻（1970年からのミリ秒）。
    pub opened: u64,
    pub edited: u64,
    pub summary: Summary,
    /// 開いたことのある作品だけ持つ。
    pub outline: Option<Entity<Outline>>,
    pub _events: Vec<Subscription>,
}

/// 作品の中身から取り出して、本棚に出すもの。作品と一緒に残し、中身を読まずに本棚を出せるようにする。
#[derive(Clone, Default, PartialEq)]
pub(super) struct Summary {
    pub count: usize,
    /// 書き出し。
    pub opening: SharedString,
    /// 最後に開いた話の名前と、その終わりの一文。
    pub last: (SharedString, SharedString),
}

impl Summary {
    pub fn new(contents: &Contents, here: Option<Id>) -> Self {
        let count = contents
            .episodes()
            .flat_map(|(_, _, text)| text.chars())
            .filter(|c| !c.is_whitespace())
            .count();
        let opening = contents
            .episodes()
            .find(|(_, _, text)| !text.trim().is_empty())
            .map(|(_, _, text)| text.trim_end().chars().take(OPENING).collect::<String>())
            .unwrap_or_default();
        let last = contents
            .episodes()
            .find(|(id, ..)| Some(*id) == here)
            .or_else(|| contents.episodes().next())
            .map(|(_, name, text)| (name, last_sentence(text).to_owned().into()))
            .unwrap_or_default();
        Self {
            count,
            opening: opening.into(),
            last,
        }
    }

    /// 題名にも本文にも出てこない文字で区切って残す。
    pub fn write(&self) -> Vec<u8> {
        let (name, sentence) = &self.last;
        [&self.count.to_string(), &*self.opening, name, sentence]
            .join("\0")
            .into_bytes()
    }

    pub fn read(bytes: &[u8]) -> Option<Self> {
        let parts: Vec<&str> = str::from_utf8(bytes).ok()?.split('\0').collect();
        let [count, opening, name, sentence] = parts[..] else {
            return None;
        };
        let text = |text: &str| SharedString::from(text.to_owned());
        Some(Self {
            count: count.parse().ok()?,
            opening: text(opening),
            last: (text(name), text(sentence)),
        })
    }
}

/// 終わりの一文。後ろに続く閉じかっこも含める。
fn last_sentence(text: &str) -> &str {
    let line = text.trim_end().lines().last().unwrap_or_default().trim();
    let (mut start, mut ended) = (0, false);
    for (at, c) in line.char_indices() {
        if "。！？!?".contains(c) {
            ended = true;
        } else if ended && !"」』）)】〕］]".contains(c) {
            (start, ended) = (at, false);
        }
    }
    &line[start..]
}

impl Work {
    pub fn name(&self) -> SharedString {
        if self.title.is_empty() {
            UNTITLED.into()
        } else {
            self.title.clone()
        }
    }

    pub fn edited(&self) -> Zoned {
        let at = Timestamp::from_millisecond(self.edited as i64).unwrap_or_default();
        at.to_zoned(TimeZone::system())
    }

    pub fn tone(&self) -> PaperFolderTone {
        PaperFolderTone::ALL[(self.id % PaperFolderTone::ALL.len() as u64) as usize]
    }
}

/// 出す作品の絞り込み。
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Filter {
    All,
    Writing,
    Done,
}

impl Filter {
    pub fn takes(self, work: &Work) -> bool {
        match self {
            Filter::All => true,
            Filter::Writing => !work.done,
            Filter::Done => work.done,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Sort {
    Edited,
    Title,
    Count,
}

impl Sort {
    pub const ALL: [Self; 3] = [Self::Edited, Self::Title, Self::Count];

    pub fn label(self) -> &'static str {
        match self {
            Sort::Edited => "更新日時",
            Sort::Title => "題名",
            Sort::Count => "文字数",
        }
    }
}

/// 「今日 9:05」「昨日 23:40」「12/18」「2025/12/31」。
pub(super) fn date_label(at: &Zoned, now: &Zoned) -> SharedString {
    let time = format!("{}:{:02}", at.hour(), at.minute());
    let (day, today) = (at.date(), now.date());
    let label = if day == today {
        format!("今日 {time}")
    } else if today
        .checked_sub(1.day())
        .is_ok_and(|yesterday| day == yesterday)
    {
        format!("昨日 {time}")
    } else if day.year() == today.year() {
        format!("{}/{}", day.month(), day.day())
    } else {
        format!("{}/{}/{}", day.year(), day.month(), day.day())
    };
    label.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_sentence_keeps_its_closing_bracket() {
        assert_eq!(last_sentence("海だ。「早いね。」\n\n"), "「早いね。」");
        assert_eq!(last_sentence("海だ。坂の下に光って"), "坂の下に光って");
        assert_eq!(last_sentence(""), "");
    }
}
