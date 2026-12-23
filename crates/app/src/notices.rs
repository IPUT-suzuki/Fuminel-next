//! 作業の面の下に出すお知らせと、そこから開く窓：新しい端末の承認、ぶつかった段落、同期できない理由。

use std::fmt::Display;

use egpui::{
    ActiveTheme, Alert, AlertDescription, AlertTitle, AlertTone, Button, ButtonSize, ButtonVariant,
    Dialog, Loader, OTPInput,
};
use fuminel_crypto::pairing::DIGITS;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FontWeight, SharedString, Subscription, Window,
    div, prelude::*, px,
};

use crate::{
    cloud::{self, Act, Cloud, Halt, LogInAgain, Stage},
    conflict, document,
    outline::{Outline, Revised},
    plugins::Plugins,
    recovery::{actions, message, note},
};

pub(crate) struct Notices {
    plugins: Entity<Plugins>,
    /// 開いている作品の目次。
    outline: Option<Entity<Outline>>,
    _outline: Option<Subscription>,
    /// 承認する番号を入力する欄。前の番号が違っていれば、作り直す。
    code: Option<(Stage, Entity<OTPInput>)>,
    /// ぶつかった段落を選ぶ窓を開いている。
    choosing: bool,
    /// いま出すわけのあるお知らせ。閉じたものも入る。
    current: Vec<SharedString>,
    /// 閉じたお知らせ。わけが無くなれば忘れ、次に起きたときはまた出す。
    dismissed: Vec<SharedString>,
}

impl EventEmitter<LogInAgain> for Notices {}

impl Notices {
    pub fn new(plugins: Entity<Plugins>) -> Self {
        Self {
            plugins,
            outline: None,
            _outline: None,
            code: None,
            choosing: false,
            current: Vec::new(),
            dismissed: Vec::new(),
        }
    }

    /// 執筆画面に出ている作品を合わせる。
    pub fn show(&mut self, outline: Option<Entity<Outline>>, cx: &mut Context<Self>) {
        if self.outline != outline {
            self._outline = outline
                .as_ref()
                .map(|outline| cx.subscribe(outline, |_, _, _: &Revised, cx| cx.notify()));
            self.outline = outline;
            self.choosing = false;
            cx.notify();
        }
    }

    /// 承認の窓か、ぶつかった段落を選ぶ窓を開いている。
    pub fn is_asking(&self, cx: &App) -> bool {
        self.choosing || cloud::get(cx).is_some_and(|cloud| cloud.read(cx).approving.is_some())
    }

    /// `id` は、中身の文が同じになりうるお知らせも見分けられるものにする。
    fn alert(
        &mut self,
        id: impl Display,
        tone: AlertTone,
        title: impl Into<SharedString>,
        text: impl Into<SharedString>,
        action: Option<Button>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (title, text) = (title.into(), text.into());
        let key = SharedString::from(format!("{id}/{title}{text}"));
        self.current.push(key.clone());
        if self.dismissed.contains(&key) {
            return None;
        }
        let id = key.clone();
        let dismiss = cx.listener(move |notices: &mut Self, _: &(), _, cx| {
            notices.dismissed.push(key.clone());
            cx.notify();
        });
        let alert = Alert::new(id)
            .tone(tone)
            .dismissible(true)
            .on_dismiss(move |window, cx| dismiss(&(), window, cx))
            .child(AlertTitle::new().child(title))
            .child(AlertDescription::new().child(text));
        let alert = match action {
            Some(action) => alert.action(action.size(ButtonSize::Sm)),
            None => alert,
        };
        Some(alert.into_any_element())
    }

