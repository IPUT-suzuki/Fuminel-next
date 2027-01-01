//! 名前を変える欄。目次の章と話、資料、本棚の作品で、名前のあった所に出す。

use egpui::{InlineField, TextInput, TextInputEvent};
use gpui::{Context, Entity, FocusHandle, SharedString, Subscription, Window, div, prelude::*, px};

pub(crate) struct Rename<K> {
    /// 名前を変えているもの。
    pub target: K,
    input: Entity<TextInput>,
    /// 欄を開く前に焦点があった所。
    before: Option<FocusHandle>,
    _events: Subscription,
}

/// 欄を閉じるときに、`keep` なら書いた名前にし、`back` なら焦点を元の所へ戻す。
type End<V> = fn(&mut V, keep: bool, back: bool, &mut Window, &mut Context<V>);

impl<K> Rename<K> {
    /// 欄を開き、中の名前を選んで焦点を移す。`shown` は、名前が空のときに薄く出す。
    pub fn start<V: 'static>(
        target: K,
        title: String,
        shown: SharedString,
        end: End<V>,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        let before = window.focused(cx);
        let input = cx.new(|cx| {
            let mut input = TextInput::new(window, cx)
                .default_value(title)
                .placeholder(shown)
                .text_size(px(13.));
            input.select_all(cx);
            input.focus(window, cx);
            input
        });
        let events = cx.subscribe_in(&input, window, move |view, _, event, window, cx| {
            let (keep, back) = match event {
                TextInputEvent::Enter => (true, true),
                TextInputEvent::Blur => (true, false),
                TextInputEvent::Escape => (false, true),
                _ => return,
            };
            end(view, keep, back, window, cx);
        });
        Self {
            target,
            input,
            before,
            _events: events,
        }
    }

    /// 名前の代わりに出す欄。枠の分だけ左に出し、字の位置を名前とそろえる。
    pub fn field(&self) -> impl IntoElement + use<K> {
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .ml(px(-5.))
            .mr(px(5.))
            .child(InlineField::new(&self.input))
    }

    /// 書いた名前。
    pub fn title<V>(&self, cx: &Context<V>) -> String {
        self.input.read(cx).value().trim().to_owned()
    }

    /// 欄を閉じたあと、開く前の所へ焦点を戻さない。
    pub fn forget_before(&mut self) {
        self.before = None;
    }

    /// 焦点を、欄を開く前の所へ戻す。
    pub fn give_back<V>(self, window: &mut Window, cx: &mut Context<V>) {
        match self.before {
            Some(before) => window.focus(&before, cx),
            None => egpui::focus::leave(window, cx),
        }
    }
}
