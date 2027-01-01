//! お知らせ：左下に浮かべる札と、帯のベルから開く一覧。そこから開く、新しい端末の承認の窓。

use std::{cmp::Reverse, fmt::Display};

use egpui::{
    ActiveTheme, Alert, AlertDescription, AlertTitle, AlertTone, Button, ButtonSize, ButtonVariant,
    Dialog, Icon, IconName, Loader, OTPInput, PanelHeading, PanelNote, StatusDot,
    motion::Tween,
    tailwind::{AMBER_400, AMBER_600, RED_400, RED_600, SKY_400, SKY_600},
};
use fuminel_crypto::pairing::DIGITS;
use fuminel_plugin::WorkId;
use gpui::{
    AnimationExt, AnyElement, App, Context, Entity, EventEmitter, FontWeight, Hsla, SharedString,
    Subscription, Task, Window, div, prelude::*, px, rgb,
};
use jiff::{Timestamp, ZonedDateTime, tz::TimeZone};
use serde_json::{Value, json};

use crate::{
    cloud::{self, Act, Cloud, Halt, LogInAgain, Stage},
    document,
    frame::{RAIL_WIDTH, STATUS_HEIGHT, is_compact, side_panel},
    host,
    library::{Copy, Gone, date_label, now},
    outline::{Outline, Revised},
    recovery::{actions, message, note},
    status::Online,
};

/// 前のお知らせを残す名前。
pub(crate) const PAST: &str = "notices";
/// 残しておく数。
const MOST: usize = 50;
/// 一度に浮かべる札の数。ほかは一覧で見る。
const FLOATING: usize = 3;
const WIDTH: f32 = 360.;
/// 札と、窓の端や帯との間。
const MARGIN: f32 = 12.;

/// 出すわけのある間だけ続く、1つのお知らせ。
#[derive(Clone, PartialEq)]
struct Notice {
    /// 同じお知らせか見分けるもの。続いている間に文が変わっても、これは変わらない。
    id: SharedString,
    tone: AlertTone,
    title: SharedString,
    text: SharedString,
    action: Option<Action>,
}

impl Notice {
    fn new(
        id: impl Display,
        tone: AlertTone,
        title: impl Into<SharedString>,
        text: impl Into<SharedString>,
        action: Option<Action>,
    ) -> Self {
        Self {
            id: id.to_string().into(),
            tone,
            title: title.into(),
            text: text.into(),
            action,
        }
    }

    /// 閉じたか見分けるもの。文が変われば、また浮かべる。
    fn key(&self) -> SharedString {
        format!("{}/{}{}", self.id, self.title, self.text).into()
    }

    fn icon(&self) -> IconName {
        match self.tone {
            AlertTone::Danger => IconName::CircleAlert,
            AlertTone::Warning => IconName::TriangleAlert,
            _ => IconName::Info,
        }
    }
}

/// お知らせのボタンで、すること。
#[derive(Clone, Copy, PartialEq)]
enum Action {
    Approve(u64),
    KnowDevice(u64),
    AcceptRecovery,
    LogIn,
    /// オフラインで書いた分のコピーを開く。
    OpenCopy(WorkId),
    /// ほかの端末で消された作品の、送っていない文を書き出す。
    Save(WorkId),
}

impl Action {
    fn label(self) -> &'static str {
        match self {
            Action::Approve(_) => "確かめる",
            Action::KnowDevice(_) => "自分の端末です",
            Action::AcceptRecovery => "自分でした",
            Action::LogIn => "ログイン",
            Action::OpenCopy(_) => "コピーを開く",
            Action::Save(_) => "書き出す",
        }
    }
}

/// 出ているか、前に出たお知らせが変わった。
pub(crate) struct Changed;

/// 利用者が、オフラインで書いた分のコピーを開くことを選んだ。
pub(crate) struct OpenCopy(pub WorkId);

/// ほかの端末で消された作品の、送っていない文のお知らせを、利用者が閉じた。
pub(crate) struct Forget(pub WorkId);

