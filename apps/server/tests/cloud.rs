//! 本物のサーバーと PostgreSQL を動かして、端末の側の部品でつなぐ。
//!
//! `FUMINEL_TEST_DATABASE_URL` に、データベースを作れる PostgreSQL の接続文字列を入れたときだけ動く。無ければ、
//! どの試験も ignored（流していない）と出る。同期をするサーバーは1つのデータベースに1つだけなので、
//! データベースは試験ごとに作る。
//! ログインの窓口（Supabase Auth）の代わりは、鍵を配るだけの小さなサーバーで済ませる。

use std::{
    collections::BTreeMap,
    env,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::Path,
    http::{HeaderMap, StatusCode},
    routing::{delete, get, post},
};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD as BASE64};
use fuminel_core::{Id, Parent, Replica};
use fuminel_crypto::{
    Account, Master, Recovery, Signer,
    pairing::{Answer, Approver, Newcomer, Route, Scanned},
    random, sha256,
};
use fuminel_protocol::{
    CHUNK, Doc, Gatherer, IMAGE, Image, ImageAnswer, LIBRARY, Mark, PROOF_SECONDS, Refusal,
    ToClient, ToServer, VERSION, split,
};
use fuminel_server::{Cloud, Config, Server};
use fuminel_sync::{Docs, Identity, new_device, recover};
use futures_util::{SinkExt, StreamExt};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use libtest_mimic::{Arguments, Trial};
use p256::{SecretKey, elliptic_curve::sec1::ToSec1Point, pkcs8::EncodePrivateKey};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, Executor};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::oneshot,
    time::timeout,
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

const EPISODE: Id = 10;
const WORK: Doc = 77;

/// 動いているサーバーと、ログインの窓口の代わり。
struct World {
    address: String,
    auth: String,
    key: EncodingKey,
    database: String,
    /// ログインを取り消された印。
    signed_out: Arc<Mutex<Vec<String>>>,
    stored: Stored,
    /// 手放すと、サーバーが終わる。
    end: oneshot::Sender<()>,
}

/// 画像の置き場の代わりにあるもの。名前と中身。
type Stored = Arc<Mutex<BTreeMap<String, Bytes>>>;

/// 試験を、それぞれ別のデータベースで動かす。
macro_rules! trials {
    ($($name:ident),* $(,)?) => {
        vec![$(Trial::test(stringify!($name), || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
            runtime.block_on(async {
                let database = Database::new(stringify!($name)).await;
                $name(world(&database.url).await).await;
                database.drop().await;
            });
            Ok(())
        })),*]
    };
}

fn main() {
    let arguments = Arguments::from_args();
    let skip = env::var_os("FUMINEL_TEST_DATABASE_URL").is_none();
    if skip {
        eprintln!("FUMINEL_TEST_DATABASE_URL が無いので、データベースの要る試験は流しません");
    }
    let trials = trials![
        only_real_logins_get_in,
        a_login_without_the_device_key_can_do_nothing,
        a_new_device_is_approved_by_number,
        a_new_device_is_approved_by_scanning_or_denied,
        a_removed_device_is_cut_at_once,
        a_removed_device_cannot_read_what_comes_after,
        an_open_device_alone_cannot_lock_the_owner_out,
        what_one_device_writes_reaches_the_other,
        devices_that_come_and_go_end_in_the_same_state,
        a_full_account_stops_and_starts_again,
        a_full_account_can_be_emptied_and_never_goes_over,
        a_deleted_account_leaves_nothing,
        what_is_kept_is_told_with_its_mark_and_the_space_used,
        an_account_has_a_limited_number_of_devices,
        a_stranger_is_cut_when_the_login_expires,
        a_device_with_a_taken_number_is_not_added,
        only_one_server_syncs_at_a_time,
        an_older_database_keeps_what_it_has,
        strangers_cannot_crowd_out_the_owner,
        a_device_that_does_not_read_is_cut,
        unfinished_messages_have_a_limit,
        devices_that_do_not_read_share_what_is_sent,
        many_accounts_are_saved_together,
        what_is_being_written_is_shown_before_it_is_kept,
        reading_and_connecting_too_much_is_refused,
        only_the_device_itself_changes_when_it_was_seen,
        nothing_is_lost_when_things_fall,
        a_number_past_the_end_is_refused,
        what_a_false_device_reads_is_counted,
        a_silent_database_line_does_not_stop_everyone,
        a_device_that_came_and_left_is_told,
        a_late_save_does_not_come_back,
        pages_are_served_while_the_database_is_away,
        an_image_is_kept_only_when_it_is_as_large_as_told,
        an_image_goes_with_the_last_document_that_uses_it,
    ];
    let trials = trials
        .into_iter()
        .map(|trial| trial.with_ignored_flag(skip));
    libtest_mimic::run(&arguments, trials.collect()).exit();
}

/// 1つの試験で使うデータベース。
struct Database {
    server: sqlx::PgPool,
    name: String,
    url: String,
}

impl Database {
    async fn new(test: &str) -> Self {
        let url = env::var("FUMINEL_TEST_DATABASE_URL").expect("FUMINEL_TEST_DATABASE_URL が無い");
        let (server, base) = url.rsplit_once('/').unwrap();
        let mut name = format!("{base}_{test}");
        name.truncate(63);
        let database = Self {
            server: sqlx::PgPool::connect(&url).await.unwrap(),
            url: format!("{server}/{name}"),
            name,
        };
        database
            .run("drop database if exists", "with (force)")
            .await;
        database.run("create database", "template template0").await;
        let pool = sqlx::PgPool::connect(&database.url).await.unwrap();
        pool.execute(
            "create schema auth; create table auth.users (id uuid primary key); \
                      create table auth.sessions (id uuid primary key, user_id uuid)",
        )
        .await
        .unwrap();
        pool.close().await;
        database
    }

    async fn run(&self, what: &str, how: &str) {
        let sql = format!("{what} \"{}\" {how}", self.name);
        self.server.execute(AssertSqlSafe(sql)).await.unwrap();
    }

    async fn drop(self) {
        self.run("drop database", "with (force)").await;
    }
}

async fn world(database: &str) -> World {
    let secret = SecretKey::from_bytes(&random().into()).unwrap();
    let point = secret.public_key().to_sec1_point(false);
    let jwk = json!({ "keys": [{
        "kty": "EC", "crv": "P-256", "alg": "ES256", "use": "sig", "kid": "k1",
        "x": BASE64.encode(point.x().unwrap()), "y": BASE64.encode(point.y().unwrap()),
    }]});
    let signed_out = Arc::<Mutex<Vec<String>>>::default();
    let heard = signed_out.clone();
    let auth = Router::new()
        .route("/auth/v1/.well-known/jwks.json", get(async || Json(jwk)))
        .route(
            "/auth/v1/logout",
            post(async move |headers: axum::http::HeaderMap| {
                let token = headers["authorization"].to_str().unwrap().to_owned();
                heard.lock().unwrap().push(token);
            }),
        );
    let stored = Stored::default();
    let auth = auth.nest("/storage/v1/object", storage(&stored));
    let auth = format!("http://{}", serve(auth).await);

    let (address, end) = sync(&auth, database).await;
    until_open(&address).await;
    World {
        address,
        auth,
        key: EncodingKey::from_ec_der(secret.to_pkcs8_der().unwrap().as_bytes()),
        database: database.into(),
        signed_out,
        stored,
        end,
    }
}

/// 画像の置き場（Supabase の Storage）の代わり。
fn storage(stored: &Stored) -> Router {
    let secret = |headers: &HeaderMap| assert_eq!(headers["apikey"], "sb_secret_test");
    let (up, down, info, gone) = (
        stored.clone(),
        stored.clone(),
        stored.clone(),
        stored.clone(),
    );
    Router::new()
        .route(
            "/upload/sign/images/{*path}",
            post(async move |headers: HeaderMap, Path(path): Path<String>| {
                secret(&headers);
                Json(json!({ "url": format!("/object/upload/sign/images/{path}?token=x") }))
            })
            .put(async move |Path(path): Path<String>, bytes: Bytes| {
                let mut stored = up.lock().unwrap();
                match stored.contains_key(&path) {
                    true => StatusCode::BAD_REQUEST,
                    false => {
                        stored.insert(path, bytes);
                        StatusCode::OK
                    }
                }
            }),
        )
        .route(
            "/sign/images/{*path}",
            post(async move |headers: HeaderMap, Path(path): Path<String>| {
                secret(&headers);
                Json(json!({ "signedURL": format!("/object/sign/images/{path}?token=x") }))
            })
            .get(async move |Path(path): Path<String>| down.lock().unwrap()[&path].clone()),
        )
        .route(
            "/info/images/{*path}",
            get(async move |headers: HeaderMap, Path(path): Path<String>| {
                secret(&headers);
                let size = info.lock().unwrap().get(&path).map(Bytes::len);
                size.map(|size| Json(json!({ "size": size })))
                    .ok_or(StatusCode::BAD_REQUEST)
            }),
        )
        .route(
            "/images",
            delete(async move |headers: HeaderMap, Json(what): Json<Value>| {
                secret(&headers);
                let paths = what["prefixes"].as_array().unwrap();
                let mut stored = gone.lock().unwrap();
                for path in paths {
                    stored.remove(path.as_str().unwrap());
                }
            }),
        )
}

/// サーバーを1つ動かす。
async fn sync(auth: &str, database: &str) -> (String, oneshot::Sender<()>) {
    let cloud = Cloud {
        url: auth.into(),
        key: "sb_publishable_test".into(),
        database: database.into(),
        certificate: None,
        client_ip: None,
        storage: Some(("sb_secret_test".into(), "images".into())),
    };
    let config = Config {
        site: "/nonexistent".into(),
        cloud: Some(cloud),
    };
    let server = Server::new(config).await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let (end, ended) = oneshot::channel();
    tokio::spawn(server.run(listener, async {
        let _ = ended.await;
    }));
    (address, end)
}

/// 同期の口が開いているか。
async fn is_open(address: &str) -> bool {
    let connecting = tokio_tungstenite::connect_async(format!("ws://{address}/sync"));
    connecting.await.is_ok()
}

async fn until_open(address: &str) {
    for _ in 0..500 {
        if is_open(address).await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("同期が始まらない");
}

async fn serve(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async { axum::serve(listener, app).await.unwrap() });
    address
}

impl World {
    fn claims(&self, account: &Account) -> Value {
        let now = SystemTime::UNIX_EPOCH.elapsed().unwrap().as_secs();
        json!({
            "sub": uuid::Uuid::from_bytes(*account), "aud": "authenticated",
            "iss": format!("{}/auth/v1", self.auth), "exp": now + 3600,
            "session_id": uuid::Uuid::from_bytes(random()),
        })
    }

    fn sign(&self, claims: &Value) -> String {
        let mut header = Header::new(Algorithm::ES256);
        header.kid = Some("k1".into());
        encode(&header, claims, &self.key).unwrap()
    }

    fn token(&self, account: &Account) -> String {
        self.sign(&self.claims(account))
    }

    /// `ago` 秒前に `method` でログインした印。
    fn proof(&self, account: &Account, method: &str, ago: u64) -> ToServer {
        let mut claims = self.claims(account);
        let at = SystemTime::UNIX_EPOCH.elapsed().unwrap().as_secs() - ago;
        claims["amr"] = json!([{ "method": method, "timestamp": at }]);
        let token = self.sign(&claims);
        ToServer::Prove { token }
    }

    async fn pool(&self) -> sqlx::PgPool {
        sqlx::PgPool::connect(&self.database).await.unwrap()
    }

