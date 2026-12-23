//! 「ショートカット」の中身。

use egpui::{Button, ButtonSize, ButtonVariant, SettingGroup, SettingRow};
use gpui::{AnyElement, Context, div, prelude::*, px};

use super::Settings;
use crate::shortcuts::{self, Command, Keys, Shortcuts};

/// キーの入力を待っている操作。押したキーが使えなければ、その理由も持つ。
pub(super) struct Recording {
    command: Command,
    refused: Option<&'static str>,
}

impl Settings {
    pub(super) fn shortcuts_page(&self, two_columns: bool, cx: &mut Context<Self>) -> AnyElement {
        let mut group = |name: &'static str, commands: &[Command]| {
            let rows: Vec<_> = commands
                .iter()
                .map(|command| self.shortcut_row(*command, cx))
                .collect();
            SettingGroup::new(name).rows(rows)
        };
        let (writing, screen) = (
            group("執筆", &shortcuts::WRITING),
            group("画面", &shortcuts::SCREEN),
        );
        let changed = *Shortcuts::get(cx) != Shortcuts::default();
        div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(
                div()
                    .grid()
                    .grid_cols(if two_columns { 2 } else { 1 })
                    .gap(px(18.))
                    .child(writing)
                    .child(screen),
            )
            .child(
                div().flex().child(
                    Button::new("reset-shortcuts")
                        .label("はじめのキーに戻す")
                        .size(ButtonSize::Sm)
                        .variant(ButtonVariant::Outline)
                        .disabled(!changed)
                        .on_click(cx.listener(|settings, _, _, cx| {
                            settings.recording = None;
                            shortcuts::change(cx, |shortcuts| *shortcuts = Shortcuts::default());
                            cx.notify();
                        })),
                ),
            )
            .into_any_element()
    }

    fn shortcut_row(&self, command: Command, cx: &mut Context<Self>) -> SettingRow {
        let recording = self
            .recording
            .as_ref()
            .filter(|recording| recording.command == command);
        let mac = cx.platform_info().is_mac();
        let label = match (recording, Shortcuts::get(cx).of(command)) {
            (Some(_), _) => "キーを入力".to_owned(),
            (None, Some(keys)) => keys.label(mac),
            (None, None) => "なし".to_owned(),
        };
        let row = SettingRow::new(command.name()).control(
            Button::new(command.id())
                .label(label)
                .size(ButtonSize::Sm)
                .variant(match recording {
                    Some(_) => ButtonVariant::Primary,
                    None => ButtonVariant::Outline,
                })
                .on_click(cx.listener(move |settings, _, window, cx| {
                    let waiting = settings.recording.take();
                    if waiting.is_none_or(|recording| recording.command != command) {
                        settings.recording = Some(Recording {
                            command,
                            refused: None,
                        });
                    }
                    // Enter や Space が、このボタンを押すことにならないようにする。
                    window.focus(&settings.frame, cx);
                    cx.notify();
                })),
        );
        match recording {
            Some(recording) => row.description(
                recording
                    .refused
                    .unwrap_or("Esc でやめます。Backspace でキーを外します。"),
            ),
            None => row,
        }
    }

    /// 次に押すキーを、操作に割り当てるか。
    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    /// 待っている操作に、押したキーを割り当てる。
    pub fn record(&mut self, keys: Keys, cx: &mut Context<Self>) {
        let Some(recording) = &mut self.recording else {
            return;
        };
        let command = recording.command;
        cx.notify();
        let keys = match keys.plain() {
            Some("escape") => {
                self.recording = None;
                return;
            }
            Some("backspace" | "delete") => None,
            _ => {
                recording.refused = keys.refused(cx.platform_info().is_mac());
                if recording.refused.is_some() {
                    return;
                }
                Some(keys)
            }
        };
        self.recording = None;
        shortcuts::change(cx, |shortcuts| shortcuts.set(command, keys));
    }
}