    fn cloud_alerts(&mut self, cloud: &Entity<Cloud>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut alerts = Vec::new();
        let button = |id: &'static str, label: &'static str| Button::new(id).label(label);
        let state = cloud.read(cx);
        let (halt, full, trouble, late, replaced) = (
            state.halt(),
            state.is_full(),
            state.trouble(),
            state.is_scan_late(),
            state.is_recovery_replaced(),
        );
        let answering = state.approving_id();
        let asks: Vec<_> = state
            .asks
            .iter()
            .filter(|(request, _)| Some(request.id) != answering)
            .map(|(request, label)| (request.id, label.clone()))
            .collect();
        let strangers: Vec<_> = state
            .strangers()
            .map(|(id, label)| (id, label.to_owned()))
            .collect();
        for (id, label) in asks {
            let approve = cx.listener({
                let cloud = cloud.clone();
                move |_, _, _, cx| cloud.update(cx, |cloud, cx| cloud.approve(id, cx))
            });
            alerts.extend(self.alert(
                format!("ask-{id}"),
                AlertTone::Info,
                format!("「{label}」がログインしようとしています"),
                "ご自分の端末なら、確かめて承認してください。",
                Some(button("answer", "確かめる").on_click(approve)),
                cx,
            ));
        }
        for (id, label) in strangers {
            let known = cx.listener({
                let cloud = cloud.clone();
                move |_, _, _, cx| cloud.update(cx, |cloud, cx| cloud.know_device(id, cx))
            });
            alerts.extend(self.alert(
                format!("device-{id}"),
                AlertTone::Warning,
                format!("「{label}」が、このアカウントに加わりました"),
                "心当たりが無ければ、設定の「アカウント」でその端末を外し、復元コードを作り直してください。",
                Some(button("known", "自分の端末です").on_click(known)),
                cx,
            ));
        }
        if late {
            alerts.extend(self.alert(
                "late",
                AlertTone::Warning,
                "読んだ QR は、もう使えません",
                "新しい端末で、QR を出し直してください。",
                None,
                cx,
            ));
        }
        if replaced {
            let known = cx.listener({
                let cloud = cloud.clone();
                move |_, _, _, cx| cloud.update(cx, |cloud, cx| cloud.accept_recovery(cx))
            });
            alerts.extend(self.alert(
                "replaced",
                AlertTone::Warning,
                "復元コードが作り直されました",
                "心当たりが無ければ、設定の「アカウント」で知らない端末を外し、復元コードを作り直してください。",
                Some(button("known", "自分でした").on_click(known)),
                cx,
            ));
        }
        match halt {
            Some(Halt::Login) => {
                let again = button("log-in-again", "ログイン")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(LogInAgain)));
                alerts.extend(self.alert(
                    "ended",
                    AlertTone::Warning,
                    "ログインが切れました",
                    "書いたものは、この端末に残ります。ログインし直すと、同期が戻ります。",
                    Some(again),
                    cx,
                ));
            }
            Some(Halt::Outdated) => alerts.extend(self.alert(
                "outdated",
                AlertTone::Warning,
                "Fuminel が新しくなりました",
                "書いたものは、この端末に残っています。画面を読み直すと、同期が戻ります。",
                None,
                cx,
            )),
            Some(Halt::Unknown) => alerts.extend(self.alert(
                "unknown",
                AlertTone::Warning,
                "クラウドに、この端末の登録がありません",
                "書いたものと鍵は、この端末に残っています。しばらくしても戻らなければ、設定の「アカウント」で\
                 ログアウトし、ログインし直してください。",
                None,
                cx,
            )),
            None => {}
        }
        if full {
            alerts.extend(self.alert(
                "full",
                AlertTone::Warning,
                "クラウドの容量がいっぱいです",
                "書いたものは、この端末に残ります。空きができると、同期が戻ります。",
                None,
                cx,
            ));
        }
        if let Some(trouble) = trouble {
            alerts.extend(self.alert(
                "trouble",
                AlertTone::Danger,
                "同期できない作品があります",
                trouble.to_string(),
                None,
                cx,
            ));
        }
        alerts
    }

    fn work_alerts(
        &mut self,
        outline: &Entity<Outline>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut alerts = Vec::new();
        let count = conflict::count(outline, &self.plugins, cx);
        if count > 0 {
            let open = cx.listener(|notices, _, _, cx| {
                notices.choosing = true;
                cx.notify();
            });
            alerts.extend(self.alert(
                "conflict",
                AlertTone::Warning,
                "段落がぶつかりました",
                format!("{count}か所。どちらも残してあります。"),
                Some(Button::new("choose").label("くらべて選ぶ").on_click(open)),
                cx,
            ));
        }
        let locked = outline.read(cx).locked_elsewhere();
        if let Some(name) = locked {
            alerts.extend(self.alert(
                "locked",
                AlertTone::Info,
                format!("「{name}」がロックされました"),
                "ほかの端末からです。外すまで書き換えられません。",
                None,
                cx,
            ));
        }
        alerts
    }

    /// 承認の窓の中身。
    fn approval(
        &mut self,
        cloud: &Entity<Cloud>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let approving = cloud.read(cx).approving.as_ref()?;
        let (stage, label) = (approving.stage, approving.label.clone());
        let id = cloud.read(cx).approving_id()?;
        let act = |id: &'static str, label: &'static str, variant: ButtonVariant, act: Act| {
            let cloud = cloud.clone();
            Button::new(id)
                .label(label)
                .size(ButtonSize::Sm)
                .variant(variant)
                .on_click(move |_, _, cx| cloud.update(cx, |cloud, cx| act(cloud, cx)))
        };
        let deny = || {
            act(
                "deny",
                "承認しない",
                ButtonVariant::Outline,
                Box::new(move |cloud, cx| cloud.deny(id, cx)),
            )
        };
        let close = act(
            "close-approval",
            "閉じる",
            ButtonVariant::Primary,
            Box::new(|cloud, cx| cloud.close_approving(cx)),
        );
        let caution =
            "心当たりが無ければ、承認しないでください。承認した端末は、すべての作品を読めます。";
        let title = match stage {
            Stage::Approved => "承認しました",
            Stage::Failed | Stage::Taken => "承認できませんでした",
            _ => "新しい端末の承認",
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(label.clone());
        let body = match stage {
            Stage::Scan => body
                .child(note(
                    "新しい端末に出ている QR を、ログイン済みのスマホのカメラで読んでください。\
                     スマホが無ければ、新しい端末で「ほかの方法にする」を押し、番号を選んでください。",
                    cx,
                ))
                .child(note(caution, cx))
                .child(actions().child(deny()).child(close)),
            Stage::Wait | Stage::Sent => body
                .child(
                    div()
                        .py(px(12.))
                        .flex()
                        .justify_center()
                        .child(Loader::new("approving")),
                )
                .child(actions().child(deny())),
            Stage::Enter(left) => {
                let code = self.code_input(stage, cloud, window, cx);
                body.child(note("新しい端末に出ている、6桁の番号を入力してください。", cx))
                    .child(div().py(px(4.)).flex().justify_center().child(code))
                    .children(left.map(|left| {
                        message(
                            "wrong-code",
                            format!("番号が違います。あと{left}回入力できます。"),
                        )
                    }))
                    .child(note(caution, cx))
                    .child(actions().child(deny()))
            }
            Stage::Confirm => body
                .child(note(
                    "ご自分の新しい端末に出ている QR を、いま読んだときだけ承認してください。\
                     メールなどで届いたリンクから開いたなら、承認しないでください。",
                    cx,
                ))
                .child(note(caution, cx))
                .child(
                actions().child(deny()).child(act(
                    "approve",
                    "承認する",
                    ButtonVariant::Primary,
                    Box::new(|cloud, cx| cloud.confirm(None, cx)),
                )),
            ),
            Stage::Approved => body
                .child(note("新しい端末でも、作品を読み書きできます。", cx))
                .child(actions().child(close)),
            Stage::Failed => body
                .child(note("新しい端末で、もう一度初めからお試しください。", cx))
                .child(actions().child(close)),
            Stage::Taken => body
                .child(note(
                    "新しい端末の前の登録が残っています。設定で外してから、もう一度お試しください。",
                    cx,
                ))
                .child(actions().child(close)),
        };
        Some(body.into_any_element())
    }

    fn code_input(
        &mut self,
        stage: Stage,
        cloud: &Entity<Cloud>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<OTPInput> {
        if let Some((at, input)) = &self.code
            && *at == stage
        {
            return input.clone();
        }
        let cloud = cloud.clone();
        let input = cx.new(|cx| {
            OTPInput::new(window, cx)
                .length(DIGITS)
                .auto_focus(true)
                .on_complete(move |code, _, cx| {
                    let code = code.to_owned();
                    cloud.update(cx, |cloud, cx| cloud.confirm(Some(&code), cx));
                })
        });
        self.code = Some((stage, input.clone()));
        input
    }
}

/// 窓の形。
pub(crate) fn dialog(id: &'static str, open: bool, width: f32, cx: &App) -> Dialog {
    let theme = cx.theme();
    Dialog::new(id)
        .open(open)
        .w_full()
        .max_w(px(width))
        .p(px(20.))
        .rounded(px(16.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.bg)
}

impl Render for Notices {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cloud = cloud::get(cx);
        let mut alerts = Vec::new();
        self.current.clear();
        if let Some(cloud) = &cloud {
            alerts.extend(self.cloud_alerts(cloud, cx));
        }
        if let Some(outline) = self.outline.clone() {
            alerts.extend(self.work_alerts(&outline, cx));
        }
        if document::is_failed(cx) {
            let detail = match document::is_outdated(cx) {
                true => "新しい Fuminel で書いたものがあります。この画面を読み直してください。",
                false => {
                    "端末の空きを増やしてください。保存できるまで、この画面を閉じないでください。"
                }
            };
            alerts.extend(self.alert(
                "failed",
                AlertTone::Danger,
                "この端末に保存できません",
                detail,
                None,
                cx,
            ));
        }
        self.dismissed.retain(|key| self.current.contains(key));
        let approval = cloud
            .as_ref()
            .and_then(|cloud| self.approval(cloud, window, cx));
        if approval.is_none() {
            self.code = None;
        }
        let approving = dialog("approval", approval.is_some(), 400., cx)
            // 番号を確かめている途中で、うっかり閉じないようにする。
            .close_on_outside_press(false)
            .children(approval);
        let choice = self
            .outline
            .clone()
            .filter(|_| self.choosing)
            .and_then(|outline| conflict::choice(&outline, &self.plugins, window, cx));
        // 全部選び終わったら閉じる。
        self.choosing &= choice.is_some();
        let choosing = dialog("choice", choice.is_some(), 720., cx)
            .on_open_change(cx.listener(|notices, open: &bool, _, cx| {
                notices.choosing = *open;
                cx.notify();
            }))
            .children(choice);
        // 本文に重ねると読めなくなるので、面の下に場所を取る。
        div()
            .flex_none()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .when(!alerts.is_empty(), |notices| {
                notices.px(px(12.)).py(px(8.)).child(
                    div()
                        .w_full()
                        .max_w(px(520.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .children(alerts),
                )
            })
            .child(approving)
            .child(choosing)
    }
}
