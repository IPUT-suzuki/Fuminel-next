//! 同期をするサーバーを、1つのデータベースに1つだけにする。
//!
//! 端末への知らせや、外した端末を切ることは、1つのサーバーの中でしか届かない。入れ替えのときに新旧が並んでも、
//! データベースの錠を持っているほうだけが同期をする。

use std::time::Duration;

use sqlx::{Connection, Executor, PgConnection, postgres::PgConnectOptions};
use tokio::{
    sync::watch,
    time::{sleep, timeout},
};

/// 錠の番号。データベースごとに別になる。
const LOCK: i64 = 0x0066_756d_696e_656c;
/// 錠を取れたか、まだ持っているかを確かめる間隔。
const CHECK: Duration = Duration::from_secs(1);
/// データベースの返事を待つ長さ。
const PATIENCE: Duration = Duration::from_secs(5);
/// 錠の接続を使わないまま、データベースが切るまでの長さ。持っている間は [`CHECK`] ごとに使う。サーバーが急に
/// 落ちたり、線が黙って途切れたりしても、前の錠が長く残って、次に始められなくならないようにする。
const UNUSED: &str = "set idle_session_timeout = '15s'";
/// 終わるときに、同期の接続が切れるのを待つ長さ。
const LEAVING: Duration = Duration::from_secs(5);

/// `now` が `to` になるまで待つ。もう変わらないときも戻る。
pub async fn turned(now: &mut watch::Receiver<bool>, to: bool) {
    let _ = now.wait_for(|now| *now == to).await;
}

/// 錠を持っている間だけ、`open` を `true` にする。`ended` になったら、接続が切れるのを待って錠を放す。
///
/// 錠の接続が切れたら、いまの同期の接続をすべて切り、`lost` を呼んでから取り直す。
pub async fn keep(
    options: PgConnectOptions,
    open: watch::Sender<bool>,
    mut ended: watch::Receiver<bool>,
    lost: impl Fn(),
) {
    let (mut connection, mut held) = (None, false);
    loop {
        let checked = tokio::select! {
            () = turned(&mut ended, true) => break,
            checked = timeout(PATIENCE, check(&options, &mut connection, held)) => checked,
        };
        let now = matches!(checked, Ok(Ok(true)));
        if !matches!(checked, Ok(Ok(_))) {
            connection = None;
        }
        if held && !now {
            eprintln!("データベースの錠の接続が切れたので、同期を止めて取り直します");
            open.send_replace(false);
            tokio::select! {
                () = turned(&mut ended, true) => break,
                () = open.closed() => {}
            }
            lost();
        } else if now && !held {
            open.send_replace(true);
        }
        held = now;
        tokio::select! {
            () = turned(&mut ended, true) => break,
            () = sleep(CHECK) => {}
        }
    }
    open.send_replace(false);
    let _ = timeout(LEAVING, open.closed()).await;
    if let Some(mut connection) = connection {
        let releasing = async {
            connection
                .execute("select pg_advisory_unlock_all()")
                .await?;
            connection.close().await
        };
        let _ = timeout(CHECK, releasing).await;
    }
}

/// 錠を持っているか。持っていなければ、取ってみる。
async fn check(
    options: &PgConnectOptions,
    connection: &mut Option<PgConnection>,
    held: bool,
) -> sqlx::Result<bool> {
    let connection = match connection {
        Some(connection) => connection,
        None => {
            let new = connection.insert(PgConnection::connect_with(options).await?);
            new.execute(UNUSED).await?;
            new
        }
    };
    if held {
        connection.execute("select 1").await?;
        return Ok(true);
    }
    let sql = "select pg_try_advisory_lock($1)";
    sqlx::query_scalar(sql)
        .bind(LOCK)
        .fetch_one(connection)
        .await
}
