//! サーバーの中身。入口は `main.rs`。

mod doors;
mod flow;
mod hub;
mod ledger;
mod login;
mod meter;
mod saver;
mod socket;
mod store;
mod turn;

use std::{
    error::Error,
    net::SocketAddr,
    pin::{Pin, pin},
    sync::Arc,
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
use store::Store;
use turn::turned;

/// 同時につなげる数。
const CONNECTIONS: usize = 10_000;
/// 同時に開いておく HTTP の接続の数。同期に移ったものは数えない。超えた分は、空くまで待たせる。
/// 1本がソケットとファイルを1つずつ開いても、よくある上限の1024に、同期の分を残す。
const REQUESTS: usize = 400;
/// ログインを確かめている途中の接続の数。つながったものとは別に数え、ログインの無い接続だけで全体を埋められない
/// ようにする。
const GREETINGS: usize = 1_000;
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
}

pub struct Server {
    app: Router,
    /// 同期の順番を取るための、つなぎ方と、口を開けているか。
    turn: Option<(PgConnectOptions, watch::Sender<bool>, Store)>,
}

#[derive(Clone)]
struct Sync {
    hub: Arc<Hub>,
    doors: Doors,
    inside: Arc<Semaphore>,
    open: watch::Sender<bool>,
    client_ip: Option<HeaderName>,
}

impl Server {
    /// 表を用意する。待ち受けは、まだ始めない。
    pub async fn new(config: Config) -> Result<Self, Box<dyn Error>> {
        let files = ServeDir::new(config.site)
            .precompressed_br()
            .precompressed_gzip();
        let mut app = Router::new().route("/healthz", get(|| async { "ok" }));
        let (mut public, mut auth, mut turn) = (Value::Null, String::new(), None);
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
            auth = format!("{url}/auth/v1");
            public = json!({ "auth": auth, "key": key });
            let options = store::options(&cloud.database, cloud.certificate.as_deref())?;
            let store = Store::open(options.clone()).await?;
            let login = Login::new(auth.clone(), key);
            let kept = store.clone();
            let open = watch::Sender::new(false);
            let sync = Sync {
                hub: Arc::new(Hub::new(store, login)),
                doors: Doors::new(GREETINGS),
                inside: Arc::new(Semaphore::new(CONNECTIONS)),
                open: open.clone(),
                client_ip: cloud.client_ip,
            };
            let hub = sync.hub.clone();
            tokio::spawn(async move { hub.login.renew().await });
            app = app.route("/sync", get(connect).with_state(sync));
            turn = Some((options, open, kept));
        }
        let policy = HeaderValue::from_str(&policy(&auth))?;
        let doors = Doors::new(REQUESTS);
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
            }));
        Ok(Self { app, turn })
    }

    /// `end` まで動かす。終わるときは、同期を切り、送りかけのものを少しだけ待つ。
    pub async fn run(self, listener: TcpListener, end: impl Future<Output = ()>) {
        let (ending, ended) = watch::channel(false);
        if let Some((options, open, store)) = self.turn {
            let lost = move || store.renew();
            tokio::spawn(turn::keep(options, open, ended.clone(), lost));
        }
        tokio::spawn(accept(listener, self.app, ended));
        end.await;
        ending.send_replace(true);
        let _ = timeout(ENDING, ending.closed()).await;
    }
}

async fn accept(listener: TcpListener, app: Router, mut ended: watch::Receiver<bool>) {
    let requests = Arc::new(Semaphore::new(REQUESTS));
    loop {
        let accepting = async {
            let request = requests.clone().acquire_owned().await;
            (request, listener.accept().await)
        };
        let (request, accepted) = tokio::select! {
            () = turned(&mut ended, true) => return,
            accepting = accepting => accepting,
        };
        match accepted {
            Ok((stream, peer)) => {
                #[cfg(target_os = "linux")]
                let _ = socket2::SockRef::from(&stream).set_tcp_user_timeout(Some(STALLED));
                let answering = answer(stream, peer, app.clone(), ended.clone());
                tokio::spawn(async move {
                    answering.await;
                    drop(request);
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
    let Some(door) = door else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    // 大きなものは、分けて送られてくる。
    upgrade
        // 何も送ってこない接続のために、大きな場所を取っておかない。
        .read_buffer_size(8 << 10)
        .max_message_size(CHUNK + 1)
        .max_frame_size(CHUNK + 1)
        .on_upgrade(async move |socket| {
            socket::serve(socket, sync.hub, door, sync.inside, open).await;
        })
}

/// 画面が読み込めるものを、このサーバーと、ログインの窓口だけにする。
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
