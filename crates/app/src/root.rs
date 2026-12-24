//! 窓のいちばん外側。ログインが要るうちはその画面を、済んだら画面の枠を出す。

use fuminel_crypto::{Account, pairing::Scanned};
use fuminel_sync::{
    Identity,
    login::{Config, Session},
};
use gpui::{
    App, AppContext, AsyncApp, AsyncWindowContext, Context, Div, Entity, FocusHandle, FontWeight,
    SharedString, Subscription, WeakEntity, Window, div, prelude::*, px, relative,
};

use egpui::{ActiveTheme, Button, ButtonSize, ButtonVariant};

use crate::{
    cloud::{self, Act, Cloud, CloudEvent, Deletion, Leaving, LogInAgain},
    display::{Display, Face},
    document,
    gate::{Arrival, Entered, Gate},
    host,
    login::{self, Kept},
    look::paint,
    rare,
    recovery::{actions, message, note},
    remains::{self, Remains},
    shell::Shell,
};

/// 起動して初めに出すもの。
pub(crate) struct Start {
    config: Option<Config>,
    kept: Option<Kept>,
    arrival: Arrival,
    /// クラウドを使い始めている。
    ready: bool,
}

impl Start {
    /// 窓を開く前に、初めに出すものを決める。
    pub async fn read(cx: &AsyncApp) -> Result<Self, String> {
        let config = login::config(cx).await?;
        let arrival = cx.update(|cx| Arrival::read(cx));
        let mut start = Self {
            config,
            kept: None,
            arrival,
            ready: false,
        };
        let owner = remains::find_owner(cx).await?;
        let Some(config) = &start.config else {
            cx.update(|cx| host::use_local_shelf(owner, cx));
            return Ok(start);
        };
        let mut kept = Kept::read(cx).await?;
        let session = kept.session.clone();
        let identity = session.as_ref().and_then(|s| kept.identity(&s.account));
        // Google から戻ってきたら、先にログインを終える。
        let google = matches!(start.arrival, Arrival::Google(_));
        if let (Some(session), Some(identity), false) = (session, identity, google) {
            let scanned = match &start.arrival {
                Arrival::Pair(bytes) => Scanned::from_bytes(bytes),
                _ => None,
            };
            kept.session = None;
            Cloud::start(config.clone(), session, identity, scanned, cx).await?;
            start.ready = true;
        }
        start.kept = Some(kept);
        Ok(start)
    }
}

enum Page {
    /// ログインの画面。`Shell` は、途中でログインし直しているときの、戻る先。
    Gate(
        Entity<Gate>,
        Option<Box<Page>>,
        #[expect(dead_code)] Subscription,
    ),
    Shell(
        Entity<Shell>,
        #[expect(dead_code)] Subscription,
        #[expect(dead_code)] Option<[Subscription; 2]>,
    ),
    /// 切り替えている途中。
    Blank,
    /// 切り替えられなかった。
    Failed(SharedString),
}

pub(crate) struct Root {
    config: Option<Config>,
    page: Page,
    arrival: Arrival,
    /// ログインの画面で、キーを受ける。
    focus: FocusHandle,
    /// アカウントの削除を頼んだあとの画面を出している。
    deleting: bool,
    _appearance: [Subscription; 2],
}

impl Root {
    pub fn new(start: Start, window: &mut Window, cx: &mut Context<Self>) -> Self {
        paint(window, cx);
        let mut root = Self {
            config: start.config,
            page: Page::Blank,
            arrival: start.arrival,
            focus: cx.focus_handle(),
            deleting: false,
            _appearance: [
                cx.observe_window_appearance(window, |_, window, cx| paint(window, cx)),
                cx.observe_global_in::<Display>(window, |_, window, cx| paint(window, cx)),
            ],
        };
        match (&root.config, start.kept) {
            (Some(config), Some(kept)) if !start.ready => {
                let can_skip = kept.can_open();
                let config = config.clone();
                root.show_gate(config, &kept, can_skip, window, cx);
            }
            _ => root.show_shell(window, cx),
        }
        root
    }

