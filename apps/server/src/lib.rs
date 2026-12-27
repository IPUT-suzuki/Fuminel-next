//! サーバーの中身。入口は `main.rs`。

mod doors;
mod flow;
mod hub;
mod ledger;
mod login;
mod meter;
mod saver;
mod socket;
mod storage;
mod store;
mod turn;

/// 試験だけで使う。
#[doc(hidden)]
pub mod inside {
    pub use crate::{ledger::Next, store::Store};
}

use std::{
    error::Error,
    net::SocketAddr,
    pin::{Pin, pin},
    sync::{Arc, OnceLock},
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    Json, Router,
    body::{Body, Bytes, HttpBody},
    extract::{ConnectInfo, Request, State, WebSocketUpgrade},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use fuminel_protocol::CHUNK;
use hyper::{
    body::{Frame, Incoming, SizeHint},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{Value, json};
use sqlx::postgres::PgConnectOptions;
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Semaphore, watch},
    time::{sleep, timeout},
};
use tower::ServiceExt;
use tower_http::services::ServeDir;

use doors::{Door, Doors};
use hub::Hub;
use login::Login;
use storage::Storage;
use store::Store;
use turn::turned;

/// 同時につなげる数。
const CONNECTIONS: usize = 10_000;
/// 同時に扱う HTTP の接続の数。同期に移ったものは数えない。超えた分は、空くまで待たせる。
const REQUESTS: usize = 1_000;
/// 空くのを待たせておく接続の数。これも超えたら、すぐに切る。
const QUEUE: usize = 1_000;
/// 1つの所からの、HTTP の頼みの数。初めて開くときは大きいファイルをいくつか読むので、同じ学校や職場の何十人かが
/// 一度に開いても足りる数にする。
const REQUESTS_EACH: usize = 200;
/// ログインを確かめている途中の接続の数。つながったものとは別に数え、ログインの無い接続だけで全体を埋められない
/// ようにする。
const GREETINGS: usize = 1_000;
/// 1つの所からの、ログインを確かめている途中の接続の数。どれもすぐ終わる。
const GREETINGS_EACH: usize = 100;
/// 始めたときにデータベースにつながらなければ、これだけ間を置いて試し続ける。
const AGAIN: Duration = Duration::from_secs(5);
/// 送ったものを相手が少しも受け取らないときに、切るまで待つ長さ。遅くても、進んでいれば切らない。
#[cfg(target_os = "linux")]
const STALLED: Duration = Duration::from_secs(30);
/// 頼みの見出しを送り終えるまでと、次の頼みまで待つ長さ。
const HEADER: Duration = Duration::from_secs(30);
/// 終わるときに待つ長さ。
const ENDING: Duration = Duration::from_secs(8);

pub struct Config {
    /// 配信するフォルダ。
    pub site: String,
    pub cloud: Option<Cloud>,
}

pub struct Cloud {
    pub url: String,
    pub key: String,
    pub database: String,
    pub certificate: Option<String>,
    /// つないできた端末の番地を、前にある中継が入れる見出し。
    pub client_ip: Option<HeaderName>,
    /// 画像の置き場の、秘密の鍵とバケットの名前。無ければ、画像は使えない。
    pub storage: Option<(String, String)>,
}

pub struct Server {
    app: Router,
    starting: Option<Starting>,
}

/// 同期を始めるのに要るもの。
struct Starting {
    options: PgConnectOptions,
    /// 始めたときに、データベースにつながらなければ `None`。
    store: Option<Store>,
    login: Login,
    storage: Option<Storage>,
    hub: Arc<OnceLock<Arc<Hub>>>,
    /// 口を開けているか。
    open: watch::Sender<bool>,
}

#[derive(Clone)]
struct Sync {
    /// 口を開ける前に入る。
    hub: Arc<OnceLock<Arc<Hub>>>,
    doors: Doors,
    inside: Arc<Semaphore>,
    open: watch::Sender<bool>,
    client_ip: Option<HeaderName>,
}