pub(crate) struct Notices {
    /// 開いている作品と、その名前と目次。本棚や設定を出している間は、最後に開いていたもの。
    work: Option<(WorkId, SharedString, Entity<Outline>)>,
    _outline: Option<Subscription>,
    /// 承認する番号を入力する欄。前の番号が違っていれば、作り直す。
    code: Option<(Stage, Entity<OTPInput>)>,
    /// ほかの端末で消された作品。
    gone: Vec<Gone>,
    /// 本棚に足した、オフラインで書いた分のコピー。開いたか消したら外す。
    copies: Vec<Copy>,
    /// 読めなかった本棚か作品の、題と理由。
    unread: Option<(SharedString, SharedString)>,
    /// 帯の隣に、一覧を出している。
    listed: bool,
    /// いま出すわけのあるお知らせ。閉じたものも入る。
    current: Vec<Notice>,
    /// 閉じたか、一覧で見たお知らせの [`Notice::key`]。わけが無くなれば忘れ、次に起きたときはまた浮かべる。
    dismissed: Vec<SharedString>,
    /// 出たことのあるお知らせと、出た時刻（1970年からのミリ秒）。新しいものを先に並べる。
    past: Vec<(u64, Notice)>,
    keeping: Option<Task<()>>,
}

impl EventEmitter<LogInAgain> for Notices {}
impl EventEmitter<Changed> for Notices {}
impl EventEmitter<OpenCopy> for Notices {}
impl EventEmitter<Forget> for Notices {}

