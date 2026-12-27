//! データベースとのやり取り。

use std::{
    collections::HashMap,
    error::Error,
    sync::{Arc, PoisonError, RwLock},
    time::Duration,
};

use fuminel_crypto::{Account, Given, Holder, sha256};
use fuminel_protocol::{Device, Doc, Image, Keys, Mark, NewDevice, Opened, Sealed, Tag};
use sqlx::{
    Connection, Executor, PgConnection, PgPool, Row,
    postgres::{PgConnectOptions, PgPoolOptions, PgSslMode},
};
use tokio::{sync::mpsc, time::timeout};
use uuid::Uuid;

use crate::{
    ledger::{Ledger, Next, Row as Line},
    saver::{Save, Saver},
    storage::Storage,
};

#[derive(Clone)]
pub struct Store(Pool, Saver, mpsc::UnboundedSender<Seen>);

/// つながった端末と、そのログイン。
type Seen = (Uuid, i64, Option<Uuid>);

/// データベースとの接続。線が途切れたあとで、まるごと新しくできる。
#[derive(Clone)]
pub struct Pool {
    options: PgConnectOptions,
    now: Arc<RwLock<PgPool>>,
}

pub type Result<T, E = sqlx::Error> = std::result::Result<T, E>;

/// Supabase で、transaction 方式の接続を受ける番号。
const TRANSACTION_POOLER: u16 = 6543;

/// これより長く使っていない接続は、使う前に、まだつながっているかを確かめる。
const IDLE: Duration = Duration::from_secs(10);

/// 初めにつなぐときに、返事を待つ長さ。
const FIRST: Duration = Duration::from_secs(10);

/// 使わない接続を閉じるまでの長さ。データベースの側の期限（[`LIMITS`]）より短くする。
const UNUSED: Duration = Duration::from_secs(240);

/// 1つの接続にかける期限。線が黙って途切れると、データベースは切れたことに気づかないので、残った接続が錠や
/// 接続の数をふさぎ続けないようにする。
const LIMITS: &str = "set statement_timeout = '30s'; set idle_session_timeout = '5min'; \
                      set idle_in_transaction_session_timeout = '30s'";

/// 登録できる端末の数と、外した記録を残す数。容量に数えないので、数で限る。
/// ブラウザのデータが消えるたびに1つ増えるので、毎週そうなる人でも何年も届かない数にする。
const DEVICES: i64 = fuminel_protocol::DEVICES as i64;

/// 端末を加えようとした結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Added {
    Done,
    /// 同じ番号で鍵の違う端末が、もうある。
    Taken,
    /// 端末が多すぎる。
    Full,
}

/// 部分と、その目録。
type Parts<'a> = (Vec<(Tag, Option<Vec<u8>>)>, &'a [u8]);

/// 部分を替えた結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Replaced {
    /// まとまりを除いた使用量と、消したまとまりの大きさの合計。
    Done(u64, u64),
    /// ほかの端末が先に替えていた。
    Stale,
    /// 容量がいっぱい。
    Full,
}

impl Replaced {
    fn new((code, size, folded): (i64, Option<i64>, Option<i64>)) -> Self {
        match (code, size.zip(folded)) {
            (0, Some((size, folded))) => Self::Done(from_db(size), from_db(folded)),
            (-2, _) => Self::Full,
            _ => Self::Stale,
        }
    }
}

/// 台帳にする行。`a` は `fuminel.accounts`。
macro_rules! lines {
    () => {
        "(select coalesce(json_agg(json_build_array(l.doc, l.erased, l.head, encode(l.mark, 'hex'), \
                                                    l.base, l.manifest, l.size, l.total, l.folded, \
                                                    l.images)), \
                          '[]')::text \
            from fuminel.ledger l where l.account = a.id) as lines"
    };
}

type Listed = (i64, bool, i64, Option<String>, i64, i64, i64, i64, i64, i64);

fn lines(text: &str) -> Result<Vec<Line>> {
    let listed: Vec<Listed> =
        serde_json::from_str(text).map_err(|error| sqlx::Error::Decode(error.into()))?;
    let line =
        |(doc, erased, head, mark, base, manifest, size, total, folded, images): Listed| Line {
            doc: from_db(doc),
            erased,
            head: from_db(head),
            mark: mark.and_then(|mark| Some(u64::from_str_radix(&mark, 16).ok()?.to_be_bytes())),
            base: from_db(base),
            manifest: from_db(manifest),
            size: from_db(size),
            total: from_db(total),
            folded: from_db(folded),
            images: from_db(images),
        };
    Ok(listed.into_iter().map(line).collect())
}

