//! キーで呼べる操作と、その割り当て。端末ごとに覚える。

use gpui::{App, Global, Keystroke};

use crate::host;

pub(crate) const KEY: &str = "shortcuts";

/// キーで呼べる操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    AddEpisode,
    AddChapter,
    NextEpisode,
    PreviousEpisode,
    CloseTab,
    Split,
    Turn,
    Search,
    LeftSide,
    RightSide,
    Library,
    Settings,
}

/// 執筆画面だけで使う操作。
pub(crate) const WRITING: [Command; 7] = [
    Command::AddEpisode,
    Command::AddChapter,
    Command::NextEpisode,
    Command::PreviousEpisode,
    Command::CloseTab,
    Command::Split,
    Command::Turn,
];

/// 画面を動かす操作。
pub(crate) const SCREEN: [Command; 5] = [
    Command::Search,
    Command::LeftSide,
    Command::RightSide,
    Command::Library,
    Command::Settings,
];

impl Command {
    /// 残すときの名前と、画面に出す名前と、はじめのキー。
    fn parts(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::AddEpisode => ("add-episode", "話を追加", "secondary-enter"),
            Self::AddChapter => ("add-chapter", "章を追加", "secondary-shift-enter"),
            Self::NextEpisode => ("next-episode", "次の話へ", "secondary-]"),
            Self::PreviousEpisode => ("previous-episode", "前の話へ", "secondary-["),
            // ブラウザは Ctrl+W をページに渡さない。
            Self::CloseTab if cfg!(target_family = "wasm") => ("close-tab", "タブを閉じる", ""),
            Self::CloseTab => ("close-tab", "タブを閉じる", "secondary-w"),
            Self::Split => ("split", "左右に分割", "secondary-\\"),
            Self::Turn => ("turn", "縦書きと横書きの切り替え", "secondary-e"),
            Self::Search => ("search", "検索欄へ", "secondary-shift-f"),
            Self::LeftSide => ("left-side", "左のサイドバーの開け閉め", "secondary-b"),
            Self::RightSide => (
                "right-side",
                "右のサイドバーの開け閉め",
                "secondary-shift-b",
            ),
            Self::Library => ("library", "本棚へ", "secondary-o"),
            Self::Settings => ("settings", "設定の開け閉め", "secondary-,"),
        }
    }

    pub fn id(self) -> &'static str {
        self.parts().0
    }

    pub fn name(self) -> &'static str {
        self.parts().1
    }

    pub fn all() -> impl Iterator<Item = Self> {
        WRITING.into_iter().chain(SCREEN)
    }
}

/// 押すキーの組。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Keys {
    /// macOS では ⌘、ほかでは Ctrl。
    secondary: bool,
    /// macOS の control。ほかでは Windows キーなど。
    other: bool,
    alt: bool,
    shift: bool,
    key: String,
}

impl Keys {
    pub fn pressed(keystroke: &Keystroke, cx: &App) -> Self {
        let modifiers = keystroke.modifiers;
        Self {
            secondary: modifiers.secondary(cx),
            other: if cx.platform_info().is_mac() {
                modifiers.control
            } else {
                modifiers.platform
            },
            alt: modifiers.alt,
            shift: modifiers.shift,
            key: keystroke.key.clone(),
        }
    }

    fn read(saved: &str) -> Option<Self> {
        let mut keys = Self {
            secondary: false,
            other: false,
            alt: false,
            shift: false,
            key: String::new(),
        };
        let mut rest = saved;
        loop {
            let (held, after) = match rest.split_once('-') {
                Some(("secondary", after)) => (&mut keys.secondary, after),
                Some(("other", after)) => (&mut keys.other, after),
                Some(("alt", after)) => (&mut keys.alt, after),
                Some(("shift", after)) => (&mut keys.shift, after),
                _ => break,
            };
            *held = true;
            rest = after;
        }
        keys.key = rest.to_owned();
        (!rest.is_empty()).then_some(keys)
    }

    fn write(&self) -> String {
        let mut out = String::new();
        for (held, name) in [
            (self.secondary, "secondary-"),
            (self.other, "other-"),
            (self.alt, "alt-"),
            (self.shift, "shift-"),
        ] {
            if held {
                out.push_str(name);
            }
        }
        out + &self.key
    }

    /// 一緒に押すキーが無ければ、キーの名前。
    pub fn plain(&self) -> Option<&str> {
        let held = self.secondary || self.other || self.alt || self.shift;
        (!held).then_some(&self.key)
    }

