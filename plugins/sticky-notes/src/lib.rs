//! 公式プラグイン：付箋。画面の上に置いて、覚え書きを書く。
//!
//! 中身はまだ保存しない。アプリを開いている間だけ残る。

mod bin;
mod board;
mod fit;
mod place;
mod shelf;

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use egpui::{IconName, StickyNote, StickyNoteTone};
use fuminel_plugin::{Access, Contributions, Manifest, Plugin, RailItem, Tier, WorkId};
use gpui::{AnyElement, App, Pixels, Point, SharedString, Window, div, prelude::*, px};

use bin::Bin;
use board::Board;
use place::Stowed;
use shelf::Shelf;

static MANIFEST: Manifest = Manifest {
    id: "sticky-notes",
    name: "付箋",
    description: "画面の好きな所に貼る覚え書きです。いまは、再読み込みすると消えます。",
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

/// 付箋1枚の中身。
struct Note {
    id: usize,
    tone: StickyNoteTone,
    text: SharedString,
    /// 窓の左上からの位置。
    /// しまっている間も、出したときに戻る場所として残す。
    position: Point<Pixels>,
    stowed: Option<Stowed>,
    /// ゴミ箱に入っている。
    trashed: bool,
}

/// 後ろのものほど手前に出す。
type Notes = Rc<RefCell<Vec<Note>>>;

#[derive(Default)]
pub struct StickyNotes {
    works: RefCell<HashMap<WorkId, Notes>>,
}

impl Plugin for StickyNotes {
    fn manifest(&self) -> &'static Manifest {
        &MANIFEST
    }

    fn activate(
        &self,
        work: WorkId,
        access: Access,
        window: &mut Window,
        cx: &mut App,
    ) -> Contributions {
        let editable = access == Access::Full;
        let notes = self.works.borrow_mut().entry(work).or_default().clone();
        let board = cx.new(|cx| Board::new(notes, editable, window, cx));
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
            trash: Some(bin.into()),
        }
    }
}
