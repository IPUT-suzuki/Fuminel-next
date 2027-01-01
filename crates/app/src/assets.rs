//! 画面で使う絵。egpui に無いアイコンだけを足す。

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

pub(crate) const FOLDER_OPEN: &str = "fuminel/icons/folder-open.svg";
pub(crate) const KEYBOARD: &str = "fuminel/icons/keyboard.svg";
pub(crate) const LOGO_CURSOR: &str = "fuminel/icons/logo-cursor.svg";
pub(crate) const LOGO_LINES: &str = "fuminel/icons/logo-lines.svg";
pub(crate) const MATERIAL: &str = "fuminel/icons/material.svg";
pub(crate) const PENCIL: &str = "fuminel/icons/pencil.svg";
pub(crate) const PANEL_RIGHT: &str = "fuminel/icons/panel-right.svg";
pub(crate) const PUZZLE: &str = "fuminel/icons/puzzle.svg";
pub(crate) const REDO: &str = "fuminel/icons/redo.svg";
pub(crate) const TEMPLATE: &str = "fuminel/icons/template.svg";
pub(crate) const TEXT_HORIZONTAL: &str = "fuminel/icons/text-horizontal.svg";
pub(crate) const TEXT_VERTICAL: &str = "fuminel/icons/text-vertical.svg";

/// 端末ごとの入口が、gpui の `with_assets` に渡す。
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match path {
            FOLDER_OPEN => Ok(Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/folder-open.svg"
            )))),
            KEYBOARD => Ok(Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/keyboard.svg"
            )))),
            LOGO_CURSOR => Ok(Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/logo-cursor.svg"
            )))),
            LOGO_LINES => Ok(Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/logo-lines.svg"
            )))),
            MATERIAL => Ok(Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/material.svg"
            )))),
            PENCIL => Ok(Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/pencil.svg"
            )))),
            PANEL_RIGHT => Ok(Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/panel-right.svg"
            )))),
            PUZZLE => Ok(Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/puzzle.svg"
            )))),
            REDO => Ok(Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/redo.svg"
            )))),
            TEMPLATE => Ok(Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/template.svg"
            )))),
            TEXT_HORIZONTAL => Ok(Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/text-horizontal.svg"
            )))),
            TEXT_VERTICAL => Ok(Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/text-vertical.svg"
            )))),
            _ => egpui::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        egpui::Assets.list(path)
    }
}