/// つながった端末に、初めに知らせること。
pub struct Overview {
    /// データベースから読んだ、おおよその大きさ。
    pub size: usize,
    /// 断ったログインだった。
    pub denied: bool,
    /// この端末を確かめる公開の鍵。外されていれば `None`。
    pub public: Option<Vec<u8>>,
    /// 利用者がこの端末を外した。
    pub removed: bool,
    pub docs: Vec<(Doc, u64, Option<Mark>)>,
    pub ledger: Ledger,
    pub devices: Vec<Device>,
    /// 復元コードを確かめる公開の鍵。
    pub recovery: Vec<u8>,
    pub keys: Keys,
}

/// 復元コードで入るのに要るもの。
#[derive(sqlx::FromRow)]
pub struct Words {
    #[sqlx(rename = "recovery_public")]
    pub public: Vec<u8>,
    /// 復元コードを作ったときに包んだ主鍵と、そのあとで新しくされた主鍵。
    #[sqlx(rename = "recovery_wrapped")]
    pub wrapped: Vec<u8>,
    #[sqlx(rename = "recovery_given")]
    pub given: Option<Vec<u8>>,
}

/// 主鍵を新しくするときの、復元コードの側。
pub enum Renewed<'a> {
    /// 端末 `.0` を外す。復元コードはそのままで、新しい主鍵を渡す。
    Removed(u64, &'a Given),
    /// 復元コードを替える。
    Words {
        public: &'a [u8],
        wrapped: &'a [u8],
        holder: &'a Holder,
    },
}

/// 新しい主鍵を渡す相手。
pub struct Holders {
    pub generation: u64,
    pub devices: Vec<(u64, Option<Holder>)>,
    pub recovery: Option<Holder>,
}

// 番号は、データベースでは符号の付いた64ビットとして持つ。
fn to_db(id: u64) -> i64 {
    id.cast_signed()
}

fn from_db(id: i64) -> u64 {
    id.cast_unsigned()
}

fn uuid(account: &Account) -> Uuid {
    Uuid::from_bytes(*account)
}

/// つなぎ方。同じ機械の中でなければ、相手が本物かを必ず確かめる。
pub fn options(url: &str, certificate: Option<&str>) -> Result<PgConnectOptions, Box<dyn Error>> {
    let mut options: PgConnectOptions = url.parse()?;
    // つないだ間だけ効く設定と錠を使うので、問い合わせのたびに相手の替わる接続では動かない。
    if options.get_port() == TRANSACTION_POOLER {
        let error = "FUMINEL_DATABASE_URL には、直接か session 方式の接続文字列を入れてください\
                     （6543 番の transaction 方式では動きません）";
        return Err(error.into());
    }
    let near = ["localhost", "127.0.0.1", "::1"].contains(&options.get_host())
        || options.get_socket().is_some();
    if !near {
        options = options.ssl_mode(PgSslMode::VerifyFull);
    }
    if let Some(certificate) = certificate {
        options = options.ssl_root_cert(certificate);
    }
    Ok(options)
}

impl Pool {
    pub fn get(&self) -> PgPool {
        let now = self.now.read().unwrap_or_else(PoisonError::into_inner);
        now.clone()
    }
}

fn pool_options() -> PgPoolOptions {
    PgPoolOptions::new()
        .max_connections(10)
        .idle_timeout(UNUSED)
        // 使う前に毎回確かめると、そのたびに1往復かかる。しばらく使っていないものだけを確かめる。
        .test_before_acquire(false)
        .before_acquire(|connection, about| {
            Box::pin(async move {
                if about.idle_for > IDLE {
                    connection.ping().await?;
                }
                Ok(true)
            })
        })
        .after_connect(|connection, _| {
            Box::pin(async move {
                connection.execute(LIMITS).await?;
                Ok(())
            })
        })
}

impl Store {
    /// 表を用意して、つなぐ。
    pub async fn open(options: PgConnectOptions) -> Result<Self> {
        let connecting = timeout(FIRST, PgConnection::connect_with(&options));
        let late = |_| sqlx::Error::Io(std::io::ErrorKind::TimedOut.into());
        let mut connection = connecting.await.map_err(late)??;
        // 表の版の記録も、外に出ない schema に置く。前のサーバーがまだ書いているので、表の錠を長く待つと、その間の
        // 保存も止めてしまう。待ちすぎたら、前の版のままにする。
        connection
            .execute(
                "set lock_timeout = '10s'; \
                 create schema if not exists fuminel; set search_path to fuminel",
            )
            .await?;
        // `run` は、裏で動かす仕事の中から呼べない（sqlx の型の都合）。中身は同じ。
        sqlx::migrate!()
            .run_direct(None, &mut connection, false)
            .await?;
        connection.close().await?;
        let pool = pool_options().connect_with(options.clone()).await?;
        let pool = Pool {
            options,
            now: Arc::new(RwLock::new(pool)),
        };
        let saver = Saver::new(pool.clone());
        let (seen, waiting) = mpsc::unbounded_channel();
        tokio::spawn(see(pool.clone(), waiting));
        Ok(Self(pool, saver, seen))
    }

