//! 資料の先頭の項目と、続く本文を読むための写し。編集欄や保存する段落には戻さない。

use std::collections::HashSet;

use egpui::{Block, BlockKind, Line, LineStyle, PageColumn};

/// 項目と同じ並びの画像はプロフィール用。本文中の挿絵はその位置に残す。
pub(crate) struct Sheet<'a> {
    fields: &'a [Block],
    body: &'a [Block],
}

impl<'a> Sheet<'a> {
    pub fn new(blocks: &'a [Block]) -> Self {
        let count = blocks
            .iter()
            .take_while(|b| {
                b.column.is_none()
                    && (matches!(b.kind, BlockKind::Property { .. })
                        || (b.span > 0 && matches!(b.kind, BlockKind::Image { .. })))
            })
            .count();
        let (fields, body) = blocks.split_at(count);
        Self { fields, body }
    }

    // 自動の見出しと記入例は省く。見出しの下に書いた文や、自分で付けた見出しは残す。
    fn content(&self) -> Vec<Block> {
        let notes = super::notes_start(self.body);
        let mut out = Vec::new();
        for (i, block) in self.body.iter().enumerate() {
            if block.hint == super::NOTES_HINT
                && matches!(block.kind, BlockKind::Heading(_))
                && (block.line.text.is_empty() || block.line.text == "自由記入")
            {
                continue;
            }
            if notes == Some(i)
                && (out.is_empty()
                    || self
                        .body
                        .iter()
                        .skip(i + 2)
                        .all(|b| b.kind == BlockKind::Text && b.line.text.is_empty()))
            {
                continue;
            }
            if matches!(&block.kind, BlockKind::Image { key } if key.is_empty())
                || (block.kind == BlockKind::Text
                    && block.line.text.is_empty()
                    && !block.hint.is_empty())
            {
                continue;
            }
            if matches!(block.kind, BlockKind::Heading(_))
                && self.body.get(i + 1).is_some_and(|b| {
                    b.kind == BlockKind::Text && b.line.text.is_empty() && !b.hint.is_empty()
                })
                && self
                    .body
                    .get(i + 2)
                    .is_none_or(|b| matches!(b.kind, BlockKind::Heading(_) | BlockKind::Divider))
            {
                continue;
            }
            let mut row = if let BlockKind::Property { name } = &block.kind {
                if block.line.text.trim().is_empty() {
                    continue;
                }
                let mut field = property(name, &block.line);
                field.column = block.column;
                field
            } else {
                block.clone()
            };
            row.hint.clear();
            out.push(row);
        }
        out
    }

    pub fn preview(&self, title: &str) -> Vec<Block> {
        let mut left = Vec::new();
        let mut right = vec![Block::new(BlockKind::Heading(1), title)];
        for b in self.fields {
            match &b.kind {
                BlockKind::Image { key } if !key.is_empty() => left.push(b.clone()),
                BlockKind::Property { name } if !b.line.text.trim().is_empty() => {
                    if name.trim() == "名前" && b.line.text == title {
                        continue;
                    }
                    right.push(property(name, &b.line));
                }
                _ => {}
            }
        }
        if !left.is_empty() {
            for (side, rows) in [(false, &mut left), (true, &mut right)] {
                for row in rows {
                    row.span = 0;
                    row.column = Some(PageColumn {
                        group: 0,
                        right: side,
                        split: 30,
                    });
                }
            }
        }
        let mut out = left;
        out.extend(right);
        let body = self.content();
        if out.len() > 1 && !body.is_empty() {
            out.push(Block::new(BlockKind::Divider, ""));
        }
        out.extend(body);
        for row in &mut out {
            // 空の説明欄には編集用の「画像の説明」を出さない。
            if matches!(row.kind, BlockKind::Image { .. }) && row.line.text.is_empty() {
                row.hint = " ".into();
            }
        }
        out
    }

