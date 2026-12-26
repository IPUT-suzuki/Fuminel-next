//! 何人分もの保存を、1回の書き込みにまとめる。
//!
//! データベースは、書き込みを終えるたびにディスクを待つので、書いている人が増えると回数が効く。前の書き込みを
//! 待っている間に来た分を、次の1回で一緒に書く。わざと待たせることはないので、1人のときの速さは変わらない。

use std::{sync::Arc, time::Duration};

use sqlx::PgPool;
use tokio::{
    sync::{Mutex, mpsc, oneshot},
    time::timeout,
};
use uuid::Uuid;

use crate::store::Result;

/// 一度にまとめる数。
const MOST: usize = 64;
/// 並べて書く数。1つの組の返事が届くまでの間に、もう1つを書く。CPU 1つのデータベースで測ると、これより増やしても
/// 速くならず、1組が小さくなって、ディスクに書く回数だけが増えた。
const WORKERS: usize = 2;
/// これより大きいものは、まとめない。ほかの人の小さい保存を待たせる。
const LARGE: usize = 64 << 10;
/// 1回の書き込みを待つ長さ。データベースの側の期限（30秒）より長くする。接続が黙って切れても、全員を待たせ続けない。
const PATIENCE: Duration = Duration::from_secs(35);

/// 残す変更のまとまり。
pub struct Save {
    pub account: Uuid,
    pub doc: i64,
    pub device: i64,
    pub count: i64,
    pub bytes: Vec<u8>,
}

/// 付いた番号（[`crate::store::Kept`] の形）と、そのあとの使用量。
type Saved = (i64, i64);
type Waiting = (Save, oneshot::Sender<Result<Saved>>);

#[derive(Clone)]
pub struct Saver {
    pool: PgPool,
    queue: mpsc::Sender<Waiting>,
}

impl Saver {
    pub fn new(pool: PgPool) -> Self {
        let (queue, waiting) = mpsc::channel(MOST);
        let waiting = Arc::new(Mutex::new(waiting));
        for _ in 0..WORKERS {
            tokio::spawn(work(pool.clone(), waiting.clone()));
        }
        Self { pool, queue }
    }

    /// 残し終えてから返す。
    pub async fn save(&self, save: Save) -> Result<Saved> {
        if save.bytes.len() > LARGE {
            return one(&self.pool, &save).await;
        }
        let (answer, answered) = oneshot::channel();
        let queued = self.queue.send((save, answer)).await;
        queued.map_err(|_| sqlx::Error::WorkerCrashed)?;
        answered.await.map_err(|_| sqlx::Error::WorkerCrashed)?
    }
}

async fn work(pool: PgPool, waiting: Arc<Mutex<mpsc::Receiver<Waiting>>>) {
    let mut group = Vec::new();
    // 錠は、受け取る間だけ持つ。
    while waiting.lock().await.recv_many(&mut group, MOST).await > 0 {
        let (saves, answers): (Vec<_>, Vec<_>) = group.drain(..).unzip();
        let saving = timeout(PATIENCE, all(&pool, &saves)).await;
        match saving.unwrap_or(Err(sqlx::Error::PoolTimedOut)) {
            Ok(saved) => {
                for (answer, saved) in answers.into_iter().zip(saved) {
                    let _ = answer.send(Ok(saved));
                }
            }
            // 1つでも誤りがあると、まとめた全部が取り消される。ほかの人を巻き込まないように、1つずつやり直す。
            Err(sqlx::Error::Database(_)) if saves.len() > 1 => {
                for (answer, save) in answers.into_iter().zip(saves) {
                    let _ = answer.send(one(&pool, &save).await);
                }
            }
            // つながらないときは、待つだけ長くなるので、やり直さない。端末がつなぎ直して、続きから送る。
            Err(error) => {
                let error = error.to_string();
                for answer in answers {
                    let _ = answer.send(Err(sqlx::Error::Protocol(error.clone())));
                }
            }
        }
    }
}

/// 同じ人のものは、部屋の中で1つずつ来るので、1つの組にも、並べて書いている組にも、2つは入らない。
async fn all(pool: &PgPool, saves: &[Save]) -> Result<Vec<Saved>> {
    if let [save] = saves {
        return Ok(vec![one(pool, save).await?]);
    }
    let column = |of: fn(&Save) -> i64| saves.iter().map(of).collect::<Vec<_>>();
    // アカウントが無ければ、使用量も無い。
    let sql = "select p.new_seq, coalesce(p.now_used, 0) \
               from unnest($1::uuid[], $2::bigint[], $3::bigint[], $4::bigint[], $5::bytea[]) \
                      with ordinality as s (account, doc, device, count, bytes, at) \
               cross join lateral \
                    fuminel.push_counted(s.account, s.doc, s.device, s.count, s.bytes) p \
               order by s.at";
    sqlx::query_as(sql)
        .bind(saves.iter().map(|save| save.account).collect::<Vec<_>>())
        .bind(column(|save| save.doc))
        .bind(column(|save| save.device))
        .bind(column(|save| save.count))
        .bind(saves.iter().map(|save| &save.bytes[..]).collect::<Vec<_>>())
        .fetch_all(pool)
        .await
}

async fn one(pool: &PgPool, save: &Save) -> Result<Saved> {
    let sql = "select new_seq, coalesce(now_used, 0) \
               from fuminel.push_counted($1, $2, $3, $4, $5)";
    sqlx::query_as(sql)
        .bind(save.account)
        .bind(save.doc)
        .bind(save.device)
        .bind(save.count)
        .bind(&save.bytes)
        .fetch_one(pool)
        .await
}
