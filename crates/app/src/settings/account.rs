//! 「アカウント」の中身。

use egpui::{
    Button, ButtonSize, ButtonVariant, Icon, IconName, PanelNote, SettingGroup, SettingRow,
    form::Checkbox,
};
use gpui::{
    AnyElement, Context, Div, Entity, FontWeight, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use jiff::{Timestamp, ZonedDateTime, tz::TimeZone};

use super::{
    Settings,
    prove::{Prove, Proven, Stopped},
};
use crate::{
    cloud::{self, Act, Cloud, Halt, LogInAgain},
    host,
    notices::dialog,
    recovery::{NewWords, OldWords, Typed, Written, actions, note, strong},
};

/// この端末の作品を消さずにログアウトするときに、伝えること。
const LATER: &str = "作品の写しは、この端末に残ります。ログアウトしたあとの画面でも消せます。";

/// 残した作品を消さないと約束されていないときに、伝えること。iPhone では、ホーム画面のものは別の所に残す。
const VANISHING: &str = "しばらく開かないとブラウザが作品を消すことがありますが、ホーム画面に足した Fuminel で書くと\
                         消えにくくなります（iPhone では、いまの作品は移りません）。";

/// 開いている窓。
pub(super) enum Ask {
    RemoveDevice(u64, SharedString),
    /// 控えが正しいかを確かめる。`true` なら、正しかった。
    CheckWords(Entity<OldWords>, bool, #[expect(dead_code)] Subscription),
    /// 復元コードを作り直す。`true` なら、サーバーに送った。替わったかは、サーバーの返事で決まる。
    RenewWords(Entity<NewWords>, bool, #[expect(dead_code)] Subscription),
    SignOut,
    /// ログアウトする前に、復元コードの控えを確かめる。
    SignOutWords(Entity<OldWords>, #[expect(dead_code)] Subscription),
    /// クラウドに登録の無い端末から、鍵を消す。
    GiveUp,
    Delete,
    /// メールの番号で、本人と確かめる。
    Prove(Entity<Prove>, #[expect(dead_code)] [Subscription; 2]),
}

/// 本人と確かめてからすること。
enum Grave {
    RemoveDevice(u64),
    /// 新しい24語を作り、控えてもらう。
    RenewWords,
    /// 控えてもらった24語に替える。
    SetWords(Entity<NewWords>),
    Delete,
}

fn button(id: impl Into<gpui::ElementId>, label: &'static str, variant: ButtonVariant) -> Button {
    Button::new(id)
        .label(label)
        .size(ButtonSize::Sm)
        .variant(variant)
}

/// 大きさを、MB で書く。
fn megabytes(bytes: u64) -> String {
    match bytes as f64 / 1e6 {
        size if size < 10. => format!("{size:.1}MB"),
        size => format!("{size:.0}MB"),
    }
}

/// 最後に使った日。
fn seen(seconds: u64, now: &ZonedDateTime) -> String {
    let at = Timestamp::from_second(seconds as i64).unwrap_or_default();
    let at = at.to_zoned_datetime(TimeZone::system()).date();
    match (now.date() - at).get_days() {
        0 if now.date() == at => "最後に使った日：今日".into(),
        1 => "最後に使った日：昨日".into(),
        _ => format!(
            "最後に使った日：{}年{}月{}日",
            at.year(),
            at.month(),
            at.day()
        ),
    }
}

impl Settings {
    pub(super) fn account_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(cloud) = cloud::get(cx) else {
            let mut text =
                "この Fuminel は、クラウドを使わない設定です。作品は、この端末だけに残ります。"
                    .to_owned();
            if !host::is_lasting(cx) {
                text += VANISHING;
            }
            return PanelNote::new(text).into_any_element();
        };
        let state = cloud.read(cx);
        // つながっていないときは、端末や鍵を変えさせない。
        let online = state.is_connected();
        let unknown = state.halt() == Some(Halt::Unknown);
        let (me, now) = (state.me(), ZonedDateTime::now());
        let sync = match (state.halt(), state.is_full(), state.trouble()) {
            (Some(Halt::Login), ..) => "ログインが切れています。".into(),
            (Some(Halt::Outdated), ..) => {
                "Fuminel が新しくなっています。画面を読み直してください。".into()
            }
            (Some(Halt::Unknown), ..) => "クラウドに、この端末の登録がありません。".into(),
            (_, true, _) => "クラウドの容量がいっぱいです。".into(),
            (.., Some(trouble)) => format!("{trouble}。"),
            _ if online => "つながっています。".into(),
            _ => "つながっていません。書いたものは、つながったときに送ります。".into(),
        };
        let sending = state.sending();
        let usage = state.usage.map(|usage| {
            let (used, limit) = (megabytes(usage.used), megabytes(usage.limit));
            // 0.1MB に届かないものは、すぐに送り終わる。
            let sending = match sending >= 100_000 {
                true => format!("（ほかに {} を送信待ち）", megabytes(sending)),
                false => String::new(),
            };
            format!("{limit} のうち {used} を使用中{sending}")
        });
        let again = (state.halt() == Some(Halt::Login)).then(|| {
            button("log-in-again", "ログイン", ButtonVariant::Primary)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(LogInAgain)))
        });
        let email = state.email().to_owned();
        let devices = state.devices.clone();
        let alone = devices.iter().all(|device| device.id == me);
        let sync = SettingRow::new("同期").description(sync);
        let sync = match again {
            Some(again) => sync.control(again),
            None => sync,
        };
        let devices = devices.into_iter().map(|device| {
            let label = SharedString::from(device.label);
            let row = SettingRow::new(label.clone());
            if device.id == me {
                return row.description("この端末");
            }
            row.description(seen(device.seen, &now)).control(
                button(("remove", device.id), "外す", ButtonVariant::Outline)
                    .disabled(!online)
                    .on_click(cx.listener(move |settings, _, _, cx| {
                        settings.ask = Some(Ask::RemoveDevice(device.id, label.clone()));
                        cx.notify();
                    })),
            )
        });
        let devices = SettingGroup::new("ログイン中の端末").rows(devices);
        let words = SettingGroup::new("復元コード")
            .row(
                SettingRow::new("控えを確かめる")
                    .description(if alone {
                        "いまはこの端末だけです。なくすと、復元コードでしか戻せません。"
                    } else {
                        "控えた24語が正しいかを確かめます。"
                    })
                    .control(
                        button("check-words", "確かめる", ButtonVariant::Outline)
                            .disabled(!online)
                            .on_click(cx.listener(Self::ask_words)),
                    ),
            )
            .row(
                SettingRow::new("作り直す")
                    .description(
                        "控えをなくしたか、だれかに見られたときに。前の24語は使えなくなります。",
                    )
                    .control(
                        button("renew-words", "作り直す", ButtonVariant::Outline)
                            .disabled(!online)
                            .on_click(cx.listener(|settings, _, window, cx| {
                                settings.act(Grave::RenewWords, window, cx)
                            })),
                    ),
            );
        div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(
                SettingGroup::new("プロフィール")
                    .row(
                        SettingRow::new(email)
                            .icon(Icon::new(IconName::CircleUserRound))
                            .description("無料プラン"),
                    )
                    .row(sync)
                    .rows(usage.map(|usage| SettingRow::new("クラウドの容量").description(usage))),
            )
            .child(devices)
            .child(words)
            .child(
                SettingGroup::new("アカウントの操作")
                    .row(
                        SettingRow::new("ログアウト")
                            .description("この端末では、作品を開けなくなります。クラウドの作品は消えません。")
                            .control(
                                button("sign-out", "ログアウト", ButtonVariant::Outline)
                                    .disabled(!online && !unknown)
                                    .on_click(cx.listener(move |settings, _, window, cx| {
                                        settings.erase = false;
                                        if let Some(cloud) = cloud::get(cx) {
                                            // 送り終えていれば、この端末の作品も消せる。
                                            cloud.update(cx, |cloud, cx| {
                                                cloud.push_all(cx).detach()
                                            });
                                        }
                                        if alone && !unknown {
                                            return settings.ask_sign_out_words(window, cx);
                                        }
                                        settings.ask = Some(match unknown {
                                            true => Ask::GiveUp,
                                            false => Ask::SignOut,
                                        });
                                        cx.notify();
                                    })),
                            ),
                    )
                    .row(
                        SettingRow::new("アカウントを削除")
                            .description("すべての作品が消えます。元に戻せません。")
                            .control(
                                button("delete-account", "削除", ButtonVariant::Destructive)
                                    .disabled(!online)
                                    .on_click(cx.listener(|settings, _, _, cx| {
                                        settings.ask = Some(Ask::Delete);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(self.account_dialog(&cloud, cx))
            .into_any_element()
    }

    fn ask_words(&mut self, _: &gpui::ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let words = cx.new(|cx| OldWords::new("確かめる", window, cx));
        let typed = cx.subscribe(&words, |settings, words, typed: &Typed, cx| {
            if !Self::is_right(&words, typed, cx) {
                return;
            }
            if let Some(Ask::CheckWords(_, right, _)) = &mut settings.ask {
                *right = true;
            }
            cx.notify();
        });
        self.ask = Some(Ask::CheckWords(words, false, typed));
        cx.notify();
    }

    /// 入力した24語が正しいか。違えば、欄に出す。
    fn is_right(words: &Entity<OldWords>, typed: &Typed, cx: &mut Context<Self>) -> bool {
        let right = cloud::get(cx).is_some_and(|cloud| cloud.read(cx).is_recovery(&typed.0));
        if !right {
            words.update(cx, |words, cx| {
                words.fail("このアカウントの復元コードではありません", cx)
            });
        }
        right
    }

    /// 少し前に確かめていなければ、メールの番号で本人と確かめてから行う。
    fn act(&mut self, grave: Grave, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cloud) = cloud::get(cx) else {
            return;
        };
        if cloud.read(cx).is_proven() {
            return self.finish(grave, &cloud, cx);
        }
        let (label, variant) = match grave {
            Grave::RemoveDevice(_) => ("外す", ButtonVariant::Destructive),
            Grave::RenewWords | Grave::SetWords(_) => ("次へ", ButtonVariant::Primary),
            Grave::Delete => ("すべて削除する", ButtonVariant::Destructive),
        };
        // 控えてもらった24語は、やめても捨てない。
        let words = match &grave {
            Grave::SetWords(words) => Some(words.clone()),
            _ => None,
        };
        let prove = cx.new(|cx| Prove::new(cloud.clone(), label, variant, window, cx));
        let mut grave = Some(grave);
        let proven = cx.subscribe(&prove, move |settings, _, _: &Proven, cx| {
            if let Some(grave) = grave.take() {
                settings.finish(grave, &cloud, cx);
            }
        });
        let stopped = cx.subscribe(&prove, move |settings, _, _: &Stopped, cx| {
            settings.ask = words.clone().map(|words| Self::renewing(words, true, cx));
            cx.notify();
        });
        self.ask = Some(Ask::Prove(prove, [proven, stopped]));
        cx.notify();
    }

    fn finish(&mut self, grave: Grave, cloud: &Entity<Cloud>, cx: &mut Context<Self>) {
        self.ask = match grave {
            Grave::RemoveDevice(id) => {
                cloud.update(cx, |cloud, _| cloud.remove_device(id));
                None
            }
            Grave::RenewWords => {
                let words = cx.new(|_| NewWords::new());
                Some(Self::renewing(words, false, cx))
            }
            Grave::SetWords(words) => {
                cloud.update(cx, |cloud, cx| {
                    cloud.set_recovery(words.read(cx).recovery())
                });
                Some(Self::renewing(words, true, cx))
            }
            Grave::Delete => {
                cloud.update(cx, |cloud, cx| cloud.delete_account(cx));
                None
            }
        };
        cx.notify();
    }

    fn renewing(words: Entity<NewWords>, sent: bool, cx: &mut Context<Self>) -> Ask {
        let written = cx.subscribe(&words, |settings, words, _: &Written, cx| {
            if let Some(cloud) = cloud::get(cx) {
                cloud.update(cx, |cloud, cx| {
                    cloud.set_recovery(words.read(cx).recovery())
                });
            }
            if let Some(Ask::RenewWords(_, sent, _)) = &mut settings.ask {
                *sent = true;
            }
            cx.notify();
        });
        Ask::RenewWords(words, sent, written)
    }

    fn ask_sign_out_words(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let words = cx.new(|cx| OldWords::new("ログアウト", window, cx));
        let typed = cx.subscribe(&words, |settings, words, typed: &Typed, cx| {
            if Self::is_right(&words, typed, cx) {
                settings.sign_out(cx);
            }
        });
        self.ask = Some(Ask::SignOutWords(words, typed));
        cx.notify();
    }

    fn sign_out(&self, cx: &mut Context<Self>) {
        if let Some(cloud) = cloud::get(cx) {
            // 選んだあとに書いたものがあれば、消さない。
            let erase = self.erase && cloud.read(cx).unsent(cx).is_none();
            cloud.update(cx, |cloud, cx| cloud.sign_out(erase, cx));
        }
    }

    /// 端末に残る写しをどうするかを選んでもらう。残す作品は、封をしていない。
    fn erase_choice(&self, cloud: &Entity<Cloud>, cx: &Context<Self>) -> Div {
        let unsent = cloud.read(cx).unsent(cx);
        let checkbox = Checkbox::new("erase-works")
            .label("この端末の作品も消す")
            .checked(self.erase && unsent.is_none())
            .disabled(unsent.is_some())
            .on_change(cx.listener(|settings, erase: &bool, _, cx| {
                settings.erase = *erase;
                cx.notify();
            }));
        let text = match unsent {
            Some(unsent) => format!("{unsent}{LATER}"),
            None => "ほかの人も使う端末なら、消してください。クラウドの作品は消えません。".into(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(checkbox)
            .child(note(text, cx))
    }

    fn account_dialog(
        &self,
        cloud: &Entity<Cloud>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let close = |label: &'static str| {
            button("close-ask", label, ButtonVariant::Outline).on_click(cx.listener(
                |settings, _, _, cx| {
                    settings.ask = None;
                    cx.notify();
                },
            ))
        };
        let act = |id: &'static str, label: &'static str, act: Act| {
            let cloud = cloud.clone();
            button(id, label, ButtonVariant::Destructive).on_click(cx.listener(
                move |settings, _, _, cx| {
                    settings.ask = None;
                    cloud.update(cx, |cloud, cx| act(cloud, cx));
                    cx.notify();
                },
            ))
        };
        let grave = |id: &'static str, label: &'static str, grave: Box<dyn Fn() -> Grave>| {
            button(id, label, ButtonVariant::Destructive).on_click(
                cx.listener(move |settings, _, window, cx| settings.act(grave(), window, cx)),
            )
        };
        let titled = |title: String| {
            div().flex().flex_col().gap(px(12.)).child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
        };
        let content = |title: String, text: &'static str| titled(title).child(note(text, cx));
        let replaced = |words: &Entity<NewWords>| {
            let state = cloud.read(cx);
            state.is_recovery(words.read(cx).recovery())
        };
        let body = self.ask.as_ref().map(|ask| match ask {
            Ask::RemoveDevice(_, label) if !cloud.read(cx).is_recoverable() => content(
                format!("「{label}」を外す前に"),
                "先に、復元コードを作り直してください。前の Fuminel で作った復元コードのままだと、\
                 端末を外したあとに書いたものを、復元コードで戻せなくなります。",
            )
            .child(actions().child(close("閉じる"))),
            Ask::RemoveDevice(id, label) => {
                let id = *id;
                content(
                    format!("「{label}」を外しますか"),
                    "その端末は、次につながったときに鍵が消え、作品を開けなくなります。もう一度使うには、ログインと承認が要ります。\
                     作品の写しは、その端末の画面で消すまで残ります。外したあとに書いたものは、その端末では読めません。\
                     なくした端末や盗まれた端末なら、外したあとで、復元コードも作り直してください。",
                )
                .child(actions().child(close("やめる")).child(grave(
                    "remove-device",
                    "外す",
                    Box::new(move || Grave::RemoveDevice(id)),
                )))
            }
            Ask::CheckWords(_, true, _) => content(
                "控えは正しいです".into(),
                "このまま、安全な所に保存しておいてください。",
            )
            .child(actions().child(close("閉じる"))),
            Ask::RenewWords(words, true, _) if replaced(words) => content(
                "復元コードを替えました".into(),
                "前の控えは、もう使えません。捨ててください。",
            )
            .child(actions().child(close("閉じる"))),
            // 途中で切れると、替わらないことがある。替わるまでは、前の控えを捨てさせない。
            Ask::RenewWords(words, true, _) => {
                let words = words.clone();
                content(
                    "復元コードを替えています".into(),
                    "まだ替わっていません。前の控えも、捨てないでください。",
                )
                .child(
                    actions().child(close("閉じる")).child(
                        button("renew-again", "もう一度試す", ButtonVariant::Primary)
                            .disabled(!cloud.read(cx).is_connected())
                            .on_click(cx.listener(move |settings, _, window, cx| {
                                settings.act(Grave::SetWords(words.clone()), window, cx)
                            })),
                    ),
                )
            }
            Ask::CheckWords(words, ..) => content(
                "復元コードの控えを確かめる".into(),
                "控えた24語を入力してください。この端末の中だけで確かめます。",
            )
            .child(words.clone())
            .child(actions().child(close("やめる"))),
            Ask::RenewWords(words, ..) => titled("復元コードを作り直す".into()).child(strong(
                "新しい復元コードの確認が終わるまでは、今までの復元コードを使えます。", cx,
            ))
            .child(words.clone())
            .child(actions().child(close("やめる"))),
            Ask::SignOut => content(
                "ログアウトしますか".into(),
                "この端末から鍵を消します。もう一度使うには、ログインと、ほかの端末での承認か、復元コードが要ります。\
                 先に、ほかの端末で Fuminel を開き、作品を読めることを確かめてください。",
            )
            .child(self.erase_choice(cloud, cx))
            .child(
                actions()
                    .child(close("やめる"))
                    .child(
                        button("sign-out-words", "復元コードで確かめる", ButtonVariant::Outline)
                            .on_click(cx.listener(|settings, _, window, cx| {
                                settings.ask_sign_out_words(window, cx)
                            })),
                    )
                    .child(
                        button(
                            "sign-out-now",
                            "ほかの端末で読めたので、ログアウト",
                            ButtonVariant::Destructive,
                        )
                        .on_click(cx.listener(|settings, _, _, cx| {
                            settings.sign_out(cx);
                            settings.ask = None;
                            cx.notify();
                        })),
                    ),
            ),
            Ask::SignOutWords(words, _) => content(
                "ログアウトしますか".into(),
                "ログアウトしたあと、ほかに作品を開ける端末が無ければ、復元コードでしか戻せません。\
                 控えた24語を入力してください。",
            )
            .child(self.erase_choice(cloud, cx))
            .child(words.clone())
            .child(actions().child(close("やめる"))),
            Ask::GiveUp => content(
                "ログアウトしますか".into(),
                "クラウドに、この端末の登録がありません。ログインし直すために、この端末から鍵を消します。\
                 そのあとは、ほかの端末での承認か、復元コードが無ければ、作品を開けません。",
            )
            .child(note(LATER, cx))
            .child(actions().child(close("やめる")).child(act(
                "give-up",
                "鍵を消してログアウト",
                Box::new(|cloud, cx| cloud.give_up(cx)),
            ))),
            Ask::Delete => content(
                "アカウントを削除しますか".into(),
                "クラウドとこの端末から、すべての作品が消えます。元に戻せません。運営でも戻せません。",
            )
            .child(actions().child(close("やめる")).child(grave(
                "delete-now",
                "すべて削除する",
                Box::new(|| Grave::Delete),
            ))),
            Ask::Prove(prove, _) => div().child(prove.clone()),
        });
        let width = match &self.ask {
            Some(Ask::RenewWords(words, false, _)) => words.read(cx).width(460.),
            _ => 460.,
        };
        dialog("account-dialog", body.is_some(), width, cx)
            .on_open_change(cx.listener(|settings, open: &bool, _, cx| {
                if !open {
                    match &settings.ask {
                        // 控えてもらった24語を、捨てない。
                        Some(Ask::Prove(prove, _)) => prove.update(cx, |_, cx| cx.emit(Stopped)),
                        _ => settings.ask = None,
                    }
                    cx.notify();
                }
            }))
            .children(body)
    }
}