    /// つないで、1回限りの値を受け取る。
    async fn dial(&self) -> (Wire, [u8; 32]) {
        let url = format!("ws://{}/sync", self.address);
        let (socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        let mut wire = Wire(socket, Gatherer::default());
        let ToClient::Challenge(nonce) = wire.next().await.unwrap() else {
            panic!("初めに Challenge が来ない");
        };
        (wire, nonce)
    }

    /// まだ承認されていない端末としてつなぐ。
    async fn stranger(&self, account: &Account) -> (Wire, [u8; 32], ToClient) {
        let (mut wire, nonce) = self.dial().await;
        wire.send(&hello(self.token(account))).await;
        let first = wire.next().await.unwrap();
        (wire, nonce, first)
    }

    /// 承認済みの端末としてつなぐ。
    async fn known(&self, identity: &Identity) -> (Wire, ToClient) {
        let (mut wire, nonce) = self.dial().await;
        let token = self.token(&identity.account);
        wire.send(&identity.hello(&nonce, token)).await;
        let first = wire.next().await.unwrap();
        (wire, first)
    }

    /// 初めての端末で、アカウントを作る。
    async fn found(&self) -> (Identity, Recovery) {
        let identity = identity(random(), 1, Master::new());
        let recovery = Recovery::new();
        let user = uuid::Uuid::from_bytes(identity.account);
        let add = sqlx::query("insert into auth.users (id) values ($1)").bind(user);
        add.execute(&self.pool().await).await.unwrap();
        let (mut wire, _, first) = self.stranger(&identity.account).await;
        assert_eq!(first, ToClient::New { exists: false });
        wire.send(&create(&identity, &recovery)).await;
        assert!(matches!(wire.next().await, Some(ToClient::Joined { .. })));
        (identity, recovery)
    }
}

fn hello(token: String) -> ToServer {
    ToServer::Hello {
        version: VERSION,
        token,
        device: None,
    }
}

fn identity(account: Account, device: u64, master: Master) -> Identity {
    Identity {
        account,
        device,
        signer: Signer::new(),
        master,
    }
}

fn create(identity: &Identity, recovery: &Recovery) -> ToServer {
    identity.create("Chrome\n".into(), recovery)
}

struct Wire(
    WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>,
    Gatherer,
);

impl Wire {
    async fn send(&mut self, message: &ToServer) {
        for chunk in split(message) {
            // 切られたあとのことは、受け取る側で確かめる。
            let _ = self.0.send(Message::Binary(chunk.into())).await;
        }
    }

    /// 次に届いたもの。切れたら `None`。
    async fn next(&mut self) -> Option<ToClient> {
        loop {
            let next = timeout(Duration::from_secs(5), self.0.next());
            let Ok(Message::Binary(bytes)) = next.await.expect("5秒待っても届かない")?
            else {
                return None;
            };
            let message = self.1.gather(&bytes).expect("読めないものが届いた");
            if message.is_some() {
                return message;
            }
        }
    }

    /// 待たずに、もう届いているものだけを返す。
    async fn ready(&mut self) -> Option<ToClient> {
        loop {
            let next = timeout(Duration::from_millis(1), self.0.next()).await;
            let Ok(Message::Binary(bytes)) = next.ok()?? else {
                return None;
            };
            let message = self.1.gather(&bytes).unwrap();
            if message.is_some() {
                return message;
            }
        }
    }
}

/// 1つの作品を開いている端末。
struct Writer {
    identity: Identity,
    wire: Wire,
    docs: Docs,
    replica: Replica,
}

impl Writer {
    async fn open(world: &World, identity: Identity) -> Self {
        let (wire, first) = world.known(&identity).await;
        assert!(matches!(first, ToClient::Welcome { .. }), "{first:?}");
        let mut writer = Self {
            replica: Replica::new(identity.device),
            identity,
            wire,
            docs: Docs::default(),
        };
        writer.start().await;
        writer
    }

    async fn start(&mut self) {
        let master = &self.identity.master;
        let open = self.docs.open(WORK, master, &self.replica);
        self.wire.send(&open).await;
    }

    async fn reconnect(&mut self, world: &World) {
        self.docs.disconnect();
        self.wire = world.known(&self.identity).await.0;
        self.start().await;
    }

    fn write(&mut self, text: &str) {
        let shown = self.replica.lines(EPISODE);
        self.replica.edit(EPISODE, &shown, text);
    }

    async fn push(&mut self) {
        let device = self.identity.device;
        if let Some(message) = self.docs.push(WORK, device, &mut self.replica) {
            self.wire.send(&message).await;
        }
        if let Some(message) = self.docs.compact(WORK, &self.replica) {
            self.wire.send(&message).await;
        }
    }

    /// ほかの端末も開いていると分かるまで待つ。
    async fn meet(&mut self) {
        while !self.docs.has_others(WORK) {
            let message = self.wire.next().await.expect("切れた");
            self.take(message).await;
        }
    }

    /// 書いている途中の文を流す。
    async fn flow(&mut self) {
        let live = self
            .docs
            .flow(WORK, self.identity.device, &self.replica)
            .expect("流すものが無い");
        self.wire.send(&live).await;
    }

    /// `text` が見えるまで受け取る。
    async fn see(&mut self, text: &str) {
        while self.text() != text {
            let message = self.wire.next().await.expect("切れた");
            self.take(message).await;
        }
    }

    async fn take(&mut self, message: ToClient) {
        let master = &self.identity.master;
        let answer = self.docs.receive(WORK, message, master, &mut self.replica);
        assert_eq!(self.docs.trouble(WORK), None);
        if let Some(answer) = answer {
            self.wire.send(&answer).await;
        }
    }

    /// 送るものも、返事を待つものも無くなるまで進める。
    async fn settle(&mut self) {
        loop {
            self.push().await;
            if self.docs.is_settled(WORK, &self.replica) {
                return;
            }
            let message = self.wire.next().await.expect("切れた");
            self.take(message).await;
        }
    }

    /// 送り終えるか、容量がいっぱいで送れなくなるまで進める。
    async fn stop(&mut self) {
        loop {
            self.push().await;
            if self.docs.can_push(WORK)
                && (self.docs.is_full(WORK) || self.docs.is_settled(WORK, &self.replica))
            {
                return;
            }
            let message = self.wire.next().await.expect("切れた");
            self.take(message).await;
        }
    }

    /// `seq` 番まで受け取る。
    async fn catch_up(&mut self, seq: u64) {
        while self.replica.seq() < seq {
            let message = self.wire.next().await.expect("切れた");
            self.take(message).await;
        }
    }