    /// データベースとの線が途切れた。前の接続は、返事を待ち続けているものも含めて使うのをやめ、つなぎ直す。
    pub fn renew(&self) {
        let new = pool_options().connect_lazy_with(self.0.options.clone());
        *self.0.now.write().unwrap_or_else(PoisonError::into_inner) = new;
    }

    /// 端末がつながった時刻と、そのログインを、あとで書く。
    pub fn see(&self, account: &Account, device: u64, login: &str) {
        let login = login.parse().ok();
        let _ = self.2.send((uuid(account), to_db(device), login));
    }

    /// アカウントが無ければ `None`。
    pub async fn recovery(&self, account: &Account) -> Result<Option<Words>> {
        let sql = "select recovery_public, recovery_wrapped, recovery_given \
                   from fuminel.accounts where id = $1";
        sqlx::query_as(sql)
            .bind(uuid(account))
            .fetch_optional(&self.0.get())
            .await
    }

    /// アカウントを作る。もうあれば `false`。ログインの利用者が消えていれば、外部キーの誤りになる。
    pub async fn create(
        &self,
        account: &Account,
        device: &NewDevice,
        recovery: &[u8],
        wrapped: &[u8],
        holder: &Holder,
    ) -> Result<bool> {
        let mut transaction = self.0.get().begin().await?;
        let made = sqlx::query(
            "insert into fuminel.accounts \
               (id, recovery_public, recovery_wrapped, recovery_holder, recovery_tag) \
             values ($1, $2, $3, $4, $5) on conflict do nothing",
        )
        .bind(uuid(account))
        .bind(recovery)
        .bind(wrapped)
        .bind(&holder.public)
        .bind(&holder.tag[..])
        .execute(&mut *transaction)
        .await?;
        if made.rows_affected() == 0 {
            return Ok(false);
        }
        add_device(&mut *transaction, account, device, false).await?;
        transaction.commit().await?;
        Ok(true)
    }

    /// 端末を加える。`by_words` なら、承認されたのではなく、復元コードで加わる。
    pub async fn add_device(
        &self,
        account: &Account,
        device: &NewDevice,
        by_words: bool,
    ) -> Result<Added> {
        let sql = "select count(*) from fuminel.devices where account = $1 and id <> $2";
        let others: i64 = sqlx::query_scalar(sql)
            .bind(uuid(account))
            .bind(to_db(device.id))
            .fetch_one(&self.0.get())
            .await?;
        if others >= DEVICES {
            return Ok(Added::Full);
        }
        let added = add_device(&self.0.get(), account, device, by_words).await?;
        Ok(match added {
            true => Added::Done,
            false => Added::Taken,
        })
    }

    /// このログインを断ったことを残す。印の期限より長く、1日残す。
    pub async fn deny(&self, account: &Account, login: &str) -> Result<()> {
        let sql = "with old as (delete from fuminel.denied where at < now() - interval '1 day' \
                                 and (account, login) <> ($1, $2)) \
                   insert into fuminel.denied (account, login) values ($1, $2) \
                   on conflict (account, login) do update set at = now()";
        sqlx::query(sql)
            .bind(uuid(account))
            .bind(&sha256(login.as_bytes())[..])
            .execute(&self.0.get())
            .await?;
        Ok(())
    }

    /// 断ったログインか。
    pub async fn is_denied(&self, account: &Account, login: &str) -> Result<bool> {
        let sql = "select exists (select 1 from fuminel.denied where account = $1 and login = $2)";
        sqlx::query_scalar(sql)
            .bind(uuid(account))
            .bind(&sha256(login.as_bytes())[..])
            .fetch_one(&self.0.get())
            .await
    }

    pub async fn remove_device(&self, account: &Account, device: u64) -> Result<()> {
        remove_device(&self.0.get(), account, device).await?;
        Ok(())
    }

    /// 端末が、新しい主鍵を受け取る鍵を残す。
    pub async fn register(&self, account: &Account, device: u64, holder: &Holder) -> Result<()> {
        let sql = "update fuminel.devices set holder = $3, tag = $4 where account = $1 and id = $2";
        sqlx::query(sql)
            .bind(uuid(account))
            .bind(to_db(device))
            .bind(&holder.public)
            .bind(&holder.tag[..])
            .execute(&self.0.get())
            .await?;
        Ok(())
    }

