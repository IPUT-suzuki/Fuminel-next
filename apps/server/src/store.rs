//! データベースとのやり取り。

use std::{error::Error, time::Duration};

use fuminel_crypto::{Account, Given, Holder, sha256};
use fuminel_protocol::{Device, Doc, Keys, Mark, NewDevice, Opened, Sealed, Tag, Usage};
use sqlx::{
    Connection, Executor, PgConnection, PgPool, Row,
    postgres::{PgConnectOptions, PgPoolOptions, PgSslMode},
};
use uuid::Uuid;

use crate::saver::{Save, Saver};

#[derive(Clone)]
pub struct Store(PgPool, Saver);

pub type Result<T, E = sqlx::Error> = std::result::Result<T, E>;

/// Supabase で、transaction 方式の接続を受ける番号。
const TRANSACTION_POOLER: u16 = 6543;

/// これより長く使っていない接続は、使う前に、まだつながっているかを確かめる。
const IDLE: Duration = Duration::from_secs(10);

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

/// 残そうとした結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Kept<T> {
    Done(T),
    /// 番号が続きになっていない。
    Stale,
    /// 容量がいっぱい。
    Full,
    /// 完全に消した文書。
    Erased,
}

impl<T> Kept<T> {
    fn new(code: i64, done: T) -> Self {
        match code {
            -1 => Self::Stale,
            -2 => Self::Full,
            -3 => Self::Erased,
            _ => Self::Done(done),
        }
    }
}

