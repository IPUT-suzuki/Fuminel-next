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
        let middle = Self::between(before, Some(after));
        Self::halve(before, &middle, left, orders);
        orders.push(middle.clone());
        Self::halve(Some(&middle), after, count - left - 1, orders);
    }

    /// `before` と `after` の間。つながっていない端末が同じ所に足しても重ならないように、終わりに乱数を付ける。
    pub fn between(before: Option<&Self>, after: Option<&Self>) -> Self {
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
                    let middle = low + high.saturating_sub(low) / 2;
                    bytes.push(middle as u8);
                    if middle > low {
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

#[cfg(test)]
mod tests {
    use super::*;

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
