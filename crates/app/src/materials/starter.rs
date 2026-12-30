//! 資料やテンプレートを作るときに一度だけ並べる。作ったあとは、どの行も普通の資料と同じ。

use egpui::{Block, BlockKind, IconName};

use crate::page;

pub(super) struct Starter {
    pub name: &'static str,
    pub icon: IconName,
    fields: &'static [(&'static str, &'static str, u8)],
    sections: &'static [(&'static str, &'static str)],
}

pub(super) const STARTERS: &[Starter] = &[
    Starter {
        name: "登場人物",
        icon: IconName::UserRound,
        fields: &[
            ("名前", "人物の名前", 1),
            ("呼び名", "あだ名や別名", 1),
            ("役割", "物語での役割", 1),
            ("年齢", "年齢や年代", 1),
            ("所属", "家族や組織", 2),
        ],
        sections: &[
            ("性格", "どんなときに、その人らしさが出る？"),
            ("背景", "今のその人を形づくった出来事"),
            ("人間関係", "誰と、どんな関わりがある？"),
        ],
    },
    Starter {
        name: "場所",
        icon: IconName::House,
        fields: &[
            ("名前", "場所の名前", 1),
            ("位置", "どこにある？", 1),
            ("時代", "時代や季節", 1),
            ("住人", "ここで暮らす人々", 1),
            ("目印", "特徴的な建物や風景", 2),
        ],
        sections: &[
            ("雰囲気", "見えるもの、音やにおい"),
            ("歴史", "この場所の成り立ち"),
            ("出来事", "ここで何が起きる？"),
        ],
    },
];

impl Starter {
    pub fn text(&self) -> String {
        let mut blocks = vec![Block {
            span: 1,
            ..Block::new(BlockKind::Image { key: String::new() }, "")
        }];
        for &(name, hint, span) in self.fields {
            blocks.push(Block {
                span,
                hint: hint.into(),
                ..Block::new(BlockKind::Property { name: name.into() }, "")
            });
        }
        for &(title, hint) in self.sections {
            blocks.push(Block::new(BlockKind::Heading(2), title));
            blocks.push(Block {
                hint: hint.into(),
                ..Block::default()
            });
        }
        page::write(&blocks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starters_keep_their_layout_and_hints_out_of_values() {
        for starter in STARTERS {
            let text = starter.text();
            let blocks = page::read(&text);
            assert_eq!(page::write(&blocks), text);
            assert!(matches!(&blocks[0].kind, BlockKind::Image { key } if key.is_empty()));
            assert_eq!(blocks[0].span, 1);
            let items = page::items(&text);
            assert_eq!(items.len(), starter.fields.len());
            for (index, (name, value)) in items.iter().enumerate() {
                let field = &blocks[index + 1];
                assert_eq!(field.span, starter.fields[index].2);
                assert_eq!(name.as_ref(), starter.fields[index].0);
                assert!(value.is_empty());
                assert_eq!(field.hint, starter.fields[index].1);
            }
            assert!(blocks[items.len() + 1..].iter().all(|b| b.span == 0));
        }
    }
}