/// つながった端末に、初めに知らせること。
pub struct Overview {
    /// 断ったログインだった。
    pub denied: bool,
    pub docs: Vec<(Doc, u64, Option<Mark>)>,
    pub usage: Usage,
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

impl Store {
    /// 表を用意して、つなぐ。
    pub async fn open(options: PgConnectOptions) -> Result<Self> {
        let mut connection = PgConnection::connect_with(&options).await?;
        // 表の版の記録も、外に出ない schema に置く。
        connection
            .execute("create schema if not exists fuminel; set search_path to fuminel")
            .await?;
        sqlx::migrate!().run(&mut connection).await?;
        connection.close().await?;
        let pool = PgPoolOptions::new()
            .max_connections(10)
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
                    connection.execute("set statement_timeout = '30s'").await?;
                    Ok(())
                })
            })
            .connect_with(options)
            .await?;
        let saver = Saver::new(pool.clone());
        Ok(Self(pool, saver))
    }

    /// 端末の公開の鍵。外されていれば `None`。
    pub async fn device(&self, account: &Account, device: u64) -> Result<Option<Vec<u8>>> {
        let sql = "select public from fuminel.devices where account = $1 and id = $2";
        sqlx::query_scalar(sql)
            .bind(uuid(account))
            .bind(to_db(device))
            .fetch_optional(&self.0)
            .await
    }

    /// 利用者が外した端末か。
    pub async fn is_removed(&self, account: &Account, device: u64) -> Result<bool> {
        let sql = "select exists (select 1 from fuminel.removed where account = $1 and id = $2)";
        sqlx::query_scalar(sql)
            .bind(uuid(account))
            .bind(to_db(device))
            .fetch_one(&self.0)
            .await
    }

    /// アカウントが無ければ `None`。
    pub async fn recovery(&self, account: &Account) -> Result<Option<Words>> {
        let sql = "select recovery_public, recovery_wrapped, recovery_given \
                   from fuminel.accounts where id = $1";
        sqlx::query_as(sql)
            .bind(uuid(account))
            .fetch_optional(&self.0)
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
        let mut transaction = self.0.begin().await?;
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
        add_device(&mut *transaction, account, device).await?;
        transaction.commit().await?;
        Ok(true)
    }

    /// 端末を加える。
    pub async fn add_device(&self, account: &Account, device: &NewDevice) -> Result<Added> {
        let sql = "select count(*) from fuminel.devices where account = $1 and id <> $2";
        let others: i64 = sqlx::query_scalar(sql)
            .bind(uuid(account))
            .bind(to_db(device.id))
            .fetch_one(&self.0)
            .await?;
        if others >= DEVICES {
            return Ok(Added::Full);
        }
        Ok(match add_device(&self.0, account, device).await? {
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
            .execute(&self.0)
            .await?;
        Ok(())
    }

    /// 断ったログインか。
    pub async fn is_denied(&self, account: &Account, login: &str) -> Result<bool> {
        let sql = "select exists (select 1 from fuminel.denied where account = $1 and login = $2)";
        sqlx::query_scalar(sql)
            .bind(uuid(account))
            .bind(&sha256(login.as_bytes())[..])
            .fetch_one(&self.0)
            .await
    }

    pub async fn remove_device(&self, account: &Account, device: u64) -> Result<()> {
        remove_device(&self.0, account, device).await
    }

    /// 端末が、新しい主鍵を受け取る鍵を残す。
    pub async fn register(&self, account: &Account, device: u64, holder: &Holder) -> Result<()> {
        let sql = "update fuminel.devices set holder = $3, tag = $4 where account = $1 and id = $2";
        sqlx::query(sql)
            .bind(uuid(account))
            .bind(to_db(device))
            .bind(&holder.public)
            .bind(&holder.tag[..])
            .execute(&self.0)
            .await?;
        Ok(())
    }

    /// 主鍵の世代。
    pub async fn generation(&self, account: &Account) -> Result<u64> {
        let sql = "select generation from fuminel.accounts where id = $1";
        let generation = sqlx::query_scalar(sql).bind(uuid(account));
        generation.fetch_one(&self.0).await.map(from_db)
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
            .fetch_one(&self.0)
            .await?;
        let sql = "select id, holder, tag from fuminel.devices where account = $1";
        let devices: Vec<(i64, _, _)> = sqlx::query_as(sql)
            .bind(uuid(account))
            .fetch_all(&self.0)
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

    /// 端末 `remove` を外し、残りに新しい主鍵を渡す。`devices` のうち、渡すものの無い端末も外す。
    pub async fn rotate(
        &self,
        account: &Account,
        remove: u64,
        devices: &[(u64, Option<Given>)],
        recovery: &Given,
    ) -> Result<()> {
        let mut transaction = self.0.begin().await?;
        sqlx::query(
            "update fuminel.accounts set generation = generation + 1, recovery_given = $2, \
             recovery_tag = $3 where id = $1",
        )
        .bind(uuid(account))
        .bind(&recovery.wrapped)
        .bind(&recovery.tag[..])
        .execute(&mut *transaction)
        .await?;
        remove_device(&mut *transaction, account, remove).await?;
        for (device, given) in devices {
            let Some(given) = given else {
                remove_device(&mut *transaction, account, *device).await?;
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
        transaction.commit().await
    }

    pub async fn set_recovery(
        &self,
        account: &Account,
        public: &[u8],
        wrapped: &[u8],
        holder: &Holder,
    ) -> Result<()> {
        sqlx::query(
            "update fuminel.accounts set recovery_public = $2, recovery_wrapped = $3, \
             recovery_holder = $4, recovery_tag = $5, recovery_given = null where id = $1",
        )
        .bind(uuid(account))
        .bind(public)
        .bind(wrapped)
        .bind(&holder.public)
        .bind(&holder.tag[..])
        .execute(&self.0)
        .await?;
        Ok(())
    }

    /// アカウントとクラウドの中身を消し、ログインもできなくする。
    pub async fn delete_account(&self, account: &Account) -> Result<()> {
        let mut transaction = self.0.begin().await?;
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

    /// 証明の済んだ端末 `device` に、初めに知らせること。最後につないだ時刻も書く。
    ///
    /// サーバーを入れ替えると、すべての端末が一斉につなぎ直す。遅れないように、1回の問い合わせで済ませる。
    pub async fn overview(&self, account: &Account, device: u64, login: &str) -> Result<Overview> {
        let sql = "
            with denied as (select exists (select 1 from fuminel.denied
                                            where account = $1 and login = $3) as yes),
                 seen as (update fuminel.devices set seen_at = now()
                           where account = $1 and id = $2 and not (select yes from denied))
            select (select yes from denied) as denied, a.used, a.space, a.recovery_public,
                   a.generation, me.wrapped, me.holder is not null as registered,
                   a.recovery_holder is not null as recoverable,
                   devices.ids as devices, devices.labels, devices.seen,
                   docs.ids as docs, docs.heads, docs.marks
              from fuminel.accounts a
              left join fuminel.devices me on me.account = a.id and me.id = $2
             cross join lateral
                   (select coalesce(array_agg(d.id order by d.at desc), '{}') as ids,
                           coalesce(array_agg(d.label order by d.at desc), '{}') as labels,
                           coalesce(array_agg(extract(epoch from d.at)::bigint order by d.at desc),
                                    '{}') as seen
                      from (select id, label, case when id = $2 then now() else seen_at end as at
                              from fuminel.devices where account = a.id) d) devices
             cross join lateral
                   (select coalesce(array_agg(d.id), '{}') as ids,
                           coalesce(array_agg(d.head), '{}') as heads,
                           coalesce(array_agg(case when d.head = d.base then d.base_mark
                                                   else b.mark end), '{}') as marks
                      from fuminel.docs d left join fuminel.batches b
                        on b.account = d.account and b.doc = d.id and b.seq = d.head
                     where d.account = a.id and not d.erased) docs
             where a.id = $1";
        let row = sqlx::query(sql)
            .bind(uuid(account))
            .bind(to_db(device))
            .bind(&sha256(login.as_bytes())[..])
            .fetch_one(&self.0)
            .await?;
        let numbers = |name| row.try_get::<Vec<i64>, _>(name);
        let labels: Vec<String> = row.try_get("labels")?;
        let marks: Vec<Option<Vec<u8>>> = row.try_get("marks")?;
        let devices = numbers("devices")?.into_iter().zip(labels);
        let docs = numbers("docs")?.into_iter().zip(numbers("heads")?);
        Ok(Overview {
            denied: row.try_get("denied")?,
            docs: docs
                .zip(marks)
                .map(|((doc, head), mark)| {
                    let mark = mark.and_then(|mark| mark.try_into().ok());
                    (from_db(doc), from_db(head), mark)
                })
                .collect(),
            usage: Usage {
                used: from_db(row.try_get("used")?),
                limit: from_db(row.try_get("space")?),
            },
            devices: devices
                .zip(numbers("seen")?)
                .map(|((id, label), seen)| Device {
                    id: from_db(id),
                    label,
                    seen: from_db(seen),
                })
                .collect(),
            recovery: row.try_get("recovery_public")?,
            keys: Keys {
                generation: from_db(row.try_get("generation")?),
                wrapped: row.try_get("wrapped")?,
                registered: row.try_get("registered")?,
                recoverable: row.try_get("recoverable")?,
            },
        })
    }

    pub async fn usage(&self, account: &Account) -> Result<Usage> {
        let (used, limit): (i64, i64) =
            sqlx::query_as("select used, space from fuminel.accounts where id = $1")
                .bind(uuid(account))
                .fetch_one(&self.0)
                .await?;
        Ok(Usage {
            used: from_db(used),
            limit: from_db(limit),
        })
    }

    pub async fn devices(&self, account: &Account) -> Result<Vec<Device>> {
        let sql = "select id, label, extract(epoch from seen_at)::bigint from fuminel.devices \
                   where account = $1 order by seen_at desc";
        let devices: Vec<(i64, String, i64)> = sqlx::query_as(sql)
            .bind(uuid(account))
            .fetch_all(&self.0)
            .await?;
        let device = |(id, label, seen)| Device {
            id: from_db(id),
            label,
            seen: from_db(seen),
        };
        Ok(devices.into_iter().map(device).collect())
    }

    /// [`Self::read`] で読むものの大きさ。完全に消した文書なら `None`。
    pub async fn size(&self, account: &Account, doc: Doc, seq: u64) -> Result<Option<u64>> {
        let sql = "
            select case when d.erased then -1 else (octet_length(d.manifest)
                + (select coalesce(sum(coalesce(octet_length(p.bytes), 0) + 32), 0) from fuminel.parts p
                    where p.account = $1 and p.doc = $2 and p.seq > $3 and d.base > $3)
                + (select coalesce(sum(octet_length(b.bytes) + 32), 0) from fuminel.batches b
                    where b.account = $1 and b.doc = $2 and b.seq > $3))::bigint end
              from fuminel.docs d where d.account = $1 and d.id = $2";
        let size: Option<i64> = sqlx::query_scalar(sql)
            .bind(uuid(account))
            .bind(to_db(doc))
            .bind(to_db(seq))
            .fetch_optional(&self.0)
            .await?;
        Ok(u64::try_from(size.unwrap_or_default()).ok())
    }

    /// `seq` 番より後のもの。部分がそれより新しければ、変わった部分も返す。
    pub async fn read(&self, account: &Account, doc: Doc, seq: u64) -> Result<Opened> {
        let sql = "
            with doc as (select base, head, manifest, base_mark
                           from fuminel.docs where account = $1 and id = $2)
            select 0 as kind, base as seq, head as device,
                   (select coalesce(sum(octet_length(b.bytes)), 0)::bigint from fuminel.batches b
                     where b.account = $1 and b.doc = $2) as count,
                   case when base >= $3 then base_mark else
                     (select substr(sha256(b.bytes), 1, 8) from fuminel.batches b
                       where b.account = $1 and b.doc = $2 and b.seq = $3) end as tag,
                   manifest as bytes from doc
            union all
            select 1, p.seq, null, null, p.tag, p.bytes from fuminel.parts p, doc
             where p.account = $1 and p.doc = $2 and p.seq > $3 and doc.base > $3
            union all
            select 2, b.seq, b.device, b.count, null, b.bytes from fuminel.batches b, doc
             where b.account = $1 and b.doc = $2 and b.seq > $3
            order by kind, seq";
        let rows = sqlx::query(sql)
            .bind(uuid(account))
            .bind(to_db(doc))
            .bind(to_db(seq))
            .fetch_all(&self.0)
            .await?;
        let mut opened = Opened::default();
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
                _ => opened.log.push(Sealed {
                    seq,
                    device: from_db(row.try_get("device")?),
                    count: from_db(row.try_get("count")?),
                    bytes: row.try_get("bytes")?,
                }),
            }
        }
        Ok(opened)
    }

    /// 変更のまとまりを残し、番号と、そのあとの使用量を返す。
    pub async fn push(
        &self,
        account: &Account,
        doc: Doc,
        device: u64,
        count: u64,
        bytes: &[u8],
    ) -> Result<Kept<(u64, u64)>> {
        let save = Save {
            account: uuid(account),
            doc: to_db(doc),
            device: to_db(device),
            count: to_db(count),
            bytes: bytes.to_vec(),
        };
        let (seq, used) = self.1.save(save).await?;
        Ok(Kept::new(seq, (from_db(seq), from_db(used))))
    }

    pub async fn compact(
        &self,
        account: &Account,
        doc: Doc,
        (base, seq): (u64, u64),
        parts: Vec<(Tag, Option<Vec<u8>>)>,
        manifest: &[u8],
    ) -> Result<Kept<()>> {
        let (tags, contents) = columns(parts);
        let code = sqlx::query_scalar("select fuminel.compact($1, $2, $3, $4, $5, $6, $7)")
            .bind(uuid(account))
            .bind(to_db(doc))
            .bind(to_db(base))
            .bind(to_db(seq))
            .bind(tags)
            .bind(contents)
            .bind(manifest)
            .fetch_one(&self.0)
            .await?;
        Ok(Kept::new(code, ()))
    }

    /// 変更のまとまりを残し、同時に部分を替える。
    pub async fn fold(
        &self,
        account: &Account,
        doc: Doc,
        (device, count, bytes): (u64, u64, &[u8]),
        (base, seq): (u64, u64),
        parts: Vec<(Tag, Option<Vec<u8>>)>,
        manifest: &[u8],
    ) -> Result<Kept<()>> {
        let (tags, contents) = columns(parts);
        let sql = "select fuminel.fold($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)";
        let code = sqlx::query_scalar(sql)
            .bind(uuid(account))
            .bind(to_db(doc))
            .bind(to_db(device))
            .bind(to_db(count))
            .bind(bytes)
            .bind(to_db(base))
            .bind(to_db(seq))
            .bind(tags)
            .bind(contents)
            .bind(manifest)
            .fetch_one(&self.0)
            .await?;
        Ok(Kept::new(code, ()))
    }

    /// 文書を完全に消す。もう無ければ `false`。
    pub async fn erase(&self, account: &Account, doc: Doc) -> Result<bool> {
        sqlx::query_scalar("select fuminel.erase($1, $2)")
            .bind(uuid(account))
            .bind(to_db(doc))
            .fetch_one(&self.0)
            .await
    }
}

/// 部分を、データベースに渡す2つの列にする。
fn columns(parts: Vec<(Tag, Option<Vec<u8>>)>) -> (Vec<Vec<u8>>, Vec<Option<Vec<u8>>>) {
    let parts = parts.into_iter();
    parts.map(|(tag, bytes)| (tag.to_vec(), bytes)).unzip()
}

async fn remove_device(
    to: impl sqlx::PgExecutor<'_>,
    account: &Account,
    device: u64,
) -> Result<()> {
    // 外したことを残す。残っていなければ、控えから戻すなどで登録が消えただけだと分かる。
    let sql = "with gone as (delete from fuminel.devices where account = $1 and id = $2 \
                             returning account, id), \
               old as (delete from fuminel.removed where account = $1 and id in \
                        (select id from fuminel.removed where account = $1 \
                          order by at desc offset $3)) \
               insert into fuminel.removed (account, id) select account, id from gone \
               on conflict do nothing";
    sqlx::query(sql)
        .bind(uuid(account))
        .bind(to_db(device))
        .bind(DEVICES - 1)
        .execute(to)
        .await?;
    Ok(())
}

async fn add_device(
    to: impl sqlx::PgExecutor<'_>,
    account: &Account,
    device: &NewDevice,
) -> Result<bool> {
    // 番号は端末が決める。ほかの端末の鍵を、上から書き替えさせない。
    let added = sqlx::query(
        "with back as (delete from fuminel.removed where account = $1 and id = $2) \
         insert into fuminel.devices as d (account, id, public, label) values ($1, $2, $3, $4) \
         on conflict (account, id) do update set label = excluded.label \
         where d.public = excluded.public",
    )
    .bind(uuid(account))
    .bind(to_db(device.id))
    .bind(&device.public)
    .bind(&device.label)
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
