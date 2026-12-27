//! 画像の置き場（Supabase の Storage）とのやり取り。ほかの置き場に替えるときは、ここだけを直す。
//!
//! 画像の中身は、端末が置き場と直接やり取りする。ここでは、そのための期限つきのアドレスを作り、上がったものの
//! 大きさを確かめ、もう使わないものを消す。端末から置き場につなぐので、別の所にあるものに替えるときは、
//! 画面の決まり（`lib.rs` の `policy`）の `connect-src` にも足す。

use std::{sync::Arc, time::Duration};

use serde_json::{Value, json};
use tokio::sync::Semaphore;
use ureq::Error;

/// 下ろすアドレスの期限（秒）。端末は、もらってすぐに使う。
const LASTS: u64 = 300;
/// 置き場の返事を待つ長さ。
const TIMEOUT: Duration = Duration::from_secs(10);
/// 置き場に同時に頼む数。
const ASKING: usize = 32;

/// 置き場から返ってきたもの。失敗したら、わけを記録に出して `None`。
type Answer<T> = Option<T>;

#[derive(Clone)]
pub struct Storage(Arc<Inside>);

struct Inside {
    /// `https://….supabase.co/storage/v1` の形。
    url: String,
    /// 秘密の鍵。端末には渡さない。
    key: String,
    bucket: String,
    asking: Semaphore,
}

impl Storage {
    pub fn new(url: &str, key: String, bucket: String) -> Self {
        Self(Arc::new(Inside {
            url: format!("{url}/storage/v1"),
            key,
            bucket,
            asking: Semaphore::new(ASKING),
        }))
    }

    async fn ask<T: Send + 'static>(
        &self,
        what: &str,
        act: impl FnOnce(&Inside) -> Result<T, Error> + Send + 'static,
    ) -> Answer<T> {
        let _asking = self.0.asking.acquire().await.ok()?;
        let inside = self.0.clone();
        let asked = tokio::task::spawn_blocking(move || act(&inside)).await;
        match asked {
            Ok(Ok(answer)) => return Some(answer),
            Ok(Err(error)) => eprintln!("画像の置き場で{what}できませんでした：{error}"),
            Err(error) => eprintln!("画像の置き場で{what}できませんでした：{error}"),
        }
        None
    }

    /// `path` に上げるアドレス。2時間使える。もうあるものは、上書きできない。
    pub async fn put(&self, path: String) -> Answer<String> {
        self.ask("上げるアドレスを作ることが", move |inside| {
            let sign = inside.post(&format!("object/upload/sign/{}/{path}", inside.bucket));
            inside.address(sign.send_empty()?, "url")
        })
        .await
    }

    /// `path` を下ろすアドレス。
    pub async fn get(&self, path: String) -> Answer<String> {
        self.ask("下ろすアドレスを作ることが", move |inside| {
            let sign = inside.post(&format!("object/sign/{}/{path}", inside.bucket));
            inside.address(sign.send_json(json!({ "expiresIn": LASTS }))?, "signedURL")
        })
        .await
    }

    /// `path` にあるものの大きさ。まだ無ければ `Some(None)`。
    pub async fn size(&self, path: String) -> Answer<Option<u64>> {
        self.ask("大きさを確かめることが", move |inside| {
            let url = format!("{}/object/info/{}/{path}", inside.url, inside.bucket);
            let request = ureq::get(url).header("apikey", &inside.key).config();
            match request.timeout_global(Some(TIMEOUT)).build().call() {
                Ok(mut answer) => {
                    let info: Value = answer.body_mut().read_json()?;
                    let size = info["size"].as_u64();
                    size.map(Some)
                        .ok_or_else(|| Error::Other("大きさが無い".into()))
                }
                // 無いことを、400 で返すこともある。
                Err(Error::StatusCode(400 | 404)) => Ok(None),
                Err(error) => Err(error),
            }
        })
        .await
    }

    /// `paths` にあるものを消す。無いものは、そのままでよい。
    pub async fn delete(&self, paths: Vec<String>) -> Answer<()> {
        self.ask("消すことが", move |inside| {
            let url = format!("{}/object/{}", inside.url, inside.bucket);
            let request = ureq::delete(url).header("apikey", &inside.key).config();
            let request = request.timeout_global(Some(TIMEOUT)).build();
            request
                .force_send_body()
                .send_json(json!({ "prefixes": paths }))?;
            Ok(())
        })
        .await
    }
}

impl Inside {
    fn post(&self, path: &str) -> ureq::RequestBuilder<ureq::typestate::WithBody> {
        let request = ureq::post(format!("{}/{path}", self.url)).header("apikey", &self.key);
        request.config().timeout_global(Some(TIMEOUT)).build()
    }

    /// 返事の `name` にある、`/object/…?token=…` の形のアドレス。
    fn address(
        &self,
        mut answer: ureq::http::Response<ureq::Body>,
        name: &str,
    ) -> Result<String, Error> {
        let answer: Value = answer.body_mut().read_json()?;
        let path = answer[name].as_str();
        let path = path.filter(|path| path.starts_with("/object/"));
        path.map(|path| format!("{}{path}", self.url))
            .ok_or_else(|| Error::Other("アドレスが無い".into()))
    }
}
