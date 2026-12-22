//! 付箋・耳・束の大きさと、置く場所。位置はどれも、重ねる層の左上から測る。

use gpui::{Pixels, Point, Size, point, px, size};

use crate::Note;

pub const NOTE: Size<Pixels> = size(px(208.), px(176.));
/// しまった付箋が端に残す、耳の大きさ。
pub const EAR: Size<Pixels> = size(px(20.), px(34.));
/// 近づけたときの耳の幅。1行目が読める。
pub const EAR_OPEN: Pixels = px(150.);

/// 束の1枚。引き出す前の付箋が、右の端から顔を出したもの。
pub const LEAF: Size<Pixels> = size(px(56.), px(38.));
/// 束の1枚ごとの間。少しずつ重ねる。
pub const LEAF_STEP: Pixels = px(34.);
/// 束の下の余白。
pub const PILE_BOTTOM: Pixels = px(24.);

/// 左右の端からこの距離までで離すと、しまう。
const STOW_ZONE: Pixels = px(28.);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// しまった付箋の、端と、耳の上端の高さ。
#[derive(Clone, Copy)]
pub struct Stowed {
    pub side: Side,
    pub y: Pixels,
    /// しまった順。あとからしまったほうが、先の耳を避ける。
    pub order: usize,
}

/// `size` のものの全体が見える位置。層のほうが小さければ、左上を優先する。
pub fn inside(at: Point<Pixels>, size: Size<Pixels>, area: Size<Pixels>) -> Point<Pixels> {
    point(
        at.x.clamp(px(0.), (area.width - size.width).max(px(0.))),
        at.y.clamp(px(0.), (area.height - size.height).max(px(0.))),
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

/// 束の上端の高さと、束の高さ。
pub fn pile(leaves: usize, area: Size<Pixels>) -> (Pixels, Pixels) {
    let height = LEAF_STEP * leaves.saturating_sub(1) as f32 + LEAF.height;
    (area.height - PILE_BOTTOM - height, height)
}

/// 耳が互いにも束にも重ならないよう、しまった高さから一番近い空きに置く。空きが無ければ重ねる。
/// 返すのは、付箋の id と、耳の場所。
pub fn ears(notes: &[Note], leaves: usize, area: Size<Pixels>) -> Vec<(usize, Stowed)> {
    let bottom = (area.height - EAR.height).max(px(0.));
    let mut taken: Vec<Stowed> = Vec::new();
    let mut placed = Vec::new();
    let mut stowed: Vec<_> = notes
        .iter()
        .filter_map(|note| note.stowed.map(|stowed| (note.id, stowed)))
        .collect();
    stowed.sort_by_key(|(_, stowed)| stowed.order);
    for (id, Stowed { side, y, order }) in stowed {
        let want = y.clamp(px(0.), bottom);
        let mut busy: Vec<_> = taken
            .iter()
            .filter(|ear| ear.side == side)
            .map(|ear| (ear.y, ear.y + EAR.height))
            .collect();
        if side == Side::Right && leaves > 0 {
            let (top, height) = pile(leaves, area);
            busy.push((top, top + height));
        }
        // 一番近い空きは、望みの高さか、ふさがった所のすぐ上かすぐ下。
        let y = busy
            .iter()
            .flat_map(|(from, to)| [*from - EAR.height, *to])
            .chain([want])
            .filter(|y| {
                *y >= px(0.)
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
