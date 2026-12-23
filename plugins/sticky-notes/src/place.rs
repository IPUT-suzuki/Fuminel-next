//! 付箋・耳・束の大きさと、置く場所。位置はどれも、窓の左上から測る。

use std::ops::Range;

use egpui::{StickyNotePile, StickyNoteSide as Side, StickyNoteTab};
use gpui::{Bounds, Pixels, Point, Size, point, px, size};

use crate::note::Note;

pub const NOTE: Size<Pixels> = size(px(208.), px(176.));
/// しまった付箋が端に残す、耳の大きさ。
pub const EAR: Size<Pixels> = StickyNoteTab::SIZE;

/// 束の下の余白。
const PILE_BOTTOM: Pixels = px(24.);

/// 左右の端からこの距離までで離すと、しまう。
const STOW_ZONE: Pixels = px(28.);

/// しまった付箋の、端と、耳の上端の高さ。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stowed {
    pub side: Side,
    pub y: Pixels,
    /// しまった順。あとからしまったほうが、先の耳を避ける。
    pub order: usize,
}

/// `size` のものの全体が `room` に入る位置。入りきらなければ、左上を優先する。
pub fn inside(at: Point<Pixels>, size: Size<Pixels>, room: Bounds<Pixels>) -> Point<Pixels> {
    point(
        at.x.clamp(room.left(), (room.right() - size.width).max(room.left())),
        at.y.clamp(room.top(), (room.bottom() - size.height).max(room.top())),
    )
}

/// 端の近くなら、その側。
pub fn near_side(x: Pixels, area: Size<Pixels>) -> Option<Side> {
    if x <= STOW_ZONE {
        Some(Side::Left)
    } else if x >= area.width - STOW_ZONE {
        Some(Side::Right)
    } else {
        None
    }
}

/// 付箋の3分の1より多くが端の外に出ていれば、その側。
pub fn pushed_out(left: Pixels, area: Size<Pixels>) -> Option<Side> {
    let limit = NOTE.width / 3.;
    if left < -limit {
        Some(Side::Left)
    } else if left + NOTE.width > area.width + limit {
        Some(Side::Right)
    } else {
        None
    }
}

/// 束の上端の高さと、束の高さ。`bottom` は、右端の使える高さの下。
pub fn pile(bottom: Pixels) -> (Pixels, Pixels) {
    let (length, step) = StickyNotePile::SPACING;
    let height = StickyNotePile::extent(length, step);
    (bottom - PILE_BOTTOM - height, height)
}

/// 耳が互いにも束にも重ならないよう、しまった高さから一番近い空きに置く。空きが無ければ重ねる。
/// 端のボタンを隠さないよう、`left` と `right` の高さに収める。返すのは、付箋の id と、耳の場所。
pub fn ears(
    notes: &[Note],
    has_pile: bool,
    left: &Range<Pixels>,
    right: &Range<Pixels>,
) -> Vec<(u64, Stowed)> {
    let mut taken: Vec<Stowed> = Vec::new();
    let mut placed = Vec::new();
    let mut stowed: Vec<_> = notes
        .iter()
        .filter(|note| !note.trashed)
        .filter_map(|note| note.stowed.map(|stowed| (note.id, stowed)))
        .collect();
    stowed.sort_by_key(|(_, stowed)| stowed.order);
    for (id, Stowed { side, y, order }) in stowed {
        let edge = match side {
            Side::Left => left,
            Side::Right => right,
        };
        let top = edge.start;
        let bottom = (edge.end - EAR.height).max(top);
        let want = y.clamp(top, bottom);
        let mut busy: Vec<_> = taken
            .iter()
            .filter(|ear| ear.side == side)
            .map(|ear| (ear.y, ear.y + EAR.height))
            .collect();
        if side == Side::Right && has_pile {
            let (from, height) = pile(right.end);
            busy.push((from, from + height));
        }
        // 一番近い空きは、望みの高さか、ふさがった所のすぐ上かすぐ下。
        let y = busy
            .iter()
            .flat_map(|(from, to)| [*from - EAR.height, *to])
            .chain([want])
            .filter(|y| {
                *y >= top
                    && *y <= bottom
                    && busy
                        .iter()
                        .all(|(from, to)| *y + EAR.height <= *from || *y >= *to)
            })
            .min_by_key(|y| (*y - want).abs())
            .unwrap_or(want);
        let ear = Stowed { side, y, order };
        taken.push(ear);
        placed.push((id, ear));
    }
    placed
}
