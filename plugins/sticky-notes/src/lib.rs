//! 公式プラグイン：付箋。画面の上に置いて、覚え書きを書く。
//!
//! 中身はまだ保存しない。アプリを開いている間だけ残る。

mod board;
mod place;

use std::{cell::RefCell, rc::Rc};

use egpui::IconName;
use fuminel_plugin::{Access, Contributions, Manifest, Plugin, RailItem, Tier};
use gpui::{App, AppContext, Pixels, Point, SharedString, Window};

use board::Board;
use place::Stowed;

static MANIFEST: Manifest = Manifest {
    id: "sticky-notes",
    name: "付箋",
    description: "右下の束から付箋を引き出して、覚え書きを書きます。左右の端に寄せると、しまえます。いまは、再読み込みすると消えます。",
    icon: IconName::FileText,
    tier: Tier::Free,
};

/// 付箋の紙の色。
struct Paper {
    face: u32,
    line: u32,
}

/// 束に並べる順。
static PAPERS: [Paper; 5] = [
    Paper {
        face: 0xfdeeb0,
        line: 0xe6cf78,
    },
    Paper {
        face: 0xffdce6,
        line: 0xeba3b9,
    },
    Paper {
        face: 0xd9e8ff,
        line: 0x9dbcea,
    },
    Paper {
        face: 0xd9f2dc,
        line: 0x9bcfa1,
    },
    Paper {
        face: 0xe8dcff,
        line: 0xb8a1e6,
    },
];

/// 付箋1枚の中身。
struct Note {
    id: usize,
    paper: &'static Paper,
    text: SharedString,
    /// 重ねる層の左上からの位置。
    /// しまっている間も、出したときに戻る場所として残す。
    position: Point<Pixels>,
    stowed: Option<Stowed>,
}

/// 後ろのものほど手前に出す。
type Notes = Rc<RefCell<Vec<Note>>>;

#[derive(Default)]
pub struct StickyNotes {
    notes: Notes,
}

impl Plugin for StickyNotes {
    fn manifest(&self) -> &'static Manifest {
        &MANIFEST
    }

    fn activate(&self, access: Access, window: &mut Window, cx: &mut App) -> Contributions {
        let editable = access == Access::Full;
        let notes = self.notes.clone();
        let board = cx.new(|cx| Board::new(notes, editable, window, cx));
        let mut rail = Vec::new();
        if editable {
            let board = board.clone();
            rail.push(RailItem {
                id: "add",
                label: "付箋を足す".into(),
                icon: MANIFEST.icon,
                on_click: Rc::new(move |window, cx| {
                    board.update(cx, |board, cx| board.add(window, cx));
                }),
            });
        }
        Contributions {
            rail,
            overlay: Some(board.into()),
        }
    }
}
