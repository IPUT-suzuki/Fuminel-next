//! 何人分もの保存を、1回の書き込みにまとめる。
//!
//! データベースは、書き込みを終えるたびにディスクを待つので、書いている人が増えると回数が効く。前の書き込みを
//! 待っている間に来た分を、次の1回で一緒に書く。わざと待たせることはないので、1人のときの速さは変わらない。

use std::{sync::Arc, time::Duration};

use sqlx::{PgConnection, Postgres, error::DatabaseError, pool::PoolConnection};
use tokio::{
    sync::{Mutex, mpsc, oneshot},
    time::timeout,
};
use uuid::Uuid;

use crate::store::{Pool, Result};

/// 一度にまとめる数。
const MOST: usize = 64;
/// 並べて書く数。1つの組の返事が届くまでの間に、もう1つを書く。CPU 1つのデータベースで測ると、これより増やしても
/// 速くならず、1組が小さくなって、ディスクに書く回数だけが増えた。
const WORKERS: usize = 2;
/// これより大きいものは、まとめない。ほかの人の小さい保存を待たせる。
const LARGE: usize = 64 << 10;
/// 1回の書き込みを待つ長さ。データベースの側の期限（30秒）より長くする。接続が黙って切れても、全員を待たせ続けない。
const PATIENCE: Duration = Duration::from_secs(35);

/// 残す変更のまとまり。番号は、もう決まっている。
pub struct Save {
    pub account: Uuid,
    pub doc: i64,
    pub seq: i64,
    pub device: i64,
    pub count: i64,
    /// この文書に残した、すべてのまとまりの大きさの合計。
    pub total: i64,
    pub bytes: Vec<u8>,
}

type Waiting = (Save, oneshot::Sender<Result<()>>);

#[derive(Clone)]
pub struct Saver {
    pool: Pool,
    queue: mpsc::Sender<Waiting>,
}

impl Saver {
    pub fn new(pool: Pool) -> Self {
        let (queue, waiting) = mpsc::channel(MOST);
        let waiting = Arc::new(Mutex::new(waiting));
        for _ in 0..WORKERS {
            tokio::spawn(work(pool.clone(), waiting.clone()));
        }
        Self { pool, queue }
    }

    /// 残し終えてから返す。
    pub async fn save(&self, save: Save) -> Result<()> {
        if save.bytes.len() > LARGE {
            let mut connection = self.pool.get().acquire().await?;
            return write(&mut connection, &[save]).await;
        }
        let (answer, answered) = oneshot::channel();
        let queued = self.queue.send((save, answer)).await;
        queued.map_err(|_| sqlx::Error::WorkerCrashed)?;
        answered.await.map_err(|_| sqlx::Error::WorkerCrashed)?
    }
}

async fn work(pool: Pool, waiting: Arc<Mutex<mpsc::Receiver<Waiting>>>) {
    let mut group = Vec::new();
    // 返すたびに確かめる1往復を省くために、次が並んでいる間は、同じ接続を持ち続ける。
    let mut held: Option<PoolConnection<Postgres>> = None;
    loop {
        if !waiting.try_lock().is_ok_and(|waiting| !waiting.is_empty()) {
            held = None;
        }
        // 錠は、受け取る間だけ持つ。
        if waiting.lock().await.recv_many(&mut group, MOST).await == 0 {
            return;
        }
        let (saves, answers): (Vec<_>, Vec<_>) = group.drain(..).unzip();
        let saving = async {
            let connection = match &mut held {
                Some(connection) => connection,
                None => held.insert(pool.get().acquire().await?),
            };
            write(connection, &saves).await
        };
        let saved = timeout(PATIENCE, saving).await;
        match saved.unwrap_or(Err(sqlx::Error::PoolTimedOut)) {
            Ok(()) => {
                for answer in answers {
                    let _ = answer.send(Ok(()));
                }
            }
            // 1つでも誤りがあると、まとめた全部が取り消される。ほかの人を巻き込まないように、1つずつやり直す。
            Err(sqlx::Error::Database(error)) if saves.len() > 1 && !is_busy(&*error) => {
                held = None;
                for (answer, save) in answers.into_iter().zip(saves) {
                    let saving = async { write(&mut *pool.get().acquire().await?, &[save]).await };
                    let saved = timeout(PATIENCE, saving).await;
                    let _ = answer.send(saved.unwrap_or(Err(sqlx::Error::PoolTimedOut)));
                }
            }
            // つながらないときは、待つだけ長くなるので、やり直さない。端末がつなぎ直して、続きから送る。
            Err(error) => {
                held = None;
                let error = error.to_string();
                for answer in answers {
                    let _ = answer.send(Err(sqlx::Error::Protocol(error.clone())));
                }
            }
        }
    }
}

/// 期限切れや資源の不足など、どれか1つの保存のせいではない誤り。やり直しても、また待つだけになる。
fn is_busy(error: &dyn DatabaseError) -> bool {
    let code = error.code().unwrap_or_default();
    code.starts_with("53") || code.starts_with("57")
}

/// 同じ人のものは、部屋の中で1つずつ来るので、1つの組にも、並べて書いている組にも、2つは入らない。
async fn write(connection: &mut PgConnection, saves: &[Save]) -> Result<()> {
    let column = |of: fn(&Save) -> i64| saves.iter().map(of).collect::<Vec<_>>();
    // 1番なら、文書の行も一緒に作る。作った行は、同じ文の中からは見えない。
    //
    // 遅れて届いた書き込みが、もう部分に替えた番号や、消した作品の所に入ると、番号と使用量が狂うので、入れない。
    let sql = "with s as (select * from unnest($1::uuid[], $2::bigint[], $3::bigint[], $4::bigint[], \
                                               $5::bigint[], $6::bigint[], $7::bytea[]) \
                          as s (account, doc, seq, device, count, total, bytes)), \
                    new as (insert into fuminel.docs (account, id) \
                            select account, doc from s where seq = 1 on conflict do nothing) \
               insert into fuminel.batches (account, doc, seq, device, count, total, bytes) \
               select s.account, s.doc, s.seq, s.device, s.count, s.total, s.bytes from s \
                 left join fuminel.docs d on d.account = s.account and d.id = s.doc \
                where case when d.id is null then s.seq = 1 else not d.erased and s.seq > d.base end";
    let written = sqlx::query(sql)
        .bind(saves.iter().map(|save| save.account).collect::<Vec<_>>())
        .bind(column(|save| save.doc))
        .bind(column(|save| save.seq))
        .bind(column(|save| save.device))
        .bind(column(|save| save.count))
        .bind(column(|save| save.total))
        .bind(saves.iter().map(|save| &save.bytes[..]).collect::<Vec<_>>())
        .execute(connection)
        .await?;
    match written.rows_affected() == saves.len() as u64 {
        true => Ok(()),
        false => Err(sqlx::Error::Protocol("もう替えた番号に書こうとした".into())),
    }
}
