//! 復元コードの24語を、見せて控えてもらう画面と、入力してもらう画面。

use std::rc::Rc;

use egpui::{
    ActiveTheme, Alert, AlertDescription, AlertTone, Button, ButtonSize, ButtonVariant, Icon,
    IconName, TextInput, TextInputEvent,
    form::{Input, Textarea},
};
use fuminel_crypto::{BadWords, Recovery, random};
use gpui::{
    App, ClipboardItem, ClipboardKind, Context, Div, Entity, EventEmitter, SharedString,
    Subscription, Window, div, prelude::*, px, relative,
};
use jiff::{ZonedDateTime, civil::Date};

use crate::{frame::is_compact, host};

/// 控えを確かめるために、入れ直してもらう語の数。
const CHECKS: usize = 3;

/// 24語を見せる画面の幅。文と24語が、低い画面にもなるべく収まるようにする。
const WIDTH: f32 = 600.;

/// 控えてもらい、確かめ終わった。
pub(crate) struct Written;

/// 新しい復元コードを見せ、控えたかを3語で確かめる。
pub(crate) struct NewWords {
    recovery: Recovery,
    made: Date,
    /// 確かめる語の場所（0から）と、入力する欄。見せている間は空。
    checks: Vec<(usize, Entity<TextInput>)>,
    wrong: bool,
    printed: bool,
    downloaded: bool,
    copied: bool,
    _events: Vec<Subscription>,
}

impl EventEmitter<Written> for NewWords {}

impl NewWords {
    pub fn new() -> Self {
        Self {
            recovery: Recovery::new(),
            made: ZonedDateTime::now().date(),
            checks: Vec::new(),
            wrong: false,
            printed: false,
            downloaded: false,
            copied: false,
            _events: Vec::new(),
        }
    }

    pub fn recovery(&self) -> &Recovery {
        &self.recovery
    }

    /// 今の画面の幅。確かめる画面は、ほかの画面と同じ `other` にする。
    pub fn width(&self, other: f32) -> f32 {
        if self.checks.is_empty() { WIDTH } else { other }
    }

    /// 3語の欄を出す。場所は毎回変える。
    fn start_check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut places: Vec<usize> = Vec::new();
        while places.len() < CHECKS {
            let [byte] = random();
            let place = usize::from(byte) % self.recovery.words().len();
            if !places.contains(&place) {
                places.push(place);
            }
        }
        places.sort_unstable();
        self.wrong = false;
        self._events.clear();
        self.checks = places
            .into_iter()
            .map(|place| {
                let input = cx.new(|cx| TextInput::new(window, cx).max_length(20));
                // Enter では進めない。「確かめる」を押したときだけ確かめる。
                let events = cx.subscribe(&input, |words, _, event, cx| {
                    if let TextInputEvent::Change = event {
                        words.wrong = false;
                        cx.notify();
                    }
                });
                self._events.push(events);
                (place, input)
            })
            .collect();
        if let Some((_, first)) = self.checks.first() {
            first
                .clone()
                .update(cx, |first, cx| first.focus(window, cx));
        }
        cx.notify();
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        let words = self.recovery.words();
        let right = self.checks.iter().all(|(place, input)| {
            let typed = input.read(cx).value().trim().to_lowercase();
            typed == words[*place]
        });
        match right {
            true => cx.emit(Written),
            false => self.wrong = true,
        }
        cx.notify();
    }

    fn sheet(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let columns = if compact { 2 } else { 3 };
        let words = self.recovery.words();
        let words = words.into_iter().enumerate().map(|(at, word)| {
            div()
                // ちょうど等分にすると、端数で最後の列が次の行に送られる。
                .w(relative(0.999 / columns as f32))
                .py(px(3.))
                .flex()
                .gap(px(8.))
                .child(
                    div()
                        .w(px(20.))
                        .text_right()
                        .text_color(theme.text_secondary)
                        .child((at + 1).to_string()),
                )
                .child(word)
        });
        div()
            .w_full()
            .p(px(14.))
            .rounded(px(12.))
            .border_1()
            .border_color(theme.border)
            .flex()
            .flex_wrap()
            .children(words)
    }

    fn print(&mut self, cx: &mut Context<Self>) {
        let words = self.recovery.words();
        let enter = format!(
            "24個の単語を1番から順に、空白で区切って入力します。番号は入力しません。\n　（例：{} …）",
            words[..4].join(" ")
        );
        host::get(cx).print(TITLE, &words, &guide(self.made, &enter));
        self.printed = true;
        cx.notify();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let record = record(&self.recovery, self.made);
        cx.write_clipboard(ClipboardKind::Standard, ClipboardItem::new_string(record));
        self.copied = true;
        cx.notify();
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        let file = format!("Fuminel-復元コード-{}.txt", self.made);
        host::get(cx).download(&file, &record(&self.recovery, self.made));
        self.downloaded = true;
        cx.notify();
    }
}