    /// 主鍵の世代。
    pub async fn generation(&self, account: &Account) -> Result<u64> {
        let sql = "select generation from fuminel.accounts where id = $1";
        let generation = sqlx::query_scalar(sql).bind(uuid(account));
        generation.fetch_one(&self.0.get()).await.map(from_db)
    }

    pub async fn holders(&self, account: &Account) -> Result<Holders> {
        type Kept = (Option<Vec<u8>>, Option<Vec<u8>>);
        let holder = |(public, tag): Kept| {
            let tag = tag?.try_into().ok()?;
            Some(Holder {
                public: public?,
                tag,
            })
        };
        let sql =
            "select generation, recovery_holder, recovery_tag from fuminel.accounts where id = $1";
        let (generation, public, tag): (i64, _, _) = sqlx::query_as(sql)
            .bind(uuid(account))
            .fetch_one(&self.0.get())
            .await?;
        let sql = "select id, holder, tag from fuminel.devices where account = $1";
        let devices: Vec<(i64, _, _)> = sqlx::query_as(sql)
            .bind(uuid(account))
            .fetch_all(&self.0.get())
            .await?;
        let devices = devices.into_iter();
        Ok(Holders {
            generation: from_db(generation),
            devices: devices
                .map(|(id, public, tag)| (from_db(id), holder((public, tag))))
                .collect(),
            recovery: holder((public, tag)),
        })
    }

    /// 主鍵を新しくして、残りの端末に渡す。`devices` のうち、渡すものの無い端末は外す。外した端末の、最後の
    /// ログインを返す。
    pub async fn rotate(
        &self,
        account: &Account,
        recovery: Renewed<'_>,
        devices: &[(u64, Option<Given>)],
    ) -> Result<Vec<Uuid>> {
        let mut transaction = self.0.get().begin().await?;
        let mut logins = Vec::new();
        match recovery {
            Renewed::Removed(remove, given) => {
                sqlx::query(
                    "update fuminel.accounts set generation = generation + 1, \
                     recovery_given = $2, recovery_tag = $3 where id = $1",
                )
                .bind(uuid(account))
                .bind(&given.wrapped)
                .bind(&given.tag[..])
                .execute(&mut *transaction)
                .await?;
                logins.extend(remove_device(&mut *transaction, account, remove).await?);
            }
            Renewed::Words {
                public,
                wrapped,
                holder,
            } => {
                sqlx::query(
                    "update fuminel.accounts set generation = generation + 1, \
                     recovery_public = $2, recovery_wrapped = $3, recovery_holder = $4, \
                     recovery_tag = $5, recovery_given = null where id = $1",
                )
                .bind(uuid(account))
                .bind(public)
                .bind(wrapped)
                .bind(&holder.public)
                .bind(&holder.tag[..])
                .execute(&mut *transaction)
                .await?;
            }
        }
        for (device, given) in devices {
            let Some(given) = given else {
                logins.extend(remove_device(&mut *transaction, account, *device).await?);
                continue;
            };
            sqlx::query(
                "update fuminel.devices set wrapped = $3, tag = $4 where account = $1 and id = $2",
            )
            .bind(uuid(account))
            .bind(to_db(*device))
            .bind(&given.wrapped)
            .bind(&given.tag[..])
            .execute(&mut *transaction)
            .await?;
        }
        transaction.commit().await?;
        Ok(logins)
    }

    /// ログインを終わらせる。印を取り直せなくなり、Supabase もその印を受け付けない。
    pub async fn end_logins(&self, account: &Account, logins: &[Uuid]) -> Result<()> {
        let sql = "delete from auth.sessions where user_id = $1 and id = any ($2)";
        sqlx::query(sql)
            .bind(uuid(account))
            .bind(logins)
            .execute(&self.0.get())
            .await?;
        Ok(())
    }

    /// アカウントとクラウドの中身を消し、ログインもできなくする。
    pub async fn delete_account(&self, account: &Account) -> Result<()> {
        let mut transaction = self.0.get().begin().await?;
        for sql in [
            "delete from fuminel.accounts where id = $1",
            "delete from auth.users where id = $1",
        ] {
            sqlx::query(sql)
                .bind(uuid(account))
                .execute(&mut *transaction)
                .await?;
        }
        transaction.commit().await
    }

