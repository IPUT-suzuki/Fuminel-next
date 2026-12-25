//! 元に戻せない操作の前に、メールに届く番号で本人と確かめる窓の中身。

use std::{mem, time::Duration};

use egpui::{Button, ButtonSize, ButtonVariant, OTPInput};
use fuminel_crypto::pairing::DIGITS;
use fuminel_sync::login::LoginError;
use gpui::{Context, Entity, EventEmitter, FontWeight, Task, Window, div, prelude::*, px};

use crate::{
    cloud::Cloud,
    login,
    recovery::{actions, message, note},
};

/// 番号を送り直せるようになるまでの長さ。
const RESEND: Duration = Duration::from_secs(60);

/// 本人と確かめられた。
pub(super) struct Proven;

/// 本人と確かめるのをやめる。
pub(super) struct Stopped;

pub(super) struct Prove {
    cloud: Entity<Cloud>,
    email: String,
    code: Entity<OTPInput>,
    /// 確かめたあとにすること。ボタンの名前になる。
    label: &'static str,
    variant: ButtonVariant,
    error: Option<LoginError>,
    /// 番号を送り終えた。
    sent: bool,
    /// 次に描くときに、番号の欄の初めへ焦点を移す。
    focus: bool,
    /// 番号を送っているか、確かめている。
    asking: Option<Task<()>>,
    /// 送り直せるようになるのを待っている。
    waiting: Option<Task<()>>,
}

impl EventEmitter<Proven> for Prove {}
impl EventEmitter<Stopped> for Prove {}

impl Prove {
    pub fn new(
        cloud: Entity<Cloud>,
        label: &'static str,
        variant: ButtonVariant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = cx.weak_entity();
        let code = cx.new(|cx| {
            OTPInput::new(window, cx)
                .length(DIGITS)
                .auto_focus(true)
                .on_submit(move |_, _, cx| {
                    let this = this.clone();
                    // 欄の仕事が終わってから、欄を読む。
                    cx.defer(move |cx| {
                        let _ = this.update(cx, |prove, cx| prove.enter(cx));
                    });
                })
        });
        cx.observe(&code, |_, _, cx| cx.notify()).detach();
        let mut prove = Self {
            email: cloud.read(cx).email().to_owned(),
            cloud,
            code,
            label,
            variant,
            error: None,
            sent: false,
            focus: false,
            asking: None,
            waiting: None,
        };
        prove.send(cx);
        prove
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let request = self.cloud.read(cx).login().0.send_code(&self.email);
        self.error = None;
        self.asking = Some(cx.spawn(async move |prove, cx| {
            let sent = login::ask(request, cx).await;
            let _ = prove.update(cx, |prove, cx| {
                prove.asking = None;
                prove.error = sent.err();
                if prove.error.is_none() {
                    (prove.sent, prove.focus) = (true, true);
                    prove.wait(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn wait(&mut self, cx: &mut Context<Self>) {
        let timer = cx.background_executor().timer(RESEND);
        self.waiting = Some(cx.spawn(async move |prove, cx| {
            timer.await;
            let _ = prove.update(cx, |prove, cx| {
                prove.waiting = None;
                cx.notify();
            });
        }));
    }

    fn enter(&mut self, cx: &mut Context<Self>) {
        let code = self.code.read(cx).code();
        if code.len() < DIGITS || self.asking.is_some() {
            return;
        }
        let request = self.cloud.read(cx).login().0.enter_code(&self.email, &code);
        self.error = None;
        self.asking = Some(cx.spawn(async move |prove, cx| {
            let entered = login::again(request, cx).await;
            let _ = prove.update(cx, |prove, cx| {
                prove.asking = None;
                match entered {
                    Ok(session) => {
                        prove.cloud.update(cx, |cloud, cx| cloud.prove(session, cx));
                        cx.emit(Proven);
                    }
                    Err(error) => {
                        (prove.error, prove.focus) = (Some(error), true);
                        prove.code.update(cx, |code, cx| code.set_value("", cx));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for Prove {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if mem::take(&mut self.focus) {
            self.code.update(cx, |code, cx| code.focus(window, cx));
        }
        let busy = self.asking.is_some();
        let button = |id: &'static str, label, variant| {
            Button::new(id)
                .label(label)
                .size(ButtonSize::Sm)
                .variant(variant)
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("メールの番号で確かめます"),
            )
            .child(note(
                format!(
                    "ご本人の操作かを確かめるために、{} に6桁の番号を{}。",
                    self.email,
                    if self.sent {
                        "送りました"
                    } else {
                        "送ります"
                    }
                ),
                cx,
            ))
            .child(
                div()
                    .py(px(4.))
                    .flex()
                    .justify_center()
                    .child(self.code.clone()),
            )
            .children(
                self.error
                    .map(|error| message("prove-error", error.to_string())),
            )
            .child(
                actions()
                    .child(
                        button("stop-proving", "やめる", ButtonVariant::Outline)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Stopped))),
                    )
                    .child(
                        button("send-again", "もう一度送る", ButtonVariant::Outline)
                            .disabled(busy || self.waiting.is_some())
                            .on_click(cx.listener(|prove, _, _, cx| prove.send(cx))),
                    )
                    .child(
                        button("prove", self.label, self.variant)
                            .disabled(busy || self.code.read(cx).code().len() < DIGITS)
                            .on_click(cx.listener(|prove, _, _, cx| prove.enter(cx))),
                    ),
            )
    }
}
