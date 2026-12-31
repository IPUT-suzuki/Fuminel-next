//! Fuminel の画面の枠。OS にもブラウザにも依存しない。
//!
//! 端末ごとの入口（`apps/*`）が、gpui を起動して [`open`] を呼ぶ。

mod activity;
mod assets;
mod cloud;
mod contents;
mod desk;
mod display;
mod document;
mod editor;
mod frame;
mod gate;
mod host;
mod images;
mod items;
mod library;
mod login;
mod logo;
mod look;
mod materials;
mod notices;
mod openings;
mod outline;
mod page;
mod paper;
mod plugins;
mod qr;
mod rare;
mod recovery;
mod remains;
mod rename;
mod root;
mod scroll;
mod settings;
mod shell;
mod shortcuts;
mod status;
mod table;
mod tree;
mod typeset;
mod versions;
mod vertical;

use std::rc::Rc;

use fuminel_plugin::Plugin;
use gpui::{App, AppContext, Task, WindowOptions};

use root::{Root, Start};
use shortcuts::Shortcuts;
use status::Online;

pub use assets::Assets;
pub use host::{FontRequest, Host, Line, Picked, ReadRequest, Request, WriteRequest, Written};
pub use paper::receive_image;

/// 同梱するプラグイン。足すときはここに並べる。
fn plugins() -> Vec<Rc<dyn Plugin>> {
    vec![Rc::new(fuminel_sticky_notes::StickyNotes)]
}

/// ネットワークにつながっているかを伝える。伝えなければ、つながっているものとして扱う。
pub fn set_online(online: bool, cx: &mut App) {
    cx.set_global(Online(online));
    // 起動の途中には、まだ設定を読んでいない。
    if online && cx.has_global::<display::Display>() {
        display::load_fonts(cx);
    }
    if let Some(cloud) = cloud::get(cx) {
        cloud.update(cx, |cloud, cx| cloud.set_online(online, cx));
    }
}

/// 画面が見えているかを伝える。隠れたら、まだ残していない変更を残し、クラウドにも送り始める。返したものを待つ。
pub fn set_visible(visible: bool, cx: &mut App) -> Vec<WriteRequest> {
    if let Some(cloud) = cloud::get(cx) {
        cloud.update(cx, |cloud, cx| {
            if !visible {
                cloud.push_all(cx).detach();
            }
            cloud.set_visible(visible, cx);
        });
    }
    match visible {
        true => {
            document::check(cx);
            Vec::new()
        }
        false => document::flush(cx),
    }
}

/// まだ残していない変更を、すべてすぐに残し始める。画面を閉じる前や隠れたときに呼び、返したものを待つ。
pub fn flush(cx: &mut App) -> Vec<WriteRequest> {
    document::flush(cx)
}

/// 端末に残せていない。閉じると消えるので、閉じる前に確かめる。
pub fn is_failed(cx: &mut App) -> bool {
    document::is_failed(cx)
}

/// 同じ端末のほかの画面が、[`Host::jot`] で控えを残したことを伝える。
pub fn jotted(cx: &mut App) {
    document::pick_up(cx);
}

/// 同じ端末のほかの画面が [`Host::write`] で残したものを伝える。`before` は、残す前に `after` の所にあった中身。
pub fn written(parts: Vec<Written>, before: Option<Vec<u8>>, cx: &mut App) {
    images::written(&parts, cx);
    document::written(parts, before, cx);
}

/// 同じ端末のほかの画面が、[`Host::save`] で設定を残したことを伝える。
pub fn setting_changed(key: &str, cx: &mut App) {
    // 起動の途中には、まだ設定を読んでいない。
    if !cx.has_global::<Shortcuts>() {
        return;
    }
    match key {
        display::KEY => display::reload(cx),
        shortcuts::KEY => shortcuts::init(cx),
        plugins::ENABLED => cx.set_global(plugins::Switched),
        _ if key.starts_with(cloud::SEEN) => {
            if let Some(cloud) = cloud::get(cx) {
                cloud.update(cx, |cloud, cx| cloud.compare_recovery(cx));
            }
        }
        _ if key.starts_with(cloud::KNOWN) => {
            if let Some(cloud) = cloud::get(cx) {
                cloud.update(cx, |cloud, cx| cloud.compare_devices(cx));
            }
        }
        _ => return,
    }
    cx.refresh_windows();
}

/// 窓を開く。
pub fn open(host: impl Host + 'static, cx: &mut App) -> Task<gpui::Result<()>> {
    egpui::init(cx);
    host::set(Rc::new(host), cx);
    rare::init(cx);
    images::init(cx);
    // 字を打つ所の、右クリックのメニュー。本文を明朝にしても、ほかのメニューと同じ書体で出す。
    cx.set_global(egpui::TextMenu {
        cut: "切り取り".into(),
        copy: "コピー".into(),
        paste: "貼り付け".into(),
        select_all: "すべて選択".into(),
        font: Some(rare::full_font(display::Face::Gothic, cx)),
    });
    cx.set_global(egpui::PageWords {
        text: "文章".into(),
        show_more: "もっと見る".into(),
        heading: "見出し".into(),
        heading_1: "見出し（大）".into(),
        heading_2: "見出し（中）".into(),
        heading_3: "見出し（小）".into(),
        bullet: "箇条書き".into(),
        numbered: "番号つき".into(),
        todo: "チェック".into(),
        quote: "引用".into(),
        divider: "区切り線".into(),
        property: "項目（名前と中身）".into(),
        add_column: "右に列を追加".into(),
        flatten: "縦に並べる".into(),
        below_columns: "段組みの下に追加".into(),
        move_before: "前へ移動".into(),
        move_after: "後ろへ移動".into(),
        add_property: "項目".into(),
        widths: ["幅  ¼", "幅  ½", "幅  ¾", "幅  全体"].map(Into::into),
        part_name: "項目名".into(),
        part_value: "ここに入力".into(),
        table: "表".into(),
        image: "画像".into(),
        insert_image: "ここに画像を挿入".into(),
        image_caption: "画像の説明".into(),
        replace_image: "画像を変更".into(),
        crop_image: "切り抜き".into(),
        free_crop: "自由".into(),
        reset_crop: "元に戻す".into(),
        cancel_crop: "キャンセル".into(),
        apply_crop: "確定".into(),
        turn_into: "種類を変える".into(),
        duplicate: "複製".into(),
        delete: "削除".into(),
        row_above: "上に行を足す".into(),
        row_below: "下に行を足す".into(),
        column_left: "左に列を足す".into(),
        column_right: "右に列を足す".into(),
        delete_row: "行を削除".into(),
        delete_column: "列を削除".into(),
        text_to_hint: "薄い案内にする".into(),
        hint_to_text: "案内を文に戻す".into(),
    });
    display::init(cx);
    shortcuts::init(cx);
    cx.spawn(async move |cx| {
        let start = Start::read(cx)
            .await
            .map_err(gpui::private::anyhow::Error::msg)?;
        let opening = cx.update(|cx| {
            cx.open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| Root::new(start, window, cx))
            })
        });
        opening.await?;
        host::ask_to_last(cx);
        Ok(())
    })
}
