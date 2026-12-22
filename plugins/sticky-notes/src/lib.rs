//! 公式プラグイン：付箋。画面の上に置いて、覚え書きを書く。
//!
//! 中身はまだ保存しない。アプリを開いている間だけ残る。

mod bin;
mod board;
mod fit;
mod place;
mod shelf;

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use egpui::{IconName, StickyNoteTone};
use fuminel_plugin::{Access, Contributions, Manifest, Plugin, RailItem, Tier, WorkId};
use gpui::{App, AppContext, Pixels, Point, SharedString, Window};

use bin::Bin;
use board::Board;
use place::Stowed;
use shelf::Shelf;

static MANIFEST: Manifest = Manifest {
    id: "sticky-notes",
    name: "付箋",
    description: "右下か、帯から開く一覧にある束から付箋を引き出して、覚え書きを書きます。左右の端に寄せると、しまえます。ゴミ箱に入れても、戻せます。いまは、再読み込みすると消えます。",
    icon: IconName::StickyNote,
    tier: Tier::Free,
};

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
