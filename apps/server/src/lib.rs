//! サーバーの中身。入口は `main.rs`。

mod hub;
mod login;
mod meter;
mod socket;
mod store;

use std::{error::Error, sync::Arc};

use axum::{
    Json, Router,
    extract::{Request, State, WebSocketUpgrade},
    http::{HeaderName, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use fuminel_protocol::CHUNK;
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tower_http::services::ServeDir;

use hub::Hub;
use login::Login;
use store::Store;

/// 同時につなげる数。
const CONNECTIONS: usize = 10_000;
/// そのうち、ログインを確かめている途中の数。別に数え、ログインの無い接続だけで全体を埋められないようにする。
const DOORS: usize = 1_000;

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
}

#[derive(Clone)]
struct Sync {
    hub: Arc<Hub>,
    doors: Arc<Semaphore>,
    inside: Arc<Semaphore>,
}

pub async fn router(config: Config) -> Result<Router, Box<dyn Error>> {
    let files = ServeDir::new(config.site)
        .precompressed_br()
        .precompressed_gzip();
    let mut app = Router::new().route("/healthz", get(|| async { "ok" }));
    let (mut public, mut auth) = (Value::Null, String::new());
    if let Some(cloud) = config.cloud {
        let url = cloud.url.trim_end_matches('/');
        auth = format!("{url}/auth/v1");
        public = json!({ "auth": auth, "key": cloud.key });
        let store = Store::open(&cloud.database, cloud.certificate.as_deref()).await?;
        let login = Login::new(auth.clone(), cloud.key);
        let sync = Sync {
            hub: Arc::new(Hub::new(store, login)),
            doors: Arc::new(Semaphore::new(DOORS)),
            inside: Arc::new(Semaphore::new(CONNECTIONS)),
        };
        let hub = sync.hub.clone();
        tokio::spawn(async move { hub.login.renew().await });
        app = app.route("/sync", get(connect).with_state(sync));
    }
    let policy = HeaderValue::from_str(&policy(&auth))?;
    Ok(app
        .route("/config.json", get(async || Json(public)))
        .fallback_service(files)
        .layer(middleware::from_fn(move |request: Request, next: Next| {
            let policy = policy.clone();
            async move { guard(next, request, policy).await }
        })))
}

async fn connect(State(sync): State<Sync>, upgrade: WebSocketUpgrade) -> Response {
    let Ok(door) = sync.doors.try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    // 大きなものは、分けて送られてくる。
    upgrade
        // 何も送ってこない接続のために、大きな場所を取っておかない。
        .read_buffer_size(8 << 10)
        .max_message_size(CHUNK + 1)
        .max_frame_size(CHUNK + 1)
        .on_upgrade(async move |socket| {
            socket::serve(socket, sync.hub, door, sync.inside).await;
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
