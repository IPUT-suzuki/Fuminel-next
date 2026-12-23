//! 「アカウント」の中身。

use egpui::{Button, ButtonSize, ButtonVariant, Icon, IconName, SettingGroup, SettingRow};
use gpui::{AnyElement, div, prelude::*, px};

/// アカウントの仮の画面。中身は見本で、ボタンは何もしない。
pub(super) fn page() -> AnyElement {
    let button = |id: &'static str, label: &'static str, variant: ButtonVariant| {
        Button::new(id)
            .label(label)
            .size(ButtonSize::Sm)
            .variant(variant)
    };
    div()
        .flex()
        .flex_col()
        .gap(px(18.))
        .child(
            SettingGroup::new("プロフィール").row(
                SettingRow::new("見本の名前")
                    .icon(Icon::new(IconName::CircleUserRound))
                    .description("mihon@example.com")
                    .control(button("edit-name", "変更", ButtonVariant::Outline)),
            ),
        )
        .child(
            SettingGroup::new("プラン").row(
                SettingRow::new("無料")
                    .icon(Icon::new(IconName::CreditCard))
                    .description("100MB のうち 12MB を使用中")
                    .control(button("plus", "Plus にする", ButtonVariant::Primary)),
            ),
        )
        .child(
            SettingGroup::new("ログイン中の端末")
                .row(SettingRow::new("Windows の Chrome").description("この端末"))
                .row(
                    SettingRow::new("iPhone の Safari")
                        .description("最後に使った日：昨日")
                        .control(button(
                            "sign-out-device",
                            "ログアウト",
                            ButtonVariant::Outline,
                        )),
                ),
        )
        .child(
            SettingGroup::new("アカウントの操作")
                .row(
                    SettingRow::new("ログアウト")
                        .description("この端末では、作品を開けなくなります。")
                        .control(button("sign-out", "ログアウト", ButtonVariant::Outline)),
                )
                .row(
                    SettingRow::new("アカウントを削除")
                        .description("すべての作品が消えます。元に戻せません。")
                        .control(button("delete-account", "削除", ButtonVariant::Destructive)),
                ),
        )
        .into_any_element()
}