    /// YAML の文字列には JSON の引用符を使う。名前が重なっても項目を上書きしない。
    pub fn markdown(&self) -> String {
        let mut lines = Vec::new();
        let mut keys = HashSet::new();
        if !self.fields.is_empty() {
            lines.push("---".to_owned());
            let mut field = |name: &str, value: &str| {
                let name = if name.trim().is_empty() {
                    "項目"
                } else {
                    name
                };
                let mut key = name.to_string();
                let mut index = 1;
                while !keys.insert(key.clone()) {
                    index += 1;
                    key = format!("{name} {index}");
                }
                // 予約語、コロン、改行などを含む名前・値も一行に収める。
                let quote = |s: &str| serde_json::to_string(s).expect("文字列を引用する");
                lines.push(format!("{}: {}", quote(&key), quote(value)));
            };
            for b in self.fields {
                match &b.kind {
                    BlockKind::Image { key } => {
                        field("画像", key);
                        if !b.line.text.is_empty() {
                            field("画像の説明", &b.line.text);
                        }
                    }
                    BlockKind::Property { name } => field(name, &b.line.text),
                    _ => {}
                }
            }
            lines.push("---".into());
            lines.push(String::new());
        }
        for row in self.content() {
            match &row.kind {
                BlockKind::Image { key } => {
                    lines.push(format!("![[{key}]]"));
                    if !row.line.text.is_empty() {
                        lines.push(row.line.text);
                    }
                }
                BlockKind::Table { rows } => {
                    for (at, cells) in rows.iter().enumerate() {
                        let mut line = String::from("|");
                        for cell in cells {
                            super::write_line(&mut line, cell);
                            line.push('|');
                        }
                        lines.push(line);
                        if at == 0 {
                            lines.push(format!("|{}", "---|".repeat(cells.len())));
                        }
                    }
                }
                BlockKind::Todo(done) => lines.push(format!(
                    "- [{}] {}",
                    if *done { "x" } else { " " },
                    row.line.text
                )),
                _ => lines.push(super::write_block(&row)),
            }
        }
        lines.join("\n")
    }
}

fn property(name: &str, value: &Line) -> Block {
    let mut line = value.clone();
    if !name.is_empty() {
        let prefix = format!("{name}　");
        line.text.insert_str(0, &prefix);
        for (range, _) in &mut line.marks {
            range.start += prefix.len();
            range.end += prefix.len();
        }
        line.marks.insert(0, (0..name.len(), LineStyle::Bold));
    }
    Block::new(BlockKind::Text, line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page;

    #[test]
    fn the_portrait_is_beside_the_fields_and_an_illustration_stays_in_the_body() {
        let input = "@1|!() \n@1|名前:: ハル\n@2|役割:: 灯台守\n## 背景\n港町\n!(map) 地図";
        let mut rows = page::read(input);
        assert_eq!(Sheet::new(&rows).preview("ハル")[0].column, None);
        rows[0].kind = BlockKind::Image {
            key: "portrait".into(),
        };
        let sheet = Sheet::new(&rows);
        let view = sheet.preview("ハル");
        assert!(!view[0].column.unwrap().right);
        assert!(view[1].column.unwrap().right);
        assert_eq!(view[2].line.text, "役割　灯台守");
        assert_eq!(view.last(), rows.last());
        assert_eq!(
            sheet.markdown(),
            "---\n\"画像\": \"portrait\"\n\"名前\": \"ハル\"\n\"役割\": \"灯台守\"\n---\n\n## 背景\n港町\n![[map]]\n地図"
        );
    }

    #[test]
    fn a_renamed_notes_heading_and_a_property_in_the_body_keep_their_place() {
        let mut rows = page::read(&page::from_template("@1|年齢:: 17"));
        let heading = rows
            .iter_mut()
            .find(|b| b.hint == page::NOTES_HINT)
            .unwrap();
        heading.line = "出来事".into();
        rows.push(Block::new(
            BlockKind::Property {
                name: "日付".into(),
            },
            "九月",
        ));
        let sheet = Sheet::new(&rows);
        let md = sheet.markdown();
        assert!(md.contains("## 出来事"));
        assert!(md.ends_with("**日付**　九月"));
        assert_eq!(
            sheet.preview("ミナ").last().unwrap().line.text,
            "日付　九月"
        );
    }

    #[test]
    fn blank_fields_and_prompts_remain_editable_and_repeated_keys_are_distinct() {
        let input =
            page::from_template("@1|名前:: %%名前を入力\n@1|名前:: ミナ\n## 性格\n%%どんな人？");
        let rows = page::read(&input);
        let sheet = Sheet::new(&rows);
        assert_eq!(sheet.preview("ミナ").len(), 1);
        let md = sheet.markdown();
        assert!(md.contains("\"名前 2\": \"ミナ\""));
        assert!(!md.contains("どんな人"));
        assert_eq!(page::write(&rows), input);
    }
}
