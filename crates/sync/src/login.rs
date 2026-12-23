//! Supabase でのログイン。Google か、メールに届く6桁の番号だけを使う。
//!
//! ここでは頼みの形を作り、返事を読む。送るのは画面の側に任せる。

use std::fmt;

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use fuminel_crypto::{Account, random, sha256};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// サーバーの `config.json`。
#[derive(Clone, Debug, Deserialize)]
pub struct Config {
    /// Supabase Auth のアドレス。
    pub auth: String,
    /// 公開してよい鍵。
    pub key: String,
}

/// 送るもの。返事を [`read`] に渡す。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: String,
}

/// ログインの印。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub account: Account,
    pub email: String,
    /// 約1時間で切れる。
    pub access: String,
    /// 新しい `access` をもらうための印。1度使うと替わる。
    pub refresh: String,
    /// `access` が切れる時刻（1970年からの秒）。
    pub expires: u64,
}

impl Session {
    pub fn to_bytes(&self) -> Vec<u8> {
        fuminel_protocol::encode(self)
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        fuminel_protocol::decode(bytes)
    }
}

/// ログインできなかった理由。アカウントがあるかどうかは、伝えない。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginError {
    /// 番号が違うか、期限が切れている。
    Code,
    /// メールアドレスの形が違う。
    Email,
    /// 短い間に頼みすぎている。
    TooMany,
    /// ログインが切れているか、取り消されている。
    Ended,
    /// つながらないか、思わぬ返事が来た。
    Other,
}

impl fmt::Display for LoginError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Code => "番号が違うか、期限が切れています",
            Self::Email => "メールアドレスを確かめてください",
            Self::TooMany => "しばらく待ってから、もう一度お試しください",
            Self::Ended => "ログインが切れました。もう一度ログインしてください",
            Self::Other => "うまくいきませんでした。少し待って、もう一度お試しください",
        })
    }
}

impl std::error::Error for LoginError {}

impl Config {
    fn post(&self, path: &str, body: &Value) -> Request {
        Request {
            url: format!("{}/{path}", self.auth),
            headers: vec![
                ("apikey", self.key.clone()),
                ("Content-Type", "application/json".into()),
            ],
            body: body.to_string(),
        }
    }

    /// メールに6桁の番号を送ってもらう。
    pub fn send_code(&self, email: &str) -> Request {
        self.post("otp", &json!({ "email": email, "create_user": true }))
    }

    /// 届いた番号でログインする。
    pub fn enter_code(&self, email: &str, code: &str) -> Request {
        let body = json!({ "type": "email", "email": email, "token": code });
        self.post("verify", &body)
    }

    /// Google のログインの画面。`verifier` は、戻ってくるまで端末に残す。
    pub fn google(&self, verifier: &str, back_to: &str) -> String {
        let challenge = BASE64_URL_SAFE_NO_PAD.encode(sha256(verifier.as_bytes()));
        format!(
            "{}/authorize?provider=google&redirect_to={}&code_challenge={challenge}\
             &code_challenge_method=s256",
            self.auth,
            escape(back_to),
        )
    }

    /// Google から戻ってきたときの `code` でログインする。
    pub fn enter_google(&self, code: &str, verifier: &str) -> Request {
        let body = json!({ "auth_code": code, "code_verifier": verifier });
        self.post("token?grant_type=pkce", &body)
    }

    pub fn refresh(&self, session: &Session) -> Request {
        let body = json!({ "refresh_token": session.refresh });
        self.post("token?grant_type=refresh_token", &body)
    }

    /// この端末のログインだけを終える。
    pub fn sign_out(&self, session: &Session) -> Request {
        let mut request = self.post("logout?scope=local", &json!({}));
        let bearer = format!("Bearer {}", session.access);
        request.headers.push(("Authorization", bearer));
        request
    }
}

/// Google のログインの間だけ使う、推測できない文字。
pub fn new_verifier() -> String {
    BASE64_URL_SAFE_NO_PAD.encode(random::<32>())
}

/// ログインの返事を読む。`now` はいまの時刻（1970年からの秒）。
pub fn read(status: u16, body: &str, now: u64) -> Result<Session, LoginError> {
    #[derive(Deserialize)]
    struct Answer {
        access_token: String,
        refresh_token: String,
        expires_in: u64,
        user: User,
    }
    #[derive(Deserialize)]
    struct User {
        id: String,
        #[serde(default)]
        email: String,
    }
    check(status, body)?;
    let answer: Answer = serde_json::from_str(body).map_err(|_| LoginError::Other)?;
    Ok(Session {
        account: account(&answer.user.id).ok_or(LoginError::Other)?,
        email: answer.user.email,
        access: answer.access_token,
        refresh: answer.refresh_token,
        expires: now + answer.expires_in,
    })
}

/// 中身を使わない返事を確かめる。
pub fn check(status: u16, body: &str) -> Result<(), LoginError> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    let body: Value = serde_json::from_str(body).unwrap_or_default();
    Err(match body["error_code"].as_str().unwrap_or_default() {
        "otp_expired" | "otp_disabled" => LoginError::Code,
        "email_address_invalid" | "validation_failed" => LoginError::Email,
        "refresh_token_not_found"
        | "refresh_token_already_used"
        | "session_not_found"
        | "session_expired"
        | "user_not_found"
        | "bad_code_verifier"
        | "flow_state_expired"
        | "flow_state_not_found"
        | "user_banned" => LoginError::Ended,
        _ if status == 429 => LoginError::TooMany,
        _ => LoginError::Other,
    })
}

/// UUID の文字を、16バイトにする。
fn account(id: &str) -> Option<Account> {
    let hex: String = id.chars().filter(|c| *c != '-').collect();
    let number = (hex.len() == 32).then(|| u128::from_str_radix(&hex, 16).ok());
    number.flatten().map(u128::to_be_bytes)
}

fn escape(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        Config {
            auth: "https://x.supabase.co/auth/v1".into(),
            key: "sb_publishable_x".into(),
        }
    }

    #[test]
    fn the_google_page_gets_only_the_hash() {
        // RFC 7636 の付録 B の値。
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let url = config().google(verifier, "https://a.example/?b=c");
        assert!(url.contains("code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"));
        assert!(url.contains("redirect_to=https%3A%2F%2Fa.example%2F%3Fb%3Dc&"));
        assert!(!url.contains(verifier));
        assert_ne!(new_verifier(), new_verifier());
    }

    #[test]
    fn an_answer_becomes_a_session() {
        let body = r#"{"access_token":"a","refresh_token":"r","expires_in":3600,
            "user":{"id":"00000000-0000-0000-0000-0000000000ff","email":"a@example.com"}}"#;
        let session = read(200, body, 100).unwrap();
        assert_eq!((session.account[15], session.expires), (255, 3700));
        assert_eq!(Session::from_bytes(&session.to_bytes()), Some(session));
        let wrong = r#"{"code":403,"error_code":"otp_expired","msg":"…"}"#;
        assert_eq!(read(403, wrong, 0), Err(LoginError::Code));
        assert_eq!(read(429, "", 0), Err(LoginError::TooMany));
        assert_eq!(read(200, "{}", 0), Err(LoginError::Other));
    }
}
