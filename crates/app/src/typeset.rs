//! 縦書きの段落を組む。禁則とぶら下げは jlreq に任せ、ここでは描く字の位置とカーソルの位置に直す。
//!
//! 位置は2つの軸で表す。行に沿う向き（下）と、行から行へ進む向き（左）。

use std::{borrow::Cow, ops::Range, sync::Arc};

use egpui::ruby::Shown;
use fuminel_jlreq::{
    Alignment, DocumentBuilder, FontLibrary, GlyphPlacement, GlyphTransform, LayoutEngine,
    LayoutError, LayoutOptions, MetricsFrame, OpenTypeFeature, OpenTypeTag, ResourceLimits,
    SpanStyle, Style, TextLayout, WritingMode,
    style::{HangingPunctuation, PunctuationSpacing},
};
use gpui::{App, Global};
use unicode_segmentation::GraphemeCursor;

use crate::display::Face;

/// 日本語フォントの名前。[`add_font`] で足したものを、描くときにも使う。
pub(crate) fn family(face: Face) -> &'static str {
    match face {
        Face::Gothic => "Noto Sans CJK JP",
        Face::Mincho => "Noto Serif JP",
    }
}

/// 描く1文字。`along` は行の始まりから下へ、`across` は行の右端から左へ測った、字形の原点。
pub(crate) struct Glyph {
    pub id: u32,
    pub along: f32,
    pub across: f32,
    /// 字の大きさ。ルビは本文より小さい。
    pub size: f32,
    /// 時計回りに90度回して描く。
    pub rotated: bool,
}

/// 同梱のフォントに無い字。ほかのフォントで、この升目の真ん中に描く。
pub(crate) struct Missing {
    pub text: String,
    pub along: f32,
    pub length: f32,
    /// 行の右端から左へ測った、升目の真ん中。
    pub middle: f32,
    pub size: f32,
}

#[derive(Default)]
pub(crate) struct Line {
    /// 段落の中のバイト位置。
    pub range: Range<usize>,
    pub glyphs: Vec<Glyph>,
    pub missing: Vec<Missing>,
    /// 続いたダッシュ。すき間なく、1本の線で描く。
    pub dashes: Vec<Range<f32>>,
    /// 傍点を打つ字の真ん中。
    pub dots: Vec<f32>,
    /// カーソルを置ける所の、バイト位置と行の始まりからの長さ。
    stops: Vec<(usize, f32)>,
}

impl Line {
    /// バイト位置の、行の始まりからの長さ。
    fn along(&self, at: usize) -> f32 {
        let next = self.stops.partition_point(|stop| stop.0 <= at);
        next.checked_sub(1).map_or(0., |index| self.stops[index].1)
    }

    /// 行の始まりから `along` に、いちばん近いバイト位置。
    pub fn nearest(&self, along: f32) -> usize {
        self.stops
            .iter()
            .min_by(|a, b| (a.1 - along).abs().total_cmp(&(b.1 - along).abs()))
            .map_or(self.range.start, |stop| stop.0)
    }
}

/// 組んだ段落。空の段落にも、行が1つある。
///
/// 外とは、ルビと傍点の記号を含めた本文の位置でやり取りする。
pub(crate) struct Paragraph {
    pub lines: Vec<Line>,
    shown: Shown,
    layout: Option<TextLayout>,
}

impl Paragraph {
    fn empty() -> Self {
        Self {
            lines: vec![Line {
                stops: vec![(0, 0.)],
                ..Line::default()
            }],
            shown: Shown::default(),
            layout: None,
        }
    }

    /// `line` 番目の行の、バイト位置の、行の始まりからの長さ。
    pub fn along(&self, line: usize, at: usize) -> f32 {
        self.lines[line].along(self.shown.settle(at))
    }

    /// バイト位置のある行。折り返した所では、`end` なら前の行、そうでなければ次の行。
    pub fn line_at(&self, at: usize, end: bool) -> usize {
        let at = self.shown.settle(at);
        let next = self.lines.partition_point(|line| {
            if end {
                line.range.start < at
            } else {
                line.range.start <= at
            }
        });
        next.saturating_sub(1)
    }

    pub fn next_boundary(&self, at: usize) -> Option<usize> {
        let next = self.layout.as_ref()?;
        let next = next.next_grapheme_boundary(self.shown.to_shown(at))?;
        Some(self.shown.to_text(next))
    }

