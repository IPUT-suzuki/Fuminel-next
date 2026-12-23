//! クラウドとの同期と、ログインの手順。
//!
//! 通信も、時計も、画面も持たない。届いたものを渡すと、送るものを返す。
//!
//! - [`Docs`]：開いている文書ごとに、変更を送り、届いた変更を当てる
//! - [`Identity`]：この端末の鍵。クラウドにつなぐ証明と、原稿の封に使う
//! - [`login`]：Supabase でのログイン

mod docs;
mod identity;
pub mod login;

pub use docs::{Docs, Trouble};
pub use identity::{Identity, LIBRARY, doc_of, new_device, recover};