    fn show_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shell = cx.new(|cx| Shell::new(crate::plugins(), window, cx));
        let left = cloud::get(cx).map(|cloud| {
            let left = cx.subscribe_in(&cloud, window, |root, cloud, event, window, cx| {
                if let CloudEvent::Left(leaving) = event {
                    root.leave(cloud, *leaving, window, cx);
                }
            });
            let deleting = cx.observe_in(&cloud, window, |root, cloud, window, cx| {
                let deleting = cloud.read(cx).deletion().is_some();
                if deleting && !root.deleting {
                    window.focus(&root.focus, cx);
                }
                if deleting || root.deleting {
                    root.deleting = deleting;
                    cx.notify();
                }
            });
            [left, deleting]
        });
        self.deleting = false;
        let again = cx.subscribe_in(&shell, window, |root, _, _: &LogInAgain, window, cx| {
            root.log_in_again(window, cx);
        });
        self.page = Page::Shell(shell, again, left);
        cx.notify();
    }

    fn show_gate(
        &mut self,
        config: Config,
        kept: &Kept,
        can_skip: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let arrival = std::mem::replace(&mut self.arrival, Arrival::None);
        let gate = cx.new(|cx| Gate::new(config, kept, &arrival, can_skip, window, cx));
        if let Arrival::Pair(_) = arrival {
            // この端末もまだ加わっていなければ、終わってから答える。
            self.arrival = arrival;
        }
        let entered = cx.subscribe_in(&gate, window, |root, _, entered: &Entered, window, cx| {
            root.enter(entered, window, cx);
        });
        let before = std::mem::replace(&mut self.page, Page::Blank);
        let before = matches!(before, Page::Shell(..)).then(|| Box::new(before));
        self.page = Page::Gate(gate, before, entered);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// 切れたログインを、やり直してもらう。
    fn log_in_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(config) = self.config.clone() else {
            return;
        };
        cx.spawn_in(window, async move |root, cx| {
            let kept = Kept::read(cx).await;
            root.update_in(cx, |root, window, cx| {
                if let (Ok(kept), Page::Shell(..)) = (kept, &root.page) {
                    root.show_gate(config, &kept, true, window, cx);
                }
            })
        })
        .detach();
    }

    /// ログインが終わった。
    fn enter(&mut self, entered: &Entered, window: &mut Window, cx: &mut Context<Self>) {
        let Page::Gate(_, before, _) = &mut self.page else {
            return;
        };
        let before = before.take();
        let Some(entered) = entered.take() else {
            // ログインしないで、端末の作品を開く。
            return match before {
                Some(before) => {
                    self.page = *before;
                    cx.notify();
                }
                None => self.restart(None, window, cx),
            };
        };
        self.restart(Some(entered), window, cx);
    }

    /// 書いたものを残し終えてから、このアカウントの中身で始め直す。前のアカウントのものを消すと決めていれば、
    /// だれもそれを開いていない間に消す。
    fn restart(
        &mut self,
        account: Option<(Session, Identity, Option<Remains>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(config) = self.config.clone() else {
            return;
        };
        self.page = Page::Blank;
        let scanned = match std::mem::replace(&mut self.arrival, Arrival::None) {
            Arrival::Pair(bytes) => Scanned::from_bytes(&bytes),
            _ => None,
        };
        let entered = account.is_some();
        let saving = document::flush(cx);
        let work = async move |root: &WeakEntity<Self>, cx: &mut AsyncWindowContext| {
            for saving in saving {
                let _ = saving.await;
            }
            let mut remains = None;
            let account = match account {
                Some((session, identity, erase)) => {
                    remains = erase;
                    Some((session, identity))
                }
                None => {
                    let kept = Kept::read(cx).await?;
                    let session = kept.session.clone();
                    session.and_then(|session| {
                        let identity = kept.identity(&session.account)?;
                        Some((session, identity))
                    })
                }
            };
            cx.update(|_, cx| Cloud::stop(cx))
                .map_err(|e| e.to_string())?;
            let erased = match remains {
                Some(remains) => remains.erase(cx).await,
                None => Ok(()),
            };
            if let Some((session, identity)) = account {
                Cloud::start(config, session, identity, scanned, cx).await?;
            }
            if entered {
                cx.update(|_, cx| host::get(cx).reopen_others())
                    .map_err(|e| e.to_string())?;
            }
            // 消せなければ、わけを読んでもらってから、このアカウントで開き直す。
            erased.map_err(|error| format!("前のアカウント：{error}"))?;
            root.update_in(cx, |root, window, cx| root.show_shell(window, cx))
                .map_err(|error| error.to_string())
        };
        cx.spawn_in(window, async move |root, cx| {
            if let Err(error) = work(&root, cx).await {
                let _ = root.update(cx, |root, cx| root.fail(error, cx));
            }
        })
        .detach();
        cx.notify();
    }

    /// 切り替えられなかったわけを出し、開き直してもらう。
    fn fail(&mut self, error: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.page = Page::Failed(error.into());
        cx.notify();
    }

    /// この端末では開けなくなったので、ログインの画面に戻す。
    fn leave(
        &mut self,
        cloud: &Entity<Cloud>,
        leaving: Leaving,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(config), Page::Shell(..)) = (self.config.clone(), &self.page) else {
            return;
        };
        let account = cloud.read(cx).account();
        if let Leaving::SignedOut(_) = leaving {
            let (config, session) = cloud.read(cx).login();
            cx.spawn(async move |_, cx| {
                let _ = login::end(&config, session, cx).await;
            })
            .detach();
        }
        let saving = document::flush(cx);
        self.page = Page::Blank;
        let forgetting = match leaving {
            // アカウントは残っているかもしれない。鍵が無いと、写しも開けなくなる。
            Leaving::Unsure => login::forget_session(cx),
            _ => login::forget(&account, cx),
        };
        cx.spawn_in(window, async move |root, cx| {
            for saving in saving {
                let _ = saving.await;
            }
            let mut left = false;
            for forgetting in forgetting {
                left |= forgetting.await.is_err();
            }
            let erased = match leaving {
                Leaving::SignedOut(true) => Self::erase_own(&account, false, cx).await,
                // 送っていない文も含めて、すべて消すと決めている。
                Leaving::Deleted => Self::erase_own(&account, true, cx).await,
                _ => Ok(()),
            };
            let kept = Kept::read(cx).await;
            root.update_in(cx, |root, window, cx| {
                Cloud::stop(cx);
                // ほかの端末でのことなら、どの画面にも届く。消している途中の画面を、開き直さない。
                if matches!(
                    leaving,
                    Leaving::SignedOut(_) | Leaving::Deleted | Leaving::Unsure
                ) {
                    host::get(cx).reopen_others();
                }
                if left {
                    return root.fail(
                        "この端末から、鍵を消せませんでした。ブラウザの設定から、このサイトのデータを消してください",
                        cx,
                    );
                }
                let kept = match kept {
                    Ok(kept) => kept,
                    Err(error) => return root.fail(error, cx),
                };
                root.show_gate(config, &kept, false, window, cx);
                if let Page::Gate(gate, ..) = &root.page {
                    let text: SharedString = match (leaving, erased) {
                        (Leaving::SignedOut(false), _) => return,
                        (Leaving::SignedOut(true), Ok(())) => {
                            "ログアウトし、この端末の作品も消しました".into()
                        }
                        (Leaving::SignedOut(true), Err(error)) => {
                            format!("ログアウトしました。{error}").into()
                        }
                        (Leaving::Removed, _) => "ほかの端末から、この端末が外されました".into(),
                        (Leaving::DeletedElsewhere, _) => {
                            "ほかの端末から、アカウントが削除されました".into()
                        }
                        (Leaving::Unsure, _) => {
                            "アカウントを削除できたかを、確かめられませんでした。この端末の鍵と作品は、残してあります。\
                             もう一度ログインして、前の作品が開けば、削除されていません。"
                                .into()
                        }
                        (Leaving::Deleted, Ok(())) => "アカウントを削除しました".into(),
                        (Leaving::Deleted, Err(error)) => {
                            format!("アカウントは削除しました。{error}").into()
                        }
                    };
                    gate.update(cx, |gate, cx| gate.say(text, cx));
                }
            })
        })
        .detach();
        cx.notify();
    }
}

