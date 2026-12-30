//! 資料のページと、文書に残す文の間の行き来。
//!
//! 1行が1段落になる（表だけは、横の並びごとに1段落）。Markdown に近い形にし、行の種類は頭の記号で、
//! 飾りは文の中の記号で表す。同じ字を文として書いたときは `\` を前に付ける。
//!
//! ```text
//! # 見出し          - 箇条書き      1. 番号      [x] チェック   > 引用   ---
//! 年齢:: 17歳       |#名前|年齢|    |ハル|17|    !(番号) 画像の説明
//! @c7,1,40|年齢:: 17歳 （段組み7の右列。左列が40%）
//! @2|年齢:: 17歳    （幅が4分の2のパーツ）
//! **太字** ~~取り消し線~~ ==red|色== [[番号|リンク]] %%薄い案内
//! ```

pub(crate) mod preview;

use std::mem::discriminant;

use egpui::{Block, BlockKind, Line, LineColor, LineStyle, PageColumn};
use gpui::SharedString;

const COLORS: [(LineColor, &str); 6] = [
    (LineColor::Gray, "gray"),
    (LineColor::Red, "red"),
    (LineColor::Orange, "orange"),
    (LineColor::Green, "green"),
    (LineColor::Blue, "blue"),
    (LineColor::Purple, "purple"),
];

const BOLD: &str = "**";
const STRIKE: &str = "~~";
const COLOR: &str = "==";
const LINK: &str = "[[";
const LINK_END: &str = "]]";
const HINT: &str = "%%";
const NAME_END: &str = "::";
/// 2つ続くと記号になる字。
const DOUBLED: &str = "*~=[]%:";

/// ページを、文書に残す文にする。
pub(crate) fn write(blocks: &[Block]) -> String {
    let mut lines = Vec::new();
    for block in blocks {
        let prefix = block
            .column
            .map(|c| format!("@c{},{},{}|", c.group, u8::from(c.right), c.split));
        if let BlockKind::Table { rows } = &block.kind {
            for (at, row) in rows.iter().enumerate() {
                let mut line = prefix.clone().unwrap_or_default();
                line.push_str(if at == 0 { "|#" } else { "|" });
                for cell in row {
                    write_line(&mut line, cell);
                    line.push('|');
                }
                lines.push(line);
            }
        } else {
            let line = write_block(block);
            // 普通の文の | は必ずエスケープされる。幅だけを行頭に添え、各行を独立した段落に保つ。
            if let Some(prefix) = prefix {
                lines.push(prefix + &line);
            } else if (1..=4).contains(&block.span) && block.kind != BlockKind::Divider {
                lines.push(format!("@{}|{line}", block.span));
            } else {
                lines.push(line);
            }
        }
    }
    lines.join("\n")
}

/// 自由記入の見出しは、題を消しても使い方が分かるように案内を持つ。
/// 同名の見出しを自分で書いても、そこを境にテンプレートを切らない。
const NOTES_HINT: &str = "この資料だけの自由記入";

fn notes_start(blocks: &[Block]) -> Option<usize> {
    let at = blocks.iter().position(|block| {
        matches!(block.kind, BlockKind::Heading(_)) && block.hint == NOTES_HINT
    })?;
    Some(if at > 0 && blocks[at - 1].kind == BlockKind::Divider {
        at - 1
    } else {
        at
    })
}

/// テンプレートを写すたび、段組みの外に新しい記入欄を用意する。
pub(crate) fn from_template(text: &str) -> String {
    let mut blocks = read(text);
    if let Some(at) = notes_start(&blocks) {
        blocks.truncate(at);
    }
    if !text.is_empty() {
        blocks.push(Block::new(BlockKind::Divider, ""));
        blocks.push(Block {
            hint: NOTES_HINT.into(),
            ..Block::new(BlockKind::Heading(2), "自由記入")
        });
        blocks.push(Block {
            hint: "ここに書くか、「＋」で追加".into(),
            ..Block::default()
        });
    }
    write(&blocks)
}

