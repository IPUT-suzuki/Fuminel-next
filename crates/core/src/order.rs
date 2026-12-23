//! 並び順。間にいくつでも挟める。

use serde::{Deserialize, Serialize};

use crate::random;

/// 並び順。小さいものほど前に来る。番号を振り直さずに、いつでも2つの間に挟める。
///
/// 終わりのバイトは 0 にしない。`[5]` と `[5, 0]` の間には、何も挟めないため。
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Order(Vec<u8>);

/// 終わりに足すときの、前との間。
const STEP: u32 = 1 << 8;
/// 続けて並べるときの、前との間。乱数の幅に比べて小さいので、ほかの人が並べたものとはまず重ならない。
const NEXT: u32 = 1 << 4;
/// 隣よりこれだけ長ければ、同じ向きに続けて足しているとみなす。
const LONGER: usize = 2;

impl Order {
    /// `before` と `after` の間に、`count` 個を並べる。`None` は端。
    ///
    /// 2つ目からは前のもののすぐ後ろに並べ、つながっていない端末が同じ所に並べたものと入り混じらないようにする。
    /// `goes_on` なら、`before` は同じ人が続けて並べているもので、1つ目もそのすぐ後ろに並べる。
    pub fn spread(
        before: Option<&Self>,
        after: Option<&Self>,
        count: usize,
        goes_on: bool,
    ) -> Vec<Self> {
        let mut orders: Vec<Self> = Vec::with_capacity(count);
        for at in 0..count {
            let last = orders.last().or(before);
            let next = last.filter(|_| at > 0 || goes_on).and_then(Self::next);
            let next = next.filter(|next| after.is_none_or(|after| next < after));
            let next = next.unwrap_or_else(|| Self::between(last, after));
            orders.push(next);
        }
        orders
    }

    /// すぐ後ろ。終わりの乱数を少し進めるだけなので、長くならない。進める余りが無ければ `None`。
    fn next(&self) -> Option<Self> {
        let (head, noise) = self.0.split_last_chunk::<3>()?;
        let [a, b, c] = *noise;
        let noise = u32::from_be_bytes([0, a, b, c]) + NEXT;
        let [0, a, b, c] = noise.to_be_bytes() else {
            return None;
        };
        Some(Self([head, &[a, b, c | 1]].concat()))
    }

    /// `before` と `after` の間。つながっていない端末が同じ所に足しても重ならないように、終わりに乱数を付ける。
    pub fn between(before: Option<&Self>, after: Option<&Self>) -> Self {
        // 続けて挟むと長くなるので、長いほうが、いま足したもの。そのすぐ隣に置いて、反対の側を広く空けておく。
        let length = |order: Option<&Self>| order.map_or(0, |order| order.0.len());
        let near = match (length(before), length(after)) {
            (before, after) if before >= after + LONGER => Near::Before,
            (before, after) if after >= before + LONGER => Near::After,
            _ => Near::Middle,
        };
        Self::place(before, after, near)
    }

    fn place(before: Option<&Self>, after: Option<&Self>, near: Near) -> Self {
        let before = before.map_or(&[][..], |order| &order.0);
        // 同じ並び順の間には挟めない。後ろに置く。
        let mut after = after.map(|order| &order.0[..]).filter(|a| before < *a);
        let mut bytes = Vec::new();
        let head = before
            .iter()
            .chain(&[0; 4])
            .take(4)
            .fold(0_u32, |head, byte| head << 8 | u32::from(*byte));
        match head.checked_add(STEP) {
            Some(next) if after.is_none() => bytes.extend(next.to_be_bytes()),
            _ => {
                for at in 0.. {
                    let low = before.get(at).copied().map_or(0, u16::from);
                    let high = match after {
                        Some(after) => after.get(at).copied().map_or(0, u16::from),
                        None => 256,
                    };
                    let room = high.saturating_sub(low);
                    let step = match near {
                        _ if room < 2 => 0,
                        Near::Before => 1,
                        Near::Middle => room / 2,
                        Near::After => room - 1,
                    };
                    bytes.push((low + step) as u8);
                    if step > 0 {
                        break;
                    }
                    if high > low {
                        after = None;
                    }
                }
            }
        }
        let noise = random().to_be_bytes();
        bytes.extend([noise[0], noise[1], noise[2] | 1]);
        Self(bytes)
    }
}