    pub fn previous_boundary(&self, at: usize) -> Option<usize> {
        let previous = self.layout.as_ref()?;
        let previous = previous.prev_grapheme_boundary(self.shown.to_shown(at))?;
        Some(self.shown.to_text(previous))
    }

    pub fn word_at(&self, at: usize) -> Option<Range<usize>> {
        let word = self.layout.as_ref()?;
        let word = word.word_range_at(self.shown.to_shown(at))?;
        Some(self.shown.to_text(word.start)..self.shown.to_text(word.end))
    }
}

pub(crate) struct Typesetter {
    fonts: FontLibrary,
    engine: LayoutEngine,
    /// ベースラインから升目の下までの、字の大きさに対する割合。負の数。
    descent: f32,
}

/// 読み込んだ書体。
#[derive(Default)]
struct Typesetters {
    gothic: Option<Typesetter>,
    mincho: Option<Typesetter>,
}

impl Global for Typesetters {}

/// 読み込んだ書体を、横書きでも縦書きでも使えるようにする。使えないフォントなら `false`。
pub(crate) fn add_font(face: Face, font: Vec<u8>, cx: &mut App) -> bool {
    let font: Arc<[u8]> = font.into();
    let Ok(typesetter) = Typesetter::new(font.clone()) else {
        return false;
    };
    // 大きいので、組むのと描くのとで同じものを使う。足した書体は外せないので、終わりまで持っていてよい。
    let font: &'static Arc<[u8]> = Box::leak(Box::new(font));
    let added = cx.text_system().add_fonts(vec![Cow::Borrowed(font)]);
    let added = added.is_ok();
    if added {
        let typesetters = cx.default_global::<Typesetters>();
        *typesetters.of(face) = Some(typesetter);
    }
    added
}

impl Typesetters {
    fn of(&mut self, face: Face) -> &mut Option<Typesetter> {
        match face {
            Face::Gothic => &mut self.gothic,
            Face::Mincho => &mut self.mincho,
        }
    }
}

/// 段落を、1行 `columns` 字で組む。書体をまだ読み込んでいなければ、空の段落になる。
pub(crate) fn typeset(
    text: &Shown,
    font_size: f32,
    columns: usize,
    face: Face,
    cx: &mut App,
) -> Paragraph {
    match cx.default_global::<Typesetters>().of(face) {
        Some(typesetter) => typesetter.paragraph(text, font_size, columns),
        None => Paragraph::empty(),
    }
}

impl Typesetter {
    fn new(font: Arc<[u8]>) -> Result<Self, LayoutError> {
        let mut fonts = FontLibrary::new();
        fonts.register_font(font)?;
        let descent = fonts
            .fonts()
            .first()
            .and_then(|font| font.metrics())
            .map_or(-0.12, |metrics| metrics.descent());
        Ok(Self {
            fonts,
            engine: LayoutEngine::new(),
            descent,
        })
    }

    fn paragraph(&mut self, shown: &Shown, font_size: f32, columns: usize) -> Paragraph {
        let text = shown.text();
        let bases: Vec<_> = shown.bases().collect();
        // 同梱のフォントには「—」が無く、「―」がある。タブは全角の空きとして組む。どれもバイト数は変わらない。
        let source = text.replace('—', "―").replace('\t', " ");
        let wide = runs(text, |c| matches!(c, '—' | '―' | '\t'));
        let mut layout = |source: &str| self.layout(source, &wide, &bases, font_size, columns);
        let layout = match text {
            "" => None,
            // 組めない並びがあっても、ほかの字は出す。
            _ => layout(&source).or_else(|_| layout(&plain(&source))).ok(),
        };
        let Some(layout) = layout else {
            return Paragraph::empty();
        };
        Paragraph {
            lines: layout
                .lines()
                .iter()
                .map(|line| self.line(line, shown, &bases))
                .collect(),
            shown: shown.clone(),
            layout: Some(layout),
        }
    }

