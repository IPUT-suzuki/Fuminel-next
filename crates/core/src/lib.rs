//! 作品のデータの形と、変更を重ね合わせる決まり。画面にも、ブラウザにも、通信にも依存しない。
//!
//! 文書は「本棚」が1つと、作品ごとに1つある。どちらも次の2つでできている。
//!
//! - 項目（[`Field`]）：章、話、作品、付箋などの、題名や並びや印
//! - 段落（[`Paragraph`]）：文
//!
//! どちらも、別々の端末で書いたら、あとからサーバーに届いたほうが残る。オフラインで書いている間にオンラインのほうが
//! 進んでいたら、書いた分は当てずに、丸ごとバージョン（[`Snapshot`]）に移す。
//!
//! 端末の中の写しは [`Replica`] が持ち、変更は [`Batch`] にまとめて、決まった順番で当てる。
//! どの端末でも同じ順番で当てるので、同じ中身になる。

mod batch;
mod draft;
mod order;
mod replica;
mod snapshot;
mod state;
mod text;

pub use batch::{Batch, Op};
pub use draft::Draft;
pub use order::Order;
pub use replica::{Deleted, Gap, MARK, Part, Replica, Spot, Unreadable};
pub use snapshot::{Snapshot, Why};
pub use state::{Field, Paragraph, Parent, State, Value};
pub use text::{Edit, Line, Mirror, edits};

/// 作品、章、話、段落、付箋、端末の番号。乱数で決めるので、つながっていない端末どうしでも重ならない。
pub type Id = u64;

/// 新しい番号。
pub fn new_id() -> Id {
    random()
}

/// 試験では、失敗をもう一度起こせるように、いつも同じ並びにする。
#[cfg(test)]
fn random() -> u64 {
    use std::cell::Cell;
    thread_local!(static STATE: Cell<u64> = const { Cell::new(0) });
    STATE.set(STATE.get().wrapping_add(0x9e37_79b9_7f4a_7c15));
    let mixed = STATE.get();
    let mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    mixed ^ (mixed >> 31)
}

#[cfg(not(test))]
fn random() -> u64 {
    // 乱数を出せない端末では、番号が重なって中身を壊すより、止まるほうがよい。
    getrandom::u64().expect("乱数を出せません")
}
