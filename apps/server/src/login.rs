//! ログインの印（Supabase Auth の JWT）を確かめる。

use std::{
    sync::{Arc, PoisonError, RwLock},
    time::{Duration, Instant, SystemTime},
};

use fuminel_crypto::Account;
use fuminel_protocol::PROOF_SECONDS;
use jsonwebtoken::{
    Algorithm, DecodingKey, Validation, dangerous::insecure_decode_claims, decode, decode_header,
    jwk::JwkSet,
};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Mutex;
use uuid::Uuid;

/// 知らない鍵の印が来ても、これより短い間には取り直さない。
const REFETCH: Duration = Duration::from_secs(60);

/// 取れなかったときは、これだけ間を置く。
const AGAIN: Duration = Duration::from_secs(5);

/// 知っている鍵も、これだけたったら取り直す。
const RENEW: Duration = Duration::from_secs(10 * 60);

/// 公開の鍵は手元に持っておき、確かめるたびに Supabase に聞かない。
pub struct Login {
    /// Supabase Auth のアドレス。`https://….supabase.co/auth/v1` の形。
    auth: String,
    /// 公開してよい鍵（`sb_publishable_…`）。Supabase の入口を通るのに要る。
    key: String,
    keys: Arc<RwLock<Arc<JwkSet>>>,
    /// 次に取り直してよい時刻。
    next: Arc<Mutex<Option<Instant>>>,
}

#[derive(Deserialize)]
struct Claims {
    sub: Uuid,
    exp: u64,
    session_id: Option<String>,
    #[serde(default)]
    is_anonymous: bool,
    /// ログインに使った方法。
    #[serde(default)]
    amr: Value,
}

impl Claims {
    /// パスワードでログインしている。使わない方法なので、ほかの人が付けたものかもしれない。
    fn by_password(&self) -> bool {
        let mut methods = self.amr.as_array().into_iter().flatten();
        methods.any(|each| each == "password" || each["method"] == "password")
    }

    /// 最後にメールの番号でログインした時刻。印を取り直しても変わらない。
    fn proven(&self) -> u64 {
        let methods = self.amr.as_array().into_iter().flatten();
        let codes = methods.filter(|each| each["method"] == "otp");
        let times = codes.filter_map(|each| each["timestamp"].as_u64());
        times.max().unwrap_or_default()
    }
}

/// 確かめた印の中身。
pub struct Session {
    pub account: Account,
    /// ログイン1回ごとの番号。印を取り直しても変わらない。
    pub id: String,
    /// 印が切れる時刻（1970年からの秒）。
    pub expires: u64,
    /// 最後にメールの番号でログインした時刻（1970年からの秒）。無ければ 0。
    pub proven: u64,
}

impl Session {
    /// 印が切れるまでの長さ。
    pub fn left(&self) -> Duration {
        Duration::from_secs(self.expires.saturating_sub(now()))
    }

    /// あと `seconds` 秒は切れない。
    pub fn lasts(&self, seconds: u64) -> bool {
        self.expires >= now() + seconds
    }
}

/// 時刻 `at` に本人と確かめたことが、まだ効いている。
pub fn is_proven(at: u64) -> bool {
    at + PROOF_SECONDS > now()
}

fn now() -> u64 {
    let now = SystemTime::UNIX_EPOCH.elapsed();
    now.unwrap_or_default().as_secs()
}

/// Supabase の、公開してよい鍵か。
pub fn is_public(key: &str) -> bool {
    if let Some(name) = key.strip_prefix("sb_publishable_") {
        let plain = |c: char| c.is_ascii_alphanumeric() || "_-".contains(c);
        return !name.is_empty() && name.chars().all(plain);
    }
    insecure_decode_claims::<Value>(key).is_ok_and(|claims| claims["role"] == "anon")
}

impl Login {
    pub fn new(auth: String, key: String) -> Self {
        Self {
            auth,
            key,
            keys: Arc::new(RwLock::new(Arc::new(JwkSet { keys: Vec::new() }))),
            next: Arc::default(),
        }
    }

    /// 印が本物で、期限の内なら、中身を返す。断ったログインのものかは、部屋に入るときに確かめる。
    pub async fn check(&self, token: &str) -> Option<Session> {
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
        let allowed = !claims.is_anonymous && !claims.by_password();
        let session = Session {
            account: claims.sub.into_bytes(),
            proven: claims.proven(),
            id: claims.session_id.unwrap_or_else(|| token.to_owned()),
            expires: claims.exp,
        };
        allowed.then_some(session)
    }

    fn find(&self, kid: &str) -> Option<DecodingKey> {
        let keys = self.keys.read().ok()?.clone();
        DecodingKey::from_jwk(keys.find(kid)?).ok()
    }

    /// 取り消された鍵の印を受け付け続けないように、ときどき取り直す。
    pub async fn renew(&self) {
        loop {
            tokio::time::sleep(RENEW).await;
            self.fetch().await;
        }
    }

    async fn fetch(&self) {
        let mut next = self.next.clone().lock_owned().await;
        if next.is_some_and(|next| Instant::now() < next) {
            return;
        }
        let url = format!("{}/.well-known/jwks.json", self.auth);
        let kept = self.keys.clone();
        // 待つ端末が切れても最後まで続け、そのあいだは錠を放さない。同時に取りに行くのは、いつも1つだけになる。
        let fetching = tokio::task::spawn_blocking(move || {
            let request = ureq::get(url).config().timeout_global(Some(TIMEOUT));
            let answer = request.build().call();
            let keys = answer.and_then(|mut answer| answer.body_mut().read_json());
            let wait = if keys.is_ok() { REFETCH } else { AGAIN };
            *next = Some(Instant::now() + wait);
            match keys {
                Ok(keys) => {
                    *kept.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(keys);
                }
                Err(error) => eprintln!("ログインの鍵を取れませんでした：{error}"),
            }
        });
        if let Err(error) = fetching.await {
            eprintln!("ログインの鍵を取れませんでした：{error}");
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

#[cfg(test)]
mod tests {
    use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD as BASE64};

    use super::*;

    #[test]
    fn only_a_public_key_is_used() {
        let old = |role: &str| {
            let claims = format!(r#"{{"iss":"supabase","role":"{role}"}}"#);
            format!("{}.{}.x", BASE64.encode("{}"), BASE64.encode(claims))
        };
        assert!(is_public("sb_publishable_x-1_y") && is_public(&old("anon")));
        for key in ["sb_secret_x", " sb_secret_x", "sb_publishable_", "test", ""] {
            assert!(!is_public(key), "{key}");
        }
        assert!(!is_public("sb_publishable_x sb_secret_x") && !is_public(&old("service_role")));
    }
}