    fn text(&self) -> String {
        self.replica.text(EPISODE)
    }
}

/// 同じアカウントの、2台目の端末を足す。
async fn second(world: &World, first: &Identity, recovery: &Recovery, device: u64) -> Identity {
    let (mut wire, nonce, answer) = world.stranger(&first.account).await;
    assert_eq!(answer, ToClient::New { exists: true });
    let signer = Signer::new();
    let new = new_device(device, &signer, "iPhone".into());
    let message = recover(recovery, &nonce, &first.account, new);
    wire.send(&message).await;
    let Some(ToClient::Joined { wrapped, given }) = wire.next().await else {
        panic!("復元コードで入れない");
    };
    let master = recovery.unwrap(&first.account, &wrapped, given.as_deref());
    let master = master.unwrap();
    Identity {
        account: first.account,
        device,
        signer,
        master,
    }
}

async fn only_real_logins_get_in(world: World) {
    let account: Account = random();
    let good = world.claims(&account);
    let with = |name: &str, value: Value| {
        let mut claims = good.clone();
        claims[name] = value;
        world.sign(&claims)
    };
    let mut unsigned = world.token(&account);
    unsigned.truncate(unsigned.rfind('.').unwrap() + 1);
    let shared = {
        let mut header = Header::new(Algorithm::HS256);
        header.kid = Some("k1".into());
        encode(&header, &good, &EncodingKey::from_secret(&[1; 64]).unwrap()).unwrap()
    };
    let bad = [
        String::new(),
        unsigned,
        shared,
        with("exp", json!(1)),
        with("aud", json!("anon")),
        with("iss", json!("https://other.example/auth/v1")),
        with("is_anonymous", json!(true)),
        with("sub", json!("x")),
        with("amr", json!([{ "method": "password", "timestamp": 1 }])),
    ];
    for token in bad {
        let (mut wire, _) = world.dial().await;
        wire.send(&hello(token)).await;
        let refused = Some(ToClient::Refused(Refusal::Login));
        assert_eq!(wire.next().await, refused);
        assert_eq!(wire.next().await, None);
    }
    let (mut wire, _) = world.dial().await;
    wire.send(&ToServer::DeleteAccount).await;
    let refused = Some(ToClient::Refused(Refusal::Broken));
    assert_eq!(wire.next().await, refused);
}

/// ログインの印を盗んだだけでは、何もできない。
async fn a_login_without_the_device_key_can_do_nothing(world: World) {
    let (mine, recovery) = world.found().await;
    // 端末の番号を知っていても、鍵が無い。
    let thief = identity(mine.account, mine.device, Master::new());
    let (_, first) = world.known(&thief).await;
    assert_eq!(first, ToClient::Refused(Refusal::Unknown));
    // 前に使った署名は、もう使えない。
    let (mut wire, nonce) = world.dial().await;
    let old = mine.hello(&nonce, world.token(&mine.account));
    wire.send(&old).await;
    assert!(matches!(wire.next().await, Some(ToClient::Welcome { .. })));
    let (mut wire, _) = world.dial().await;
    wire.send(&old).await;
    let refused = Some(ToClient::Refused(Refusal::Unknown));
    assert_eq!(wire.next().await, refused);

    for message in [
        ToServer::Open { doc: 0, seq: 0 },
        ToServer::RemoveDevice(1),
        ToServer::DeleteAccount,
    ] {
        let (mut wire, ..) = world.stranger(&mine.account).await;
        wire.send(&message).await;
        let refused = Some(ToClient::Refused(Refusal::Broken));
        assert_eq!(wire.next().await, refused);
        assert_eq!(wire.next().await, None);
    }
    // もうあるアカウントは、作り直せない。
    let (mut wire, nonce, _) = world.stranger(&mine.account).await;
    wire.send(&create(&thief, &Recovery::new())).await;
    let refused = Some(ToClient::Refused(Refusal::Exists));
    assert_eq!(wire.next().await, refused);
    // 違う復元コードと、ほかの接続の値に付けた署名では入れない。
    let device = || new_device(9, &thief.signer, "x".into());
    for (recovery, nonce) in [(&Recovery::new(), &nonce), (&recovery, &random())] {
        let message = recover(recovery, nonce, &mine.account, device());
        wire.send(&message).await;
        let refused = Some(ToClient::Refused(Refusal::Recovery));
        assert_eq!(wire.next().await, refused);
    }
}

async fn a_new_device_is_approved_by_number(world: World) {
    let (mine, _) = world.found().await;
    let (mut old, _) = world.known(&mine).await;
    let (mut other, _) = world.known(&mine).await;
    let (mut new, ..) = world.stranger(&mine.account).await;

    let signer = Signer::new();
    let mut newcomer = Newcomer::new(mine.account, 2, &signer, Route::Number);
    let request = newcomer.request().clone();
    let label = "iPhone の Safari".to_owned();
    let ask = ToServer::Ask {
        request,
        label: label.clone(),
    };
    new.send(&ask).await;
    let Some(ToClient::Asked {
        request,
        label: shown,
    }) = old.next().await
    else {
        panic!("頼みが届かない");
    };
    assert_eq!(shown, label);
    assert!(matches!(other.next().await, Some(ToClient::Asked { .. })));
    let id = request.id;
    let mut approver = Approver::new(&mine.account, request).unwrap();
    // 番号を確かめる前には、承認できない。
    let claim = approver.claim().clone();
    let approve = |wrapped| ToServer::Approve {
        id,
        claim: claim.clone(),
        wrapped,
        generation: 0,
    };
    let ended = |approved| Some(ToClient::AskEnded { id, approved });
    old.send(&approve(vec![])).await;
    assert_eq!(old.next().await, ended(false));

    let claim = approver.claim().clone();
    old.send(&ToServer::Claim { id, claim }).await;
    assert_eq!(other.next().await, ended(false));
    let Some(ToClient::Claimed(claim)) = new.next().await else {
        panic!("返事が届かない");
    };
    let (nonce, code) = newcomer.claimed(claim).unwrap();
    new.send(&ToServer::Reveal { nonce }).await;
    let Some(ToClient::Revealed { nonce, .. }) = old.next().await else {
        panic!("乱数が届かない");
    };
    assert!(approver.revealed(&nonce));
    assert_eq!(approver.enter(&code), Answer::Match);
    let wrapped = approver.wrap(&mine.master, Some(&code)).unwrap();
    old.send(&approve(wrapped)).await;
    let Some(ToClient::Approved { wrapped, .. }) = new.next().await else {
        panic!("承認が届かない");
    };
    assert_eq!(old.next().await, ended(true));
    let Some(ToClient::Devices(devices)) = old.next().await else {
        panic!("端末の一覧が届かない");
    };
    assert_eq!(devices.len(), 2);
    let master = newcomer.open_confirmed(&wrapped).unwrap();
    let (_, first) = world
        .known(&Identity {
            account: mine.account,
            device: 2,
            signer,
            master,
        })
        .await;
    assert!(matches!(first, ToClient::Welcome { .. }));
}

async fn a_new_device_is_approved_by_scanning_or_denied(world: World) {
    let (mine, _) = world.found().await;
    let signer = Signer::new();
    let (mut new, ..) = world.stranger(&mine.account).await;
    let newcomer = Newcomer::new(mine.account, 2, &signer, Route::Scan);
    let ask = |newcomer: &Newcomer| ToServer::Ask {
        request: newcomer.request().clone(),
        label: "x".into(),
    };
    new.send(&ask(&newcomer)).await;
    // 頼んだあとで開いた端末にも、頼みが出る。
    let mut asks = Vec::new();
    let mut old = world.known(&mine).await.0;
    while asks.is_empty() {
        let (wire, first) = world.known(&mine).await;
        old = wire;
        let ToClient::Welcome { asks: now, .. } = first else {
            panic!("つながらない");
        };
        asks = now;
    }
    let mut approver = Approver::new(&mine.account, asks[0].0.clone()).unwrap();
    let scanned = Scanned::from_bytes(&newcomer.scan().unwrap().to_bytes()).unwrap();
    assert!(approver.scanned(&scanned));
    let wrapped = approver.wrap(&mine.master, None).unwrap();
    let (id, claim) = (scanned.id, approver.claim().clone());
    let generation = 0;
    let approve = ToServer::Approve {
        id,
        claim,
        wrapped,
        generation,
    };
    old.send(&approve).await;
    let Some(ToClient::Approved { claim, wrapped }) = new.next().await else {
        panic!("承認が届かない");
    };
    let master = newcomer.open_scanned(&claim, &wrapped).unwrap();
    assert_eq!(*master.to_bytes(), *mine.master.to_bytes());

    // 断られた端末は、ログインも取り消され、同じ印ではもうつなげない。
    let (mut new, nonce) = world.dial().await;
    let token = world.token(&mine.account);
    new.send(&hello(token.clone())).await;
    assert_ne!(nonce, [0; 32]);
    assert_eq!(new.next().await, Some(ToClient::New { exists: true }));
    let (mut beside, _) = world.dial().await;
    beside.send(&hello(token.clone())).await;
    assert_eq!(beside.next().await, Some(ToClient::New { exists: true }));
    let newcomer = Newcomer::new(mine.account, 3, &signer, Route::Scan);
    new.send(&ask(&newcomer)).await;
    let id = loop {
        if let Some(ToClient::Asked { request, .. }) = old.next().await {
            break request.id;
        }
    };
    old.send(&ToServer::Deny { id }).await;
    assert_eq!(new.next().await, Some(ToClient::Denied));
    assert_eq!(new.next().await, None);
    // 同じログインの、ほかの席も切れる。
    let refused = Some(ToClient::Refused(Refusal::Login));
    assert_eq!(beside.next().await, refused);
    assert_eq!(beside.next().await, None);
    let (mut again, _) = world.dial().await;
    again.send(&hello(token.clone())).await;
    assert_eq!(again.next().await, refused);
    for _ in 0..100 {
        if !world.signed_out.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!world.signed_out.lock().unwrap().is_empty());
    // サーバーが入れ替わっても、覚えている。
    let _ = world.end.send(());
    let (address, end) = sync(&world.auth, &world.database).await;
    until_open(&address).await;
    let world = World {
        address,
        end,
        ..world
    };
    let (mut again, _) = world.dial().await;
    again.send(&hello(token)).await;
    assert_eq!(again.next().await, refused);
}

/// 新しい主鍵を渡す相手を尋ね、`device` を外す頼みを作る。
async fn rotation(wire: &mut Wire, mine: &Identity, device: u64) -> ToServer {
    wire.send(&ToServer::RemoveDevice(device)).await;
    loop {
        if let Some(ToClient::Holders {
            generation,
            devices,
            recovery,
        }) = wire.next().await
        {
            let rotate = mine.rotate(device, generation, devices, &recovery.unwrap());
            return rotate.unwrap();
        }
    }
}

/// 復元コードを `new` に替える頼み。
async fn renewal(wire: &mut Wire, mine: &Identity, new: &Recovery) -> ToServer {
    wire.send(&ToServer::AskHolders).await;
    loop {
        if let Some(ToClient::Holders {
            generation,
            devices,
            ..
        }) = wire.next().await
        {
            return mine.set_recovery(new, generation, devices).unwrap();
        }
    }
}

/// `device` を外し、新しい主鍵を受け取る。
async fn remove(wire: &mut Wire, mine: &mut Identity, device: u64) {
    wire.send(&mine.register()).await;
    let rotate = rotation(wire, mine, device).await;
    wire.send(&rotate).await;
    loop {
        if let Some(ToClient::Rekeyed { wrapped }) = wire.next().await {
            return assert!(mine.rekey(&wrapped));
        }
    }
}

async fn a_removed_device_is_cut_at_once(world: World) {
    let (mut mine, recovery) = world.found().await;
    let lost = second(&world, &mine, &recovery, 2).await;
    let (mut wire, _) = world.known(&mine).await;
    let (mut gone, _) = world.known(&lost).await;
    wire.send(&world.proof(&mine.account, "otp", 0)).await;
    remove(&mut wire, &mut mine, 2).await;
    let removed = Some(ToClient::Refused(Refusal::Removed));
    assert_eq!(gone.next().await, removed);
    assert_eq!(gone.next().await, None);
    let (_, first) = world.known(&lost).await;
    assert_eq!(Some(first), removed);
    // 登録が消えただけの端末には、外されたと言わない。
    let account = uuid::Uuid::from_bytes(mine.account);
    let forget = sqlx::query("delete from fuminel.devices where account = $1").bind(account);
    forget.execute(&world.pool().await).await.unwrap();
    let (_, first) = world.known(&mine).await;
    assert_eq!(first, ToClient::Refused(Refusal::Unknown));
}

/// 端末を外すと、残りの端末と復元コードだけが、そのあとに書いたものを読める。
async fn a_removed_device_cannot_read_what_comes_after(world: World) {
    let (mine, recovery) = world.found().await;
    let lost = second(&world, &mine, &recovery, 2).await;
    let away = second(&world, &mine, &recovery, 3).await;
    let before = away.master.generation();
    let mut a = Writer::open(&world, mine).await;
    a.replica.add(EPISODE, Parent::Root);
    a.write("海");
    a.settle().await;
    let (mut wire, _) = world.known(&away).await;
    wire.send(&away.register()).await;
    let mut away = Writer::open(&world, away).await;
    away.settle().await;
    drop((wire, away.wire.0.close(None).await));

    let (mut wire, _) = world.known(&a.identity).await;
    wire.send(&world.proof(&a.identity.account, "otp", 0)).await;
    wire.send(&a.identity.register()).await;
    // 尋ねてから加わった端末があれば、尋ね直す。
    let late = rotation(&mut wire, &a.identity, 2).await;
    second(&world, &a.identity, &recovery, 4).await;
    wire.send(&late).await;
    while !matches!(wire.next().await, Some(ToClient::Holders { .. })) {}
    remove(&mut wire, &mut a.identity, 2).await;
    // 開いている画面にも、そのあとの変更より先に届く。
    loop {
        if let Some(ToClient::Rekeyed { .. }) = a.wire.next().await {
            break;
        }
    }
    a.docs.rekey(&a.identity.master);
    a.write("海\n空");
    a.settle().await;

    let sql_last =
        "select device, count, bytes from fuminel.batches where doc = $1 order by seq desc";
    let last = sqlx::query_as(sql_last).bind(WORK as i64);
    let (device, count, bytes): (i64, i64, Vec<u8>) =
        last.fetch_one(&world.pool().await).await.unwrap();
    let reads = |master: &Master| {
        let key = master.doc(WORK);
        key.open_batch(device as u64, count as u64, &bytes)
            .is_some()
    };
    assert!(reads(&a.identity.master) && !reads(&lost.master));

    // 離れていた端末は、つないだときに受け取る。
    let (_, first) = world.known(&away.identity).await;
    let ToClient::Welcome { keys, .. } = first else {
        panic!("つながらない");
    };
    assert_eq!(keys.generation, before + 1);
    assert!(keys.recoverable && away.identity.rekey(&keys.wrapped.unwrap()));
    away.reconnect(&world).await;
    away.settle().await;
    assert_eq!(away.text(), "海\n空");
    // 復元コードは、24語のまま使える。
    let back = second(&world, &a.identity, &recovery, 5).await;
    assert!(reads(&back.master));
    let mut back = Writer::open(&world, back).await;
    back.settle().await;
    assert_eq!(back.text(), "海\n空");
    // 受け取る鍵の無かった端末は、一緒に外れている。
    let sql = "select count(*) from fuminel.removed where id in (2, 4)";
    let gone: i64 = sqlx::query_scalar(sql)
        .fetch_one(&world.pool().await)
        .await
        .unwrap();
    assert_eq!(gone, 2);

    // 行き違いに主鍵が新しくなっていたら、前の主鍵を包んだものは預からない。
    let new = Recovery::new();
    let mut late = renewal(&mut wire, &a.identity, &new).await;
    if let ToServer::SetRecovery { generation, .. } = &mut late {
        *generation -= 1;
    }
    wire.send(&late).await;
    while !matches!(wire.next().await, Some(ToClient::Holders { .. })) {}
    let words = second(&world, &a.identity, &recovery, 6).await;
    assert!(reads(&words.master));

    // 復元コードを替えると、前の24語で開けるものからは、そのあとに書いたものを読めない。
    let renew = renewal(&mut wire, &a.identity, &new).await;
    wire.send(&renew).await;
    let replaced = ToClient::Recovery(sha256(&new.signer().public()));
    loop {
        match wire.next().await {
            Some(ToClient::Rekeyed { wrapped }) => assert!(a.identity.rekey(&wrapped)),
            Some(message) if message == replaced => break,
            Some(_) => {}
            None => panic!("切れた"),
        }
    }
    a.docs.rekey(&a.identity.master);
    a.write("海\n空\n星");
    a.settle().await;
    let last = sqlx::query_as(sql_last).bind(WORK as i64);
    let (device, count, bytes): (i64, i64, Vec<u8>) =
        last.fetch_one(&world.pool().await).await.unwrap();
    let reads = |master: &Master| {
        let key = master.doc(WORK);
        key.open_batch(device as u64, count as u64, &bytes)
            .is_some()
    };
    assert!(reads(&a.identity.master) && !reads(&words.master) && !reads(&back.identity.master));
    assert!(reads(&second(&world, &a.identity, &new, 7).await.master));
}

/// 復元コードで加わった端末は、外れたあとも、ほかの端末に伝わる。外した端末のログインも終わる。
async fn a_device_that_came_and_left_is_told(world: World) {
    let (mut mine, recovery) = world.found().await;
    let pool = world.pool().await;
    let there = async |identity: &Identity| {
        let mut claims = world.claims(&identity.account);
        let login: uuid::Uuid = claims["session_id"].as_str().unwrap().parse().unwrap();
        let add = sqlx::query("insert into auth.sessions (id, user_id) values ($1, $2)");
        let user = uuid::Uuid::from_bytes(identity.account);
        add.bind(login).bind(user).execute(&pool).await.unwrap();
        claims["amr"] = json!([]);
        let (mut wire, nonce) = world.dial().await;
        let hello = identity.hello(&nonce, world.sign(&claims));
        wire.send(&hello).await;
        assert!(matches!(wire.next().await, Some(ToClient::Welcome { .. })));
        wire
    };
    let logins = async || -> i64 {
        let count = sqlx::query_scalar("select count(*) from auth.sessions");
        count.fetch_one(&pool).await.unwrap()
    };

    let visitor = second(&world, &mine, &recovery, 2).await;
    let mut wire = there(&visitor).await;
    wire.send(&ToServer::RemoveDevice(2)).await;
    while wire.next().await.is_some() {}
    let (_, first) = world.known(&mine).await;
    let ToClient::Welcome { devices, .. } = first else {
        panic!("つながらない");
    };
    let gone: Vec<_> = devices.iter().map(|each| (each.id, each.gone)).collect();
    assert!(gone.contains(&(1, false)) && gone.contains(&(2, true)) && gone.len() == 2);

    let lost = second(&world, &mine, &recovery, 3).await;
    let before = logins().await;
    let _lost = there(&lost).await;
    // ログインは、つないだあとで、まとめて書く。
    let sql = "select exists (select 1 from fuminel.devices where id = 3 and login is not null)";
    while !sqlx::query_scalar::<_, bool>(sql)
        .fetch_one(&pool)
        .await
        .unwrap()
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(logins().await, before + 1);
    let (mut wire, _) = world.known(&mine).await;
    wire.send(&world.proof(&mine.account, "otp", 0)).await;
    remove(&mut wire, &mut mine, 3).await;
    while !matches!(wire.next().await, Some(ToClient::Devices(_))) {}
    assert_eq!(logins().await, before);
}

/// データベースにつながらない間も画面は配り、つながったら同期を始める。
async fn pages_are_served_while_the_database_is_away(world: World) {
    let (user, rest) = world.database.split_once('@').unwrap();
    let (real, name) = rest.split_once('/').unwrap();
    let port = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let away = port.local_addr().unwrap();
    drop(port);
    let (address, _end) = sync(&world.auth, &format!("{user}@{away}/{name}")).await;
    let status = async |path: &str| {
        let mut stream = tokio::net::TcpStream::connect(&address).await.unwrap();
        let ask = format!("GET {path} HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n");
        stream.write_all(ask.as_bytes()).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        answer.split(' ').nth(1).unwrap().to_owned()
    };
    assert_eq!(status("/healthz").await, "200");
    assert_eq!(status("/config.json").await, "200");
    assert!(!is_open(&address).await);

    // 前のサーバーを止めてから、データベースへの道をつなぐ。
    let _ = world.end.send(());
    let port = TcpListener::bind(away).await.unwrap();
    let real = real.to_owned();
    tokio::spawn(async move {
        while let Ok((mut from, _)) = port.accept().await {
            let mut to = tokio::net::TcpStream::connect(&real).await.unwrap();
            tokio::spawn(async move { tokio::io::copy_bidirectional(&mut from, &mut to).await });
        }
    });
    until_open(&address).await;
}

/// もう部分に替えた番号や、消した作品の所に、遅れて届いた保存は入らない。
async fn a_late_save_does_not_come_back(world: World) {
    let (mine, _) = world.found().await;
    let pool = world.pool().await;
    let account = uuid::Uuid::from_bytes(mine.account);
    let add = "insert into fuminel.docs (account, id, base, erased) values ($1, 8, 5, false), ($1, 9, 0, true)";
    sqlx::query(add).bind(account).execute(&pool).await.unwrap();
    let store = fuminel_server::inside::Store::open(world.database.parse().unwrap());
    let store = store.await.unwrap();
    let save = async |doc, seq| {
        let next = fuminel_server::inside::Next { seq, total: 600 };
        let saving = store.push(&mine.account, doc, (1, seq), next, &[0; 600]);
        saving.await.is_ok()
    };
    assert!(!save(8, 5).await && save(8, 6).await && !save(9, 1).await);
    assert!(save(10, 1).await && !save(10, 1).await && !save(11, 2).await);
}

/// 開いたままの端末を触られても、メールの番号が無ければ、ほかの端末を外すことも、復元コードを替えることも、
/// アカウントを消すこともできない。
async fn an_open_device_alone_cannot_lock_the_owner_out(world: World) {
    let (mut mine, recovery) = world.found().await;
    second(&world, &mine, &recovery, 2).await;
    let new = Recovery::new();
    let (mut wire, _) = world.known(&mine).await;
    wire.send(&world.proof(&mine.account, "otp", 0)).await;
    wire.send(&mine.register()).await;
    let grave = [
        ToServer::RemoveDevice(2),
        rotation(&mut wire, &mine, 2).await,
        renewal(&mut wire, &mine, &new).await,
        ToServer::DeleteAccount,
    ];
    let bad = [
        None,
        // 古すぎるか、番号でないか、ほかの人のもの。
        Some(world.proof(&mine.account, "otp", PROOF_SECONDS + 1)),
        Some(world.proof(&mine.account, "oauth", 0)),
        Some(world.proof(&random(), "otp", 0)),
        Some(ToServer::Prove { token: "x".into() }),
    ];
    for proof in bad {
        let (mut wire, _) = world.known(&mine).await;
        if let Some(proof) = &proof {
            wire.send(proof).await;
        }
        for message in &grave {
            wire.send(message).await;
            assert_eq!(wire.next().await, Some(ToClient::Unproven));
        }
    }
    let (mut wire, _) = world.known(&mine).await;
    wire.send(&world.proof(&mine.account, "otp", 0)).await;
    remove(&mut wire, &mut mine, 2).await;
    let Some(ToClient::Devices(devices)) = wire.next().await else {
        panic!("端末の一覧が来ない");
    };
    assert_eq!(devices.iter().filter(|device| !device.gone).count(), 1);
    let renew = renewal(&mut wire, &mine, &new).await;
    wire.send(&renew).await;
    let replaced = Some(ToClient::Recovery(sha256(&new.signer().public())));
    loop {
        let message = wire.next().await;
        if message == replaced {
            break;
        }
        assert!(message.is_some(), "切れた");
    }
    // ログアウトは、確かめ直さなくてもできる。
    let (mut wire, _) = world.known(&mine).await;
    wire.send(&ToServer::RemoveDevice(mine.device)).await;
    let removed = Some(ToClient::Refused(Refusal::Removed));
    assert_eq!(wire.next().await, removed);
}

async fn what_one_device_writes_reaches_the_other(world: World) {
    let (mine, recovery) = world.found().await;
    let theirs = second(&world, &mine, &recovery, 2).await;
    let mut a = Writer::open(&world, mine).await;
    a.replica.add(EPISODE, Parent::Root);
    a.write("海\n空");
    a.settle().await;
    let mut b = Writer::open(&world, theirs).await;
    b.settle().await;
    assert_eq!(b.text(), "海\n空");
    b.meet().await;

    a.write("青い海\n空");
    a.settle().await;
    b.catch_up(a.replica.seq()).await;
    assert_eq!(b.text(), "青い海\n空");

    // 離れている間に、同じ段落を書いた。
    a.write("赤い海\n空");
    a.settle().await;
    b.write("黒い海\n空");
    b.reconnect(&world).await;
    b.settle().await;
    a.catch_up(b.replica.seq()).await;
    // オンラインのほうが残り、離れて書いた分は、バージョンにある。
    assert_eq!((&*a.text(), &*b.text()), ("赤い海\n空", "赤い海\n空"));
    let versions = || a.replica.state().snapshots();
    assert_eq!(versions().count(), 1);
    let (version, _) = versions().next().unwrap();
    let version = a.replica.state().at_version(version).unwrap();
    let texts: Vec<_> = version.paragraphs(EPISODE).map(|(_, p)| &*p.text).collect();
    assert_eq!(texts, ["黒い海", "空"]);
    assert!(a.replica.state() == b.replica.state());

    // データベースには、読める形では残っていない。
    let pool = world.pool().await;
    for sql in [
        "select bytes from fuminel.batches",
        "select bytes from fuminel.parts where bytes is not null",
        "select recovery_wrapped from fuminel.accounts",
    ] {
        let rows: Vec<Vec<u8>> = sqlx::query_scalar(sql).fetch_all(&pool).await.unwrap();
        // 短い文字では、ほかの試験が書いた乱数と偶然に合うことがある。
        let sea = "い海".as_bytes();
        assert!(
            rows.iter()
                .all(|row| !row.windows(sea.len()).any(|at| at == sea))
        );
    }
}

/// 残す前の文が、ほかの端末の保存も待たずに届き、残らずに切れたら消える。
async fn what_is_being_written_is_shown_before_it_is_kept(world: World) {
    let (mine, recovery) = world.found().await;
    let two = second(&world, &mine, &recovery, 2).await;
    let three = second(&world, &mine, &recovery, 3).await;
    let mut a = Writer::open(&world, mine).await;
    a.replica.add(EPISODE, Parent::Root);
    a.write("海\n空");
    a.settle().await;
    let mut b = Writer::open(&world, two).await;
    b.settle().await;
    let mut c = Writer::open(&world, three).await;
    c.settle().await;
    a.meet().await;
    b.meet().await;

    // 端末3の保存が、データベースで止まっている。
    let pool = world.pool().await;
    let mut stuck = pool.begin().await.unwrap();
    let lock = "lock table fuminel.batches in access exclusive mode";
    stuck.execute(lock).await.unwrap();
    c.write("海\n空と雲");
    c.push().await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    a.write("青い海\n空");
    a.flow().await;
    b.see("青い海\n空").await;
    assert!(b.replica.seq() == 1 && !b.replica.is_pending());
    stuck.rollback().await.unwrap();
    b.see("青い海\n空と雲").await;

    // 残ったら、流した文は要らなくなる。
    a.settle().await;
    b.catch_up(a.replica.seq()).await;
    a.flow().await;
    a.write("赤い海\n空と雲");
    a.flow().await;
    b.see("赤い海\n空と雲").await;

    // 残す前に切れたら、残っている文に戻る。
    drop(a);
    b.see("青い海\n空と雲").await;
    assert!(b.replica.state().snapshots().count() == 0 && !b.replica.is_pending());
}

/// 3台がでたらめに書き、切れ、つなぎ直しても、終わりには同じ中身になる。
async fn devices_that_come_and_go_end_in_the_same_state(world: World) {
    for seed in 0..4_u64 {
        let mut state = seed;
        let mut random = move |below: usize| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize % below
        };
        let (mine, recovery) = world.found().await;
        let two = second(&world, &mine, &recovery, 2).await;
        let three = second(&world, &mine, &recovery, 3).await;
        let mut writers = Vec::new();
        for identity in [mine, two, three] {
            writers.push(Writer::open(&world, identity).await);
        }
        writers[0].replica.add(EPISODE, Parent::Root);
        for step in 0..150 {
            let who = random(3);
            let writer = &mut writers[who];
            match random(10) {
                0..=3 => {
                    let text = writer.text();
                    let mut lines: Vec<_> = text.split('\n').map(str::to_owned).collect();
                    let at = random(lines.len());
                    match random(3) {
                        0 => lines.insert(at, format!("新{who}-{step}")),
                        // 部分を替えるほど、たくさん書く。乱数なので縮まない。
                        1 => {
                            let long: [u8; 60_000] = fuminel_crypto::random();
                            lines[at] = BASE64.encode(long);
                        }
                        _ => lines[at] = format!("{who}-{step}"),
                    }
                    writer.write(&lines.join("\n"));
                }
                4 => writer.reconnect(&world).await,
                5 | 6 => writer.push().await,
                _ => {
                    while let Some(message) = writer.wire.ready().await {
                        writer.take(message).await;
                    }
                }
            }
        }
        for writer in &mut writers {
            writer.settle().await;
        }
        let head = writers.iter().map(|w| w.replica.seq()).max().unwrap();
        for writer in &mut writers {
            writer.catch_up(head).await;
        }
        let new = second(&world, &writers[0].identity, &recovery, 4).await;
        writers.push(Writer::open(&world, new).await);
        writers[3].catch_up(head).await;
        for writer in &writers {
            assert!(writer.replica.state() == writers[0].replica.state());
        }
        // 使用量は、残っているものの大きさと合う。
        let pool = world.pool().await;
        let sizes: (i64, i64, i64) = sqlx::query_as(
            "select (select sum(size + total - folded)::bigint from fuminel.ledger where account = id),
                (select coalesce(sum(octet_length(bytes) + 256), 0)::bigint from fuminel.batches where account = id)
                    + (select count(*) * 256 from fuminel.senders where account = id),
                (select coalesce(sum(coalesce(octet_length(bytes), 0) + 256), 0)::bigint from fuminel.parts where account = id)
                    + (select sum(octet_length(manifest) + 256)::bigint from fuminel.docs where account = accounts.id)
             from fuminel.accounts where id = $1",
        )
        .bind(uuid::Uuid::from_bytes(writers[0].identity.account))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(sizes.0, sizes.1 + sizes.2);
        assert!(sizes.2 > 0, "部分を1度も替えていない");
    }
}

