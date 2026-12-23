//! Fuminel のサーバー。いまは Web 版を配信するだけ。
//!
//! - `FUMINEL_ADDR`：待ち受けるアドレス（既定 `127.0.0.1:8080`）
//! - `FUMINEL_SITE`：配信するフォルダ（既定 `target/site`）

use std::{env, io};

use axum::{
    Router,
    extract::Request,
    http::{HeaderValue, header::CACHE_CONTROL},
    middleware::{self, Next},
    response::Response,
    routing::get,
};
use tokio::net::TcpListener;
use tower_http::services::ServeDir;

#[tokio::main]
async fn main() -> io::Result<()> {
    let addr = env::var("FUMINEL_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let site = env::var("FUMINEL_SITE").unwrap_or_else(|_| "target/site".into());

    let app = Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .fallback_service(ServeDir::new(site).precompressed_br().precompressed_gzip())
        .layer(middleware::from_fn(cache));

    let listener = TcpListener::bind(&addr).await?;
    println!("http://{}", listener.local_addr()?);
    axum::serve(listener, app).await
}

/// 名前に中身の印が付いたものは、ずっと残してよい。ほかは、使う前に毎回確かめさせる。
async fn cache(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let marked = path.starts_with("/app-") || path.starts_with("/fonts-");
    let mut response = next.run(request).await;
    let kept = if marked && response.status().is_success() {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static(kept));
    response
}
