//! 短い間に使いすぎる端末やアカウントを、待たせるか断る。

use std::{
    collections::HashMap,
    hash::Hash,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use fuminel_crypto::Account;

/// 1回のログインで、続けてつなげる数と、1秒に戻る数。いくつものタブを開いても、電波が何度も切れても足りる。
const KNOCKS: (f64, f64) = (60., 0.2);
/// 1つのアカウントが1日に読み出してよい量は、容量のこの倍。1日に何台もの端末を足しても足りる。
const READS: f64 = 5.;
/// 容量が小さくても、読み出してよい量はこの容量の分より減らさない。
const SPACE: u64 = 100_000_000;
const DAY: f64 = 60. * 60. * 24.;

/// 使った分だけ減り、時間がたつと戻る。
struct Bucket {
    left: f64,
    size: f64,
    /// 1秒に戻る量。
    refill: f64,
    at: Instant,
}

impl Bucket {
    fn new(size: f64, refill: f64) -> Self {
        Self {
            left: size,
            size,
            refill,
            at: Instant::now(),
        }
    }

    /// たった時間の分を戻し、残りを返す。
    fn fill(&mut self) -> f64 {
        let now = Instant::now();
        let back = (now - self.at).as_secs_f64() * self.refill;
        self.at = now;
        self.left = (self.left + back).min(self.size);
        self.left
    }

    /// `amount` を使う。足りなければ、待つ長さを返す。
    fn take(&mut self, amount: f64) -> Duration {
        self.left = self.fill() - amount;
        Duration::from_secs_f64((-self.left / self.refill).max(0.))
    }

    /// 足りるときだけ、`amount` を使う。
    fn try_take(&mut self, amount: f64) -> bool {
        let enough = self.fill() >= amount;
        if enough {
            self.left -= amount;
        }
        enough
    }
}

/// つなぎ直しても戻らない、ログインごとのつなぐ回数と、アカウントごとの読み出した量。
#[derive(Default)]
pub struct Quotas {
    knocks: Mutex<HashMap<String, Bucket>>,
    reads: Mutex<HashMap<Reader, Bucket>>,
}

/// 読み出した量を、だれの分として数えるか。
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Reader {
    Account(Account),
    /// 端末の証明ができなかったログイン。アカウントの分にすると、ログインだけを持つ人が、持ち主を締め出せる。
    Login(String),
}

/// `key` の残りを使う。もう戻りきったものは片付ける。
fn with<K: Eq + Hash, R>(
    all: &Mutex<HashMap<K, Bucket>>,
    key: K,
    new: impl FnOnce() -> Bucket,
    act: impl FnOnce(&mut Bucket) -> R,
) -> R {
    let mut all = all.lock().unwrap_or_else(PoisonError::into_inner);
    all.retain(|_, bucket| bucket.fill() < bucket.size);
    act(all.entry(key).or_insert_with(new))
}

impl Quotas {
    /// つなぐ。つなぎすぎていれば `false`。アカウントではなくログインごとに数え、ほかのログインを持つ人が、
    /// 持ち主を締め出せないようにする。
    pub fn knock(&self, login: &str) -> bool {
        let (size, refill) = KNOCKS;
        let new = || Bucket::new(size, refill);
        with(&self.knocks, login.to_owned(), new, |bucket| {
            bucket.try_take(1.)
        })
    }

    fn reads<R>(&self, reader: &Reader, space: u64, act: impl FnOnce(&mut Bucket) -> R) -> R {
        let size = space.max(SPACE) as f64 * READS;
        let new = || Bucket::new(size, size / DAY);
        with(&self.reads, reader.clone(), new, act)
    }

    /// データベースから `size` バイトまでを読む前に呼ぶ。読み出しすぎていれば `false`。`space` は、アカウントの容量。
    pub fn may_read(&self, reader: &Reader, space: u64, size: u64) -> bool {
        self.reads(reader, space, |bucket| bucket.fill() >= size as f64)
    }

    /// `size` バイト読んだ。
    pub fn has_read(&self, reader: &Reader, space: u64, size: usize) {
        self.reads(reader, space, |bucket| bucket.take(size as f64));
    }
}

/// 1本の接続が送ってよい、数と大きさ。
pub struct Meter {
    count: Bucket,
    bytes: Bucket,
}

impl Meter {
    /// 承認済みの端末。すべての作品を続けて開いても、待たせない。
    pub fn known() -> Self {
        Self {
            count: Bucket::new(1000., 40.),
            bytes: Bucket::new((64 << 20) as f64, (4 << 20) as f64),
        }
    }

    /// まだ承認されていない端末。
    pub fn stranger() -> Self {
        Self {
            count: Bucket::new(10., 0.5),
            bytes: Bucket::new((64 << 10) as f64, 1024.),
        }
    }

    /// 送りすぎていれば、戻るまで待つ。
    pub async fn take(&mut self, bytes: usize) {
        let wait = self.count.take(1.).max(self.bytes.take(bytes as f64));
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn too_much_at_once_has_to_wait() {
        let mut bucket = Bucket::new(2., 1.);
        assert!(bucket.take(1.).is_zero());
        assert!(bucket.take(1.).is_zero());
        assert!(bucket.take(1.) > Duration::from_millis(900));
    }

    #[test]
    fn what_is_used_comes_back_only_with_time() {
        let quotas = Quotas::default();
        assert!((0..60).all(|_| quotas.knock("a")));
        assert!(!quotas.knock("a") && quotas.knock("b"));

        let (one, two) = (Reader::Account([1; 16]), Reader::Login("a".into()));
        let read = |reader, space: u64| {
            let may = quotas.may_read(reader, space, space);
            quotas.has_read(reader, space, space as usize);
            may
        };
        assert!((0..5).all(|_| read(&one, SPACE)));
        assert!(!quotas.may_read(&one, SPACE, SPACE / 10));
        assert!(quotas.may_read(&two, SPACE, SPACE));
        // 容量の大きいアカウントは、その分だけ多く読める。
        let three = Reader::Account([3; 16]);
        assert!((0..5).all(|_| read(&three, SPACE * 50)));
        // 使いすぎたら、戻るまで何も読めない。
        quotas.has_read(&two, SPACE, 600_000_000);
        assert!(!quotas.may_read(&two, SPACE, 0));
    }
}
