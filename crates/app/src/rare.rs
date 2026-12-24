//! 先に読む書体に無い字を、その字が出たときに読む。分けたファイルは `tools/more-fonts.py` で作る。

use std::collections::{BTreeMap, BTreeSet};

use egpui::ActiveTheme;
use gpui::{App, Font, FontFallbacks, Global, font, px};

use crate::{
    display::{Display, Face, Loading},
    host,
    typeset::family,
};

const LIST: &str = include_str!("../assets/fonts/more/list.txt");

/// 分けた書体の1つ。書体名とファイルの名前は同じで、「more-書体-初めの字-終わりの字」。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Part(&'static str);

impl Part {
    fn all(face: Face) -> impl Iterator<Item = Self> {
        let start = match face {
            Face::Gothic => "more-sans-",
            Face::Mincho => "more-serif-",
        };
        LIST.lines()
            .filter(move |name| name.starts_with(start))
            .map(Self)
    }

    fn holds(self, char: char) -> bool {
        let mut ends = self.0.rsplit('-').map(|end| u32::from_str_radix(end, 16));
        let (Some(Ok(last)), Some(Ok(first))) = (ends.next(), ends.next()) else {
            return false;
        };
        (first..=last).contains(&u32::from(char))
    }
}

#[derive(Default)]
struct Rare {
    /// 画面に出た、先に読む書体に無い字。
    seen: BTreeSet<char>,
    /// `true` なら読み終えた。
    parts: BTreeMap<Part, bool>,
}

impl Global for Rare {}

/// 画面に出た字を見張る。
pub(crate) fn init(cx: &mut App) {
    cx.set_global(Rare::default());
    cx.on_missing_glyphs(|missing, cx| {
        // 絵文字などの、いくつもの字でできたものは、ブラウザの書体に任せる。
        let chars = missing.iter().filter_map(|missing| {
            let mut chars = missing.grapheme().chars();
            chars.next().filter(|_| chars.next().is_none())
        });
        let chars: Vec<_> = chars.collect();
        cx.global_mut::<Rare>().seen.extend(chars);
        load(cx);
    })
    .detach();
}

/// 書体と、その書体に無い字を描くもの。
pub(crate) fn full_font(face: Face, cx: &App) -> Font {
    let (name, first) = match face {
        Face::Gothic => (cx.theme().font_sans.clone(), Some(family(face))),
        Face::Mincho => (family(face).into(), None),
    };
    let parts = &cx.global::<Rare>().parts;
    let parts = Part::all(face).filter(|part| parts.get(part) == Some(&true));
    let names = first.into_iter().chain(parts.map(|part| part.0));
    let mut font = font(name);
    font.fallbacks = Some(FontFallbacks::from_fonts(names.map(Into::into).collect()));
    font
}

/// 画面に出た字に要るもので、まだ無いものを読み込む。前に読み込めなかったものも、もう一度試す。
pub(crate) fn load(cx: &mut App) {
    let display = Display::get(cx);
    for face in Face::ALL {
        let is_used = face == Face::Gothic || display.chosen == face;
        // 先に読む書体が来る前は、どの字が無いのか分からない。
        if !is_used || display.loading(face) != Loading::Done {
            continue;
        }
        let first = cx.text_system().resolve_font(&font(family(face)));
        let rare = cx.global::<Rare>();
        let lacks = |char: &char| {
            let drawn = cx.text_system().typographic_bounds(first, px(1.), *char);
            drawn.is_err()
        };
        let chars: Vec<_> = rare.seen.iter().copied().filter(lacks).collect();
        let parts: Vec<_> = Part::all(face)
            .filter(|part| !rare.parts.contains_key(part))
            .filter(|part| chars.iter().any(|char| part.holds(*char)))
            .collect();
        for part in parts {
            fetch(part, cx);
        }
    }
}

fn fetch(part: Part, cx: &mut App) {
    cx.global_mut::<Rare>().parts.insert(part, false);
    let request = host::get(cx).font(&format!("{}.otf", part.0));
    cx.spawn(async move |cx| {
        let font = request.await;
        cx.update(|cx| {
            let added =
                font.is_ok_and(|font| cx.text_system().add_fonts(vec![font.into()]).is_ok());
            let parts = &mut cx.global_mut::<Rare>().parts;
            if !added {
                parts.remove(&part);
                return;
            }
            parts.insert(part, true);
            // 本文は、見え方の設定が変わったときに組み直す。
            cx.global_mut::<Display>();
            cx.refresh_windows();
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_face_has_one_file_for_a_rare_character() {
        for face in Face::ALL {
            let parts = |char| Part::all(face).filter(|part| part.holds(char)).count();
            assert_eq!(parts('𰻞'), 1);
            // ハングルは、ブラウザの書体で描く。
            assert_eq!(parts('한'), 0);
        }
    }
}
