//! ログインと、この端末を加える手続きの画面。終わるまで、本棚は出さない。
//!
//! 1. Google か、メールに届く6桁の番号でログインする
//! 2. 初めてなら、復元コードを控えてアカウントを作る
//! 3. もうアカウントがあれば、ログイン済みの端末で承認してもらう。できなければ、復元コードで入る

use std::{cell::RefCell, mem, rc::Rc, time::Duration};

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use egpui::{
    ActiveTheme, Alert, AlertDescription, AlertTone, Button, ButtonSize, ButtonVariant, Icon,
    IconName, Loader, OTPCard, OTPCardStatus, TextInput, TextInputEvent, form::Input,
};
use fuminel_crypto::{
    Account, Master, Signer,
    pairing::{Claim, DIGITS, Newcomer, Route},
};
use fuminel_protocol::{PAIRING_SECONDS, Refusal, ToClient, ToServer};
use fuminel_sync::{
    Identity,
    login::{Config, LoginError, Session, new_verifier},
    new_device, recover,
};
use gpui::{
    AnyElement, App, AppContext, AsyncApp, Context, Div, Entity, EventEmitter, FontWeight,
    ScrollHandle, SharedString, Subscription, Task, WeakEntity, Window, div, prelude::*, px,
};

use crate::{
    frame::is_compact,
    host,
    login::{self, Kept, Sender, Wire},
    logo,
    qr::qr,
    recovery::{NewWords, OldWords, Typed, Written, actions, message, note},
    remains::Remains,
};

/// 承認を待つ長さ。サーバーも、これだけたつと切る。
const PAIRING: Duration = Duration::from_secs(PAIRING_SECONDS);
/// サーバーの返事を待つ長さ。
const PATIENCE: Duration = Duration::from_secs(20);
/// 番号を送り直せるまでの長さ。
const RESEND: Duration = Duration::from_secs(60);
/// 開いたときのアドレスで、QR から来たことを示す印。
const PAIR: &str = "#pair=";
/// 残っている写しに、送っていない文があるときに伝えること。
const UNSENT: &str = "まだクラウドに送っていない文もあります。";
const LOST: &str = "まだクラウドに送っていない文があります。消すと、その文は元に戻せません。";

const KEYS: &str =
    "消すと、前のアカウントをもう一度使うには、ログインと承認か、復元コードが要ります。";

/// ログインと手続きが終わった。
///
/// `None` なら、ログインしないで端末の作品を開く。
pub(crate) struct Entered(RefCell<Option<(Session, Identity, Option<Remains>)>>);

impl Entered {
    /// 1度だけ受け取れる。鍵は写しを作らない。3つ目は、前のアカウントのもので、消すと決めたもの。
    pub fn take(&self) -> Option<(Session, Identity, Option<Remains>)> {
        self.0.take()
    }
}