/// 資料からテンプレートを作り直すとき、自由記入は元の資料にだけ残す。
pub(crate) fn to_template(text: &str) -> String {
    let blocks = read(text);
    match notes_start(&blocks) {
        Some(at) => write(&blocks[..at]),
        None => text.to_owned(),
    }
}

/// 文にある項目の、名前と中身。同じ名前がいくつもあれば、初めのものだけ。中身は、書いていなければ空。
pub(crate) fn items(text: &str) -> Vec<(SharedString, SharedString)> {
    let mut items: Vec<(SharedString, SharedString)> = Vec::new();
    for block in read(text) {
        if let BlockKind::Property { name } = block.kind {
            let name: SharedString = name.trim().to_owned().into();
            if !name.is_empty() && items.iter().all(|(other, _)| *other != name) {
                items.push((name, block.line.text.trim().to_owned().into()));
            }
        }
    }
    items
}

fn write_block(block: &Block) -> String {
    let mut out = match &block.kind {
        BlockKind::Heading(level) => format!("{} ", "#".repeat((*level).clamp(1, 3).into())),
        BlockKind::Bullet => "- ".into(),
        BlockKind::Numbered => "1. ".into(),
        BlockKind::Todo(done) => if *done { "[x] " } else { "[ ] " }.into(),
        BlockKind::Quote => "> ".into(),
        BlockKind::Divider => return "---".into(),
        BlockKind::Image { key } => {
            let mut out = String::from("!(");
            for c in key.chars() {
                if matches!(c, ')' | '\\') {
                    out.push('\\');
                }
                out.push(c);
            }
            out + ") "
        }
        BlockKind::Property { .. } | BlockKind::Text | BlockKind::Table { .. } => String::new(),
    };
    if block.kind.is_list() {
        out.insert_str(0, &"\t".repeat(block.depth.into()));
    }
    let marked = !out.is_empty();
    if let BlockKind::Property { name } = &block.kind {
        write_text(&mut out, name, true);
        out += NAME_END;
        out.push(' ');
    }
    write_line(&mut out, &block.line);
    if !block.hint.is_empty() {
        out += HINT;
        write_text(&mut out, &block.hint, false);
    }
    // 文の頭が、たまたまほかの種類の記号と同じになっている。
    if !marked && discriminant(&head(&out).0) != discriminant(&block.kind) {
        out.insert(0, '\\');
    }
    out
}

/// 文を足す。`closing` なら、すぐ後ろに記号が続く。
fn write_text(out: &mut String, text: &str, closing: bool) {
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let near = |other: Option<char>| other == Some(c);
        let next = chars.peek().copied();
        let special = DOUBLED.contains(c)
            && (near(next) || near(out.chars().next_back()) || next.is_none() && closing);
        // 表の頭の `|#` と間違えない。
        let heading = c == '#' && out == "|";
        if matches!(c, '\\' | '|') || special || heading {
            out.push('\\');
        }
        out.push(c);
    }
}

fn write_line(out: &mut String, line: &Line) {
    let mut cuts: Vec<usize> = line
        .marks
        .iter()
        .flat_map(|(r, _)| [r.start, r.end])
        .collect();
    cuts.extend([0, line.text.len()]);
    cuts.sort();
    cuts.dedup();
    let marks = |at: usize| {
        line.marks
            .iter()
            .filter(move |(range, _)| range.contains(&at))
    };
    let mut before: Vec<&LineStyle> = Vec::new();
    for (index, at) in cuts.iter().enumerate() {
        let now: Vec<&LineStyle> = marks(*at).map(|(_, style)| style).collect();
        for style in before.iter().filter(|style| !now.contains(style)) {
            *out += match style {
                LineStyle::Bold => BOLD,
                LineStyle::Strikethrough => STRIKE,
                LineStyle::Color(_) => COLOR,
                LineStyle::Link(_) => LINK_END,
            };
        }
        for style in now.iter().filter(|style| !before.contains(style)) {
            match style {
                LineStyle::Bold => *out += BOLD,
                LineStyle::Strikethrough => *out += STRIKE,
                LineStyle::Color(color) => {
                    let name = COLORS.iter().find(|(each, _)| each == color);
                    *out += COLOR;
                    *out += name.map_or("gray", |(_, name)| name);
                    out.push('|');
                }
                LineStyle::Link(target) => {
                    *out += LINK;
                    write_text(out, target, false);
                    out.push('|');
                }
            }
        }
        if let Some(next) = cuts.get(index + 1) {
            write_text(out, &line.text[*at..*next], true);
        }
        before = now;
    }
}