    /// 端末 `device` を確かめるのに要ることと、確かめたあとに知らせること。アカウントが無ければ `None`。
    ///
    /// サーバーを入れ替えると、すべての端末が一斉につなぎ直す。遅れないように、1回の問い合わせで済ませる。
    pub async fn overview(
        &self,
        account: &Account,
        device: u64,
        login: &str,
    ) -> Result<Option<Overview>> {
        let sql = concat!(
            "select exists (select 1 from fuminel.denied where account = $1 and login = $3) as denied, \
                    exists (select 1 from fuminel.removed where account = $1 and id = $2) as removed, \
                    a.space, a.recovery_public, a.generation, me.public, me.wrapped, \
                    coalesce(me.holder is not null, false) as registered, \
                    a.recovery_holder is not null as recoverable, \
                    devices.ids as devices, devices.labels, devices.seen, devices.gone, ",
            lines!(),
            " from fuminel.accounts a \
              left join fuminel.devices me on me.account = a.id and me.id = $2 \
             cross join lateral \
                   (select coalesce(array_agg(d.id order by d.at desc), '{}') as ids, \
                           coalesce(array_agg(d.label order by d.at desc), '{}') as labels, \
                           coalesce(array_agg(extract(epoch from d.at)::bigint order by d.at desc), \
                                    '{}') as seen, \
                           coalesce(array_agg(d.gone order by d.at desc), '{}') as gone \
                      from (select id, label, false as gone, \
                                   case when id = $2 then now() else seen_at end as at \
                              from fuminel.devices where account = a.id \
                            union all \
                            select id, label, true, at from fuminel.removed \
                             where account = a.id and label is not null) d) devices \
             where a.id = $1"
        );
        let row = sqlx::query(sql)
            .bind(uuid(account))
            .bind(to_db(device))
            .bind(&sha256(login.as_bytes())[..])
            .fetch_optional(&self.0.get())
            .await?;
        let Some(row) = row else { return Ok(None) };
        let numbers = |name| row.try_get::<Vec<i64>, _>(name);
        let labels: Vec<String> = row.try_get("labels")?;
        let devices = numbers("devices")?.into_iter().zip(labels);
        let text: &str = row.try_get("lines")?;
        let lines = lines(text)?;
        let here = lines.iter().filter(|line| !line.erased);
        Ok(Some(Overview {
            size: text.len(),
            denied: row.try_get("denied")?,
            public: row.try_get("public")?,
            removed: row.try_get("removed")?,
            docs: here.map(|line| (line.doc, line.head, line.mark)).collect(),
            ledger: Ledger::new(from_db(row.try_get("space")?), &lines),
            devices: devices
                .zip(numbers("seen")?)
                .zip(row.try_get::<Vec<bool>, _>("gone")?)
                .map(|(((id, label), seen), gone)| Device {
                    id: from_db(id),
                    label,
                    seen: from_db(seen),
                    gone,
                })
                .collect(),
            recovery: row.try_get("recovery_public")?,
            keys: Keys {
                generation: from_db(row.try_get("generation")?),
                wrapped: row.try_get("wrapped")?,
                registered: row.try_get("registered")?,
                recoverable: row.try_get("recoverable")?,
            },
        }))
    }

    /// 台帳と、データベースから読んだ大きさ。
    pub async fn ledger(&self, account: &Account) -> Result<(Ledger, usize)> {
        let sql = concat!(
            "select a.space, ",
            lines!(),
            " from fuminel.accounts a where a.id = $1"
        );
        let (space, text): (i64, String) = sqlx::query_as(sql)
            .bind(uuid(account))
            .fetch_one(&self.0.get())
            .await?;
        Ok((Ledger::new(from_db(space), &lines(&text)?), text.len()))
    }

    /// アカウントの容量。
    pub async fn space(&self, account: &Account) -> Result<u64> {
        let sql = "select space from fuminel.accounts where id = $1";
        let space = sqlx::query_scalar(sql).bind(uuid(account));
        space.fetch_one(&self.0.get()).await.map(from_db)
    }

    /// 端末ごとの、最後に受け取ったまとまりが何番目か。
    pub async fn senders(&self, account: &Account, doc: Doc) -> Result<HashMap<u64, u64>> {
        let sql = "select device, max(count) from \
                     (select device, count from fuminel.senders where account = $1 and doc = $2 \
                      union all \
                      select device, count from fuminel.batches where account = $1 and doc = $2) s \
                   group by device";
        let senders: Vec<(i64, i64)> = sqlx::query_as(sql)
            .bind(uuid(account))
            .bind(to_db(doc))
            .fetch_all(&self.0.get())
            .await?;
        let senders = senders.into_iter();
        Ok(senders
            .map(|(id, count)| (from_db(id), from_db(count)))
            .collect())
    }

    pub async fn devices(&self, account: &Account) -> Result<Vec<Device>> {
        let sql = "select id, label, extract(epoch from at)::bigint, gone from \
                     (select id, label, seen_at as at, false as gone from fuminel.devices \
                       where account = $1 \
                      union all \
                      select id, label, at, true from fuminel.removed \
                       where account = $1 and label is not null) d \
                   order by at desc";
        let devices: Vec<(i64, String, i64, bool)> = sqlx::query_as(sql)
            .bind(uuid(account))
            .fetch_all(&self.0.get())
            .await?;
        let device = |(id, label, seen, gone)| Device {
            id: from_db(id),
            label,
            seen: from_db(seen),
            gone,
        };
        Ok(devices.into_iter().map(device).collect())
    }