async fn a_full_account_stops_and_starts_again(world: World) {
    let (mine, _) = world.found().await;
    let account = uuid::Uuid::from_bytes(mine.account);
    let pool = world.pool().await;
    let set = async |space: i64| {
        sqlx::query("update fuminel.accounts set space = $2 where id = $1")
            .bind(account)
            .bind(space)
            .execute(&pool)
            .await
            .unwrap();
    };
    set(4000).await;
    let mut writer = Writer::open(&world, mine).await;
    writer.replica.add(EPISODE, Parent::Root);
    writer.write("海");
    writer.settle().await;
    let long: Vec<String> = (0..200)
        .map(|_| u128::from_be_bytes(random()).to_string())
        .collect();
    let long = long.concat();
    writer.write(&long);
    writer.stop().await;
    assert_eq!(writer.text(), long);
    assert!(writer.replica.is_pending());
    set(100_000).await;
    writer.docs.make_room();
    writer.settle().await;
    assert!(!writer.replica.is_pending());
}

/// 容量がいっぱいでも、消すことはできる。クラウドは、いつも容量に収まっている。
async fn a_full_account_can_be_emptied_and_never_goes_over(world: World) {
    let (mine, recovery) = world.found().await;
    let theirs = second(&world, &mine, &recovery, 2).await;
    let account = uuid::Uuid::from_bytes(mine.account);
    let pool = world.pool().await;
    // 記録してある使用量が、表にあるものと合っていて、容量を超えていない。
    let used = async || -> i64 {
        let sql = "select
            (select coalesce(sum(size + total - folded), 0)::bigint from fuminel.ledger where account = $1),
            space, (
            (select coalesce(sum(octet_length(bytes) + 256), 0) from fuminel.batches where account = $1)
            + (select coalesce(sum(coalesce(octet_length(bytes), 0) + 256), 0) from fuminel.parts where account = $1)
            + (select coalesce(sum(octet_length(manifest) + 256), 0) from fuminel.docs where account = $1)
            + (select count(*) * 256 from fuminel.senders where account = $1)
            )::bigint from fuminel.accounts where id = $1";
        let (used, space, real): (i64, i64, i64) = sqlx::query_as(sql)
            .bind(account)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(used, real);
        assert!(used <= space, "{used} / {space}");
        used
    };
    sqlx::query("update fuminel.accounts set space = 40000 where id = $1")
        .bind(account)
        .execute(&pool)
        .await
        .unwrap();

    // いっぱいになるまで、話を足す。
    let mut a = Writer::open(&world, mine).await;
    let mut episodes = Vec::new();
    while !a.docs.is_full(WORK) {
        let id = 100 + episodes.len() as u64;
        a.replica.add(id, Parent::Root);
        let text: Vec<String> = (0..60)
            .map(|_| u128::from_be_bytes(random()).to_string())
            .collect();
        a.replica.edit(id, &[], &text.concat());
        episodes.push(id);
        a.stop().await;
        used().await;
    }
    assert!(a.replica.is_pending());
    let full = used().await;
    let mut b = Writer::open(&world, theirs).await;
    b.settle().await;

    // 送れていない話も含めて消す。
    for id in &episodes[1..] {
        a.replica.delete(*id);
    }
    a.replica.unsend(true);
    a.settle().await;
    assert!(!a.docs.is_full(WORK) && !a.replica.has_erased());
    assert!(used().await < full / 2);
    b.catch_up(a.replica.seq()).await;
    assert!(a.replica.state() == b.replica.state());
    assert!(!a.replica.text(episodes[0]).is_empty());

    // 作品ごと消すと、文書の行だけが残り、離れていた端末は、もう送れない。
    a.wire.send(&ToServer::Erase { doc: WORK }).await;
    while !matches!(a.wire.next().await, Some(ToClient::Usage(usage)) if usage.used == 256) {}
    assert_eq!(used().await, 256);
    b.replica.edit(episodes[0], &[], "離れていた");
    b.push().await;
    while !matches!(b.wire.next().await, Some(ToClient::Erased { doc: WORK })) {}
    b.docs.open(WORK, &b.identity.master, &b.replica);
    b.wire.send(&ToServer::Open { doc: WORK, seq: 0 }).await;
    while !matches!(b.wire.next().await, Some(ToClient::Erased { doc: WORK })) {}
    assert_eq!(used().await, 256);
    let (_, welcome) = world.known(&a.identity).await;
    assert!(matches!(welcome, ToClient::Welcome { docs, .. } if docs.is_empty()));

    // 本棚は消せない。
    a.wire.send(&ToServer::Erase { doc: 0 }).await;
    while let Some(message) = a.wire.next().await {
        assert!(
            matches!(
                message,
                ToClient::Usage(_) | ToClient::Others { .. } | ToClient::Refused(Refusal::Broken)
            ),
            "{message:?}"
        );
    }
}