/// 2つの間の、どこに置くか。
#[derive(Clone, Copy)]
enum Near {
    Before,
    Middle,
    After,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writing_on_stays_short() {
        // 真ん中に挟み続けて伸びたものが、もうあっても、並びは崩れない。
        let mut old = Order::spread(None, None, 100, false);
        for at in 50..250 {
            let new = Order::place(old.get(at - 1), old.get(at), Near::Middle);
            old.insert(at, new);
        }
        type Next = fn(usize, usize) -> usize;
        let patterns: [(Next, usize); 3] = [
            // 前から後ろへ、後ろから前へ、ばらばらに。
            (|at, _| at + 1, 200_000),
            (|at, _| at, 200_000),
            (|_, count| 1 + random() as usize % (count - 1), 60_000),
        ];
        for (next, most) in patterns {
            for (mut orders, mut at) in [
                (Order::spread(None, None, 100, false), 50),
                (old.clone(), 250),
            ] {
                let mut size = 0;
                let start = orders[at - 1].0.len();
                for _ in 0..5000 {
                    let new = Order::spread(orders.get(at - 1), orders.get(at), 1, false).remove(0);
                    size += new.0.len().saturating_sub(start);
                    orders.insert(at, new);
                    at = next(at, orders.len());
                }
                assert!(orders.is_sorted_by(|a, b| a < b));
                assert!(size < most, "{size}");
            }
        }
    }

    #[test]
    fn two_devices_at_the_same_place_do_not_collide() {
        let ends = Order::spread(None, None, 2, false);
        let write = || {
            let mut last = ends[0].clone();
            let next = |_| {
                last = Order::between(Some(&last), Some(&ends[1]));
                last.clone()
            };
            (0..1000).map(next).collect::<Vec<_>>()
        };
        let mut orders = [write(), write()].concat();
        orders.sort();
        assert!(orders.is_sorted_by(|a, b| a < b));
        assert!(ends[0] < orders[0] && orders[1999] < ends[1]);
    }

    #[test]
    fn something_always_fits_between() {
        let mut orders = Order::spread(None, None, 3, false);
        for round in 0..2000 {
            // 同じ所に続けて挟んでも、ばらばらに挟んでも、並びが崩れない。
            let at = if round % 2 == 0 {
                round % (orders.len() + 1)
            } else {
                1
            };
            let before = at.checked_sub(1).map(|at| orders[at].clone());
            let new = Order::between(before.as_ref(), orders.get(at));
            orders.insert(at, new);
        }
        assert!(orders.is_sorted_by(|a, b| a < b));
    }

    #[test]
    fn many_at_once_stay_short() {
        for after in [None, Some(Order::between(None, None))] {
            let orders = Order::spread(None, after.as_ref(), 20_000, false);
            assert!(orders.is_sorted_by(|a, b| a < b));
            assert!(after.is_none_or(|after| orders.iter().all(|order| *order < after)));
            assert!(orders.iter().all(|order| order.0.len() < 90));
        }
    }

    #[test]
    fn what_two_people_write_on_at_the_same_place_is_not_mixed() {
        let ends = Order::spread(None, None, 2, false);
        for after in [None, Some(&ends[1])] {
            let mut mixed = 0;
            for _ in 0..300 {
                // 1つずつ書いた人と、まとめて貼った人。
                let mut one = Order::spread(Some(&ends[0]), after, 1, false);
                for _ in 1..20 {
                    one.extend(Order::spread(one.last(), after, 1, true));
                }
                let many = Order::spread(Some(&ends[0]), after, 20, false);
                for orders in [&one, &many] {
                    assert!(orders.is_sorted_by(|a, b| a < b));
                    assert!(ends[0] < orders[0] && after.is_none_or(|after| orders[19] < *after));
                    assert!(
                        orders
                            .iter()
                            .all(|order| order.0.len() == orders[0].0.len())
                    );
                }
                mixed += usize::from(one[0] < many[19] && many[0] < one[19]);
            }
            assert!(mixed < 5, "{mixed}");
        }
    }

    #[test]
    fn writing_between_what_was_written_on_stays_short() {
        // 続けて書いた所にも、前からある所にも、書き続けては別の所に移る。
        let mut orders = Order::spread(None, None, 100, false);
        let start = orders[0].0.len();
        let mut size = 0;
        for _ in 0..500 {
            let mut at = random() as usize % (orders.len() + 1);
            for step in 0..10 {
                let before = at.checked_sub(1).map(|at| &orders[at]);
                let new = Order::spread(before, orders.get(at), 1, step > 0).remove(0);
                size += new.0.len().saturating_sub(start);
                orders.insert(at, new);
                at += 1;
            }
        }
        assert!(orders.is_sorted_by(|a, b| a < b));
        assert!(size < 60_000, "{size}");
    }
}