const TITLE: &str = "Fuminel の復元コード";

/// まとめて貼り付ける24語の見出し。この後ろには、24語だけを置く。
const PASTE: &str = "■ まとめて貼り付ける用";

/// 控えに添える説明。`enter` は、24語の入力のしかた。
fn guide(made: Date, enter: &str) -> String {
    let (year, month, day) = (made.year(), made.month(), made.day());
    format!(
        "\
作成日：{year}年{month}月{day}日

■ 復元コードとは
ログインしている端末をすべて紛失したときや、端末が故障したときに、作品を取り戻すための24個の単語です。

■ 保管するときの注意
・復元コードを紛失した場合は、運営であっても元に戻すことができません。
・復元コードを知っている人に、作品を読まれるおそれがあります。誰にも見せないでください。
・端末が故障しても取り出せる場所に、厳重に保管してください。
　（例：パスワード管理アプリ、鍵のかかる引き出し）
・復元コードを作り直すと、この控えは使えなくなります。

■ 使い方
1. 新しい端末で Fuminel を開き、いつものアカウントでログインします。
2. 「使える端末が無い（復元コード）」を選びます。
3. {enter}
"
    )
}

/// 控えの文。コピーもダウンロードも、これをそのまま渡す。
fn record(recovery: &Recovery, made: Date) -> String {
    let words = recovery.words();
    let numbered: String = (1..)
        .zip(words)
        .map(|(number, word)| format!("{number:>2}. {word}\n"))
        .collect();
    let guide = guide(
        made,
        "いちばん下にある24個の単語を貼り付けます。この文章を全部貼り付けても読み取れます。",
    );
    format!(
        "\
{TITLE}
{guide}
■ 番号付きの一覧（控えの確認では、この番号の単語を入力します）
{numbered}
{PASTE}
{}
",
        words.join(" ")
    )
}

/// 控えの文の全部か、24語だけから読む。
fn read_record(text: &str) -> Result<Recovery, BadWords> {
    Recovery::parse(text.rsplit_once(PASTE).map_or(text, |(_, words)| words))
}

impl Render for NewWords {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = div().w_full().flex().flex_col().gap(px(14.));
        if self.checks.is_empty() {
            let theme = cx.theme().clone();
            let saved = self.printed || self.downloaded || self.copied;
            let save = |id: &'static str, label: &'static str, icon: IconName, done: bool| {
                let icon = if done { IconName::Check } else { icon };
                Button::new(id)
                    .label(label)
                    .left_icon(Icon::new(icon).size(px(14.)))
                    .size(ButtonSize::Sm)
                    .variant(ButtonVariant::Outline)
                    .full_width(true)
            };
            let print = save("print-words", "印刷", IconName::Printer, self.printed)
                .on_click(cx.listener(|words, _, _, cx| words.print(cx)));
            let download = save(
                "download-words",
                "ダウンロード",
                IconName::Download,
                self.downloaded,
            )
            .on_click(cx.listener(|words, _, _, cx| words.download(cx)));
            let copy = save("copy-words", "コピー", IconName::Copy, self.copied)
                .on_click(cx.listener(|words, _, _, cx| words.copy(cx)));
            return body
                .child(strong(
                    "復元コードは、ログインしている端末をすべて紛失した場合に使用します。",
                    cx,
                ))
                .child(
                    Alert::new("keep-words").tone(AlertTone::Warning).child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(strong(
                                "復元コードを紛失した場合は、運営であっても元に戻すことができません。",
                                cx,
                            ))
                            .child(strong("復元コードは誰にも見せないようにし、厳重に保管してください。", cx)),
                    ),
                )
                .child(self.sheet(is_compact(window), cx))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .children([print, download, copy].map(|save| div().flex_1().child(save))),
                )
                .child(strong(
                    "印刷、ダウンロード、コピーのいずれかを行うと、次へ進めます。\
                     次のページでは、復元コードが手元にあるかを確認します。",
                    cx,
                ))
                .child(
                    Button::new("written")
                        .label("次へ進む")
                        .full_width(true)
                        .disabled(!saved)
                        .on_click(
                            cx.listener(|words, _, window, cx| words.start_check(window, cx)),
                        ),
                )
                // 行き先のページがまだ無いので、押しても何も起きない。サービスページができたらリンクにする。
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(5.))
                        .text_size(px(12.))
                        .text_color(theme.text_muted)
                        .child(
                            Icon::new(IconName::ShieldCheck)
                                .size(px(14.))
                                .color(theme.text_muted),
                        )
                        .child(div().underline().child("Fuminelの暗号化技術")),
                );
        }
        let checks = self.checks.iter().map(|(place, input)| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(format!("{}番目の単語", place + 1))
                .child(Input::new(input).error(self.wrong))
        });
        body.child(strong(
            "印刷した紙や保存したファイルを見ながら、次の番号の単語を入力してください。",
            cx,
        ))
        .children(checks)
        .children(self.wrong.then(|| {
            message(
                "wrong-words",
                "単語が違います。控えをもう一度確認してください。",
            )
        }))
        .child(
            actions()
                .child(
                    Button::new("see-words")
                        .label("24語に戻る")
                        .size(ButtonSize::Sm)
                        .variant(ButtonVariant::Outline)
                        .on_click(cx.listener(|words, _, _, cx| {
                            words.checks.clear();
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("check-words")
                        .label("確かめる")
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(|words, _, _, cx| words.check(cx))),
                ),
        )
    }
}

