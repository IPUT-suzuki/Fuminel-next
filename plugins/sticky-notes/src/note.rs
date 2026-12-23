//! 付箋1枚の中身と、残す形。

use egpui::{StickyNoteSide as Side, StickyNoteTone};
use fuminel_plugin::Item;
use gpui::{Pixels, Point, SharedString, point, px};

use crate::place::Stowed;

/// 付箋1枚の中身。
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub id: u64,
    /// 足した順の番号。
    pub number: usize,
    pub tone: StickyNoteTone,
    pub text: SharedString,
    /// 窓の左上からの位置。
    /// しまっている間も、出したときに戻る場所として残す。
    pub position: Point<Pixels>,
    pub stowed: Option<Stowed>,
    /// ゴミ箱に入っている。
    pub trashed: bool,
}

const TONES: [(StickyNoteTone, &str); 5] = [
    (StickyNoteTone::Yellow, "yellow"),
    (StickyNoteTone::Pink, "pink"),
    (StickyNoteTone::Blue, "blue"),
    (StickyNoteTone::Green, "green"),
    (StickyNoteTone::Purple, "purple"),
];

impl Note {
    /// 残してあるものから作る。読めない所は、はじめの値にする。
    pub fn read(item: Item) -> Self {
        let mut note = Self {
            id: item.id,
            number: 0,
            tone: StickyNoteTone::Yellow,
            text: item.text.into(),
            position: Point::default(),
            stowed: None,
            trashed: item.trashed,
        };
        for (name, value) in item.data.split(' ').filter_map(|pair| pair.split_once('=')) {
            let parts: Vec<&str> = value.split(',').collect();
            let number = |at: usize| {
                let number = parts.get(at).and_then(|part| part.parse::<f32>().ok());
                number.filter(|number| number.is_finite()).unwrap_or(0.)
            };
            match name {
                "tone" => {
                    let tone = TONES.into_iter().find(|(_, name)| *name == value);
                    note.tone = tone.map_or(note.tone, |(tone, _)| tone);
                }
                "number" => note.number = value.parse().unwrap_or_default(),
                "at" => note.position = point(px(number(0)), px(number(1))),
                "stowed" => {
                    note.stowed = Some(Stowed {
                        side: if parts[0] == "left" {
                            Side::Left
                        } else {
                            Side::Right
                        },
                        y: px(number(1)),
                        order: number(2) as usize,
                    });
                }
                _ => {}
            }
        }
        note
    }

    /// 文のほかの中身を、残す形にする。
    pub fn data(&self) -> String {
        let tone = TONES.into_iter().find(|(each, _)| *each == self.tone);
        let tone = tone.map_or("yellow", |(_, name)| name);
        let (x, y) = (f32::from(self.position.x), f32::from(self.position.y));
        let mut data = format!("number={} tone={tone} at={x},{y}", self.number);
        if let Some(Stowed { side, y, order }) = self.stowed {
            let side = match side {
                Side::Left => "left",
                Side::Right => "right",
            };
            data += &format!(" stowed={side},{},{order}", f32::from(y));
        }
        data
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_kept_comes_back() {
        for (tone, _) in TONES {
            for stowed in [None, Some((Side::Left, 3)), Some((Side::Right, 0))] {
                let stowed = stowed.map(|(side, order)| Stowed {
                    side,
                    y: px(80.5),
                    order,
                });
                let note = Note {
                    id: 1,
                    number: 7,
                    tone,
                    text: "海".into(),
                    position: point(px(12.25), px(-3.)),
                    stowed,
                    trashed: true,
                };
                let again = Note::read(Item {
                    id: note.id,
                    text: note.text.to_string(),
                    data: note.data(),
                    trashed: note.trashed,
                });
                assert_eq!(again, note);
            }
        }
    }
}