async fn a_deleted_account_leaves_nothing(world: World) {
    let (mine, _) = world.found().await;
    let account = uuid::Uuid::from_bytes(mine.account);
    let pool = world.pool().await;
    let proof = world.proof(&mine.account, "otp", 0);
    let mut writer = Writer::open(&world, mine).await;
    writer.replica.add(EPISODE, Parent::Root);
    writer.settle().await;
    writer.wire.send(&proof).await;
    writer.wire.send(&ToServer::DeleteAccount).await;
    let mut last = None;
    while let Some(message) = writer.wire.next().await {
        last = Some(message);
    }
    assert_eq!(last, Some(ToClient::Refused(Refusal::Deleted)));
    let tables = "select (select count(*) from fuminel.accounts where id = $1)
        + (select count(*) from fuminel.devices where account = $1)
        + (select count(*) from fuminel.docs where account = $1)
        + (select count(*) from fuminel.batches where account = $1)
        + (select count(*) from auth.users where id = $1)";
    let left: i64 = sqlx::query_scalar(tables)
        .bind(account)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
    // まだ切れていない印でも、作り直せない。
    let (mut wire, ..) = world.stranger(&writer.identity.account).await;
    wire.send(&create(&writer.identity, &Recovery::new())).await;
    let refused = Some(ToClient::Refused(Refusal::Login));
    assert_eq!(wire.next().await, refused);

    // ログインの側で利用者を消しても、中身が消える。
    let (other, _) = world.found().await;
    let account = uuid::Uuid::from_bytes(other.account);
    let remove = sqlx::query("delete from auth.users where id = $1").bind(account);
    remove.execute(&pool).await.unwrap();
    let left: i64 = sqlx::query_scalar(tables)
        .bind(account)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

/// 残した側にはそのあとの使用量を、つないだ端末には文書ごとの照合値を伝える。
async fn what_is_kept_is_told_with_its_mark_and_the_space_used(world: World) {
    let (mine, _) = world.found().await;
    let pool = world.pool().await;
    let (mut wire, _) = world.known(&mine).await;
    let bytes: Vec<u8> = random::<600>().to_vec();
    let digest = sha256(&bytes);
    let mark: Mark = std::array::from_fn(|at| digest[at]);
    let push = ToServer::Push {
        doc: WORK,
        count: 1,
        bytes,
    };
    wire.send(&push).await;
    let kept = wire.next().await;
    let sql = "select sum(size + total - folded)::bigint from fuminel.ledger";
    let used: i64 = sqlx::query_scalar(sql).fetch_one(&pool).await.unwrap();
    let used = used.cast_unsigned();
    assert_eq!(used, 600 + 2 * 256);
    let (doc, count, seq) = (WORK, 1, 1);
    let expected = ToClient::Kept {
        doc,
        count,
        seq,
        used,
    };
    assert_eq!(kept, Some(expected));
    let docs = async || match world.known(&mine).await.1 {
        ToClient::Welcome { docs, .. } => docs,
        other => panic!("{other:?}"),
    };
    assert_eq!(docs().await, [(WORK, 1, Some(mark))]);
    let compact = |parts| ToServer::Compact {
        doc: WORK,
        base: 0,
        seq: 1,
        parts,
        manifest: vec![0; 100],
    };
    // まとまりが部分に替わっても、同じ照合値になる。
    wire.send(&compact(vec![([1; 16], Some(vec![0; 600]))]))
        .await;
    while !matches!(wire.next().await, Some(ToClient::Compacted { .. })) {}
    assert_eq!(docs().await, [(WORK, 1, Some(mark))]);
    // 目録に載りきらない数の部分は、受け付けない。
    let (mut wire, _) = world.known(&mine).await;
    wire.send(&compact(vec![([1; 16], None); 240_000])).await;
    let refused = Some(ToClient::Refused(Refusal::Broken));
    assert_eq!(wire.next().await, refused);
}

/// 登録できる端末と、外した記録の数には、上限がある。もう登録のある端末は、入り直せる。
async fn an_account_has_a_limited_number_of_devices(world: World) {
    let (mine, words) = world.found().await;
    let pool = world.pool().await;
    let account = uuid::Uuid::from_bytes(mine.account);
    for sql in [
        "insert into fuminel.devices (account, id, public, label)
         select $1, n, '', '' from generate_series(1001, 1998) n",
        "insert into fuminel.removed (account, id) select $1, n from generate_series(5001, 6500) n",
    ] {
        let fill = sqlx::query(sql).bind(account);
        fill.execute(&pool).await.unwrap();
    }
    second(&world, &mine, &words, 2).await;
    let (mut wire, nonce, _) = world.stranger(&mine.account).await;
    for (device, signer) in [(3, &Signer::new()), (mine.device, &mine.signer)] {
        let new = new_device(device, signer, "x".into());
        wire.send(&recover(&words, &nonce, &mine.account, new))
            .await;
        let answer = wire.next().await;
        match device {
            3 => assert_eq!(answer, Some(ToClient::Refused(Refusal::TooMany))),
            _ => assert!(matches!(answer, Some(ToClient::Joined { .. }))),
        }
    }
    let (mut wire, _) = world.known(&mine).await;
    wire.send(&world.proof(&mine.account, "otp", 0)).await;
    let mut rotate = rotation(&mut wire, &mine, 2).await;
    let ToServer::Rotate {
        devices, recovery, ..
    } = &mut rotate
    else {
        unreachable!()
    };
    // 足しただけの端末も、残す。
    for (_, given) in devices {
        *given = Some(recovery.clone());
    }
    wire.send(&rotate).await;
    while !matches!(wire.next().await, Some(ToClient::Devices(_))) {}
    let (count, last): (i64, bool) =
        sqlx::query_as("select count(*), bool_or(id = 2) from fuminel.removed")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((count, last), (1000, true));
    second(&world, &mine, &words, 3).await;
}

/// まだ承認されていない端末も、ログインの期限で切る。
async fn a_stranger_is_cut_when_the_login_expires(world: World) {
    let (mine, _) = world.found().await;
    let mut claims = world.claims(&mine.account);
    let now = SystemTime::UNIX_EPOCH.elapsed().unwrap().as_secs();
    claims["exp"] = json!(now + 2);
    let (mut wire, _) = world.dial().await;
    wire.send(&hello(world.sign(&claims))).await;
    assert_eq!(wire.next().await, Some(ToClient::New { exists: true }));
    assert_eq!(wire.next().await, None);
}

/// 同じ番号で鍵の違う端末は加えず、承認した側も、つながったままにする。
async fn a_device_with_a_taken_number_is_not_added(world: World) {
    let (mine, recovery) = world.found().await;
    let (mut old, _) = world.known(&mine).await;
    let (mut new, nonce, _) = world.stranger(&mine.account).await;
    let signer = Signer::new();
    let newcomer = Newcomer::new(mine.account, mine.device, &signer, Route::Scan);
    let ask = ToServer::Ask {
        request: newcomer.request().clone(),
        label: "x".into(),
    };
    new.send(&ask).await;
    let Some(ToClient::Asked { request, .. }) = old.next().await else {
        panic!("頼みが届かない");
    };
    let id = request.id;
    let mut approver = Approver::new(&mine.account, request).unwrap();
    assert!(approver.scanned(&newcomer.scan().unwrap()));
    let wrapped = approver.wrap(&mine.master, None).unwrap();
    let claim = approver.claim().clone();
    let generation = 0;
    let approve = ToServer::Approve {
        id,
        claim,
        wrapped,
        generation,
    };
    old.send(&approve).await;
    let taken = Some(ToClient::Refused(Refusal::Taken));
    assert_eq!(new.next().await, taken);
    let approved = false;
    let ended = Some(ToClient::AskEnded { id, approved });
    assert_eq!(old.next().await, ended);
    assert_eq!(old.next().await, Some(ToClient::AskTaken { id }));
    let device = new_device(mine.device, &signer, "x".into());
    new.send(&recover(&recovery, &nonce, &mine.account, device))
        .await;
    assert_eq!(new.next().await, taken);
    // もとの端末の鍵は、そのまま使える。
    let (_, first) = world.known(&mine).await;
    assert!(matches!(first, ToClient::Welcome { .. }), "{first:?}");
}

/// 2つ目のサーバーは、1つ目が終わるまで同期をしない。錠を失ったら、つながっている端末を切ってから取り直す。
async fn only_one_server_syncs_at_a_time(world: World) {
    let (mine, _) = world.found().await;
    let (mut wire, _) = world.known(&mine).await;
    let (address, _end) = sync(&world.auth, &world.database).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!is_open(&address).await);

    let pool = world.pool().await;
    let cut = "select count(pg_terminate_backend(pid)) from pg_locks where locktype = 'advisory'
        and granted and database = (select oid from pg_database where datname = current_database())";
    let count: i64 = sqlx::query_scalar(cut).fetch_one(&pool).await.unwrap();
    assert_eq!(count, 1);
    assert_eq!(wire.next().await, None);
    // どちらか1つだけが、取り直す。
    let mut open = 0;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        open = usize::from(is_open(&address).await) + usize::from(is_open(&world.address).await);
        if open > 0 {
            break;
        }
    }
    assert_eq!(open, 1);
    let _ = world.end.send(());
    until_open(&address).await;
}