    /// `seq` 番より後のものと、端末ごとの、最後に受け取ったまとまりが何番目か。部分が `seq` 番より新しければ、
    /// 変わった部分も返す。
    pub async fn read(
        &self,
        account: &Account,
        doc: Doc,
        seq: u64,
    ) -> Result<(Opened, HashMap<u64, u64>)> {
        let sql = "
            with doc as (select base, manifest, base_mark
                           from fuminel.docs where account = $1 and id = $2),
                 log as (select seq, device, count, octet_length(bytes) as size, mark
                           from fuminel.batches where account = $1 and doc = $2)
            select 0 as kind, base as seq, coalesce((select max(seq) from log), base) as device,
                   (select coalesce(sum(size), 0)::bigint from log) as count,
                   case when base >= $3 then base_mark
                        else (select mark from log where seq = $3) end as tag,
                   manifest as bytes from doc
            union all
            select 1, p.seq, null, null, p.tag, p.bytes from fuminel.parts p, doc
             where p.account = $1 and p.doc = $2 and p.seq > $3 and doc.base > $3
            union all
            select 2, b.seq, b.device, b.count, null, b.bytes from fuminel.batches b
             where b.account = $1 and b.doc = $2 and b.seq > $3
            union all
            select 3, 0, s.device, max(s.count), null, null from
                   (select device, count from fuminel.senders where account = $1 and doc = $2
                    union all select device, count from log) s group by s.device
            order by kind, seq";
        let rows = sqlx::query(sql)
            .bind(uuid(account))
            .bind(to_db(doc))
            .bind(to_db(seq))
            .fetch_all(&self.0.get())
            .await?;
        let (mut opened, mut senders) = (Opened::default(), HashMap::new());
        for row in rows {
            let seq = from_db(row.try_get("seq")?);
            match row.try_get("kind")? {
                0 => {
                    opened.base = seq;
                    opened.head = from_db(row.try_get("device")?);
                    opened.log_size = from_db(row.try_get("count")?);
                    opened.manifest = row.try_get("bytes")?;
                    let mark: Option<Vec<u8>> = row.try_get("tag")?;
                    opened.mark = mark.and_then(|mark| mark.try_into().ok());
                }
                1 => {
                    let tag: Vec<u8> = row.try_get("tag")?;
                    let tag = tag.try_into().unwrap_or_default();
                    opened.parts.push((tag, seq, row.try_get("bytes")?));
                }
                2 => opened.log.push(Sealed {
                    seq,
                    device: from_db(row.try_get("device")?),
                    count: from_db(row.try_get("count")?),
                    bytes: row.try_get("bytes")?,
                }),
                _ => {
                    let device = from_db(row.try_get("device")?);
                    senders.insert(device, from_db(row.try_get("count")?));
                }
            }
        }
        Ok((opened, senders))
    }

    /// 変更のまとまりを `next` の所に残す。同じ番号がもうあれば、誤りになる。
    pub async fn push(
        &self,
        account: &Account,
        doc: Doc,
        (device, count): (u64, u64),
        next: Next,
        bytes: &[u8],
    ) -> Result<()> {
        let save = Save {
            account: uuid(account),
            doc: to_db(doc),
            seq: to_db(next.seq),
            device: to_db(device),
            count: to_db(count),
            total: to_db(next.total),
            bytes: bytes.to_vec(),
        };
        self.1.save(save).await
    }

    /// 部分を替える。`spare` は、空いている容量。
    pub async fn compact(
        &self,
        account: &Account,
        doc: Doc,
        (base, seq): (u64, u64),
        (parts, manifest): Parts<'_>,
        spare: i64,
    ) -> Result<Replaced> {
        let (tags, contents) = columns(parts);
        let sql = "select code, new_size, new_folded \
                   from fuminel.compact($1, $2, $3, $4, $5, $6, $7, $8)";
        let pool = self.0.get();
        let replaced = sqlx::query_as(sql)
            .bind(uuid(account))
            .bind(to_db(doc))
            .bind(to_db(base))
            .bind(to_db(seq))
            .bind(tags)
            .bind(contents)
            .bind(manifest)
            .bind(spare)
            .fetch_one(&pool);
        Ok(Replaced::new(replaced.await?))
    }

