//! 公式プラグイン：付箋。画面の上に置いて、覚え書きを書く。

mod bin;
mod board;
mod fit;
mod note;
mod place;
mod shelf;

use std::rc::Rc;

use egpui::{IconName, StickyNote, StickyNoteTone};
use fuminel_plugin::{Access, Contributions, Items, Manifest, Plugin, RailItem, Tier};
use gpui::{AnyElement, App, Window, div, prelude::*, px};

use bin::Bin;
use board::Board;
use shelf::Shelf;

static MANIFEST: Manifest = Manifest {
    id: "sticky-notes",
    name: "付箋",
    description: "画面の好きな所に貼る覚え書きです。",
    icon: IconName::StickyNote,
    cover,
    tier: Tier::Free,
};

/// 重なった3枚の付箋。
fn cover() -> AnyElement {
    let notes = [
        (StickyNoteTone::Blue, 9., 14.),
        (StickyNoteTone::Pink, 23., 7.),
        (StickyNoteTone::Yellow, 37., 14.),
    ];
    div()
        .relative()
        .size_full()
        .children(notes.map(|(tone, left, top)| {
            StickyNote::new(("cover", tone as usize), tone)
                .absolute()
                .left(px(left))
                .top(px(top))
                .size(px(24.))
                .rounded(px(4.))
                .shadow_sm()
        }))
        .into_any_element()
}

pub struct StickyNotes;

impl Plugin for StickyNotes {
    fn manifest(&self) -> &'static Manifest {
        &MANIFEST
    }

    fn activate(
        &self,
        items: Rc<dyn Items>,
        access: Access,
        window: &mut Window,
        cx: &mut App,
    ) -> Contributions {
        let editable = access == Access::Full;
        let board = cx.new(|cx| Board::new(items, editable, window, cx));
        let bin = cx.new(|cx| Bin::new(board.clone(), cx));
        let shelf = cx.new(|cx| Shelf::new(board.clone(), window, cx));
        Contributions {
            rail: vec![RailItem {
                id: "shelf",
                label: MANIFEST.name.into(),
                icon: MANIFEST.icon,
                panel: shelf.into(),
            }],
            overlay: Some(board.into()),
            removed: Some(bin.into()),
        }
    }
}
