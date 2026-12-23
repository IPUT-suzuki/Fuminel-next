//! ログインの印（Supabase Auth の JWT）を確かめる。

use std::{
    sync::{Arc, RwLock},
    time::{Duration, Instant},
};

use fuminel_crypto::Account;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header, jwk::JwkSet};
use serde::Deserialize;
use tokio::sync::Mutex;
use uuid::Uuid;

/// 知らない鍵の印が来ても、これより短い間には取り直さない。
const REFETCH: Duration = Duration::from_secs(60);

/// 公開の鍵は手元に持っておき、確かめるたびに Supabase に聞かない。
pub struct Login {
    /// Supabase Auth のアドレス。`https://….supabase.co/auth/v1` の形。
    auth: String,
    /// 公開してよい鍵（`sb_publishable_…`）。Supabase の入口を通るのに要る。
    key: String,
    keys: RwLock<Arc<JwkSet>>,
    fetched: Mutex<Option<Instant>>,
}

#[derive(Deserialize)]
struct Claims {
    sub: Uuid,
    #[serde(default)]
    is_anonymous: bool,
}

impl Login {
    pub fn new(auth: String, key: String) -> Self {
        Self {
            auth,
            key,
            keys: RwLock::new(Arc::new(JwkSet { keys: Vec::new() })),
            fetched: Mutex::new(None),
        }
    }

    /// 印が本物で、期限の内なら、アカウントの番号を返す。
    pub async fn check(&self, token: &str) -> Option<Account> {
        let kid = decode_header(token).ok()?.kid?;
        if self.find(&kid).is_none() {
            self.fetch().await;
        }
        let key = self.find(&kid)?;
        // 使う方式は決めておく。印に書いてある方式には従わない。
        let mut rules = Validation::new(Algorithm::ES256);
        rules.set_audience(&["authenticated"]);
        rules.set_issuer(&[&self.auth]);
        rules.set_required_spec_claims(&["exp", "aud", "iss", "sub"]);
        let claims = decode::<Claims>(token, &key, &rules).ok()?.claims;
        (!claims.is_anonymous).then(|| claims.sub.into_bytes())
    }

    fn find(&self, kid: &str) -> Option<DecodingKey> {
        let keys = self.keys.read().ok()?.clone();
        DecodingKey::from_jwk(keys.find(kid)?).ok()
    }

    async fn fetch(&self) {
        let mut fetched = self.fetched.lock().await;
        if fetched.is_some_and(|at| at.elapsed() < REFETCH) {
            return;
        }
        let url = format!("{}/.well-known/jwks.json", self.auth);
        let keys = tokio::task::spawn_blocking(move || -> Result<JwkSet, ureq::Error> {
            let request = ureq::get(url).config().timeout_global(Some(TIMEOUT));
            request.build().call()?.body_mut().read_json()
        });
        match keys.await {
            Ok(Ok(keys)) => {
                *fetched = Some(Instant::now());
                if let Ok(mut kept) = self.keys.write() {
                    *kept = Arc::new(keys);
                }
            }
            Ok(Err(error)) => eprintln!("ログインの鍵を取れませんでした：{error}"),
            Err(error) => eprintln!("ログインの鍵を取れませんでした：{error}"),
        }
    }

    /// 承認を断られた端末のログインを、無効にする。
    pub async fn sign_out(&self, token: String) {
        let url = format!("{}/logout?scope=local", self.auth);
        let key = self.key.clone();
        let signing_out = tokio::task::spawn_blocking(move || {
            let request = ureq::post(url)
                .header("apikey", key)
                .header("Authorization", format!("Bearer {token}"));
            request
                .config()
                .timeout_global(Some(TIMEOUT))
                .build()
                .send_empty()
        });
        if let Ok(Err(error)) = signing_out.await {
            eprintln!("ログインを無効にできませんでした：{error}");
        }
    }
}

const TIMEOUT: Duration = Duration::from_secs(10);