impl Server {
    /// 表を用意する。待ち受けは、まだ始めない。
    ///
    /// データベースにつながらないだけなら、誤りにしない。画面は配れるので、つながったときに同期を始める。設定や表の
    /// 誤りなら、前の版が動き続けられるように、始めない。
    pub async fn new(config: Config) -> Result<Self, Box<dyn Error>> {
        let files = ServeDir::new(config.site)
            .precompressed_br()
            .precompressed_gzip();
        let mut app = Router::new();
        let (mut public, mut auth, mut starting) = (Value::Null, String::new(), None);
        let client_ip = config.cloud.as_ref().and_then(|c| c.client_ip.clone());
        if let Some(cloud) = config.cloud {
            // 貼り付けたときに付いた空白は、落とす。
            let key = cloud.key.trim().to_owned();
            if !login::is_public(&key) {
                let error = "FUMINEL_SUPABASE_KEY には、公開してよい鍵（sb_publishable_…）だけを\
                             入れてください";
                return Err(error.into());
            }
            let url = cloud.url.trim_end_matches('/');
            let storage = cloud
                .storage
                .map(|(key, bucket)| (key.trim().to_owned(), bucket));
            if storage
                .as_ref()
                .is_some_and(|(key, _)| login::is_public(key))
            {
                let error = "FUMINEL_STORAGE_KEY には、秘密の鍵（sb_secret_…）を入れてください";
                return Err(error.into());
            }
            let storage = storage.map(|(key, bucket)| Storage::new(url, key, bucket));
            auth = format!("{url}/auth/v1");
            public = json!({ "auth": auth, "key": key });
            let options = store::options(&cloud.database, cloud.certificate.as_deref())?;
            let store = match Store::open(options.clone()).await {
                Err(sqlx::Error::Io(error)) => {
                    eprintln!("データベースにつながらないので、画面だけを配ります：{error}");
                    None
                }
                opened => Some(opened?),
            };
            let (hub, open) = (Arc::default(), watch::Sender::new(false));
            let sync = Sync {
                hub: Arc::clone(&hub),
                doors: Doors::new(GREETINGS, GREETINGS_EACH),
                inside: Arc::new(Semaphore::new(CONNECTIONS)),
                open: open.clone(),
                client_ip: cloud.client_ip,
            };
            app = app.route("/sync", get(connect).with_state(sync));
            starting = Some(Starting {
                options,
                store,
                login: Login::new(auth.clone(), key),
                storage,
                hub,
                open,
            });
        }
        let policy = HeaderValue::from_str(&policy(&auth))?;
        let doors = Doors::new(REQUESTS, REQUESTS_EACH);
        let app = app
            .route("/config.json", get(async || Json(public)))
            .fallback_service(files)
            .layer(middleware::from_fn(move |request: Request, next: Next| {
                let policy = policy.clone();
                let peer = request.extensions().get::<ConnectInfo<SocketAddr>>();
                let from = peer
                    .map(|peer| doors::origin(peer.0.ip(), client_ip.as_ref(), request.headers()));
                let door = from.map(|from| doors.take(from));
                async move {
                    match door {
                        // 1つの所から、同時に頼みすぎている。
                        Some(None) => StatusCode::TOO_MANY_REQUESTS.into_response(),
                        door => hold(guard(next, request, policy).await, door.flatten()),
                    }
                }
            }))
            // 混んでいるだけで、止まったと見なされないように、枠を数えない。
            .route("/healthz", get(|| async { "ok" }));
        Ok(Self { app, starting })
    }

    /// `end` まで動かす。終わるときは、同期を切り、送りかけのものを少しだけ待つ。
    pub async fn run(self, listener: TcpListener, end: impl Future<Output = ()>) {
        let (ending, ended) = watch::channel(false);
        if let Some(starting) = self.starting {
            tokio::spawn(starting.run(ended.clone()));
        }
        tokio::spawn(accept(listener, self.app, ended));
        end.await;
        ending.send_replace(true);
        let _ = timeout(ENDING, ending.closed()).await;
    }
}

impl Starting {
    /// データベースにつながるのを待ち、同期を始める。
    async fn run(self, mut ended: watch::Receiver<bool>) {
        let mut store = self.store;
        let store = loop {
            if let Some(store) = store {
                break store;
            }
            tokio::select! {
                () = turned(&mut ended, true) => return,
                () = sleep(AGAIN) => {}
            }
            let opened = Store::open(self.options.clone()).await;
            store = opened
                .inspect_err(|error| eprintln!("データベースにつながりません：{error}"))
                .ok();
        };
        let hub = Arc::new(Hub::new(store.clone(), self.login, self.storage));
        let hub = self.hub.get_or_init(|| hub).clone();
        let sweeping = hub.clone();
        tokio::spawn(async move { sweeping.sweep().await });
        tokio::spawn(async move { hub.login.renew().await });
        turn::keep(self.options, self.open, ended, move || store.renew()).await;
    }
}