impl Notices {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut notices = Self {
            work: None,
            _outline: None,
            code: None,
            gone: Vec::new(),
            copies: Vec::new(),
            unread: None,
            listed: false,
            current: Vec::new(),
            dismissed: Vec::new(),
            past: Vec::new(),
            keeping: None,
        };
        notices.keep(cx);
        notices
    }

    /// 開いている作品と、読めなかったもの、一覧を出しているかを合わせる。
    pub fn show(
        &mut self,
        work: Option<(WorkId, SharedString, Entity<Outline>)>,
        unread: Option<(SharedString, SharedString)>,
        listed: bool,
        cx: &mut Context<Self>,
    ) {
        self.listed = listed;
        self.unread = unread;
        if let Some((id, ..)) = work {
            self.forget_copy(id);
        }
        let outline =
            |work: &Option<(_, _, Entity<Outline>)>| work.as_ref().map(|work| work.2.clone());
        if outline(&self.work) != outline(&work) {
            self._outline = outline(&work)
                .map(|outline| cx.subscribe(&outline, |_, _, _: &Revised, cx| cx.notify()));
            cx.notify();
        }
        self.work = work;
    }

    /// 作品が、ほかの端末で消された。
    pub fn tell_gone(&mut self, gone: Gone, cx: &mut Context<Self>) {
        self.gone.push(gone);
        cx.notify();
    }

    /// オフラインで書いた分のコピーを、本棚に足した。
    pub fn tell_copy(&mut self, copy: Copy, cx: &mut Context<Self>) {
        self.copies.push(copy);
        cx.notify();
    }

    /// コピーを開いたか、消した。
    pub fn forget_copy(&mut self, id: WorkId) {
        self.copies.retain(|copy| copy.id != id);
    }

    /// 承認の窓を開いている。
    pub fn is_asking(&self, cx: &App) -> bool {
        cloud::get(cx).is_some_and(|cloud| cloud.read(cx).approving.is_some())
    }

    /// いま出すわけのあるお知らせ。急ぐものを先に並べる。
    fn gather(&self, cx: &mut App) -> Vec<Notice> {
        let mut notices = Vec::new();
        if document::is_failed(cx) {
            let detail = match document::is_outdated(cx) {
                true => "新しい Fuminel で書いたものがあります。この画面を読み直してください。",
                false => {
                    "端末の空きを増やしてください。保存できるまで、この画面を閉じないでください。"
                }
            };
            notices.push(Notice::new(
                "failed",
                AlertTone::Danger,
                "この端末に保存できません",
                detail,
                None,
            ));
        }
        if let Some((title, detail)) = self.unread.clone() {
            notices.push(Notice::new(
                "unread",
                AlertTone::Danger,
                title,
                detail,
                None,
            ));
        }
        if let Some(cloud) = cloud::get(cx) {
            cloud_notices(cloud.read(cx), &mut notices);
            if cx.try_global::<Online>().is_some_and(|online| !online.0) {
                notices.push(Notice::new(
                    "offline",
                    AlertTone::Info,
                    "オフラインです",
                    "このまま書けます。その間にほかの端末で書き進めると、ここで書いた作品は、コピーとして本棚に残ります。",
                    None,
                ));
            }
        }
        let is_full = cloud::get(cx).is_some_and(|cloud| cloud.read(cx).is_full());
        for Copy { id, name } in &self.copies {
            let kept = match is_full {
                true => {
                    "クラウドの容量がいっぱいなので、いまはこの端末にだけあります。空きができると送ります。"
                }
                false => "",
            };
            notices.push(Notice::new(
                format!("copy-{id}"),
                AlertTone::Info,
                "オンラインのほうが進んでいました",
                format!("オフラインで書いた作品は、「{name}」として本棚に残しました。{kept}"),
                Some(Action::OpenCopy(*id)),
            ));
        }
        for Gone { id, name, text } in &self.gone {
            let (text, action) = match text {
                Some(_) => (
                    "この端末で書いて、まだ送っていなかった文があります。必要なら書き出してください。×で閉じると、この端末からも消えます。",
                    Some(Action::Save(*id)),
                ),
                None => ("この端末からも消えました。", None),
            };
            notices.push(Notice::new(
                format!("gone-{id}"),
                AlertTone::Warning,
                format!("「{name}」は、ほかの端末で削除されました"),
                text,
                action,
            ));
        }
        if let Some((work, _, outline)) = &self.work {
            if let Some(why) = outline.read(cx).refused_image() {
                notices.push(Notice::new(
                    "image",
                    AlertTone::Warning,
                    "画像を足せませんでした",
                    why,
                    None,
                ));
            }
            if let Some(episode) = outline.read(cx).locked_elsewhere() {
                notices.push(Notice::new(
                    format!("locked-{work}/{episode}"),
                    AlertTone::Info,
                    format!("「{episode}」がロックされました"),
                    "ほかの端末からです。外すまで書き換えられません。",
                    None,
                ));
            }
            if let Some((id, name)) = outline.read(cx).trashed_elsewhere(cx) {
                notices.push(Notice::new(
                    format!("trashed-{id}"),
                    AlertTone::Info,
                    format!("「{name}」がゴミ箱に移されました"),
                    "ほかの端末からです。左の帯の「ゴミ箱」から元に戻せます。",
                    None,
                ));
            }
        }
        notices
    }

    /// いま出すわけのあるお知らせを合わせ、出たものを覚える。
    fn follow(&mut self, cx: &mut Context<Self>) {
        let current = self.gather(cx);
        if self.current != current {
            let now = now();
            for notice in &current {
                let going = self.current.iter().any(|before| before.id == notice.id);
                let kept = self.past.iter().position(|(_, past)| past.id == notice.id);
                let before = kept.map(|at| self.past.remove(at).0);
                let at = before.filter(|_| going).unwrap_or(now);
                self.past.push((at, notice.clone()));
            }
            self.current = current;
            self.sort();
            self.keep(cx);
            cx.emit(Changed);
        }
        let keys = self.current.iter().map(Notice::key);
        match self.listed {
            true => self.dismissed = keys.collect(),
            false => {
                let keys: Vec<_> = keys.collect();
                self.dismissed.retain(|key| keys.contains(key));
            }
        }
    }

    fn sort(&mut self) {
        self.past.sort_by_key(|(at, _)| Reverse(*at));
        self.past.truncate(MOST);
    }

    /// 前のお知らせを、この端末に残したものと合わせてから残す。ほかの画面が先に残していたら、合わせ直す。
    fn keep(&mut self, cx: &mut Context<Self>) {
        self.keeping = Some(cx.spawn(async move |notices, cx| {
            loop {
                let Ok(parts) = cx.update(|cx| host::read(PAST, cx)).await else {
                    return;
                };
                let before = parts.into_iter().find(|(name, _)| name == PAST);
                let before = before.map(|(_, bytes)| bytes);
                let merging = notices.update(cx, |notices, cx| {
                    notices.merge(before.as_deref().unwrap_or_default(), cx);
                    write(&notices.past)
                });
                let Ok(after) = merging else { return };
                if before.as_ref().map_or(&b"[]"[..], |before| before) == after {
                    return;
                }
                let part = |bytes| (PAST.to_owned(), bytes);
                let writing =
                    cx.update(|cx| host::write(vec![part(Some(after))], part(before), cx));
                if writing.await != Ok(false) {
                    return;
                }
            }
        }));
    }

    fn merge(&mut self, kept: &[u8], cx: &mut Context<Self>) {
        let mut changed = false;
        for (at, notice) in read(kept) {
            if self.past.iter().all(|(_, past)| past.id != notice.id) {
                self.past.push((at, notice));
                changed = true;
            }
        }
        if changed {
            self.sort();
            cx.emit(Changed);
        }
    }

    fn act(&mut self, action: Action, cx: &mut Context<Self>) {
        let cloud = cloud::get(cx);
        let ask = |cx: &mut Context<Self>, act: Act| {
            if let Some(cloud) = cloud {
                cloud.update(cx, |cloud, cx| act(cloud, cx));
            }
        };
        match action {
            Action::Approve(id) => ask(cx, Box::new(move |cloud, cx| cloud.approve(id, cx))),
            Action::KnowDevice(id) => ask(cx, Box::new(move |cloud, cx| cloud.know_device(id, cx))),
            Action::AcceptRecovery => ask(cx, Box::new(|cloud, cx| cloud.accept_recovery(cx))),
            Action::LogIn => cx.emit(LogInAgain),
            Action::OpenCopy(id) => cx.emit(OpenCopy(id)),
            Action::Save(id) => {
                let gone = self.gone.iter().find(|gone| gone.id == id);
                if let Some(Gone { name, text, .. }) = gone {
                    let text = text.as_deref().unwrap_or_default();
                    host::get(cx).download(&format!("{name}.txt"), text);
                }
            }
        }
    }

    /// 浮かべる札。
    fn floating(&self, notice: &Notice, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let key = notice.key();
        let dismiss = cx.listener({
            let (key, action) = (key.clone(), notice.action);
            move |notices: &mut Self, _: &(), _, cx| {
                notices.dismissed.push(key.clone());
                if let Some(Action::Save(id)) = action {
                    cx.emit(Forget(id));
                }
                cx.notify();
            }
        });
        let button = notice.action.map(|action| {
            div().mt(px(10.)).flex().child(
                Button::new("act")
                    .label(action.label())
                    .size(ButtonSize::Sm)
                    .on_click(cx.listener(move |notices, _, _, cx| notices.act(action, cx))),
            )
        });
        let alert = Alert::new(key.clone())
            .tone(notice.tone)
            .dismissible(true)
            .on_dismiss(move |window, cx| dismiss(&(), window, cx))
            .child(AlertTitle::new().child(notice.title.clone()))
            .child(AlertDescription::new().child(notice.text.clone()))
            .children(button);
        // 本文に重なるので、透けない地を敷く。
        div()
            .relative()
            .occlude()
            .rounded(theme.rounded_xl())
            .bg(theme.bg)
            .shadow(theme.shadow_elevated.clone())
            .child(alert)
            .with_animation(
                SharedString::from(format!("{key}/enter")),
                Tween::EASE_SOFT.animation(),
                |card, t| card.opacity(t).left(px(-MARGIN * (1. - t))),
            )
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
                let approve = enter(cloud);
                body.child(note("新しい端末に出ている、6桁の番号を入力してください。", cx))
                    .child(div().py(px(4.)).flex().justify_center().child(code.clone()))
                    .children(left.map(|left| {
                        message(
                            "wrong-code",
                            format!("番号が違います。あと{left}回入力できます。"),
                        )
                    }))
                    .child(note(caution, cx))
                    .child(
                        actions().child(deny()).child(
                            Button::new("approve-code")
                                .label("承認する")
                                .size(ButtonSize::Sm)
                                .disabled(code.read(cx).code().len() < DIGITS)
                                .on_click(move |_, _, cx| approve(&code.read(cx).code(), cx)),
                        ),
                    )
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
        let approve = enter(cloud);
        let input = cx.new(|cx| {
            OTPInput::new(window, cx)
                .length(DIGITS)
                .auto_focus(true)
                .on_submit(move |code, _, cx| approve(code, cx))
        });
        // 番号がそろったら、「承認する」を押せるようにする。
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        self.code = Some((stage, input.clone()));
        input
    }
}