enum Step {
    /// 返事を待っている。
    Busy(&'static str),
    Email,
    /// ログインは済んでいるが、サーバーとつながらなかった。
    Retry,
    /// メールに届いた番号を入力してもらう。
    Code(String),
    /// 初めてのアカウント。
    Create(Entity<NewWords>, #[expect(dead_code)] Subscription),
    /// 加え方を選んでもらう。
    Join,
    /// QR を出して、承認を待っている。
    Scan(SharedString),
    /// 番号が出るのを待っている。
    Asking,
    /// 番号を出して、承認を待っている。`true` なら、もう承認された。
    Number(SharedString, bool),
    Words(Entity<OldWords>, #[expect(dead_code)] Subscription),
    /// 加わり終えた。別のアカウントのものが残っているので、消すかを聞く。
    Switch(Box<(Session, Identity)>, Remains),
    /// 開けなくなった作品の写しを、消すかを聞く。
    Erase,
}

pub(crate) struct Gate {
    config: Config,
    session: Option<Session>,
    step: Step,
    error: Option<SharedString>,
    /// この画面に戻ったわけ。
    reason: Option<SharedString>,
    /// もうこの端末では開けない作品の写しと、使っていない鍵。
    remains: Option<Remains>,
    /// この端末で、いま開けるアカウント。
    current: Option<Account>,
    email: Entity<TextInput>,
    code: Entity<OTPCard>,
    /// 次に描くときに、番号の欄へ焦点を移す。
    focus_code: bool,
    /// 端末の作品は開けるので、あとでログインし直してもよい。
    can_skip: bool,
    /// 番号で承認された、包まれた主鍵。
    approved: Option<Rc<(Newcomer, Signer, Vec<u8>)>>,
    /// 復元コードで加わっている途中。
    recovering: bool,
    /// いまの頼み。替えると、前のものは取りやめる。
    asking: Option<Task<()>>,
    waiting: Option<Task<()>>,
    scroll: ScrollHandle,
    _email: Subscription,
}

impl EventEmitter<Entered> for Gate {}

/// 開いたときのアドレスに付いていたもの。
pub(crate) enum Arrival {
    None,
    /// Google のログインから戻った。
    Google(Result<String, ()>),
    /// 新しい端末の QR を読んだ。
    Pair(Vec<u8>),
}

impl Arrival {
    pub fn read(cx: &App) -> Self {
        let arrival = host::get(cx).arrival();
        if let Some(text) = arrival.strip_prefix(PAIR) {
            return match BASE64_URL_SAFE_NO_PAD.decode(text) {
                Ok(bytes) => Self::Pair(bytes),
                Err(_) => Self::None,
            };
        }
        let query = arrival.split('#').next().unwrap_or_default();
        let query = query.strip_prefix('?').unwrap_or_default();
        let find = |name: &str| {
            let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
            pairs.find(|(key, _)| *key == name).map(|(_, value)| value)
        };
        match (find("code"), find("error")) {
            (Some(code), _) => Self::Google(Ok(code.to_owned())),
            (None, Some(_)) => Self::Google(Err(())),
            _ => Self::None,
        }
    }
}

/// 進められなかった理由。
enum Stuck {
    Login(LoginError),
    /// ログインの印が効かない。
    Ended,
    Other(String),
}

impl From<String> for Stuck {
    fn from(error: String) -> Self {
        Self::Other(error)
    }
}

impl From<LoginError> for Stuck {
    fn from(error: LoginError) -> Self {
        match error {
            LoginError::Ended => Self::Ended,
            error => Self::Login(error),
        }
    }
}

fn refused(refusal: Refusal) -> Stuck {
    Stuck::Other(match refusal {
        Refusal::Login => return Stuck::Ended,
        Refusal::Version => "Fuminel が新しくなっています。画面を読み直してください".into(),
        Refusal::Recovery => "このアカウントの復元コードではありません".into(),
        Refusal::Exists => "もうアカウントがあります。初めからやり直してください".into(),
        Refusal::TooMany => "しばらく待ってから、もう一度お試しください".into(),
        Refusal::Deleted => "アカウントが削除されました。初めからやり直してください".into(),
        Refusal::Taken => {
            "この端末の前の登録が残っています。ほかの端末の設定で外してから、もう一度お試しください"
                .into()
        }
        Refusal::Removed | Refusal::Unknown | Refusal::Broken => LoginError::Other.to_string(),
    })
}

impl Gate {
    /// `session` があれば、ログインは済んでいるので続きから始める。
    pub fn new(
        config: Config,
        kept: &Kept,
        arrival: &Arrival,
        can_skip: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let email = cx.new(|cx| TextInput::new(window, cx).placeholder("メールアドレス"));
        let events = cx.subscribe_in(&email, window, |gate, _, event, window, cx| {
            if let TextInputEvent::Enter = event {
                gate.send_code(window, cx);
            }
        });
        let this = cx.weak_entity();
        let code = cx.new(|_| {
            let again = this.clone();
            OTPCard::new()
                .length(DIGITS)
                .submit("次へ")
                .texts(|texts| {
                    texts.title = "番号を入力".into();
                    texts.verifying = "番号を確かめています".into();
                    texts.help = "届きませんか？".into();
                    texts.help_link = "もう一度送る".into();
                })
                .on_complete(move |code, _, cx| {
                    let _ = this.update(cx, |gate, cx| gate.enter_code(code, cx));
                })
                .on_help(move |window, cx| {
                    let _ = again.update(cx, |gate, cx| gate.send_code(window, cx));
                })
        });
        let mut gate = Self {
            config,
            session: None,
            step: Step::Email,
            error: None,
            reason: None,
            remains: None,
            current: kept
                .session
                .as_ref()
                .filter(|_| kept.can_open())
                .map(|session| session.account),
            email,
            code,
            focus_code: false,
            can_skip,
            approved: None,
            recovering: false,
            asking: None,
            waiting: None,
            scroll: ScrollHandle::new(),
            _email: events,
        };
        gate.find_remains(cx);
        match (arrival, &kept.verifier) {
            (Arrival::Google(Ok(code)), Some(verifier)) => {
                let request = gate.config.enter_google(code, verifier);
                gate.log_in(request, cx);
            }
            (Arrival::Google(_), _) => {
                gate.error =
                    Some("Google でログインできませんでした。もう一度お試しください".into());
            }
            _ if can_skip => {}
            _ => {
                gate.session = kept.session.clone();
                if gate.session.is_some() {
                    gate.look(cx);
                }
            }
        }
        gate
    }

    /// 端末から外されたなどで、この画面に戻ったときに出す文。
    pub fn say(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.reason = Some(text.into());
        cx.notify();
    }

    /// もう開けない作品の写しが残っているかを調べる。いま開けるアカウントが無ければ、鍵のあるものも含める。
    fn find_remains(&self, cx: &mut Context<Self>) {
        let unused = self.current.is_none();
        cx.spawn(async move |gate, cx| {
            let found = Remains::find(|_, has_key| unused || !has_key, cx).await;
            let _ = gate.update(cx, |gate, cx| {
                gate.remains = found.ok().flatten();
                cx.notify();
            });
        })
        .detach();
    }

    /// もう開けない作品の写しを消す。
    fn erase_remains(&mut self, cx: &mut Context<Self>) {
        let Some(remains) = self.remains.take() else {
            return;
        };
        let work = async move |gate: WeakEntity<Self>, cx: &mut AsyncApp| {
            remains.erase(cx).await?;
            let _ = gate.update(cx, |gate, cx| {
                gate.step = Step::Email;
                gate.say("この端末から、作品の写しを消しました", cx);
            });
            Ok(())
        };
        let back = |gate: &mut Self, cx: &mut Context<Self>| {
            gate.step = Step::Email;
            gate.find_remains(cx);
        };
        self.run("消しています", back, work, cx);
    }

    /// 頼みを始める。うまくいかなければ、`back` に戻して理由を出す。
    fn run(
        &mut self,
        label: &'static str,
        back: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        work: impl AsyncFnOnce(WeakEntity<Self>, &mut AsyncApp) -> Result<(), Stuck> + 'static,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        self.reason = None;
        self.step = Step::Busy(label);
        self.asking = Some(cx.spawn(async move |gate, cx| {
            let Err(stuck) = work(gate.clone(), cx).await else {
                return;
            };
            let _ = gate.update(cx, |gate, cx| {
                back(gate, cx);
                gate.error = Some(match stuck {
                    Stuck::Login(error) => error.to_string().into(),
                    Stuck::Ended => {
                        gate.log_out(cx);
                        LoginError::Ended.to_string().into()
                    }
                    Stuck::Other(error) => error.into(),
                });
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// 初めの画面に戻し、もらったログインの印を捨てる。
    fn log_out(&mut self, cx: &mut Context<Self>) {
        self.step = Step::Email;
        self.error = None;
        self.asking = None;
        self.approved = None;
        if let Some(session) = self.session.take() {
            let config = self.config.clone();
            // 前から開けるアカウントなら、印を残し、そのまま開けるようにする。
            let keep = self.current == Some(session.account);
            cx.spawn(async move |gate, cx| {
                if !keep {
                    login::drop_session(&session, cx).await;
                    // 加わったあとでやめたら、鍵が残っている。
                    let _ = gate.update(cx, |gate, cx| gate.find_remains(cx));
                }
                let _ = login::ask(config.sign_out(&session), cx).await;
            })
            .detach();
        }
        cx.notify();
    }

    // --- ログイン ---

    fn send_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let email = self.email.read(cx).value().trim().to_owned();
        if email.is_empty() {
            return self.email.update(cx, |email, cx| email.focus(window, cx));
        }
        let request = self.config.send_code(&email);
        let work = async move |gate: WeakEntity<Self>, cx: &mut AsyncApp| {
            login::ask(request, cx).await?;
            let _ = gate.update(cx, |gate, cx| gate.show_code(email, cx));
            Ok(())
        };
        self.run(
            "番号を送っています",
            |gate, _| gate.step = Step::Email,
            work,
            cx,
        );
    }

    fn show_code(&mut self, email: String, cx: &mut Context<Self>) {
        self.focus_code = true;
        self.code.update(cx, |card, cx| {
            card.set_texts(
                |texts| texts.description = format!("{email} に、6桁の番号を送りました。").into(),
                cx,
            );
            card.clear(cx);
            card.set_status(OTPCardStatus::Idle, cx);
            card.set_help_disabled(true, cx);
        });
        self.step = Step::Code(email);
        let timer = cx.background_executor().timer(RESEND);
        self.waiting = Some(cx.spawn(async move |gate, cx| {
            timer.await;
            let _ = gate.update(cx, |gate, cx| {
                gate.code
                    .update(cx, |card, cx| card.set_help_disabled(false, cx));
            });
        }));
        cx.notify();
    }

    fn enter_code(&mut self, code: &str, cx: &mut Context<Self>) {
        let Step::Code(email) = &self.step else {
            return;
        };
        let request = self.config.enter_code(email, code);
        // 確かめている間も、うまくいかなかった理由も、番号のカードに出す。
        self.asking = Some(cx.spawn(async move |gate, cx| {
            let error = match login::enter(request, cx).await {
                Ok(session) => return Self::logged_in(&gate, session, cx),
                Err(error) => error.to_string(),
            };
            let _ = gate.update(cx, |gate, cx| {
                gate.focus_code = true;
                gate.code.update(cx, |card, cx| {
                    card.set_texts(|texts| texts.error = error.into(), cx);
                    card.clear(cx);
                    card.set_status(OTPCardStatus::Error, cx);
                });
                cx.notify();
            });
        }));
    }

    fn start_google(&mut self, cx: &mut Context<Self>) {
        let config = self.config.clone();
        let work = async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            let verifier = new_verifier();
            login::keep_verifier(Some(&verifier), cx).await?;
            cx.update(|cx| {
                let host = host::get(cx);
                host.visit(&config.google(&verifier, &host.address()));
            });
            Ok(())
        };
        self.run(
            "Google に移っています",
            |gate, _| gate.step = Step::Email,
            work,
            cx,
        );
    }

    /// Google から戻ってきた。
    fn log_in(&mut self, request: fuminel_sync::login::Request, cx: &mut Context<Self>) {
        let work = async move |gate: WeakEntity<Self>, cx: &mut AsyncApp| {
            let _ = login::keep_verifier(None, cx).await;
            let session = login::enter(request, cx).await?;
            Self::logged_in(&gate, session, cx);
            Ok(())
        };
        self.run(
            "ログインしています",
            |gate, _| gate.step = Step::Email,
            work,
            cx,
        );
    }

    fn logged_in(gate: &WeakEntity<Self>, session: Session, cx: &mut AsyncApp) {
        let _ = gate.update(cx, |gate, cx| {
            gate.session = Some(session);
            gate.look(cx);
        });
    }

    // --- この端末を加える ---

    /// 切れそうなら取り直した、ログインの印。
    async fn session(gate: &WeakEntity<Self>, cx: &mut AsyncApp) -> Result<Session, Stuck> {
        let kept = gate.read_with(cx, |gate, _| (gate.config.clone(), gate.session.clone()));
        let Ok((config, Some(session))) = kept else {
            return Err(Stuck::Ended);
        };
        // サーバーは、承認を待つ間に切れる印では、頼みを受け付けない。
        let session = login::fresh(&config, &session, PAIRING_SECONDS + 60, cx).await?;
        let new = session.clone();
        let _ = gate.update(cx, |gate, _| gate.session = Some(new));
        Ok(session)
    }

    /// つないで、アカウントがあるかを聞く。
    async fn dial(
        gate: &WeakEntity<Self>,
        cx: &mut AsyncApp,
    ) -> Result<(Session, Wire, [u8; 32], bool), Stuck> {
        let session = Self::session(gate, cx).await?;
        let (wire, nonce, first) = Wire::open_as_new(&session, cx).await?;
        match first {
            ToClient::New { exists } => Ok((session, wire, nonce, exists)),
            ToClient::Refused(refusal) => Err(refused(refusal)),
            _ => Err(Stuck::Login(LoginError::Other)),
        }
    }

    /// ログインしたあと、次にすることを決める。
    fn look(&mut self, cx: &mut Context<Self>) {
        let work = async move |gate: WeakEntity<Self>, cx: &mut AsyncApp| {
            // この端末は、もう承認されていることがある。
            let session = Self::session(&gate, cx).await?;
            let kept = Kept::read(cx).await?;
            if let Some(identity) = kept.identity(&session.account) {
                Self::enter(&gate, session, identity, cx).await;
                return Ok(());
            }
            let (.., exists) = Self::dial(&gate, cx).await?;
            let _ = gate.update(cx, |gate, cx| {
                match exists {
                    true => gate.step = Step::Join,
                    false => gate.start_create(cx),
                }
                cx.notify();
            });
            Ok(())
        };
        self.run(
            "確かめています",
            |gate, _| gate.step = Step::Retry,
            work,
            cx,
        );
    }

    fn start_create(&mut self, cx: &mut Context<Self>) {
        let words = cx.new(|_| NewWords::new());
        let written = cx.subscribe(&words, |gate, words, _: &Written, cx| {
            gate.create(words, cx)
        });
        self.step = Step::Create(words, written);
    }

    /// 復元コードを控えたので、アカウントを作る。
    fn create(&mut self, words: Entity<NewWords>, cx: &mut Context<Self>) {
        let made = words.clone();
        let work = async move |gate: WeakEntity<Self>, cx: &mut AsyncApp| {
            let (session, wire, ..) = Self::dial(&gate, cx).await?;
            let (device, signer) = login::newcomer(cx).await?;
            let identity = Identity {
                account: session.account,
                device,
                signer,
                master: Master::new(),
            };
            let label = cx.update(|cx| host::get(cx).label());
            let create = made.read_with(cx, |words, _| identity.create(label, words.recovery()));
            wire.sender.send(&create);
            Self::joined(&wire, cx).await?;
            Self::finish(&gate, session, identity, cx).await
        };
        let back = |gate: &mut Self, cx: &mut Context<Self>| {
            let written = cx.subscribe(&words, |gate, words, _: &Written, cx| {
                gate.create(words, cx)
            });
            gate.step = Step::Create(words, written);
        };
        self.run("アカウントを作っています", back, work, cx);
    }

    /// 加わったという返事を待ち、包まれた主鍵を受け取る。
    async fn joined(wire: &Wire, cx: &AsyncApp) -> Result<(Vec<u8>, Option<Vec<u8>>), Stuck> {
        match wire.next(PATIENCE, cx).await {
            Some(ToClient::Joined { wrapped, given }) => Ok((wrapped, given)),
            Some(ToClient::Refused(refusal)) => Err(refused(refusal)),
            _ => Err(Stuck::Login(LoginError::Other)),
        }
    }

    /// 鍵を端末に残して、使い始める。
    async fn finish(
        gate: &WeakEntity<Self>,
        session: Session,
        identity: Identity,
        cx: &mut AsyncApp,
    ) -> Result<(), Stuck> {
        login::keep_identity(&identity, cx).await?;
        Self::enter(gate, session, identity, cx).await;
        Ok(())
    }

    /// 加わり終えた。ほかのアカウントから替わるなら、残っているものを消すかを先に聞く。
    ///
    /// 鍵はもう残してあるので、ここからは「もう一度試す」で続きから進める。
    async fn enter(
        gate: &WeakEntity<Self>,
        session: Session,
        identity: Identity,
        cx: &mut AsyncApp,
    ) {
        let me = login::account_name(&session.account);
        let current = gate.update(cx, |gate, cx| {
            gate.step = Step::Busy("開いています");
            cx.notify();
            gate.current
        });
        let remains = match current.is_ok_and(|current| current == Some(session.account)) {
            true => Ok(None),
            false => Remains::find(|account, _| account != me, cx).await,
        };
        match remains {
            Ok(None) => Self::open(gate, session, identity, None, cx).await,
            Ok(Some(remains)) => {
                let _ = gate.update(cx, |gate, cx| {
                    gate.step = Step::Switch(Box::new((session, identity)), remains);
                    cx.notify();
                });
            }
            Err(_) => Self::retry(
                gate,
                "前のアカウントのものが残っているかを、調べられませんでした。もう一度お試しください",
                cx,
            ),
        }
    }

    fn retry(gate: &WeakEntity<Self>, error: &'static str, cx: &mut AsyncApp) {
        let _ = gate.update(cx, |gate, cx| {
            gate.step = Step::Retry;
            gate.error = Some(error.into());
            cx.notify();
        });
    }

    /// ログインの印をこのアカウントのものに替えて、使い始める。替えられなければ、進まない。次に開いたときや
    /// ほかの画面で、前のアカウントが開くことになる。
    async fn open(
        gate: &WeakEntity<Self>,
        session: Session,
        identity: Identity,
        erase: Option<Remains>,
        cx: &mut AsyncApp,
    ) {
        if login::keep_session(Some(&session), cx).await.is_err() {
            return Self::retry(
                gate,
                "ログインを、この端末に残せませんでした。もう一度お試しください",
                cx,
            );
        }
        let _ = gate.update(cx, |_, cx| {
            cx.emit(Entered(RefCell::new(Some((session, identity, erase)))));
        });
    }

    /// 前のアカウントのものを、消すか残すかを選んだ。
    fn switch(&mut self, erase: bool, cx: &mut Context<Self>) {
        let step = mem::replace(&mut self.step, Step::Busy("開いています"));
        let Step::Switch(entered, remains) = step else {
            self.step = step;
            return;
        };
        self.asking = Some(cx.spawn(async move |gate, cx| {
            let (session, identity) = *entered;
            Self::open(&gate, session, identity, erase.then_some(remains), cx).await;
        }));
        cx.notify();
    }

    fn start_words(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let words = cx.new(|cx| OldWords::new("この端末を加える", window, cx));
        let typed = cx.subscribe(&words, Self::recover);
        self.step = Step::Words(words, typed);
        self.error = None;
        cx.notify();
    }

    /// 復元コードで入る。入力した画面は、終わるまでそのまま出しておく。
    fn recover(&mut self, words: Entity<OldWords>, typed: &Typed, cx: &mut Context<Self>) {
        let recovery = typed.0.clone();
        self.error = None;
        self.recovering = true;
        self.asking = Some(cx.spawn(async move |gate, cx| {
            let work = async |cx: &mut AsyncApp| {
                let (session, wire, nonce, _) = Self::dial(&gate, cx).await?;
                let (device, signer) = login::newcomer(cx).await?;
                let label = cx.update(|cx| host::get(cx).label());
                let new = new_device(device, &signer, label);
                wire.sender
                    .send(&recover(&recovery, &nonce, &session.account, new));
                let (wrapped, given) = Self::joined(&wire, cx).await?;
                let master = recovery.unwrap(&session.account, &wrapped, given.as_deref());
                let identity = Identity {
                    account: session.account,
                    device,
                    signer,
                    master: master.ok_or_else(|| refused(Refusal::Recovery))?,
                };
                Self::finish(&gate, session, identity, cx).await
            };
            let done = work(cx).await;
            let _ = gate.update(cx, |gate, cx| {
                gate.recovering = false;
                cx.notify();
            });
            let error: SharedString = match done {
                Ok(()) => return,
                Err(Stuck::Ended) => {
                    let _ = gate.update(cx, |gate, cx| {
                        gate.log_out(cx);
                        gate.error = Some(LoginError::Ended.to_string().into());
                    });
                    return;
                }
                Err(Stuck::Login(error)) => error.to_string().into(),
                Err(Stuck::Other(error)) => error.into(),
            };
            words.update(cx, |words, cx| words.fail(error, cx));
        }));
        cx.notify();
    }

    /// ログイン済みの端末に、承認を頼む。
    fn ask(&mut self, route: Route, cx: &mut Context<Self>) {
        let work = async move |gate: WeakEntity<Self>, cx: &mut AsyncApp| {
            let (session, wire, ..) = Self::dial(&gate, cx).await?;
            let (device, signer) = login::newcomer(cx).await?;
            let label = cx.update(|cx| host::get(cx).label());
            let mut newcomer = Newcomer::new(session.account, device, &signer, route);
            wire.sender.send(&ToServer::Ask {
                request: newcomer.request().clone(),
                label,
            });
            let step = match newcomer.scan() {
                Some(scan) => {
                    let scan = BASE64_URL_SAFE_NO_PAD.encode(scan.to_bytes());
                    let address = cx.update(|cx| host::get(cx).address());
                    Step::Scan(format!("{address}{PAIR}{scan}").into())
                }
                None => Step::Asking,
            };
            let show = |step: Step, cx: &mut AsyncApp| {
                let _ = gate.update(cx, |gate, cx| {
                    gate.step = step;
                    cx.notify();
                });
            };
            show(step, cx);
            loop {
                match wire.next(PAIRING, cx).await {
                    Some(ToClient::Claimed(claim)) => {
                        let code = Self::show_number(&mut newcomer, claim, &wire.sender);
                        if let Some(code) = code {
                            show(Step::Number(code.into(), false), cx);
                        }
                    }
                    Some(ToClient::Approved { claim, wrapped }) => {
                        if route == Route::Number {
                            // 相手の画面に「承認しました」と出たのを見てもらうまで、使わない。
                            let _ = gate.update(cx, |gate, cx| {
                                if let Step::Number(_, approved) = &mut gate.step {
                                    *approved = true;
                                }
                                gate.approved = Some(Rc::new((newcomer, signer, wrapped)));
                                cx.notify();
                            });
                            return Ok(());
                        }
                        let master = newcomer.open_scanned(&claim, &wrapped);
                        let identity = Identity {
                            account: session.account,
                            device,
                            signer,
                            master: master.ok_or_else(broken)?,
                        };
                        return Self::finish(&gate, session, identity, cx).await;
                    }
                    Some(ToClient::Denied) => {
                        // 断られたときは、ログインも取り消されている。次に使う前に確かめる。
                        let _ = gate.update(cx, |gate, _| {
                            if let Some(session) = &mut gate.session {
                                session.expires = 0;
                            }
                        });
                        return Err(Stuck::Other("承認されませんでした".into()));
                    }
                    Some(ToClient::Refused(refusal)) => return Err(refused(refusal)),
                    Some(_) => {}
                    None => {
                        return Err(Stuck::Other(
                            "接続が切れたか、時間がたちすぎました。もう一度お試しください".into(),
                        ));
                    }
                }
            }
        };
        self.approved = None;
        self.run("頼んでいます", |gate, _| gate.step = Step::Join, work, cx);
    }

    fn show_number(newcomer: &mut Newcomer, claim: Claim, sender: &Sender) -> Option<String> {
        let (nonce, code) = newcomer.claimed(claim)?;
        sender.send(&ToServer::Reveal { nonce });
        Some(code)
    }

    /// 相手の画面に「承認しました」と出たのを、利用者が見た。
    fn confirm_number(&mut self, cx: &mut Context<Self>) {
        let (Some(approved), Some(session)) = (self.approved.clone(), self.session.clone()) else {
            return;
        };
        let Step::Number(code, _) = &self.step else {
            return;
        };
        let code = code.clone();
        // クラウドには、もう加わっている。ここでは通信をせず、鍵を残せなければ同じ画面でもう一度試せるようにする。
        let work = async move |gate: WeakEntity<Self>, cx: &mut AsyncApp| {
            let (newcomer, signer, wrapped) = &*approved;
            let identity = Identity {
                account: session.account,
                device: newcomer.request().device,
                signer: Signer::from_seed(signer.seed()),
                master: newcomer.open_confirmed(wrapped).ok_or_else(broken)?,
            };
            Self::finish(&gate, session, identity, cx).await
        };
        let back = |gate: &mut Self, _: &mut Context<Self>| gate.step = Step::Number(code, true);
        self.run("鍵を受け取っています", back, work, cx);
    }

    fn back_to_join(&mut self, cx: &mut Context<Self>) {
        self.asking = None;
        self.approved = None;
        self.error = None;
        self.step = Step::Join;
        cx.notify();
    }

    // --- 画面 ---

    fn title(&self) -> &'static str {
        match &self.step {
            Step::Busy(_) | Step::Email | Step::Code(_) | Step::Retry => "ログイン",
            Step::Create(..) => "復元コードを控える",
            Step::Join => "この端末を加える",
            Step::Scan(_) => "QR を読んで承認",
            Step::Asking | Step::Number(..) => "番号で承認",
            Step::Words(..) => "復元コードで入る",
            Step::Switch(..) => "前のアカウントのものが残っています",
            Step::Erase => "この端末から作品の写しを消す",
        }
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        let button = |id: &'static str, label: &'static str, variant: ButtonVariant| {
            Button::new(id)
                .label(label)
                .size(ButtonSize::Sm)
                .variant(variant)
        };
        let wide = |button: Button| button.size(ButtonSize::Md).full_width(true);
        let column = div().w_full().flex().flex_col().gap(px(12.));
        let other = button("back-to-join", "ほかの方法にする", ButtonVariant::Outline)
            .on_click(cx.listener(|gate, _, _, cx| gate.back_to_join(cx)));
        match &self.step {
            Step::Busy(label) => column
                .items_center()
                .py(px(24.))
                .child(Loader::new("busy"))
                .child(note(*label, cx))
                .into_any_element(),
            Step::Email => column
                .child(
                    wide(button("google", "Google でログイン", ButtonVariant::Outline))
                        .on_click(cx.listener(|gate, _, _, cx| gate.start_google(cx))),
                )
                .child(div().flex().justify_center().child(note("または", cx)))
                .child(Input::new(&self.email).left_icon(Icon::new(IconName::Mail)))
                .child(
                    wide(button("send-code", "メールで番号を受け取る", ButtonVariant::Primary))
                        .on_click(cx.listener(|gate, _, window, cx| gate.send_code(window, cx))),
                )
                .child(note("初めての方は、そのままアカウントを作れます。", cx).text_center())
                .children(self.remains.as_ref().map(|remains| {
                    let what = match remains.has_keys() {
                        true => "前のアカウントの鍵や作品",
                        false => "作品の写し",
                    };
                    let unsent = if remains.unsent { UNSENT } else { "" };
                    let text = format!("この端末に、{what}が残っています。{unsent}");
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(note(text, cx).min_w_0())
                        .child(
                            div().flex_none().child(
                                button("erase-remains", "消す", ButtonVariant::Outline).on_click(
                                    cx.listener(|gate, _, _, cx| {
                                        gate.reason = None;
                                        gate.error = None;
                                        gate.step = Step::Erase;
                                        cx.notify();
                                    }),
                                ),
                            ),
                        )
                }))
                .into_any_element(),
            Step::Retry => column
                .child(
                    wide(button("retry", "もう一度試す", ButtonVariant::Primary))
                        .on_click(cx.listener(|gate, _, _, cx| gate.look(cx))),
                )
                .into_any_element(),
            Step::Code(_) => column
                .items_center()
                .child(
                    // 番号のカードと同じ幅にして、その左上に印を重ねる。
                    div()
                        .relative()
                        .w_full()
                        .max_w(px(356.))
                        .child(self.code.clone())
                        .child(
                            div()
                                .absolute()
                                .top(px(24.))
                                .left(px(24.))
                                .child(logo::mark(px(24.), cx)),
                        ),
                )
                .child(
                    button("other-email", "メールアドレスを変える", ButtonVariant::Ghost).on_click(
                        cx.listener(|gate, _, _, cx| {
                            gate.asking = None;
                            gate.step = Step::Email;
                            cx.notify();
                        }),
                    ),
                )
                .children(self.later(cx))
                .into_any_element(),
            Step::Create(words, _) => words.clone().into_any_element(),
            Step::Join => column
                .child(note(
                    "作品は、あなたの端末だけが持つ鍵で守られています。\
                     ログイン済みの端末で承認すると、この端末でも読み書きできます。",
                    cx,
                ))
                .child(
                    wide(button("by-scan", "QR で承認", ButtonVariant::Primary))
                        .on_click(cx.listener(|gate, _, _, cx| gate.ask(Route::Scan, cx))),
                )
                .child(
                    wide(button("by-number", "番号で承認", ButtonVariant::Outline))
                        .on_click(cx.listener(|gate, _, _, cx| gate.ask(Route::Number, cx))),
                )
                .child(note(
                    "QR は、ログイン済みのスマホのカメラで読みます。カメラが無ければ、番号を選んでください。",
                    cx,
                ))
                .child(
                    wide(button(
                        "by-words",
                        "使える端末が無い（復元コード）",
                        ButtonVariant::Ghost,
                    ))
                    .on_click(cx.listener(|gate, _, window, cx| gate.start_words(window, cx))),
                )
                .into_any_element(),
            Step::Scan(address) => column
                .child(note(
                    "ログイン済みのスマホのカメラでこの QR を読み、開いた Fuminel で「承認する」を押してください。",
                    cx,
                ))
                .child(div().flex().justify_center().child(qr(address, 232.)))
                .child(actions().child(other))
                .into_any_element(),
            Step::Asking => column
                .child(note(
                    "ログイン済みの端末で Fuminel を開き、お知らせの「確かめる」を押してください。ここに番号が出ます。",
                    cx,
                ))
                .child(
                    div()
                        .py(px(16.))
                        .flex()
                        .justify_center()
                        .child(Loader::new("asking")),
                )
                .child(actions().child(other))
                .into_any_element(),
            Step::Number(code, approved) => column
                .child(note(
                    "ログイン済みの端末に、この番号を入力してください。その端末に「承認しました」と出たら、\
                     下のボタンを押してください。",
                    cx,
                ))
                .child(
                    div()
                        .py(px(8.))
                        .flex()
                        .justify_center()
                        .text_size(px(36.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("{} {}", &code[..3], &code[3..])),
                )
                .child(
                    wide(button("approved", "「承認しました」と出た", ButtonVariant::Primary))
                        .disabled(!approved)
                        .on_click(cx.listener(|gate, _, _, cx| gate.confirm_number(cx))),
                )
                .child(actions().child(other))
                .into_any_element(),
            Step::Switch(_, remains) => column
                .child(note(
                    format!(
                        "前に使っていたアカウントの鍵や作品が、この端末に残っています。ほかの人も使う端末なら、\
                         消してください。{KEYS}"
                    ),
                    cx,
                ))
                .children(remains.unsent.then(|| message("unsent", LOST)))
                .child(
                    wide(button("keep-others", "残して続ける", ButtonVariant::Primary))
                        .on_click(cx.listener(|gate, _, _, cx| gate.switch(false, cx))),
                )
                .child(
                    wide(button("erase-others", "消して続ける", ButtonVariant::Destructive))
                        .on_click(cx.listener(|gate, _, _, cx| gate.switch(true, cx))),
                )
                .into_any_element(),
            Step::Erase => column
                .child(note(
                    "前に使っていたアカウントの作品です。クラウドにある作品は消えません。\
                     アカウントを削除していれば、ここにある写しが最後のものです。",
                    cx,
                ))
                .children(
                    self.remains
                        .as_ref()
                        .is_some_and(Remains::has_keys)
                        .then(|| note(KEYS, cx)),
                )
                .children(
                    self.remains
                        .as_ref()
                        .is_some_and(|remains| remains.unsent)
                        .then(|| message("unsent", LOST)),
                )
                .child(
                    actions()
                        .child(
                            button("keep-remains", "やめる", ButtonVariant::Outline).on_click(
                                cx.listener(|gate, _, _, cx| {
                                    gate.step = Step::Email;
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            button("erase-now", "この端末から消す", ButtonVariant::Destructive)
                                .on_click(cx.listener(|gate, _, _, cx| gate.erase_remains(cx))),
                        ),
                )
                .into_any_element(),
            Step::Words(words, _) => column
                .child(note(
                    "アカウントを作ったときに保管した復元コードを入力してください。復元コードも、\
                     ログイン済みの端末も無い場合は、運営であっても作品を元に戻すことができません。",
                    cx,
                ))
                .child(words.clone())
                .children(self.can_leave().then(|| actions().child(other)))
                .into_any_element(),
        }
    }

    /// 札の題。ログインの初めの画面では、印と名前を大きく出す。
    fn heading(&self, cx: &App) -> Div {
        let title = self.title();
        if !matches!(self.step, Step::Busy(_) | Step::Email | Step::Retry) {
            return div()
                .flex()
                .items_center()
                .gap(px(10.))
                .text_size(px(18.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(logo::mark(px(24.), cx))
                .child(div().min_w_0().child(title));
        }
        div()
            .pt(px(12.))
            .pb(px(8.))
            .flex()
            .flex_col()
            .items_center()
            .child(logo::mark(px(80.), cx))
            .child(
                div()
                    .mt(px(16.))
                    .text_size(px(28.))
                    .line_height(px(36.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Fuminel"),
            )
            .child(
                div()
                    .mt(px(2.))
                    .text_color(cx.theme().text_secondary)
                    .child(title),
            )
    }

    /// 題と中身を載せる札。
    fn card(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let account = self.session.as_ref().map(|session| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(note(session.email.clone(), cx).min_w_0().truncate())
                .children(self.can_leave().then(|| {
                    div().flex_none().child(
                        Button::new("other-account")
                            .label("別のアカウント")
                            .size(ButtonSize::Sm)
                            .variant(ButtonVariant::Ghost)
                            .on_click(cx.listener(|gate, _, _, cx| gate.log_out(cx))),
                    )
                }))
        });
        div()
            .w_full()
            .p(px(24.))
            .rounded(px(16.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.bg)
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(self.heading(cx))
            .children(self.reason.clone().map(|reason| {
                Alert::new("gate-reason")
                    .tone(AlertTone::Info)
                    .child(AlertDescription::new().child(reason))
            }))
            .children(self.error.clone().map(|error| message("gate-error", error)))
            .child(self.body(cx))
            .children(account)
            .children(self.later(cx))
    }

    /// やめてよいか。進めている途中と、加わり終えたあとは、やめさせない。やめたつもりでも、鍵が残る。
    fn can_leave(&self) -> bool {
        !self.recovering && !matches!(self.step, Step::Busy(_) | Step::Switch(..))
    }

    fn later(&self, cx: &mut Context<Self>) -> Option<Button> {
        (self.can_skip && self.can_leave()).then(|| {
            Button::new("later")
                .label("あとでログインする")
                .size(ButtonSize::Sm)
                .variant(ButtonVariant::Ghost)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(Entered(RefCell::new(None)))))
        })
    }
}

fn broken() -> Stuck {
    Stuck::Other("鍵を受け取れませんでした。もう一度お試しください".into())
}

impl Render for Gate {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if mem::take(&mut self.focus_code) {
            self.code.update(cx, |code, cx| code.focus(window, cx));
        }
        // 低い画面でも、番号の欄がキーボードに隠れにくいようにする。
        let low = is_compact(window) || window.viewport_size().height < px(640.);
        self.code.update(cx, |code, cx| {
            code.set_orb_size(if low { 140. } else { 204. }, cx)
        });
        // 番号のカードは、それだけで1枚の札になっている。
        let card = match self.step {
            Step::Code(_) => self.body(cx),
            _ => self.card(cx).into_any_element(),
        };
        let width = match &self.step {
            Step::Create(words, _) => words.read(cx).width(400.),
            _ => 400.,
        };
        div()
            .id("gate")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .p(px(16.))
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(width))
                    .flex_none()
                    .my_auto()
                    .child(card),
            )
    }
}