/// 片方の列だけ同期されても残りの行を読めるよう、段組みの情報は各行に添える。
fn column(line: &str) -> Option<(PageColumn, &str)> {
    let (prefix, text) = line.strip_prefix("@c")?.split_once('|')?;
    let mut fields = prefix.split(',');
    let group = fields.next()?.parse().ok()?;
    let right = match fields.next()? {
        "0" => false,
        "1" => true,
        _ => return None,
    };
    let split = fields.next()?.parse().ok()?;
    if fields.next().is_some() || !(1..100).contains(&split) {
        return None;
    }
    Some((
        PageColumn {
            group,
            right,
            split,
        },
        text,
    ))
}

/// 残した文を、ページにする。どんな文も読める。
pub(crate) fn read(text: &str) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    for line in text.split('\n') {
        let (column, line) = column(line).map_or((None, line), |(c, rest)| (Some(c), rest));
        if let Some(cells) = line.strip_prefix('|') {
            let (heading, cells) = match cells.strip_prefix('#') {
                Some(cells) => (true, cells),
                None => (false, cells),
            };
            let row = read_cells(cells);
            // 頭の並びがほかの端末で消えていたら、残った初めの並びを頭にする。
            match blocks
                .last_mut()
                .filter(|b| b.column == column)
                .map(|block| &mut block.kind)
            {
                Some(BlockKind::Table { rows }) if !heading => rows.push(row),
                _ => blocks.push(Block {
                    kind: BlockKind::Table { rows: vec![row] },
                    column,
                    ..Block::default()
                }),
            }
        } else {
            let mut block = read_block(line);
            block.column = column;
            blocks.push(block);
        }
    }
    for block in &mut blocks {
        if let BlockKind::Table { rows } = &mut block.kind {
            let columns = rows.iter().map(Vec::len).max().unwrap_or_default();
            for row in rows {
                row.resize_with(columns, Line::default);
            }
        }
    }
    blocks
}

/// 行の種類と、残りの文の始まり。項目の名前は、ここで読む。
fn head(line: &str) -> (BlockKind, usize) {
    let marks = [
        ("# ", BlockKind::Heading(1)),
        ("## ", BlockKind::Heading(2)),
        ("### ", BlockKind::Heading(3)),
        ("> ", BlockKind::Quote),
    ];
    let listed = [
        ("- ", BlockKind::Bullet),
        ("1. ", BlockKind::Numbered),
        ("[ ] ", BlockKind::Todo(false)),
        ("[x] ", BlockKind::Todo(true)),
    ];
    if line == "---" {
        return (BlockKind::Divider, line.len());
    }
    for (mark, kind) in marks {
        if line.starts_with(mark) {
            return (kind, mark.len());
        }
    }
    let tabs = line.len() - line.trim_start_matches('\t').len();
    for (mark, kind) in listed {
        if line[tabs..].starts_with(mark) {
            return (kind, tabs + mark.len());
        }
    }
    if let Some(rest) = line.strip_prefix("!(") {
        let (key, length) = read_until(rest, ")");
        if length < rest.len() {
            let end = 2 + length + 1;
            let space = usize::from(line[end..].starts_with(' '));
            return (BlockKind::Image { key }, end + space);
        }
    }
    let (name, length) = read_until(line, NAME_END);
    if length < line.len() {
        let end = length + NAME_END.len();
        let space = usize::from(line[end..].starts_with(' '));
        return (BlockKind::Property { name }, end + space);
    }
    (BlockKind::Text, 0)
}

