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
/// 隣よりこれだけ長ければ、同じ向きに続けて足しているとみなす。
const LONGER: usize = 2;

impl Order {
    /// `before` と `after` の間に、`count` 個を並べる。`None` は端。
    pub fn spread(before: Option<&Self>, after: Option<&Self>, count: usize) -> Vec<Self> {
        let mut orders = Vec::with_capacity(count);
        match after {
            None => {
                let mut last = before.cloned();
                for _ in 0..count {
                    let next = Self::between(last.as_ref(), None);
                    orders.push(next.clone());
                    last = Some(next);
                }
            }
            Some(_) if count == 1 => orders.push(Self::between(before, after)),
            Some(after) => Self::halve(before, after, count, &mut orders),
        }
        orders
    }

    /// 真ん中から決めて、長さが伸びすぎないようにする。
    fn halve(before: Option<&Self>, after: &Self, count: usize, orders: &mut Vec<Self>) {
        if count == 0 {
            return;
        }
        let left = count / 2;
        let middle = Self::place(before, Some(after), Near::Middle);
        Self::halve(before, &middle, left, orders);
        orders.push(middle.clone());
        Self::halve(Some(&middle), after, count - left - 1, orders);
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
        let mut old = Order::spread(None, None, 100);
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
            for (mut orders, mut at) in [(Order::spread(None, None, 100), 50), (old.clone(), 250)] {
                let mut size = 0;
                let start = orders[at - 1].0.len();
                for _ in 0..5000 {
                    let new = Order::spread(orders.get(at - 1), orders.get(at), 1).remove(0);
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
        let ends = Order::spread(None, None, 2);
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
        let mut orders = Order::spread(None, None, 3);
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
            let orders = Order::spread(None, after.as_ref(), 20_000);
            assert!(orders.is_sorted_by(|a, b| a < b));
            assert!(after.is_none_or(|after| orders.iter().all(|order| *order < after)));
            assert!(orders.iter().all(|order| order.0.len() < 90));
        }
    }
}