    /// 割り当てられなければ、その理由。キーの名前は、使っている端末に合わせる。
    pub fn refused(&self, mac: bool) -> Option<&'static str> {
        let function = self
            .key
            .strip_prefix('f')
            .is_some_and(|n| n.parse::<u8>().is_ok());
        if !(self.secondary || self.other || self.alt || function) {
            return Some(if mac {
                "⌘ や Option と一緒に押してください。"
            } else {
                "Ctrl や Alt と一緒に押してください。"
            });
        }
        let editing = matches!(
            self.key.as_str(),
            "left" | "right" | "up" | "down" | "home" | "end" | "backspace" | "delete" | "tab"
        ) || self.secondary
            && !self.alt
            && matches!(self.key.as_str(), "a" | "c" | "v" | "x" | "y" | "z");
        editing.then_some("文字の編集で使うキーは選べません。")
    }

    /// 画面に出す名前。
    pub fn label(&self, mac: bool) -> String {
        let names = if mac {
            ["⌘", "Control", "Option", "Shift"]
        } else {
            ["Ctrl", "Win", "Alt", "Shift"]
        };
        let held = [self.secondary, self.other, self.alt, self.shift];
        let key = match self.key.as_str() {
            "enter" => "Enter".to_owned(),
            "escape" => "Esc".to_owned(),
            "space" => "Space".to_owned(),
            "pageup" => "PageUp".to_owned(),
            "pagedown" => "PageDown".to_owned(),
            "insert" => "Insert".to_owned(),
            key => key.to_uppercase(),
        };
        names
            .into_iter()
            .zip(held)
            .filter(|(_, held)| *held)
            .map(|(name, _)| name.to_owned())
            .chain([key])
            .collect::<Vec<_>>()
            .join(" + ")
    }
}

/// 操作ごとのキー。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shortcuts(Vec<(Command, Option<Keys>)>);

impl Global for Shortcuts {}

/// 残してあるキーを読む。
pub(crate) fn init(cx: &mut App) {
    let saved = host::get(cx).load(KEY).unwrap_or_default();
    cx.set_global(Shortcuts::read(&saved));
}

/// キーを変えて、残す。
pub(crate) fn change(cx: &mut App, edit: impl FnOnce(&mut Shortcuts)) {
    edit(cx.global_mut());
    host::get(cx).save(KEY, &Shortcuts::get(cx).write());
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self(
            Command::all()
                .map(|command| (command, Keys::read(command.parts().2)))
                .collect(),
        )
    }
}

impl Shortcuts {
    pub fn get(cx: &App) -> &Self {
        cx.global()
    }

    /// はじめのキーから変えたものだけを、1行に1つずつ残す。
    fn write(&self) -> String {
        let changed = self.0.iter().zip(Self::default().0);
        changed
            .filter(|((_, keys), (_, first))| keys != first)
            .map(|((command, keys), _)| {
                let keys = keys.as_ref().map(Keys::write).unwrap_or_default();
                format!("{}={keys}\n", command.id())
            })
            .collect()
    }

    fn read(saved: &str) -> Self {
        let mut shortcuts = Self::default();
        for (id, keys) in saved.lines().filter_map(|line| line.split_once('=')) {
            if let Some(command) = Command::all().find(|command| command.id() == id) {
                shortcuts.set(command, Keys::read(keys));
            }
        }
        shortcuts
    }

    pub fn of(&self, command: Command) -> Option<&Keys> {
        let (_, keys) = self.0.iter().find(|(each, _)| *each == command)?;
        keys.as_ref()
    }

    pub fn find(&self, pressed: &Keys) -> Option<Command> {
        self.0
            .iter()
            .find(|(_, keys)| keys.as_ref() == Some(pressed))
            .map(|(command, _)| *command)
    }

    /// キーを替える。同じキーのほかの操作からは外す。
    pub fn set(&mut self, command: Command, keys: Option<Keys>) {
        for (each, held) in &mut self.0 {
            if *each == command {
                held.clone_from(&keys);
            } else if keys.is_some() && *held == keys {
                *held = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_what_changed() {
        let first = Shortcuts::default();
        assert_eq!(first.write(), "");
        let mut changed = first.clone();
        changed.set(Command::Turn, Keys::read("secondary-alt--"));
        // 本棚のキーを設定に移すと、本棚からは外れる。
        changed.set(Command::Settings, first.of(Command::Library).cloned());
        assert_eq!(changed.of(Command::Library), None);
        assert_eq!(
            changed.of(Command::Turn).unwrap().label(false),
            "Ctrl + Alt + -"
        );
        assert_eq!(Shortcuts::read(&changed.write()), changed);
    }

    #[test]
    fn first_keys_are_all_different_and_allowed() {
        let shortcuts = Shortcuts::default();
        for command in Command::all() {
            if let Some(keys) = shortcuts.of(command) {
                assert_eq!(shortcuts.find(keys), Some(command));
                assert_eq!(keys.refused(false), None);
            }
        }
    }
}
