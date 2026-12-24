//! 明るさと左の帯、本文の見え方。端末ごとに覚える。

use gpui::{App, BorrowAppContext, Global, Pixels, SharedString, WindowAppearance, px};

use crate::{host, typeset};

pub(crate) const KEY: &str = "display";

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Brightness {
    /// 端末に合わせる。
    System,
    Light,
    Dark,
}

/// 本文の書体。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Face {
    Gothic,
    Mincho,
}

impl Face {
    pub const ALL: [Self; 2] = [Self::Gothic, Self::Mincho];

    pub fn id(self) -> &'static str {
        match self {
            Self::Gothic => "gothic",
            Self::Mincho => "mincho",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Gothic => "ゴシック",
            Self::Mincho => "明朝",
        }
    }

    fn file(self) -> &'static str {
        match self {
            Self::Gothic => "NotoSansCJKjp-Regular-Subset.otf",
            Self::Mincho => "NotoSerifJP-Regular.otf",
        }
    }
}

/// 書体の読み込み。どれも大きいので画面を開いてから読み、明朝は選んだときに読む。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Loading {
    NotYet,
    Now,
    Done,
    Failed,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Display {
    pub brightness: Brightness,
    /// 本文の字の大きさ（画素）。
    pub size: f32,
    /// 選んだ書体。読み込めるまでは [`Display::face`] が違う。
    pub chosen: Face,
    /// 字の大きさに対する行の送り（％）。
    pub leading: f32,
    /// 1行の字数の上限。
    pub measure: f32,
    /// 作品を初めて開いたときに、縦書きで出す。
    pub vertical: bool,
    /// カーソルを乗せると、左の帯を広げてボタンの名前を出す。
    pub widens: bool,
    gothic: Loading,
    mincho: Loading,
}

impl Global for Display {}

impl Default for Display {
    fn default() -> Self {
        Self {
            brightness: Brightness::System,
            size: 17.,
            chosen: Face::Gothic,
            leading: 190.,
            measure: 40.,
            vertical: false,
            widens: true,
            gothic: Loading::NotYet,
            mincho: Loading::NotYet,
        }
    }
}

impl Display {
    pub fn get(cx: &App) -> Self {
        *cx.global::<Self>()
    }

    pub fn loading(&self, face: Face) -> Loading {
        match face {
            Face::Gothic => self.gothic,
            Face::Mincho => self.mincho,
        }
    }

    fn loading_mut(&mut self, face: Face) -> &mut Loading {
        match face {
            Face::Gothic => &mut self.gothic,
            Face::Mincho => &mut self.mincho,
        }
    }

    /// いま描ける書体。
    pub fn face(&self) -> Face {
        match self.mincho {
            Loading::Done => self.chosen,
            _ => Face::Gothic,
        }
    }

    pub fn text_size(&self) -> Pixels {
        px(self.size)
    }

    pub fn line_height(&self) -> Pixels {
        px(self.size * self.leading / 100.).round()
    }

    /// 横書きの本文のフォント。`None` なら、画面のほかの字と同じ。
    pub fn family(&self) -> Option<SharedString> {
        match self.face() {
            Face::Gothic => None,
            Face::Mincho => Some(typeset::family(Face::Mincho).into()),
        }
    }

    pub fn appearance(&self, system: WindowAppearance) -> WindowAppearance {
        match self.brightness {
            Brightness::System => system,
            Brightness::Light => WindowAppearance::Light,
            Brightness::Dark => WindowAppearance::Dark,
        }
    }