    /// `wide` の字は、1つずつ全角の升目に置く。`bases` は、ルビや傍点のある字。
    fn layout(
        &mut self,
        text: &str,
        wide: &[Range<usize>],
        bases: &[(Range<usize>, Option<&str>)],
        font_size: f32,
        columns: usize,
    ) -> Result<TextLayout, LayoutError> {
        let mut document = DocumentBuilder::new(text);
        for range in wide {
            document.span(
                range.clone(),
                SpanStyle::new()
                    .with_frame(MetricsFrame::FullEm)
                    .with_feature(feature("ccmp", 0)?),
            )?;
        }
        for range in upright(text) {
            // ルビの付く字と重ねると、組めない。
            let crosses = |(base, reading): &(Range<usize>, Option<&str>)| {
                reading.is_some() && base.start < range.end && range.start < base.end
            };
            if !bases.iter().any(crosses) {
                document.tate_chu_yoko(range)?;
            }
        }
        for (base, reading) in bases {
            if let Some(reading) = reading {
                document.group_ruby(base.clone(), *reading)?;
            }
        }
        let options = LayoutOptions::try_new(columns as f32 * font_size, font_size)?
            .with_writing_mode(WritingMode::VerticalRl)
            // 字の間を広げず、入りきらない「、」「。」は枠の外に出す。
            .with_alignment(Alignment::Start)
            .with_style(
                Style::builder()
                    .hanging_punctuation(HangingPunctuation::Hanging)
                    .punctuation_spacing(PunctuationSpacing::Fixed)
                    .build()
                    .unwrap_or_default(),
            )
            .with_emergency_breaks(true)
            // 打ち足しても、前の行の折り返しを動かさない。
            .with_sequential_lines(true)
            // 上限を超えた段落は組めなくなる。長い文を貼り付けても出す。
            .with_limits(
                ResourceLimits::DEFAULT
                    .with_max_input_bytes(usize::MAX)
                    .with_max_paragraphs(usize::MAX)
                    .with_max_runs(usize::MAX)
                    .with_max_glyphs(usize::MAX)
                    .with_max_core_operations(usize::MAX),
            );
        self.engine
            .layout_document(&document.build()?, &self.fonts, options)
    }

    fn line(
        &self,
        line: &fuminel_jlreq::TextLine,
        shown: &Shown,
        bases: &[(Range<usize>, Option<&str>)],
    ) -> Line {
        let text = shown.text();
        let range = line.range();
        let mut out = Line {
            range: shown.to_text(range.start)..shown.to_text(range.end),
            ..Line::default()
        };
        // 同じ升目に並ぶ字（縦中横）の、始まりのバイト位置と、升目の範囲。
        let mut cells: Vec<(Vec<usize>, Range<f32>)> = Vec::new();
        let mut dash: Option<(Range<f32>, usize)> = None;
        // いま置いている字の範囲と、その始まりと、それより前の字形の数。
        let mut placing = (0..0, 0., 0);
        // 終わりに足した `missing` の範囲。
        let mut gone: Option<Range<usize>> = None;
        for glyph in line.glyphs() {
            let cell = glyph.cell_bounds();
            let (size, source) = (glyph.font_size(), glyph.source_range());
            let span = cell.y()..cell.y() + cell.height();
            let middle = line.origin().x() - cell.x() - size / 2.;
            if let Some(annotation) = glyph.annotation() {
                let mut readings = bases.iter().filter(|(base, _)| *base == source);
                let reading = readings.next().and_then(|(_, reading)| *reading);
                let letter = reading.and_then(|reading| reading.get(annotation.range()));
                match letter.filter(|_| glyph.glyph_id() == 0) {
                    Some(letter) => out.missing.push(Missing {
                        text: letter.to_owned(),
                        along: span.start,
                        length: span.end - span.start,
                        middle,
                        size,
                    }),
                    None => out.glyphs.push(self.glyph(glyph, line)),
                }
                continue;
            }
            match cells.last_mut() {
                Some((starts, last)) if last.start == span.start => starts.push(source.start),
                _ => cells.push((vec![source.start], span.clone())),
            }
            let is_dash = text[source.clone()].starts_with(['―', '—']);
            if is_dash {
                match &mut dash {
                    Some((range, count)) => {
                        range.end = span.end;
                        *count += 1;
                        if *count == 2 {
                            // 1つ目は、字として置いてある。
                            out.glyphs.pop();
                        }
                        continue;
                    }
                    None => dash = Some((span.clone(), 1)),
                }
            } else {
                out.dashes.extend(long(dash.take()));
            }
            if placing.0 != source {
                placing = (source.clone(), span.start, out.glyphs.len());
            }
            let same = out
                .missing
                .last_mut()
                .filter(|_| gone.as_ref() == Some(&source));
            if let Some(last) = same {
                // 絵文字のように、いくつもの字形で1つの字になるもの。
                last.length = span.end - last.along;
                continue;
            }
            if glyph.glyph_id() == 0 {
                // `1️⃣` の `1` のように、一部の字形だけがあっても、字の全体を別の書体で描く。
                out.glyphs.truncate(placing.2);
                out.missing.push(Missing {
                    text: text[source.clone()].to_owned(),
                    along: placing.1,
                    length: span.end - placing.1,
                    middle,
                    size,
                });
                gone = Some(source);
                continue;
            }
            out.glyphs.push(self.glyph(glyph, line));
        }
        out.dashes.extend(long(dash));
        let end = cells.last().map_or(0., |cell| cell.1.end);
        for (mut starts, span) in cells {
            starts.dedup();
            let step = (span.end - span.start) / starts.len() as f32;
            for (index, start) in starts.into_iter().enumerate() {
                out.stops.push((start, span.start + step * index as f32));
            }
        }
        out.stops.push((range.end, end));
        out.stops.sort_by_key(|stop| stop.0);
        out.stops.dedup_by_key(|stop| stop.0);
        for (base, _) in bases.iter().filter(|(_, reading)| reading.is_none()) {
            for pair in out.stops.windows(2) {
                let (at, next) = (pair[0], pair[1]);
                let blank = text[at.0..next.0].trim().is_empty();
                if base.contains(&at.0) && !blank {
                    out.dots.push((at.1 + next.1) / 2.);
                }
            }
        }
        for stop in &mut out.stops {
            stop.0 = shown.to_text(stop.0);
        }
        out
    }