fn read_block(line: &str) -> Block {
    let (span, line) = match line.as_bytes() {
        [b'@', n @ b'1'..=b'4', b'|', ..] => (n - b'0', &line[3..]),
        _ => (0, line),
    };
    let (kind, start) = head(line);
    let depth = line.len() - line.trim_start_matches('\t').len();
    let mut block = Block {
        span: if kind == BlockKind::Divider { 0 } else { span },
        depth: if kind.is_list() {
            depth.min(u8::MAX.into()) as u8
        } else {
            0
        },
        kind,
        ..Block::default()
    };
    if !matches!(block.kind, BlockKind::Divider) {
        let (text, length) = read_line(&line[start..], false);
        block.line = text;
        let rest = &line[start + length..];
        block.hint = read_until(rest.strip_prefix(HINT).unwrap_or(rest), "\n").0;
    }
    block
}

fn read_cells(mut line: &str) -> Vec<Line> {
    let mut cells = Vec::new();
    while !line.is_empty() {
        let (cell, length) = read_line(line, true);
        cells.push(cell);
        line = line.get(length + 1..).unwrap_or_default();
    }
    cells
}

/// `end` の前までの字と、読んだ長さ。`\` の付いた字は、そのままの字として読む。
fn read_until(text: &str, end: &str) -> (String, usize) {
    let mut read = String::new();
    let mut at = 0;
    while at < text.len() && !text[at..].starts_with(end) {
        let mut chars = text[at..].chars();
        let mut c = chars.next();
        if c == Some('\\') {
            at += 1;
            c = chars.next();
        }
        if let Some(c) = c {
            read.push(c);
            at += c.len_utf8();
        }
    }
    (read, at)
}

