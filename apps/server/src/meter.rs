//! 短い間に送りすぎる端末を待たせる。

use std::time::{Duration, Instant};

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

    /// `amount` を使う。足りなければ、待つ長さを返す。
    fn take(&mut self, amount: f64) -> Duration {
        let now = Instant::now();
        let back = (now - self.at).as_secs_f64() * self.refill;
        self.at = now;
        self.left = (self.left + back).min(self.size) - amount;
        Duration::from_secs_f64((-self.left / self.refill).max(0.))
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
}