    /// 変更のまとまりを `next` の所に残し、同時に部分をそこまでのものに替える。
    pub async fn fold(
        &self,
        account: &Account,
        doc: Doc,
        (device, count, bytes): (u64, u64, &[u8]),
        (base, next): (u64, Next),
        (parts, manifest): Parts<'_>,
        spare: i64,
    ) -> Result<Replaced> {
        let (tags, contents) = columns(parts);
        let sql = "select code, new_size, new_folded \
                   from fuminel.fold($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)";
        let pool = self.0.get();
        let replaced = sqlx::query_as(sql)
            .bind(uuid(account))
            .bind(to_db(doc))
            .bind(to_db(device))
            .bind(to_db(count))
            .bind(to_db(next.total))
            .bind(bytes)
            .bind(to_db(base))
            .bind(to_db(next.seq))
            .bind(tags)
            .bind(contents)
            .bind(manifest)
            .bind(spare)
            .fetch_one(&pool);
        Ok(Replaced::new(replaced.await?))
    }

    /// 文書を完全に消す。
    pub async fn erase(&self, account: &Account, doc: Doc) -> Result<()> {
        sqlx::query("select fuminel.erase($1, $2)")
            .bind(uuid(account))
            .bind(to_db(doc))
            .execute(&self.0.get())
            .await?;
        Ok(())
    }

    // --- 画像 ---

    /// 使用量に数えている画像の大きさと、上げ終えているか。
    pub async fn image(&self, account: &Account, image: Image) -> Result<Option<(u64, bool)>> {
        let sql = "select size, kept from fuminel.images \
                   where account = $1 and doc = $2 and id = $3 and not gone";
        let found: Option<(i64, bool)> = sqlx::query_as(sql)
            .bind(uuid(account))
            .bind(to_db(image.doc))
            .bind(to_db(image.id))
            .fetch_optional(&self.0.get())
            .await?;
        Ok(found.map(|(size, kept)| (from_db(size), kept)))
    }

    /// これから上げる画像の場所を取る。
    pub async fn add_image(&self, account: &Account, image: Image, size: u64) -> Result<()> {
        let sql = "insert into fuminel.images as i (account, doc, id, size) values ($1, $2, $3, $4) \
                   on conflict (account, doc, id) \
                   do update set size = excluded.size, gone = false, at = now() where not i.kept";
        sqlx::query(sql)
            .bind(uuid(account))
            .bind(to_db(image.doc))
            .bind(to_db(image.id))
            .bind(to_db(size))
            .execute(&self.0.get())
            .await?;
        Ok(())
    }

    /// 画像を上げ終えた。大きさが違っていれば（`good` が `false`）、もう使わないことにする。待っている間に
    /// 使わなくなっていれば `false`。
    pub async fn end_image(&self, account: &Account, image: Image, good: bool) -> Result<bool> {
        let sql = "update fuminel.images set kept = $4, gone = not $4 \
                   where account = $1 and doc = $2 and id = $3 and not kept and not gone";
        let ended = sqlx::query(sql)
            .bind(uuid(account))
            .bind(to_db(image.doc))
            .bind(to_db(image.id))
            .bind(good)
            .execute(&self.0.get())
            .await?;
        Ok(ended.rows_affected() > 0)
    }

    /// 画像を、文書 `doc` でも使っている。画像がまだ届いていなくてもよい。
    pub async fn use_image(&self, account: &Account, doc: Doc, image: Image) -> Result<()> {
        let sql = "insert into fuminel.image_uses (account, doc, id, by_doc) \
                   values ($1, $2, $3, $4) on conflict do nothing";
        sqlx::query(sql)
            .bind(uuid(account))
            .bind(to_db(image.doc))
            .bind(to_db(image.id))
            .bind(to_db(doc))
            .execute(&self.0.get())
            .await?;
        Ok(())
    }

    /// もう使わない画像を置き場から消し、残りがまだあるかを返す。
    ///
    /// 上げるアドレスは2時間使えるので、最後に渡してから3時間は待つ。1日たっても上げ終わらないものも消す。
    /// 端末が上げ直そうとしていたら、消し終えるまで待たせる。
    pub async fn sweep(&self, storage: &Storage) -> Result<bool> {
        let mut transaction = self.0.get().begin().await?;
        let sql = "select account, doc, id from fuminel.images \
                    where gone and at < now() - interval '3 hours' \
                       or not kept and at < now() - interval '1 day' \
                    order by at limit $1 for update skip locked";
        let left: Vec<(Uuid, i64, i64)> = sqlx::query_as(sql)
            .bind(SWEPT)
            .fetch_all(&mut *transaction)
            .await?;
        let path = |(account, doc, id): &(Uuid, i64, i64)| {
            let image = Image {
                doc: from_db(*doc),
                id: from_db(*id),
            };
            image_path(account.as_bytes(), image)
        };
        if left.is_empty()
            || storage
                .delete(left.iter().map(path).collect())
                .await
                .is_none()
        {
            return Ok(false);
        }
        let column = |of: fn(&(Uuid, i64, i64)) -> i64| left.iter().map(of).collect::<Vec<_>>();
        let sql = "delete from fuminel.images where (account, doc, id) in \
                     (select * from unnest($1::uuid[], $2::bigint[], $3::bigint[]))";
        sqlx::query(sql)
            .bind(left.iter().map(|each| each.0).collect::<Vec<_>>())
            .bind(column(|each| each.1))
            .bind(column(|each| each.2))
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(left.len() as i64 == SWEPT)
    }
}