/// 飾りの付いた文と、読んだ長さ。案内か、`cell` なら `|` の前で止まる。
fn read_line(text: &str, cell: bool) -> (Line, usize) {
    let mut line = Line::default();
    let mut open: Vec<(usize, LineStyle)> = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        if rest.starts_with(HINT) || cell && rest.starts_with('|') {
            break;
        }
        // 開いているなら閉じ、いなければ開く。
        let mut turn = |is: fn(&LineStyle) -> bool, new: Option<LineStyle>| match open
            .iter()
            .position(|(_, style)| is(style))
        {
            Some(found) => {
                let (start, style) = open.remove(found);
                line.marks.push((start..line.text.len(), style));
                true
            }
            None => {
                let start = line.text.len();
                open.extend(new.map(|style| (start, style)));
                false
            }
        };
        if rest.starts_with(BOLD) {
            turn(|style| *style == LineStyle::Bold, Some(LineStyle::Bold));
            at += BOLD.len();
        } else if rest.starts_with(STRIKE) {
            let strike = LineStyle::Strikethrough;
            turn(|style| *style == LineStyle::Strikethrough, Some(strike));
            at += STRIKE.len();
        } else if let Some(inside) = rest.strip_prefix(COLOR) {
            let mut colors = COLORS.iter();
            let found = colors.find(|(_, name)| {
                let after = inside.strip_prefix(name);
                after.is_some_and(|after| after.starts_with('|'))
            });
            let new = found.map(|(color, _)| LineStyle::Color(*color));
            let closed = turn(|style| matches!(style, LineStyle::Color(_)), new);
            at += COLOR.len();
            if let (false, Some((_, name))) = (closed, found) {
                at += name.len() + 1;
            }
        } else if let Some(inside) = rest.strip_prefix(LINK) {
            let (target, length) = read_until(inside, "|");
            open.push((line.text.len(), LineStyle::Link(target)));
            at = (at + LINK.len() + length + 1).min(text.len());
        } else if rest.starts_with(LINK_END) {
            turn(|style| matches!(style, LineStyle::Link(_)), None);
            at += LINK_END.len();
        } else {
            let mut chars = rest.chars();
            let mut c = chars.next();
            if c == Some('\\') {
                at += 1;
                c = chars.next();
            }
            if let Some(c) = c {
                line.text.push(c);
                at += c.len_utf8();
            }
        }
    }
    // 閉じる記号が無ければ、行の終わりまで。
    for (start, style) in open {
        line.marks.push((start..line.text.len(), style));
    }
    line.marks.retain(|(range, _)| !range.is_empty());
    line.marks
        .sort_by(|a, b| (a.0.start, a.0.end, &a.1).cmp(&(b.0.start, b.0.end, &b.1)));
    (line, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_copy_has_its_own_free_section() {
        let layout = "@c1,0,35|!() 地図\n@c1,1,35|舞台:: %%場所";
        let fresh = from_template(layout);
        let mut blocks = read(&fresh);
        assert!(blocks[2..].iter().all(|block| block.column.is_none()));
        assert_eq!(blocks[3].line.text, "自由記入");
        blocks[3].line = "考察".into();
        blocks[4].line = "一つ目だけの文".into();
        blocks.push(Block::new(
            BlockKind::Image {
                key: "private".into(),
            },
            "挿絵",
        ));
        let written = write(&blocks);
        assert_eq!(to_template(&written), layout);
        assert_eq!(from_template(&to_template(&written)), fresh);
        assert_eq!(to_template("## 自由記入\n残す"), "## 自由記入\n残す");
        assert_eq!(from_template(""), "");
    }

    fn again(blocks: &[Block]) {
        let text = write(blocks);
        assert_eq!(read(&text), blocks, "{text}");
    }

    #[test]
    fn columns_keep_images_fields_and_tables_in_reading_order() {
        let text = "@c7,0,42|!() 立ち絵\n@c7,1,42|年齢:: 17歳\n@c7,1,42|仕事:: 灯台守\n@c7,1,42||#A|B|\n@c7,1,42||1|2|\n本文";
        let blocks = read(text);
        assert_eq!(blocks.len(), 5);
        assert_eq!(write(&blocks), text);
        assert_eq!(
            blocks[2].column,
            Some(PageColumn {
                group: 7,
                right: true,
                split: 42
            })
        );
        assert_eq!(items(text).len(), 2);
        again(&[Block::text("@c7,0,42|説明"), Block::text("@c0,1,99|")]);
    }

    #[test]
    fn an_empty_image_in_a_template_keeps_its_width_and_caption() {
        let images = ["", "立ち絵"].map(|caption| Block {
            span: 2,
            ..Block::new(BlockKind::Image { key: String::new() }, caption)
        });
        again(&images);
        again(&[Block::text("!() 説明")]);
    }

    #[test]
    fn parts_keep_their_width_labels_and_marks() {
        let text = "@1|年齢:: 17歳\n@3|仕事:: **灯台守**\n@2|!(a1) 港\n@4|## 経歴\n普通の文";
        let blocks = read(text);
        assert_eq!(
            blocks.iter().map(|b| b.span).collect::<Vec<_>>(),
            [1, 3, 2, 4, 0]
        );
        assert_eq!(write(&blocks), text);
        assert_eq!(
            items(text),
            [
                ("年齢".into(), "17歳".into()),
                ("仕事".into(), "灯台守".into())
            ]
        );
        again(&[Block::text("@2|見たまま"), Block::text("@3|")]);
        again(&[Block {
            span: 2,
            ..Block::text("@4|文字")
        }]);
    }

    #[test]
    fn a_page_is_written_as_readable_text() {
        let line = Line::from("ハルは左利き").styled(9..18, LineStyle::Bold);
        let mut age = Block::new(
            BlockKind::Property {
                name: "年齢".into(),
            },
            "",
        );
        age.hint = "例：17歳".into();
        let mut deep = Block::new(BlockKind::Todo(true), "済んだ");
        deep.depth = 1;
        let rows = vec![
            vec!["名前".into(), "年".into()],
            vec!["ハル".into(), "17".into()],
        ];
        let blocks = [
            Block::new(BlockKind::Heading(2), "人物"),
            Block::new(BlockKind::Text, line),
            age,
            deep,
            Block::new(BlockKind::Divider, ""),
            Block::new(BlockKind::Table { rows }, ""),
            Block::new(BlockKind::Image { key: "a1".into() }, "灯台"),
        ];
        let text = "## 人物\nハルは**左利き**\n年齢:: %%例：17歳\n\t[x] 済んだ\n---\n|#名前|年|\n|ハル|17|\n!(a1) 灯台";
        assert_eq!(write(&blocks), text);
        assert_eq!(read(text), blocks);
    }

    #[test]
    fn text_that_looks_like_marks_stays_text() {
        let texts = [
            "",
            " ",
            "# a",
            "- ",
            "1. b",
            "[ ] c",
            "[x] ",
            "> d",
            "---",
            "!(k) e",
            "a:: b",
            "::",
            ":",
            "|a|",
            "|#a|",
            "#a",
            "=a",
            "**",
            "***",
            "a*",
            "*a",
            "__a__",
            "==red|a==",
            "[[a|b]]",
            "]]",
            "%%a",
            "\\",
            "\\\\",
            "\\# a",
            "　字下げ",
            "a:b",
            "%",
            "=",
            "]",
            "[",
        ];
        let styles = [
            LineStyle::Bold,
            LineStyle::Strikethrough,
            LineStyle::Color(LineColor::Red),
            LineStyle::Link("https://a.jp/?a|b]]::c\\".into()),
        ];
        for text in texts {
            let mut lines = vec![Line::from(text)];
            for style in &styles {
                let mut line = Line::from(format!("{text}{text}字"));
                line.marks = vec![(0..text.len(), style.clone())];
                line.marks.retain(|(range, _)| !range.is_empty());
                lines.push(line);
            }
            for line in lines {
                for kind in [
                    BlockKind::Text,
                    BlockKind::Heading(1),
                    BlockKind::Bullet,
                    BlockKind::Quote,
                    BlockKind::Property { name: text.into() },
                    BlockKind::Image { key: text.into() },
                    BlockKind::Table {
                        rows: vec![
                            vec![line.clone(), line.clone()],
                            vec![line.clone(), line.clone()],
                        ],
                    },
                ] {
                    let table = matches!(kind, BlockKind::Table { .. });
                    let mut block =
                        Block::new(kind, if table { Line::default() } else { line.clone() });
                    again(&[block.clone(), Block::text("x"), block.clone()]);
                    if !table {
                        block.hint = format!("{text}a");
                        again(&[block]);
                    }
                }
            }
        }
    }

    #[test]
    fn looks_may_overlap_and_touch() {
        let mut line = Line::from("abcdef");
        line.marks = vec![
            (0..2, LineStyle::Color(LineColor::Red)),
            (0..4, LineStyle::Bold),
            (2..5, LineStyle::Color(LineColor::Blue)),
            (3..6, LineStyle::Link("1f".into())),
            (4..6, LineStyle::Strikethrough),
        ];
        line.marks
            .sort_by(|a, b| (a.0.start, a.0.end, &a.1).cmp(&(b.0.start, b.0.end, &b.1)));
        again(&[Block::new(BlockKind::Text, line)]);
    }

    #[test]
    fn any_text_can_be_read() {
        for text in [
            "|", "|#", "||", "|a", "!(", "!()", "[[a", "==red", "a\\", "\t", "\t\ta", "**a", "%%",
        ] {
            let blocks = read(text);
            assert_eq!(read(&write(&blocks)), blocks, "{text}");
        }
    }
}