    /// 前に残した値。読めない所は、はじめの値にする。
    fn read(saved: &str) -> Self {
        let number = |value: &str, (least, most): (f32, f32)| {
            let value: f32 = value.parse().ok()?;
            (least..=most).contains(&value).then_some(value)
        };
        let mut display = Self::default();
        for (name, value) in saved.split(' ').filter_map(|pair| pair.split_once('=')) {
            match (name, value) {
                ("brightness", "light") => display.brightness = Brightness::Light,
                ("brightness", "dark") => display.brightness = Brightness::Dark,
                ("font", "mincho") => display.chosen = Face::Mincho,
                ("vertical", "true") => display.vertical = true,
                ("widens", "false") => display.widens = false,
                ("size", value) => display.size = number(value, SIZE).unwrap_or(display.size),
                ("leading", value) => {
                    display.leading = number(value, LEADING).unwrap_or(display.leading);
                }
                ("measure", value) => {
                    display.measure = number(value, MEASURE).unwrap_or(display.measure);
                }
                _ => {}
            }
        }
        display
    }

    fn write(&self) -> String {
        let brightness = match self.brightness {
            Brightness::System => "system",
            Brightness::Light => "light",
            Brightness::Dark => "dark",
        };
        let font = self.chosen.id();
        format!(
            "brightness={brightness} size={} font={font} leading={} measure={} vertical={} widens={}",
            self.size, self.leading, self.measure, self.vertical, self.widens
        )
    }
}

/// 決められる範囲。
pub(crate) const SIZE: (f32, f32) = (10., 40.);
pub(crate) const LEADING: (f32, f32) = (100., 300.);
pub(crate) const MEASURE: (f32, f32) = (10., 60.);

/// すぐに選べる値と、その名前。
pub(crate) const SIZES: [(f32, &str); 4] = [(15., "小"), (17., "標準"), (20., "大"), (24., "特大")];
pub(crate) const LEADINGS: [(f32, &str); 3] = [(160., "狭い"), (190., "標準"), (220., "広い")];
pub(crate) const MEASURES: [(f32, &str); 3] = [(30., "30字"), (40., "40字"), (50., "50字")];

/// 前に残した値で始める。
pub(crate) fn init(cx: &mut App) {
    let saved = host::get(cx).load(KEY).unwrap_or_default();
    cx.set_global(Display::read(&saved));
    load_fonts(cx);
}

/// 同じ端末のほかの画面が変えた値にする。
pub(crate) fn reload(cx: &mut App) {
    let saved = host::get(cx).load(KEY).unwrap_or_default();
    let Display { gothic, mincho, .. } = Display::get(cx);
    cx.set_global(Display {
        gothic,
        mincho,
        ..Display::read(&saved)
    });
    load_fonts(cx);
}

/// 値を変えて、この端末に残す。
pub(crate) fn change(cx: &mut App, edit: impl FnOnce(&mut Display)) {
    cx.update_global::<Display, _>(|display, _| edit(display));
    host::get(cx).save(KEY, &Display::get(cx).write());
}

/// 要る書体で、まだ無いものを読み込む。前に読み込めなかったものも、もう一度試す。
pub(crate) fn load_fonts(cx: &mut App) {
    load(Face::Gothic, cx);
    if Display::get(cx).chosen == Face::Mincho {
        load(Face::Mincho, cx);
    }
}

fn load(face: Face, cx: &mut App) {
    if matches!(Display::get(cx).loading(face), Loading::Now | Loading::Done) {
        return;
    }
    *cx.global_mut::<Display>().loading_mut(face) = Loading::Now;
    let request = host::get(cx).font(face.file());
    cx.spawn(async move |cx| {
        let font = request.await;
        cx.update(|cx| {
            let added = font.is_ok_and(|font| typeset::add_font(face, font, cx));
            *cx.global_mut::<Display>().loading_mut(face) = if added {
                Loading::Done
            } else {
                Loading::Failed
            };
            cx.refresh_windows();
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_was_saved_and_ignores_the_rest() {
        let display = Display {
            brightness: Brightness::Dark,
            size: 20.5,
            chosen: Face::Mincho,
            leading: 217.,
            measure: 33.,
            vertical: true,
            widens: false,
            ..Display::default()
        };
        assert!(Display::read(&display.write()) == display);
        assert!(Display::read("") == Display::default());
        assert!(Display::read("size=9000 leading=x font brightness=?") == Display::default());
    }
}