/// 前からある行は、利用者がいなくても残る。
async fn an_older_database_keeps_what_it_has(world: World) {
    let pool = world.pool().await;
    let account = uuid::Uuid::from_bytes(random());
    let mut connection = pool.acquire().await.unwrap();
    let older = sqlx::raw_sql(
        "alter table fuminel.accounts drop constraint accounts_owner;
         delete from fuminel._sqlx_migrations where version = 3;",
    );
    older.execute(&mut *connection).await.unwrap();
    sqlx::query(
        "insert into fuminel.accounts (id, recovery_public, recovery_wrapped) values ($1, '', '')",
    )
    .bind(account)
    .execute(&mut *connection)
    .await
    .unwrap();
    let _again = sync(&world.auth, &world.database).await;
    let kept = "update fuminel.accounts set space = 1 where id = $1";
    let kept = sqlx::query(kept).bind(account).execute(&pool).await;
    assert_eq!(kept.unwrap().rows_affected(), 1);
}

/// ログインだけを持つ人は、正規の端末も、復元コードで戻る人も締め出せない。
async fn strangers_cannot_crowd_out_the_owner(world: World) {
    let (mine, recovery) = world.found().await;
    let token = world.token(&mine.account);
    let mut strangers = Vec::new();
    let signer = Signer::new();
    for device in 10..40 {
        let (mut wire, _) = world.dial().await;
        wire.send(&hello(token.clone())).await;
        assert_eq!(wire.next().await, Some(ToClient::New { exists: true }));
        if device >= 15 {
            strangers.push(wire);
            continue;
        }
        let newcomer = Newcomer::new(mine.account, device, &signer, Route::Scan);
        for _ in 0..2 {
            let ask = ToServer::Ask {
                request: newcomer.request().clone(),
                label: "x".into(),
            };
            wire.send(&ask).await;
        }
        strangers.push(wire);
    }
    // いちばん古い席が空く。
    let back = second(&world, &mine, &recovery, 2).await;
    assert_eq!(*back.master.to_bytes(), *mine.master.to_bytes());
    let refused = Some(ToClient::Refused(Refusal::TooMany));
    assert_eq!(strangers[0].next().await, refused);
    // ほかのログインからは、まだ頼める。
    let (mut wire, ..) = world.stranger(&mine.account).await;
    let newcomer = Newcomer::new(mine.account, 20, &signer, Route::Scan);
    let ask = ToServer::Ask {
        request: newcomer.request().clone(),
        label: "x".into(),
    };
    wire.send(&ask).await;
    assert!(
        timeout(Duration::from_millis(300), wire.0.next())
            .await
            .is_err()
    );
    let (_wire, first) = world.known(&mine).await;
    assert!(matches!(first, ToClient::Welcome { .. }), "{first:?}");

    // いくつものログインでつなぎ直されても、席は奪われない。
    drop(strangers);
    let (mut back, nonce, _) = world.stranger(&mine.account).await;
    let mut strangers = Vec::new();
    let tokens: Vec<_> = (0..29).map(|_| world.token(&mine.account)).collect();
    for token in tokens.iter().chain(&tokens) {
        let (mut wire, _) = world.dial().await;
        wire.send(&hello(token.clone())).await;
        assert_eq!(wire.next().await, Some(ToClient::New { exists: true }));
        strangers.push(wire);
    }
    let new = new_device(3, &signer, "x".into());
    let message = recover(&recovery, &nonce, &mine.account, new);
    back.send(&message).await;
    assert!(matches!(back.next().await, Some(ToClient::Joined { .. })));
}

/// 受け取らない端末がいくつあっても、サーバーのメモリを使い切らせない。
async fn a_device_that_does_not_read_is_cut(world: World) {
    let (mine, _) = world.found().await;
    let (mut wire, _) = world.known(&mine).await;
    let long: Vec<u8> = (0..500).flat_map(|_| random::<60_000>()).collect();
    let bytes = long;
    let push = ToServer::Push {
        doc: WORK,
        count: 1,
        bytes,
    };
    wire.send(&push).await;
    while !matches!(wire.next().await, Some(ToClient::Kept { .. })) {}
    // 30MB の文書を、受け取らずに何度も頼む。1つのアカウントが受け取りかけにできるのは、96MiB まで。
    let mut wires = Vec::new();
    let mut opened = 0;
    for _ in 0..6 {
        let (mut wire, _) = world.known(&mine).await;
        wire.send(&ToServer::Open { doc: WORK, seq: 0 }).await;
        // 届き始めだけを見る。断られたときは、とても小さい。
        let first = wire.0.next().await.unwrap().unwrap();
        opened += usize::from(first.len() > 1_000);
        wires.push(wire);
    }
    assert_eq!(opened, 3);
}

/// 送り終えない接続も、大きさの枠を使い、期限が来るまでに枠を超えたら切られる。
async fn unfinished_messages_have_a_limit(world: World) {
    let (mine, _) = world.found().await;
    let chunk = [vec![1], vec![0; CHUNK]].concat();
    let mut wires = Vec::new();
    let mut cut = 0;
    // 1本に 30MiB ずつ、続きを送らずに置いておく。
    for _ in 0..6 {
        let (mut wire, _) = world.known(&mine).await;
        for _ in 0..(30 << 20) / CHUNK {
            let _ = wire.0.send(Message::Binary(chunk.clone().into())).await;
        }
        wires.push(wire);
    }
    for wire in &mut wires {
        let next = timeout(Duration::from_millis(500), wire.0.next()).await;
        cut += usize::from(next.is_ok());
    }
    assert!((2..6).contains(&cut), "{cut}");
    // 小さく刻んで、枠を長く使うことはできない。
    drop(wires);
    let (mut wire, _) = world.known(&mine).await;
    let small = Message::Binary(vec![1, 0].into());
    wire.0.send(small).await.unwrap();
    let refused = Some(ToClient::Refused(Refusal::Broken));
    assert_eq!(wire.next().await, refused);
}

