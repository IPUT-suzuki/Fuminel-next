//! Fuminel のサーバー。Web 版を配信し、端末どうしの同期を取り次ぐ。
//!
//! - `FUMINEL_ADDR`：待ち受けるアドレス（既定 `127.0.0.1:8080`）
//! - `FUMINEL_SITE`：配信するフォルダ（既定 `target/site`）
//!
//! クラウドを使うときは、次もすべて要る。無ければ配信だけをし、画面はログイン無しで、端末の中だけに残す。
//!
//! - `FUMINEL_SUPABASE_URL`：Supabase のアドレス（`https://….supabase.co`）
//! - `FUMINEL_SUPABASE_KEY`：公開してよい鍵（`sb_publishable_…`）
//! - `FUMINEL_DATABASE_URL`：同じ Supabase の PostgreSQL の接続文字列。秘密なので、表示もコミットもしない。
//!   直接か session 方式でつなぐ。6543 番の transaction 方式では動かない
//! - `FUMINEL_DB_CA_CERT`：Supabase の証明書のファイル。別の機械のデータベースにつなぐときに要る
//!
//! 資料に画像を入れられるようにするには、次も要る。無ければ、画像だけが使えない。
//!
//! - `FUMINEL_STORAGE_KEY`：同じ Supabase の秘密の鍵（`sb_secret_…`）。何でもできる鍵なので、表示もコミットもしない
//! - `FUMINEL_STORAGE_BUCKET`：画像を置く、非公開のバケットの名前（既定 `images`）
//!
//! 中継（Cloudflare Tunnel や Traefik）の後ろに置くときは、次も要る。無ければ、どの端末も中継からの接続に見え、
//! ログイン前の接続の数を、まとめて1つの所として数える。
//!
//! - `FUMINEL_CLIENT_IP_HEADER`：端末の番地を中継が入れる見出し（Cloudflare なら `CF-Connecting-IP`）。
//!   中継を通らずにつなげる所では、だれでも偽れるので使わない
//!
//! 同期をするのは、1つのデータベースに1つのサーバーだけ。入れ替えのときは、新しいほうも配信はすぐ始め、
//! 同期は、古いほうが終わりの合図（SIGTERM）で終わってから始める。

use std::{env, error::Error};

use tokio::{net::TcpListener, signal};

use fuminel_server::{Cloud, Config, Server};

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
            client_ip: match read("FUMINEL_CLIENT_IP_HEADER") {
                Some(name) => Some(name.parse()?),
                None => None,
            },
            storage: read("FUMINEL_STORAGE_KEY").map(|key| {
                let bucket = read("FUMINEL_STORAGE_BUCKET");
                (key, bucket.unwrap_or_else(|| "images".into()))
            }),
        }),
        [None, None, None] => None,
        _ => return Err(format!("{} は、すべて要ります", names.join("、")).into()),
    };
    let end = end()?;
    let server = Server::new(Config {
        site: read("FUMINEL_SITE").unwrap_or_else(|| "target/site".into()),
        cloud,
    })
    .await?;
    let listener = TcpListener::bind(&addr).await?;
    println!("http://{}", listener.local_addr()?);
    server.run(listener, end).await;
    Ok(())
}

/// 終わりの合図。
#[cfg(unix)]
fn end() -> std::io::Result<impl Future<Output = ()>> {
    let mut stop = signal::unix::signal(signal::unix::SignalKind::terminate())?;
    Ok(async move {
        tokio::select! {
            _ = signal::ctrl_c() => {}
            _ = stop.recv() => {}
        }
    })
}

#[cfg(not(unix))]
fn end() -> std::io::Result<impl Future<Output = ()>> {
    Ok(async {
        let _ = signal::ctrl_c().await;
    })
}