async fn accept(listener: TcpListener, app: Router, mut ended: watch::Receiver<bool>) {
    let requests = Arc::new(Semaphore::new(REQUESTS));
    let queue = Arc::new(Semaphore::new(QUEUE));
    loop {
        let accepted = tokio::select! {
            () = turned(&mut ended, true) => return,
            accepted = listener.accept() => accepted,
        };
        match accepted {
            Ok((stream, peer)) => {
                // 同じ機械の中からの動作確認は、混んでいても待たせない。
                let near = peer.ip().to_canonical().is_loopback();
                let waiting = queue.clone().try_acquire_owned();
                if !near && waiting.is_err() {
                    continue;
                }
                #[cfg(target_os = "linux")]
                let _ = socket2::SockRef::from(&stream).set_tcp_user_timeout(Some(STALLED));
                let (requests, app, ended) = (requests.clone(), app.clone(), ended.clone());
                tokio::spawn(async move {
                    let _request = match near {
                        true => None,
                        false => requests.acquire_owned().await.ok(),
                    };
                    drop(waiting);
                    answer(stream, peer, app, ended).await;
                });
            }
            // 開けるファイルの数を使い切ったときなど。少し待てば空く。
            Err(_) => sleep(Duration::from_secs(1)).await,
        }
    }
}

/// 1本の HTTP の接続。
async fn answer(
    stream: TcpStream,
    peer: SocketAddr,
    app: Router,
    mut ended: watch::Receiver<bool>,
) {
    let service = service_fn(move |mut request: hyper::Request<Incoming>| {
        request.extensions_mut().insert(ConnectInfo(peer));
        app.clone().oneshot(request)
    });
    let connection = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER)
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades();
    let mut connection = pin!(connection);
    // 相手が切っただけの誤りなので、どちらも見ない。
    tokio::select! {
        _ = connection.as_mut() => {}
        () = turned(&mut ended, true) => {
            connection.as_mut().graceful_shutdown();
            let _ = connection.await;
        }
    }
}

async fn connect(
    State(sync): State<Sync>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let open = sync.open.subscribe();
    let from = doors::origin(peer.ip(), sync.client_ip.as_ref(), &headers);
    // ほかのサーバーがまだ同期をしているか、つなぎすぎている。端末は、少し待ってつなぎ直す。
    let door = (*open.borrow()).then(|| sync.doors.take(from)).flatten();
    let (Some(door), Some(hub)) = (door, sync.hub.get().cloned()) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    // 大きなものは、分けて送られてくる。
    upgrade
        // 何も送ってこない接続のために、大きな場所を取っておかない。
        .read_buffer_size(8 << 10)
        .max_message_size(CHUNK + 1)
        .max_frame_size(CHUNK + 1)
        .on_upgrade(async move |socket| {
            socket::serve(socket, hub, door, sync.inside, open).await;
        })
}

/// 画面が読み込めるものを、このサーバーと、ログインの窓口と画像の置き場のある Supabase だけにする。
fn policy(auth: &str) -> String {
    let origin = auth.trim_end_matches("/auth/v1");
    // `wasm-unsafe-eval` は Wasm を動かすのに要る。文字から JavaScript を作ることは許さない。
    format!(
        "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; \
         connect-src 'self' {origin}; img-src 'self' data: blob:; font-src 'self' data: blob:; \
         worker-src 'self'; manifest-src 'self'; base-uri 'none'; form-action 'none'; \
         frame-ancestors 'none'"
    )
}

/// 送り終えるまで、枠を持たせた中身。
struct Held {
    body: Body,
    _door: Option<Door>,
}

impl HttpBody for Held {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        Pin::new(&mut self.body).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

/// 送り終えるまで、`door` の枠を返さない。
fn hold(response: Response, door: Option<Door>) -> Response {
    response.map(|body| Body::new(Held { body, _door: door }))
}

/// 残してよい長さと、画面を守る決まりを付ける。
async fn guard(next: Next, request: Request, policy: HeaderValue) -> Response {
    let path = request.uri().path();
    // 名前に中身の印が付いたものは、ずっと残してよい。ほかは、使う前に毎回確かめさせる。
    let marked = path.starts_with("/app-") || path.starts_with("/fonts-");
    let mut response = next.run(request).await;
    let kept = match marked && response.status().is_success() {
        true => "public, max-age=31536000, immutable",
        false => "no-cache",
    };
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_SECURITY_POLICY, policy);
    let set: [(HeaderName, &str); 6] = [
        (header::CACHE_CONTROL, kept),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::STRICT_TRANSPORT_SECURITY, "max-age=31536000"),
        (
            HeaderName::from_static("cross-origin-opener-policy"),
            "same-origin",
        ),
        (
            HeaderName::from_static("permissions-policy"),
            "camera=(), microphone=(), geolocation=()",
        ),
    ];
    for (name, value) in set {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}