/// 受け取らない端末に配っても、中身は1つを分け合い、枠を超えたら切る。
async fn devices_that_do_not_read_share_what_is_sent(world: World) {
    let (mine, _) = world.found().await;
    let mut lazy = Vec::new();
    for _ in 0..10 {
        let (mut wire, _) = world.known(&mine).await;
        wire.send(&ToServer::Open { doc: WORK, seq: 0 }).await;
        lazy.push(wire);
    }
    let (mut wire, _) = world.known(&mine).await;
    async fn push(wire: &mut Wire, count: u64) {
        let bytes: Vec<u8> = (0..134).flat_map(|_| random::<60_000>()).collect();
        let push = ToServer::Push {
            doc: WORK,
            count,
            bytes,
        };
        wire.send(&push).await;
        while !matches!(wire.next().await, Some(ToClient::Kept { .. })) {}
    }
    /// 切れるまでに届いた変更の数。`most` まで数える。
    async fn batches(wire: &mut Wire, most: usize) -> usize {
        let mut count = 0;
        while count < most
            && let Some(message) = wire.next().await
        {
            count += usize::from(matches!(message, ToClient::Batch { .. }));
        }
        count
    }
    // 8MB を6個。1つを分け合うので、枠（96MiB）に収まり、だれも切られない。
    for count in 1..=6 {
        push(&mut wire, count).await;
    }
    assert_eq!(batches(&mut lazy.pop().unwrap(), 6).await, 6);
    // もう1台が初めから読むと、枠の残りは少ない。残りの9台は、受け取らないままなので切られる。
    let (mut late, _) = world.known(&mine).await;
    late.send(&ToServer::Open { doc: WORK, seq: 0 }).await;
    late.0.next().await.unwrap().unwrap();
    for count in 7..=9 {
        push(&mut wire, count).await;
    }
    for mut wire in lazy {
        assert!(batches(&mut wire, 9).await < 9);
    }
    // 送った端末は切られず、続けられる。
    wire.send(&ToServer::Close { doc: WORK }).await;
    wire.send(&world.proof(&mine.account, "otp", 0)).await;
    wire.send(&ToServer::RemoveDevice(99)).await;
    while !matches!(wire.next().await, Some(ToClient::Holders { .. })) {}
}

/// 読み出しすぎと、つなぎすぎは、つなぎ直しても断られる。
async fn reading_and_connecting_too_much_is_refused(world: World) {
    let refused = Some(ToClient::Refused(Refusal::TooMany));
    let (mine, _) = world.found().await;
    let (mut wire, _) = world.known(&mine).await;
    let bytes: Vec<u8> = (0..500).flat_map(|_| random::<60_000>()).collect();
    let push = ToServer::Push {
        doc: WORK,
        count: 1,
        bytes,
    };
    wire.send(&push).await;
    while !matches!(wire.next().await, Some(ToClient::Kept { .. })) {}
    // 1日に 500MB までなので、30MB の作品は16回開ける。
    for time in 0..17 {
        let (mut wire, _) = world.known(&mine).await;
        wire.send(&ToServer::Open { doc: WORK, seq: 0 }).await;
        match time {
            16 => assert_eq!(wire.next().await, refused),
            // 届き始めたら切る。読み出しは済んでいる。
            _ => assert!(matches!(wire.0.next().await, Some(Ok(Message::Binary(_))))),
        }
    }
    // 続きだけなら、まだ開ける。
    wire.send(&ToServer::Open { doc: WORK, seq: 1 }).await;
    // 待っている間の、生きている知らせは飛ばす。
    let mut first = wire.next().await;
    while first == Some(ToClient::Alive) {
        first = wire.next().await;
    }
    assert!(matches!(first, Some(ToClient::Opened { .. })), "{first:?}");

    let token = world.token(&mine.account);
    // 続けてつなげるのは60回まで。時間がたつと少しずつ戻るので、遅い機械では、断られるまでに何回か多くつなげる。
    let mut times = 0;
    loop {
        let (mut wire, nonce) = world.dial().await;
        wire.send(&mine.hello(&nonce, token.clone())).await;
        let first = wire.next().await;
        if first == refused {
            break;
        }
        assert!(matches!(first, Some(ToClient::Welcome { .. })), "{first:?}");
        times += 1;
        assert!(times < 120, "断られない");
    }
    assert!(times >= 60, "{times}回で断られた");
    // ほかのログインなら、つなげる。
    let (_, first) = world.known(&mine).await;
    assert!(matches!(first, ToClient::Welcome { .. }), "{first:?}");
}