/// 24語が入力された。
pub(crate) struct Typed(pub Rc<Recovery>);

/// 控えてある24語を入力してもらう。
pub(crate) struct OldWords {
    input: Entity<TextInput>,
    action: &'static str,
    error: Option<SharedString>,
    busy: bool,
    _events: Subscription,
}

impl EventEmitter<Typed> for OldWords {}

impl OldWords {
    /// `action` は、入力し終えて押すボタンの名前。
    pub fn new(action: &'static str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .multiline(true)
                .submit_on_enter(true)
                .placeholder("例：apple river stone …")
                .text_size(px(14.))
        });
        let events = cx.subscribe(&input, |words, _, event, cx| match event {
            TextInputEvent::Enter => words.submit(cx),
            TextInputEvent::Change => {
                words.error = None;
                cx.notify();
            }
            _ => {}
        });
        Self {
            input,
            action,
            error: None,
            busy: false,
            _events: events,
        }
    }

    /// 入力した24語では、うまくいかなかった。
    pub fn fail(&mut self, error: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(error.into());
        self.busy = false;
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        match read_record(self.input.read(cx).value()) {
            Ok(recovery) => {
                self.busy = true;
                cx.emit(Typed(Rc::new(recovery)));
            }
            Err(error) => self.error = Some(error.to_string().into()),
        }
        cx.notify();
    }
}

impl Render for OldWords {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(Textarea::new(&self.input).error(self.error.is_some()))
            .child(note("24個の単語を、1番から順に空白で区切って入力してください。番号は不要です。保存した文章の貼り付けもできます。", cx))
            .children(self.error.clone().map(|error| message("bad-words", error)))
            .child(
                actions().child(
                    Button::new("enter-words")
                        .label(self.action)
                        .size(ButtonSize::Sm)
                        .loading(self.busy)
                        .on_click(cx.listener(|words, _, _, cx| words.submit(cx))),
                ),
            )
    }
}

/// ログインや窓の中の、説明の文。
pub(crate) fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    let text: SharedString = text.into();
    div()
        .text_size(px(13.))
        .text_color(cx.theme().text_secondary)
        .child(text)
}

/// 見落とされては困る文。
pub(crate) fn strong(text: &'static str, cx: &App) -> Div {
    div()
        .text_size(px(14.))
        .line_height(relative(1.6))
        .text_color(cx.theme().text_primary)
        .child(text)
}

/// うまくいかなかった理由。長い文は折り返す（`FormMessage` は1行に収まらないと切れる）。
pub(crate) fn message(id: &'static str, text: impl Into<SharedString>) -> Alert {
    Alert::new(id)
        .tone(AlertTone::Danger)
        .child(AlertDescription::new().child(text.into()))
}

/// 右に寄せて並べるボタン。
pub(crate) fn actions() -> Div {
    div().flex().flex_wrap().justify_end().gap(px(8.))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_record_and_each_list_in_it_can_be_pasted_back() {
        let recovery = Recovery::new();
        let record = record(&recovery, Date::constant(2026, 12, 23));
        let numbered = record.split("単語を入力します）").nth(1).unwrap();
        let numbered = numbered.split(PASTE).next().unwrap();
        for text in [&record, numbered, record.lines().last().unwrap()] {
            assert_eq!(read_record(text).unwrap().words(), recovery.words());
        }
    }
}