/// 一度に置き場から消す画像の数。
const SWEPT: i64 = 100;

/// 置き場での、画像の名前。
pub fn image_path(account: &Account, image: Image) -> String {
    format!("{}/{image}", uuid(account))
}

/// つながった端末の時刻とログインを書く。書いている間に来た分は、次の1回にまとめる。
async fn see(pool: Pool, mut waiting: mpsc::UnboundedReceiver<Seen>) {
    let mut group = Vec::new();
    while waiting.recv_many(&mut group, 1000).await > 0 {
        let column = |of: fn(&Seen) -> i64| group.iter().map(of).collect::<Vec<_>>();
        let accounts: Vec<_> = group.iter().map(|seen| seen.0).collect();
        let (devices, logins) = (
            column(|seen| seen.1),
            group.iter().map(|seen| seen.2).collect::<Vec<_>>(),
        );
        group.clear();
        // 端末を外している途中の行は待たない。互いに待ち合って、外すほうが誤りになるのを防ぐ。
        let sql = "with here as (select d.account, d.id, s.login from fuminel.devices d \
                                   join unnest($1::uuid[], $2::bigint[], $3::uuid[]) \
                                     as s (account, id, login) \
                                     on s.account = d.account and s.id = d.id \
                                    for update of d skip locked) \
                   update fuminel.devices d \
                      set seen_at = now(), login = coalesce(here.login, d.login) from here \
                    where d.account = here.account and d.id = here.id";
        let seeing = sqlx::query(sql).bind(accounts).bind(devices).bind(logins);
        if let Err(error) = seeing.execute(&pool.get()).await {
            eprintln!("端末がつながった時刻を書けませんでした：{error}");
        }
    }
}

/// 部分を、データベースに渡す2つの列にする。
fn columns(parts: Vec<(Tag, Option<Vec<u8>>)>) -> (Vec<Vec<u8>>, Vec<Option<Vec<u8>>>) {
    let parts = parts.into_iter();
    parts.map(|(tag, bytes)| (tag.to_vec(), bytes)).unzip()
}

/// 端末を外す。その端末の、最後のログインを返す。
async fn remove_device(
    to: impl sqlx::PgExecutor<'_>,
    account: &Account,
    device: u64,
) -> Result<Option<Uuid>> {
    // 外したことを残す。残っていなければ、控えから戻すなどで登録が消えただけだと分かる。
    let sql = "with gone as (delete from fuminel.devices where account = $1 and id = $2 \
                             returning account, id, login, \
                                       case when by_words then label end as label), \
               old as (delete from fuminel.removed where account = $1 and id in \
                        (select id from fuminel.removed where account = $1 \
                          order by at desc offset $3)), \
               kept as (insert into fuminel.removed (account, id, label) \
                        select account, id, label from gone on conflict do nothing) \
               select login from gone";
    let login = sqlx::query_scalar(sql)
        .bind(uuid(account))
        .bind(to_db(device))
        .bind(DEVICES - 1)
        .fetch_optional(to)
        .await?;
    Ok(login.flatten())
}

async fn add_device(
    to: impl sqlx::PgExecutor<'_>,
    account: &Account,
    device: &NewDevice,
    by_words: bool,
) -> Result<bool> {
    // 番号は端末が決める。ほかの端末の鍵を、上から書き替えさせない。
    let added = sqlx::query(
        "with back as (delete from fuminel.removed where account = $1 and id = $2) \
         insert into fuminel.devices as d (account, id, public, label, by_words) \
         values ($1, $2, $3, $4, $5) on conflict (account, id) \
         do update set label = excluded.label, by_words = d.by_words or excluded.by_words \
         where d.public = excluded.public",
    )
    .bind(uuid(account))
    .bind(to_db(device.id))
    .bind(&device.public)
    .bind(&device.label)
    .bind(by_words)
    .execute(to)
    .await?;
    Ok(added.rows_affected() > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transaction_pooler_is_refused() {
        let url = |port| format!("postgres://u:p@db.example.com:{port}/postgres");
        assert!(options(&url(6543), None).is_err());
        assert!(options(&url(5432), None).is_ok());
    }
}