/// 端末の鍵を持たない人がその番号を名乗っても、最後につないだ時刻は変わらない。
async fn only_the_device_itself_changes_when_it_was_seen(world: World) {
    let (mine, _) = world.found().await;
    let pool = world.pool().await;
    let back = "update fuminel.devices set seen_at = 'epoch'";
    pool.execute(back).await.unwrap();
    let seen = async || -> bool {
        let sql = "select seen_at > 'epoch' from fuminel.devices";
        sqlx::query_scalar(sql).fetch_one(&pool).await.unwrap()
    };
    let false_one = identity(mine.account, mine.device, Master::new());
    let (_, first) = world.known(&false_one).await;
    assert_eq!(first, ToClient::Refused(Refusal::Unknown));
    assert!(!seen().await);
    world.known(&mine).await;
    // 時刻は、つないだあとで、まとめて書く。
    for _ in 0..100 {
        if seen().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("つないだ時刻が残らない");
}

/// 何人もが同時に送っても、それぞれに残る。1人が残せなくても、ほかの人の分は残る。
async fn many_accounts_are_saved_together(world: World) {
    let pool = world.pool().await;
    let mut wires = Vec::new();
    for _ in 0..20 {
        let (mine, _) = world.found().await;
        let account = uuid::Uuid::from_bytes(mine.account);
        // 1人は、容量がいっぱい。
        if wires.len() == 3 {
            let fill = sqlx::query("update fuminel.accounts set space = 0 where id = $1");
            fill.bind(account).execute(&pool).await.unwrap();
        }
        let (wire, _) = world.known(&mine).await;
        wires.push((account, wire));
    }
    // もう1人は、残そうとすると誤りになる。
    let (full, broken) = (wires[3].0, wires[7].0);
    let trap = format!(
        "create function fuminel.trap() returns trigger language plpgsql as
         $$ begin raise exception 'trap'; end $$;
         create trigger trap before insert on fuminel.batches for each row
         when (new.account = '{broken}') execute function fuminel.trap()"
    );
    pool.execute(sqlx::raw_sql(AssertSqlSafe(trap)))
        .await
        .unwrap();
    let push = |count| ToServer::Push {
        doc: WORK,
        count,
        bytes: random::<600>().to_vec(),
    };
    // 前の書き込みを待たせて、残りを1つにまとめさせる。
    let mut hold = pool.begin().await.unwrap();
    let lock = "select 1 from fuminel.accounts where id = $1 for update";
    let lock = sqlx::query(lock).bind(wires[0].0);
    lock.execute(&mut *hold).await.unwrap();
    for (_, wire) in &mut wires {
        wire.send(&push(1)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    hold.commit().await.unwrap();
    for (account, wire) in &mut wires {
        let answer = wire.next().await;
        if *account == broken {
            assert_eq!(answer, None);
        } else if *account == full {
            assert_eq!(answer, Some(ToClient::Full { doc: WORK }));
        } else {
            assert!(
                matches!(answer, Some(ToClient::Kept { count: 1, seq: 1, used, .. }) if used > 600)
            );
        }
    }
    let sql = "select count(*), count(distinct account) from fuminel.batches";
    let (kept, accounts): (i64, i64) = sqlx::query_as(sql).fetch_one(&pool).await.unwrap();
    assert_eq!((kept, accounts), (18, 18));
}

/// 書いている途中で、データベースの接続やサーバーが何度落ちても、残ったと伝えた文は消えず、番号と使用量も合う。
async fn nothing_is_lost_when_things_fall(mut world: World) {
    let (mine, recovery) = world.found().await;
    let theirs = second(&world, &mine, &recovery, 2).await;
    let pool = world.pool().await;
    // 同じアカウントの2台が、別々の作品に書く。台帳は1つを分け合う。
    let works: [Doc; 2] = [WORK, WORK + 1];
    let mut writers = Vec::new();
    for (identity, work) in [mine, theirs].into_iter().zip(works) {
        let mut replica = Replica::new(identity.device);
        replica.add(EPISODE, Parent::Root);
        writers.push((identity, work, replica, String::new()));
    }
    // 1つの接続で、切れるまで書き続ける。残ったと分かった文を返す。
    async fn write(
        world: &World,
        writer: (Identity, Doc, Replica, String),
    ) -> (Identity, Doc, Replica, String) {
        let (identity, work, mut replica, mut kept) = writer;
        let mut docs = Docs::default();
        let (mut wire, nonce) = world.dial().await;
        wire.send(&identity.hello(&nonce, world.token(&identity.account)))
            .await;
        let end = tokio::time::Instant::now() + Duration::from_millis(400);
        if matches!(wire.next().await, Some(ToClient::Welcome { .. })) {
            let open = docs.open(work, &identity.master, &replica);
            wire.send(&open).await;
            while tokio::time::Instant::now() < end {
                if docs.can_push(work) {
                    let compact = docs.compact(work, &replica);
                    if compact.is_none() && !replica.is_pending() {
                        kept = replica.text(EPISODE);
                        let shown = replica.lines(EPISODE);
                        let more = random::<60_000>().map(|b| char::from(b'a' + b % 26));
                        let more = String::from_iter(more);
                        replica.edit(EPISODE, &shown, &format!("{kept}{more}\n"));
                    }
                    let push = || docs.push(work, identity.device, &mut replica);
                    if let Some(message) = compact.or_else(push) {
                        wire.send(&message).await;
                    }
                }
                let Some(message) = wire.next().await else {
                    break;
                };
                if message.doc() == Some(work)
                    && let Some(answer) =
                        docs.receive(work, message, &identity.master, &mut replica)
                {
                    wire.send(&answer).await;
                }
                assert_eq!(docs.trouble(work), None);
            }
        }
        if !replica.is_pending() {
            kept = replica.text(EPISODE);
        }
        (identity, work, replica, kept)
    }
    // 錠の接続は残し、ほかを切る。
    let cut = "select count(pg_terminate_backend(a.pid)) from pg_stat_activity a
        where a.datname = current_database() and a.pid <> pg_backend_pid()
          and not exists (select 1 from pg_locks l where l.pid = a.pid and l.locktype = 'advisory')";
    for round in 0..24 {
        let (a, b) = (writers.remove(0), writers.remove(0));
        let falling = async {
            for _ in 0..2 {
                tokio::time::sleep(Duration::from_millis(u64::from(random::<1>()[0]))).await;
                let _ = sqlx::query(cut).execute(&pool).await;
            }
        };
        let (a, b, ()) = tokio::join!(write(&world, a), write(&world, b), falling);
        writers.extend([a, b]);
        for (_, _, replica, kept) in &writers {
            assert!(replica.text(EPISODE).starts_with(kept.as_str()));
        }
        if round % 6 == 5 {
            // サーバーも入れ替える。
            let (address, end) = sync(&world.auth, &world.database).await;
            let _ = std::mem::replace(&mut world.end, end).send(());
            world.address = address;
            until_open(&world.address).await;
        }
    }
    for (identity, work, replica, kept) in &writers {
        assert!(kept.len() > 100_000, "ほとんど書けていない");
        // 何も持たない端末が開くと、残ったと伝えた文が、すべてある。
        let (mut wire, _) = world.known(identity).await;
        let (mut docs, mut new) = (Docs::default(), Replica::new(9));
        let open = docs.open(*work, &identity.master, &new);
        wire.send(&open).await;
        while !docs.can_push(*work) {
            let message = wire.next().await.unwrap();
            docs.receive(*work, message, &identity.master, &mut new);
            assert_eq!(docs.trouble(*work), None);
        }
        let text = new.text(EPISODE);
        assert!(text.starts_with(kept.as_str()) && replica.text(EPISODE).starts_with(&text));
    }
    // 番号に抜けは無く、使用量は、表にあるものと合う。
    let sql = "select
        (select sum(size + total - folded)::bigint from fuminel.ledger),
        ((select coalesce(sum(octet_length(bytes) + 256), 0) from fuminel.batches)
          + (select coalesce(sum(coalesce(octet_length(bytes), 0) + 256), 0) from fuminel.parts)
          + (select sum(octet_length(manifest) + 256) from fuminel.docs)
          + (select count(*) * 256 from fuminel.senders))::bigint,
        (select count(*) from fuminel.ledger l where l.head - l.base <>
          (select count(*) from fuminel.batches b where b.account = l.account and b.doc = l.doc)),
        (select max(base) from fuminel.docs)";
    let (used, real, gaps, base): (i64, i64, i64, i64) =
        sqlx::query_as(sql).fetch_one(&pool).await.unwrap();
    assert_eq!((used, gaps), (real, 0));
    assert!(base > 0, "部分を1度も替えていない");
}

/// 番号は、データベースに入る大きさまで。超えたものを、初めから全部という意味に取り違えない。
async fn a_number_past_the_end_is_refused(world: World) {
    let (mine, _) = world.found().await;
    for (seq, refused) in [(i64::MAX as u64, false), (1 << 63, true), (u64::MAX, true)] {
        let (mut wire, _) = world.known(&mine).await;
        wire.send(&ToServer::Open { doc: WORK, seq }).await;
        let first = wire.next().await;
        match refused {
            true => assert_eq!(first, Some(ToClient::Refused(Refusal::Broken))),
            false => assert!(matches!(first, Some(ToClient::Opened { .. })), "{first:?}"),
        }
    }
}

/// 端末の証明ができなかったときに読んだ量も数える。持ち主の分にはしない。
async fn what_a_false_device_reads_is_counted(world: World) {
    let (mine, _) = world.found().await;
    // 一覧を約16MB にする。
    let large = "insert into fuminel.docs (account, id, erased, base_mark)
        select id, 1000, true, decode(repeat('00', 8000000), 'hex') from fuminel.accounts";
    world.pool().await.execute(large).await.unwrap();
    let token = world.token(&mine.account);
    let false_one = identity(mine.account, mine.device, Master::new());
    let mut read = 0;
    loop {
        let (mut wire, nonce) = world.dial().await;
        wire.send(&false_one.hello(&nonce, token.clone())).await;
        match wire.next().await {
            Some(ToClient::Refused(Refusal::Unknown)) => read += 1,
            other => break assert_eq!(other, Some(ToClient::Refused(Refusal::TooMany))),
        }
    }
    // つなぐ回数の上限（60回）より先に、読んだ量で断る。
    assert!((20..50).contains(&read), "{read}");
    let (_, first) = world.known(&mine).await;
    assert!(matches!(first, ToClient::Welcome { .. }), "{first:?}");
}

/// データベースとの線が、切れたと知らされずに途切れても、前の接続に引きずられずに始め直せる。
async fn a_silent_database_line_does_not_stop_everyone(world: World) {
    // データベースとの間に、黙らせることのできる中継を置く。
    let (rest, name) = world.database.rsplit_once('/').unwrap();
    let (login, host) = rest.rsplit_once('@').unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay = listener.local_addr().unwrap();
    let (silent, listening) = tokio::sync::watch::channel(false);
    let host = host.to_owned();
    tokio::spawn(async move {
        loop {
            let (mut near, _) = listener.accept().await.unwrap();
            let mut far = tokio::net::TcpStream::connect(&host).await.unwrap();
            let mut silent = listening.clone();
            silent.mark_unchanged();
            tokio::spawn(async move {
                tokio::select! {
                    _ = tokio::io::copy_bidirectional(&mut near, &mut far) => {}
                    // どちらも閉じないで、何も通さなくする。
                    _ = silent.changed() => std::future::pending::<()>().await,
                }
            });
        }
    });
    let _ = world.end.send(());
    let database = format!("{login}@{relay}/{name}");
    let (address, _end) = sync(&world.auth, &database).await;
    until_open(&address).await;
    let world = World {
        address,
        end: oneshot::channel().0,
        ..world
    };
    let (mine, _) = world.found().await;
    let again = Identity::from_bytes(&mine.to_bytes()).unwrap();
    let mut writer = Writer::open(&world, mine).await;
    writer.settle().await;

    // いまある接続だけが黙る。新しい接続は通る。
    silent.send_replace(true);
    let start = tokio::time::Instant::now();
    while is_open(&world.address).await {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "途切れたことに気づかない"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    while !is_open(&world.address).await {
        assert!(start.elapsed() < Duration::from_secs(40), "始め直せない");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // 前の接続を待たずに、すぐ読める。
    let start = tokio::time::Instant::now();
    Writer::open(&world, again).await.settle().await;
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "{:?}",
        start.elapsed()
    );
}

/// 画像について頼み、その返事を待つ。
async fn ask(wire: &mut Wire, message: ToServer) -> ImageAnswer {
    wire.send(&message).await;
    loop {
        if let ToClient::Image { answer, .. } = wire.next().await.expect("切れた") {
            return answer;
        }
    }
}

/// 文書を作る。
async fn make(wire: &mut Wire, doc: Doc) {
    let bytes = random::<600>().to_vec();
    let count = 1;
    wire.send(&ToServer::Push { doc, count, bytes }).await;
    while !matches!(wire.next().await, Some(ToClient::Kept { .. })) {}
}

/// 置き場に上げる。
async fn put(url: String, size: usize) {
    let putting = move || ureq::put(url).send(&vec![7; size][..]).is_ok();
    assert!(tokio::task::spawn_blocking(putting).await.unwrap());
}

async fn upload(wire: &mut Wire, image: Image, size: u64) {
    let ImageAnswer::Put(url) = ask(wire, ToServer::Upload { image, size }).await else {
        panic!("上げるアドレスをもらえない");
    };
    put(url, size as usize).await;
    let ended = ask(wire, ToServer::Uploaded { image }).await;
    assert_eq!(ended, ImageAnswer::Kept);
}

/// いまの使用量。
async fn used(world: &World, identity: &Identity) -> u64 {
    match world.known(identity).await.1 {
        ToClient::Welcome { usage, .. } => usage.used,
        other => panic!("{other:?}"),
    }
}

/// 上げた画像は使用量に数え、ほかの端末から見える。頼んだ大きさと違うものは残さず、容量も超えない。
async fn an_image_is_kept_only_when_it_is_as_large_as_told(world: World) {
    let (mine, recovery) = world.found().await;
    let theirs = second(&world, &mine, &recovery, 2).await;
    let (mut wire, first) = world.known(&mine).await;
    assert!(matches!(first, ToClient::Welcome { images: true, .. }));
    let image = Image { doc: WORK, id: 1 };
    let ask_upload = |image, size| ToServer::Upload { image, size };
    // 文書がまだ無い。
    let early = ask(&mut wire, ask_upload(image, 1000)).await;
    assert_eq!(early, ImageAnswer::Later);
    make(&mut wire, WORK).await;
    let before = used(&world, &mine).await;
    upload(&mut wire, image, 1000).await;
    assert_eq!(used(&world, &mine).await, before + 1000 + 256);
    let again = ask(&mut wire, ask_upload(image, 1000)).await;
    assert_eq!(again, ImageAnswer::Kept);

    let (mut other, _) = world.known(&theirs).await;
    let ImageAnswer::Get(url) = ask(&mut other, ToServer::Download { image }).await else {
        panic!("下ろすアドレスをもらえない");
    };
    let getting = move || ureq::get(url).call().unwrap().body_mut().read_to_vec();
    let got = tokio::task::spawn_blocking(getting).await.unwrap().unwrap();
    assert_eq!(got, vec![7; 1000]);

    // 上げている途中のものは、数えるが、まだ見えない。
    let large = Image { doc: WORK, id: 2 };
    let ImageAnswer::Put(url) = ask(&mut wire, ask_upload(large, 1000)).await else {
        panic!("上げるアドレスをもらえない");
    };
    assert_eq!(used(&world, &mine).await, before + 2 * 1256);
    let ended = ask(&mut wire, ToServer::Uploaded { image: large }).await;
    assert_eq!(ended, ImageAnswer::Later);
    let missing = ask(&mut other, ToServer::Download { image: large }).await;
    assert_eq!(missing, ImageAnswer::Missing);
    // 頼んだ大きさより大きい。
    put(url, 5000).await;
    let ended = ask(&mut wire, ToServer::Uploaded { image: large }).await;
    assert_eq!(ended, ImageAnswer::Later);
    let missing = ask(&mut other, ToServer::Download { image: large }).await;
    assert_eq!(missing, ImageAnswer::Missing);
    assert_eq!(used(&world, &mine).await, before + 1256);

    let sql = "update fuminel.accounts set space = $1";
    let space = sqlx::query(sql).bind((before + 2000) as i64);
    space.execute(&world.pool().await).await.unwrap();
    let (mut wire, _) = world.known(&mine).await;
    let third = Image { doc: WORK, id: 3 };
    let full = ask(&mut wire, ask_upload(third, 1000)).await;
    assert_eq!(full, ImageAnswer::Full);
    upload(&mut wire, third, 400).await;

    wire.send(&ask_upload(third, IMAGE + 1)).await;
    let refused = Some(ToClient::Refused(Refusal::Broken));
    while let Some(message) = wire.next().await {
        assert!(matches!(message, ToClient::Usage(_)) || Some(message) == refused);
    }
}

/// 作品を消すと、本棚でも使っている画像だけが残る。アカウントを消すと、すべて消える。
async fn an_image_goes_with_the_last_document_that_uses_it(world: World) {
    let (mine, _) = world.found().await;
    let pool = world.pool().await;
    let (mut wire, _) = world.known(&mine).await;
    for doc in [LIBRARY, WORK] {
        make(&mut wire, doc).await;
    }
    let [shared, own] = [1, 2].map(|id| Image { doc: WORK, id });
    // 使っていることは、画像より先に届くこともある。
    let doc = LIBRARY;
    wire.send(&ToServer::Use { doc, image: shared }).await;
    upload(&mut wire, shared, 1000).await;
    upload(&mut wire, own, 1000).await;
    wire.send(&ToServer::Erase { doc: WORK }).await;
    let gone = ask(&mut wire, ToServer::Download { image: own }).await;
    assert_eq!(gone, ImageAnswer::Missing);
    let left = ask(&mut wire, ToServer::Download { image: shared }).await;
    assert!(matches!(left, ImageAnswer::Get(_)));
    // 本棚と、画像を使っている記録と、消した作品の行と、残った画像。
    let expected = (600 + 2 * 256) + 256 + 256 + 1256;
    assert_eq!(used(&world, &mine).await, expected);

    let names = || -> Vec<String> { world.stored.lock().unwrap().keys().cloned().collect() };
    let left = async |count: usize| {
        let old = "update fuminel.images set at = now() - interval '4 hours'";
        sqlx::query(old).execute(&pool).await.unwrap();
        // サーバーは、始めたときに片付ける。
        let _again = sync(&world.auth, &world.database).await;
        for _ in 0..500 {
            if names().len() == count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("置き場から消えない：{:?}", names());
    };
    // 上げるアドレスがまだ使えるうちは、消さない。
    let _again = sync(&world.auth, &world.database).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(names().len(), 2);
    left(1).await;
    assert!(names()[0].ends_with(&shared.to_string()));

    wire.send(&world.proof(&mine.account, "otp", 0)).await;
    wire.send(&ToServer::DeleteAccount).await;
    while wire.next().await.is_some() {}
    left(0).await;
}
