//! 画面で使う絵。egpui に無いアイコンだけを足す。

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

pub(crate) const PENCIL: &str = "fuminel/icons/pencil.svg";
pub(crate) const PANEL_RIGHT: &str = "fuminel/icons/panel-right.svg";

/// 端末ごとの入口が、gpui の `with_assets` に渡す。
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match path {
            PENCIL => Ok(Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/pencil.svg"
            )))),
            PANEL_RIGHT => Ok(Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/panel-right.svg"
            )))),
            _ => egpui::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        egpui::Assets.list(path)
    }
}
