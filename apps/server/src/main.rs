//! Fuminel のサーバー。いまは Web 版を配信するだけ。
//!
//! - `FUMINEL_ADDR`：待ち受けるアドレス（既定 `127.0.0.1:8080`）
//! - `FUMINEL_SITE`：配信するフォルダ（既定 `target/site`）

use std::{env, io};

use axum::{Router, routing::get};
use tokio::net::TcpListener;
use tower_http::services::ServeDir;

#[tokio::main]
async fn main() -> io::Result<()> {
    let addr = env::var("FUMINEL_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let site = env::var("FUMINEL_SITE").unwrap_or_else(|_| "target/site".into());

    let app = Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .fallback_service(ServeDir::new(site).precompressed_br().precompressed_gzip());

    let listener = TcpListener::bind(&addr).await?;
    println!("http://{}", listener.local_addr()?);
    axum::serve(listener, app).await
}
