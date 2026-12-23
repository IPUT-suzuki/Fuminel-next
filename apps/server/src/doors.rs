//! ログインを確かめている途中の接続を、全体と、つないできた所ごとに数える。

use std::{
    collections::HashMap,
    net::{IpAddr, Ipv6Addr},
    sync::{Arc, Mutex, PoisonError},
};

use axum::http::{HeaderMap, HeaderName};

/// 全体の数。つながったものとは別に数え、ログインの無い接続だけで全体を埋められないようにする。
const DOORS: usize = 1_000;
/// 1つの所からの数。確かめるのはすぐ終わるので、同じ家や学校の何台もが一度に開いても足りる。
const EACH: usize = 100;

#[derive(Clone, Default)]
pub struct Doors(Arc<Mutex<HashMap<IpAddr, usize>>>);

/// 使っている枠。手放すと返す。
pub struct Door {
    doors: Doors,
    from: IpAddr,
}

impl Doors {
    /// 枠を取る。もう無ければ `None`。
    pub fn take(&self, from: IpAddr) -> Option<Door> {
        let from = network(from);
        let mut used = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if used.values().sum::<usize>() >= DOORS || used.get(&from).is_some_and(|n| *n >= EACH) {
            return None;
        }
        *used.entry(from).or_default() += 1;
        Some(Door {
            doors: self.clone(),
            from,
        })
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        let mut used = self.doors.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = used.get_mut(&self.from) {
            *count -= 1;
            if *count == 0 {
                used.remove(&self.from);
            }
        }
    }
}

/// IPv6 は1つの家に /64 が配られるので、そこまでを1つの所とする。
fn network(from: IpAddr) -> IpAddr {
    match from.to_canonical() {
        IpAddr::V6(from) => Ipv6Addr::from_bits(from.to_bits() & (!0 << 64)).into(),
        from => from,
    }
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
        let doors = Doors::default();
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
        held.clear();
        assert!(doors.0.lock().unwrap().is_empty());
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