    /// 描く字の、原点の位置。
    fn glyph(&self, glyph: &GlyphPlacement, line: &fuminel_jlreq::TextLine) -> Glyph {
        let (cell, size) = (glyph.cell_bounds(), glyph.font_size());
        let rotated = glyph.transform() == GlyphTransform::RotateClockwise;
        let (x, along) = if rotated {
            (cell.x() - self.descent * size, cell.y())
        } else if glyph.offset_y() == 0. {
            // 縦中横は横に組まれるので、縦の原点までのずれが無い。
            (cell.x(), cell.y() + (1. + self.descent) * size)
        } else {
            (
                cell.x() + size / 2. + glyph.offset_x(),
                cell.y() + glyph.offset_y(),
            )
        };
        Glyph {
            id: glyph.glyph_id(),
            along,
            across: line.origin().x() - x,
            size,
            rotated,
        }
    }
}

/// 2つ以上続いたダッシュの範囲。
fn long(dash: Option<(Range<f32>, usize)>) -> Option<Range<f32>> {
    dash.filter(|(_, count)| *count > 1).map(|(range, _)| range)
}

fn feature(name: &str, value: u32) -> Result<OpenTypeFeature, LayoutError> {
    Ok(OpenTypeFeature::new(OpenTypeTag::try_new(name)?, value))
}

/// 条件に合う文字が続く範囲。
fn runs(text: &str, test: impl Fn(char) -> bool) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for (at, c) in text.char_indices().filter(|(_, c)| test(*c)) {
        let end = at + c.len_utf8();
        match out.last_mut() {
            Some(last) if last.end == at => last.end = end,
            _ => out.push(at..end),
        }
    }
    out
}

/// 横に並べて立てる範囲（縦中横）。2桁までの半角の数字と、2つまでの半角の `!`・`?`。
///
/// `1️⃣` のように、続く印と合わせて1つの字になるものは入れない。字の途中で切ると、段落を組めない。
fn upright(text: &str) -> Vec<Range<usize>> {
    let whole = |at| GraphemeCursor::new(at, text.len(), true).is_boundary(text, 0) == Ok(true);
    let mut words = runs(text, |c| c.is_ascii_graphic());
    words.retain(|range| {
        let word = &text[range.clone()];
        word.len() <= 2
            && (word.bytes().all(|b| b.is_ascii_digit())
                || word.bytes().all(|b| matches!(b, b'!' | b'?')))
            && whole(range.start)
            && whole(range.end)
    });
    words
}

/// 組めない原因になりうる字を、同じバイト数のほかの字に替える。
fn plain(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            ' '..='~' | '\u{3000}'..='\u{3029}' | 'ぁ'..='ゖ' | 'ァ'..='ー' => c,
            '\u{3400}'..='\u{9fff}' | '！'..='～' | '…' | '‥' | '―' => c,
            '\u{20000}'..='\u{3ffff}' => c,
            _ => match c.len_utf8() {
                1 => ' ',
                2 => '\u{a0}',
                3 => '〓',
                _ => '\u{20000}',
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_made_with_marks_is_not_cut() {
        assert_eq!(upright("12時!?"), [0..2, 5..7]);
        assert!(upright("1\u{fe0f}\u{20e3}時!\u{fe0f}2\u{301}").is_empty());
        assert!(upright("123時").is_empty());
    }
}