impl Root {
    /// 閉じたアカウントの、作品の写しを消す。`all` なら、送っていない文があっても消す。
    async fn erase_own(account: &Account, all: bool, cx: &AsyncApp) -> Result<(), String> {
        let name = login::account_name(account);
        if let Some(mut remains) = Remains::find(|each, _| each == name, cx).await? {
            remains.unsent = all;
            remains.erase(cx).await?;
        }
        Ok(())
    }

    /// アカウントの削除を頼んだあと、済んだと分かるまで出す画面。書いている途中で消えないように、作品は出さない。
    fn deletion(deletion: Deletion, cx: &App) -> Div {
        let (title, text) = match deletion {
            Deletion::Asked => (
                "アカウントを削除しています",
                "クラウドの返事を待っています。返事が届いてから、この端末の作品も消します。",
            ),
            Deletion::Cut => (
                "アカウントを削除できたか、まだ分かりません",
                "返事が届く前に、接続が切れました。つながると確かめます。それまで、この端末の作品は消しません。",
            ),
            Deletion::Undone => (
                "アカウントは、削除されていません",
                "接続が切れて、頼みが届きませんでした。クラウドの作品も、この端末の作品も残っています。",
            ),
        };
        let act = |id: &'static str, label: &'static str, variant: ButtonVariant, act: Act| {
            Button::new(id)
                .label(label)
                .size(ButtonSize::Sm)
                .variant(variant)
                .on_click(move |_, _, cx| {
                    if let Some(cloud) = cloud::get(cx) {
                        cloud.update(cx, |cloud, cx| act(cloud, cx));
                    }
                })
        };
        let back = (deletion != Deletion::Asked).then(|| {
            act(
                "stop-deleting",
                "作品に戻る",
                ButtonVariant::Outline,
                Box::new(|cloud, cx| cloud.stop_deleting(cx)),
            )
        });
        let again = (deletion == Deletion::Undone).then(|| {
            act(
                "delete-again",
                "もう一度削除する",
                ButtonVariant::Destructive,
                Box::new(|cloud, cx| cloud.delete_account(cx)),
            )
        });
        div()
            .size_full()
            .p(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(420.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(note(text, cx))
                    // 「作品に戻る」を押そうとしたときに画面が変わっても、削除を押させないように、同じ所に置く。
                    .child(actions().children(again).children(back)),
            )
    }
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let gate = match &self.page {
            Page::Shell(shell, ..) => {
                let deletion = cloud::get(cx).and_then(|cloud| cloud.read(cx).deletion());
                match deletion {
                    Some(deletion) => Some(Self::deletion(deletion, cx).into_any_element()),
                    None => return shell.clone().into_any_element(),
                }
            }
            Page::Gate(gate, ..) => Some(gate.clone().into_any_element()),
            Page::Blank => None,
            Page::Failed(error) => Some(
                div()
                    .size_full()
                    .p(px(24.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(16.))
                    .child(
                        div()
                            .max_w(px(420.))
                            .child(message("failed", error.clone())),
                    )
                    .child(
                        Button::new("open-again")
                            .label("開き直す")
                            .size(ButtonSize::Sm)
                            .on_click(|_, _, cx| {
                                let host = host::get(cx);
                                host.visit(&host.address());
                            }),
                    )
                    .into_any_element(),
            ),
        };
        let root = div()
            .size_full()
            .bg(theme.surface_raised)
            .text_color(theme.text_primary)
            .font(rare::full_font(Face::Gothic, cx))
            .text_size(px(14.))
            .line_height(relative(1.5))
            .children(gate);
        egpui::focus::root(root, &self.focus, cx).into_any_element()
    }
}
