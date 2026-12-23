//! Fuminel のサーバー。Web 版を配信し、端末どうしの同期を取り次ぐ。
//!
//! - `FUMINEL_ADDR`：待ち受けるアドレス（既定 `127.0.0.1:8080`）
//! - `FUMINEL_SITE`：配信するフォルダ（既定 `target/site`）
//!
//! クラウドを使うときは、次もすべて要る。無ければ配信だけをし、画面はログイン無しで、端末の中だけに残す。
//!
//! - `FUMINEL_SUPABASE_URL`：Supabase のアドレス（`https://….supabase.co`）
//! - `FUMINEL_SUPABASE_KEY`：公開してよい鍵（`sb_publishable_…`）
//! - `FUMINEL_DATABASE_URL`：PostgreSQL の接続文字列。秘密なので、表示もコミットもしない
//! - `FUMINEL_DB_CA_CERT`：Supabase の証明書のファイル。別の機械のデータベースにつなぐときに要る

use std::{env, error::Error};

use axum::Router;
use tokio::net::TcpListener;

use fuminel_server::{Cloud, Config, router};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let read = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
    let addr = read("FUMINEL_ADDR").unwrap_or_else(|| "127.0.0.1:8080".into());
    let names = [
        "FUMINEL_SUPABASE_URL",
        "FUMINEL_SUPABASE_KEY",
        "FUMINEL_DATABASE_URL",
    ];
    let cloud = match names.map(read) {
        [Some(url), Some(key), Some(database)] => Some(Cloud {
            url,
            key,
            database,
            certificate: read("FUMINEL_DB_CA_CERT"),
        }),
        [None, None, None] => None,
        _ => return Err(format!("{} は、すべて要ります", names.join("、")).into()),
    };
    let app: Router = router(Config {
        site: read("FUMINEL_SITE").unwrap_or_else(|| "target/site".into()),
        cloud,
    })
    .await?;
    let listener = TcpListener::bind(&addr).await?;
    println!("http://{}", listener.local_addr()?);
    axum::serve(listener, app).await?;
    Ok(())
}