/// 番号がそろっていれば、その番号で承認する。
fn enter(cloud: &Entity<Cloud>) -> impl Fn(&str, &mut App) + 'static {
    let cloud = cloud.clone();
    move |code, cx| {
        if code.len() == DIGITS {
            cloud.update(cx, |cloud, cx| cloud.confirm(Some(code), cx));
        }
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

fn cloud_notices(cloud: &Cloud, notices: &mut Vec<Notice>) {
    let answering = cloud.approving_id();
    for (request, label) in &cloud.asks {
        if Some(request.id) != answering {
            notices.push(Notice::new(
                format!("ask-{}", request.id),
                AlertTone::Info,
                format!("「{label}」がログインしようとしています"),
                "ご自分の端末なら、確かめて承認してください。",
                Some(Action::Approve(request.id)),
            ));
        }
    }
    for device in cloud.strangers() {
        let (id, label) = (device.id, &device.label);
        let (title, text) = match device.gone {
            true => (
                format!("「{label}」が復元コードで加わり、もう外れています"),
                "心当たりが無ければ、復元コードをだれかに見られています。設定の「アカウント」で作り直してください。",
            ),
            false => (
                format!("「{label}」が、このアカウントに加わりました"),
                "心当たりが無ければ、設定の「アカウント」でその端末を外し、復元コードを作り直してください。",
            ),
        };
        notices.push(Notice::new(
            format!("device-{id}{}", if device.gone { "-gone" } else { "" }),
            AlertTone::Warning,
            title,
            text,
            Some(Action::KnowDevice(id)),
        ));
    }
    if cloud.is_scan_late() {
        notices.push(Notice::new(
            "late",
            AlertTone::Warning,
            "読んだ QR は、もう使えません",
            "新しい端末で、QR を出し直してください。",
            None,
        ));
    }
    if cloud.is_recovery_replaced() {
        notices.push(Notice::new(
            "replaced",
            AlertTone::Warning,
            "復元コードが作り直されました",
            "心当たりが無ければ、設定の「アカウント」で知らない端末を外し、復元コードを作り直してください。",
            Some(Action::AcceptRecovery),
        ));
    }
    notices.extend(cloud.halt().map(|halt| match halt {
        Halt::Login => Notice::new(
            "ended",
            AlertTone::Warning,
            "ログインが切れました",
            "書いたものは、この端末に残ります。ログインし直すと、同期が戻ります。",
            Some(Action::LogIn),
        ),
        Halt::Outdated => Notice::new(
            "outdated",
            AlertTone::Warning,
            "Fuminel が新しくなりました",
            "書いたものは、この端末に残っています。画面を読み直すと、同期が戻ります。",
            None,
        ),
        Halt::Unknown => Notice::new(
            "unknown",
            AlertTone::Warning,
            "クラウドに、この端末の登録がありません",
            "書いたものと鍵は、この端末に残っています。しばらくしても戻らなければ、設定の「アカウント」で\
             ログアウトし、ログインし直してください。",
            None,
        ),
    }));
    if cloud.is_full() {
        notices.push(Notice::new(
            "full",
            AlertTone::Warning,
            "クラウドの容量がいっぱいです",
            "書いたものは、この端末に残ります。空きができると、同期が戻ります。",
            None,
        ));
    }
    if let Some(trouble) = cloud.trouble() {
        notices.push(Notice::new(
            "trouble",
            AlertTone::Danger,
            "同期できない作品があります",
            trouble.to_string(),
            None,
        ));
    }
}

/// 残す形。1つを `[時刻, id, 重さ, 題, 文]` にする。
fn write(past: &[(u64, Notice)]) -> Vec<u8> {
    let past = past.iter().map(|(at, notice)| {
        let weight = match notice.tone {
            AlertTone::Danger => 2,
            AlertTone::Warning => 1,
            _ => 0,
        };
        json!([at, &*notice.id, weight, &*notice.title, &*notice.text])
    });
    Value::from_iter(past).to_string().into_bytes()
}

fn read(bytes: &[u8]) -> Vec<(u64, Notice)> {
    let kept: Vec<(u64, String, u8, String, String)> =
        serde_json::from_slice(bytes).unwrap_or_default();
    let kept = kept.into_iter().map(|(at, id, weight, title, text)| {
        let tone = match weight {
            2 => AlertTone::Danger,
            1 => AlertTone::Warning,
            _ => AlertTone::Info,
        };
        (at, Notice::new(id, tone, title, text, None))
    });
    kept.collect()
}

/// 帯のベルに重ねる丸。まだ済んでいないお知らせがある間だけ出す。
pub(crate) fn dot(notices: &Entity<Notices>, cx: &App) -> Option<impl IntoElement + use<>> {
    let current = &notices.read(cx).current;
    let urgent = current
        .iter()
        .any(|notice| notice.tone == AlertTone::Danger);
    let color = tint(
        if urgent {
            AlertTone::Danger
        } else {
            AlertTone::Info
        },
        cx,
    );
    (!current.is_empty()).then(|| {
        div()
            .absolute()
            .top(px(7.))
            .left(px(22.))
            .child(StatusDot::new("unsettled", color))
    })
}

fn tint(tone: AlertTone, cx: &App) -> Hsla {
    let (light, dark) = match tone {
        AlertTone::Danger => (RED_600, RED_400),
        AlertTone::Warning => (AMBER_600, AMBER_400),
        _ => (SKY_600, SKY_400),
    };
    rgb(if cx.theme().is_dark() { dark } else { light }).into()
}

/// 帯の隣に出す一覧。いま出ているものと、閉じたか済んだもの。
pub(crate) fn panel(notices: &Entity<Notices>, cx: &mut App) -> impl IntoElement + use<> {
    notices.update(cx, |notices, cx| {
        let theme = cx.theme().clone();
        let today = ZonedDateTime::now();
        let mut rows = [Vec::new(), Vec::new()];
        for (at, notice) in &notices.past {
            let current = notices.current.iter().find(|each| each.id == notice.id);
            let at = Timestamp::from_millisecond(*at as i64).unwrap_or_default();
            let at = date_label(&at.to_zoned_datetime(TimeZone::system()), &today);
            let color = match current {
                Some(_) => tint(notice.tone, cx),
                None => theme.text_secondary,
            };
            let button = current.and_then(|notice| notice.action).map(|action| {
                Button::new(SharedString::from(format!("{}/act", notice.id)))
                    .label(action.label())
                    .size(ButtonSize::Sm)
                    .on_click(cx.listener(move |notices, _, _, cx| notices.act(action, cx)))
            });
            let row = div()
                .p(px(10.))
                .flex()
                .gap(px(8.))
                .when(current.is_some(), |row| {
                    row.rounded(px(10.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.bg)
                })
                .child(
                    div()
                        .flex_none()
                        .pt(px(2.))
                        .child(Icon::new(notice.icon()).size(px(14.)).color(color)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .text_size(px(12.))
                        .text_color(theme.text_secondary)
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(theme.text_primary)
                                .child(notice.title.clone()),
                        )
                        .child(notice.text.clone())
                        .child(at)
                        .children(button.map(|button| div().mt(px(6.)).flex().child(button))),
                );
            rows[usize::from(current.is_none())].push(row);
        }
        let empty = notices.past.is_empty();
        let [current, past] = rows;
        let section = |name, rows: Vec<gpui::Div>, gap| {
            (!rows.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(gap))
                    .child(PanelHeading::new(name))
                    .children(rows)
            })
        };
        side_panel("notices-panel")
            .px(px(8.))
            .pt(px(4.))
            .pb(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .children(section("いま", current, 6.))
            .children(section("これまで", past, 0.))
            .when(empty, |panel| {
                panel.child(PanelNote::new("お知らせはありません。"))
            })
    })
}

impl Render for Notices {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow(cx);
        let floating: Vec<_> = self
            .current
            .iter()
            .filter(|notice| !self.dismissed.contains(&notice.key()))
            .take(FLOATING)
            .cloned()
            .collect();
        let floating: Vec<_> = floating
            .iter()
            .map(|notice| self.floating(notice, cx))
            .collect();
        let approval = cloud::get(cx).and_then(|cloud| self.approval(&cloud, window, cx));
        if approval.is_none() {
            self.code = None;
        }
        let approving = dialog("approval", approval.is_some(), 400., cx)
            // 番号を確かめている途中で、うっかり閉じないようにする。
            .close_on_outside_press(false)
            .children(approval);
        // どの画面でも、帯のベルの隣に重ねる。画面の配置は動かさない。
        let status = if is_compact(window) {
            0.
        } else {
            STATUS_HEIGHT
        };
        let room = f32::from(window.viewport_size().width) - RAIL_WIDTH - MARGIN * 2.;
        div()
            .absolute()
            .left(px(RAIL_WIDTH + MARGIN))
            .bottom(px(status + MARGIN))
            .w(px(room.min(WIDTH)))
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(floating)
            .child(approving)
    }
}
