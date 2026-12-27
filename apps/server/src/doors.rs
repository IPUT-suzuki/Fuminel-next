//! 同時に使っている枠を、全体と、つないできた所ごとに数える。ログインを確かめている途中の接続と、HTTP の頼みに使う。

use std::{
    collections::HashMap,
    net::{IpAddr, Ipv6Addr},
    sync::{Arc, Mutex, PoisonError},
};

use axum::http::{HeaderMap, HeaderName};

/// 数える範囲。番地の頭と、その長さ。
type Place = (IpAddr, u32);

#[derive(Clone)]
pub struct Doors {
    used: Arc<Mutex<Used>>,
    most: usize,
    /// 1つの所からの数。IPv6 では、1人に広い範囲が配られることがあるので、/48 からの数もこの2倍までにする。
    each: usize,
}

#[derive(Default)]
struct Used {
    whole: usize,
    places: HashMap<Place, usize>,
}

/// 使っている枠。手放すと返す。
pub struct Door {
    doors: Doors,
    from: IpAddr,
}

impl Doors {
    /// 全体の数を `most`、1つの所からの数を `each` までにする。
    pub fn new(most: usize, each: usize) -> Self {
        Self {
            used: Arc::default(),
            most,
            each,
        }
    }

    /// 枠を取る。もう無ければ `None`。
    pub fn take(&self, from: IpAddr) -> Option<Door> {
        let mut used = self.used.lock().unwrap_or_else(PoisonError::into_inner);
        let is_full = |(place, most)| used.places.get(&place).is_some_and(|count| *count >= most);
        if used.whole >= self.most || places(from, self.each).any(is_full) {
            return None;
        }
        used.whole += 1;
        for (place, _) in places(from, self.each) {
            *used.places.entry(place).or_default() += 1;
        }
        Some(Door {
            doors: self.clone(),
            from,
        })
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        let mut used = self
            .doors
            .used
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        used.whole -= 1;
        for (place, _) in places(self.from, self.doors.each) {
            if let Some(count) = used.places.get_mut(&place) {
                *count -= 1;
                if *count == 0 {
                    used.places.remove(&place);
                }
            }
        }
    }
}

/// `from` を数える範囲と、それぞれの上限。IPv6 は1つの家に /64 が配られるので、そこまでを1つの所とする。
fn places(from: IpAddr, each: usize) -> impl Iterator<Item = (Place, usize)> {
    let places = match from.to_canonical() {
        IpAddr::V6(from) => {
            let head = |length| {
                let bits = from.to_bits() & (!0u128 << (128 - length));
                (Ipv6Addr::from_bits(bits).into(), length)
            };
            [Some((head(64), each)), Some((head(48), 2 * each))]
        }
        from => [Some(((from, 32), each)), None],
    };
    places.into_iter().flatten()
}

/// つないできた所。`header` は、前にある中継が付けるもの。いくつも並んでいれば、中継が足した最後のものを使う。
pub fn origin(peer: IpAddr, header: Option<&HeaderName>, headers: &HeaderMap) -> IpAddr {
    let last = header.and_then(|name| headers.get_all(name).iter().next_back());
    let last = last.and_then(|value| value.to_str().ok()?.rsplit(',').next()?.trim().parse().ok());
    last.unwrap_or(peer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_place_cannot_take_every_door() {
        const EACH: usize = 100;
        let doors = Doors::new(1_000, EACH);
        let ip = |text: &str| text.parse::<IpAddr>().unwrap();
        let mut held: Vec<_> = (0..EACH)
            .map(|n| doors.take(ip(&format!("2001:db8::{n:x}"))).unwrap())
            .collect();
        assert!(doors.take(ip("2001:db8::ffff:1")).is_none());
        assert!(doors.take(ip("2001:db8:0:1::1")).is_some());
        // IPv4 は、IPv6 の形で来ても1つずつ数える。
        held.extend((0..EACH).map(|_| doors.take(ip("::ffff:192.0.2.1")).unwrap()));
        assert!(doors.take(ip("192.0.2.1")).is_none());
        assert!(doors.take(ip("::ffff:192.0.2.2")).is_some());
        // 広い範囲を持つ人が /64 を替えても、枠を取り続けられない。
        held.extend((2..).map_while(|n| doors.take(ip(&format!("2001:db8:0:{n:x}::1")))));
        assert_eq!(held.len(), 3 * EACH);
        assert!(doors.take(ip("2001:db8:1::1")).is_some());
        held.clear();
        let used = doors.used.lock().unwrap();
        assert!(used.whole == 0 && used.places.is_empty());
    }

    #[test]
    fn a_header_is_used_only_when_named() {
        let name = HeaderName::from_static("x-forwarded-for");
        let mut headers = HeaderMap::new();
        let peer: IpAddr = "10.0.0.1".parse().unwrap();
        assert_eq!(origin(peer, Some(&name), &headers), peer);
        headers.insert(&name, "192.0.2.9, 192.0.2.1".parse().unwrap());
        assert_eq!(origin(peer, None, &headers), peer);
        assert_eq!(origin(peer, Some(&name), &headers).to_string(), "192.0.2.1");
    }
}
