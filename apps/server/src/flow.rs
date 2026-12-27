//! 書いている途中の文を、ほかの端末にすぐ渡す。
//!
//! 残すものではないので、データベースにも触らず、部屋の錠も待たない。受け取るのが遅い端末には、途中のものを
//! 飛ばして、いちばん新しいものだけを渡す。

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    future::pending,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use axum::body::Bytes;
use fuminel_protocol::{Doc, ToClient, encode};
use tokio::sync::Notify;

use crate::hub::{Budget, Parcel};

/// 1つのアカウントの、承認済みの接続ごとの口。
pub struct Flows {
    going: Budget,
    links: Mutex<HashMap<u64, Flow>>,
}

#[derive(Default)]
struct Flow {
    /// 開いている文書。
    docs: HashSet<Doc>,
    /// 文書と、書いている接続ごとの、まだ渡していないもの。
    latest: BTreeMap<(Doc, u64), Parcel>,
    ready: Arc<Notify>,
}

impl Flows {
    pub fn new(going: Budget) -> Self {
        Self {
            going,
            links: Mutex::default(),
        }
    }

    fn links(&self) -> MutexGuard<'_, HashMap<u64, Flow>> {
        self.links.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn enter(&self, link: u64) {
        self.links().insert(link, Flow::default());
    }

    /// 接続がいなくなった。開いていた文書を返す。
    pub fn leave(&self, link: u64) -> HashSet<Doc> {
        let mut links = self.links();
        let docs = links.remove(&link).unwrap_or_default().docs;
        docs.iter().for_each(|doc| stop(&mut links, *doc, link));
        docs
    }

    /// 接続が開いている文書の数。
    pub fn count(&self, link: u64) -> usize {
        self.links().get(&link).map_or(0, |flow| flow.docs.len())
    }

    /// もう開いていれば `false`。
    pub fn open(&self, link: u64, doc: Doc) -> bool {
        let mut links = self.links();
        links
            .get_mut(&link)
            .is_some_and(|flow| flow.docs.insert(doc))
    }

    /// 開いていなければ `false`。
    pub fn close(&self, link: u64, doc: Doc) -> bool {
        let mut links = self.links();
        let Some(flow) = links.get_mut(&link) else {
            return false;
        };
        flow.latest.retain(|(each, _), _| *each != doc);
        let closed = flow.docs.remove(&doc);
        if closed {
            stop(&mut links, doc, link);
        }
        closed
    }

    /// `doc` を開いている接続。
    pub fn here(&self, doc: Doc) -> HashSet<u64> {
        let links = self.links();
        let here = links.iter().filter(|(_, flow)| flow.docs.contains(&doc));
        here.map(|(link, _)| *link).collect()
    }

    /// 接続 `from` が書いている途中の文を、同じ文書を開いているほかの接続に渡す。
    ///
    /// 大きさの枠が無ければ渡さず、前に渡したものも消してもらう。残したものは、あとで必ず届く。
    pub fn pass(&self, from: u64, device: u64, doc: Doc, bytes: Vec<u8>) {
        let mut links = self.links();
        if !links
            .get(&from)
            .is_some_and(|flow| flow.docs.contains(&doc))
        {
            return;
        }
        let message = ToClient::Live {
            doc,
            link: from,
            device,
            bytes,
        };
        let bytes = Bytes::from(encode(&message));
        let Some(space) = self.going.take(bytes.len()) else {
            return stop(&mut links, doc, from);
        };
        let space = Some(Arc::new(space));
        give(&mut links, doc, from, &Parcel { bytes, space });
    }

    /// 接続 `link` に次に渡すもの。無ければ待つ。
    pub async fn next(&self, link: u64) -> Parcel {
        loop {
            let ready = self.links().get_mut(&link).map(|flow| {
                let next = flow.latest.pop_first();
                next.map(|(_, parcel)| parcel).ok_or(flow.ready.clone())
            });
            match ready {
                Some(Ok(parcel)) => return parcel,
                Some(Err(ready)) => ready.notified().await,
                None => pending().await,
            }
        }
    }
}

fn give(links: &mut HashMap<u64, Flow>, doc: Doc, from: u64, parcel: &Parcel) {
    for (link, flow) in links {
        if *link != from && flow.docs.contains(&doc) {
            flow.latest.insert((doc, from), parcel.clone());
            flow.ready.notify_one();
        }
    }
}

/// `from` の書いている途中の文を、もう見せないように伝える。
fn stop(links: &mut HashMap<u64, Flow>, doc: Doc, from: u64) {
    let message = ToClient::Live {
        doc,
        link: from,
        device: 0,
        bytes: Vec::new(),
    };
    let bytes = encode(&message).into();
    give(links, doc, from, &Parcel { bytes, space: None });
}

#[cfg(test)]
mod tests {
    use fuminel_protocol::decode;
    use tokio::sync::Semaphore;

    use super::*;

    #[tokio::test]
    async fn a_slow_reader_gets_only_the_latest() {
        let flows = Flows::new(Budget::new(100, &Arc::new(Semaphore::new(100))));
        for link in 1..=3 {
            flows.enter(link);
        }
        assert!(flows.open(1, 7) && flows.open(2, 7) && !flows.open(2, 7));
        // 開いていない接続からは流せず、開いていない接続には届かない。
        flows.pass(3, 30, 7, vec![9]);
        for text in 1..=5 {
            flows.pass(1, 10, 7, vec![text]);
        }
        let live = |bytes| ToClient::Live {
            doc: 7,
            link: 1,
            device: 10,
            bytes,
        };
        assert_eq!(decode(&flows.next(2).await.bytes), Some(live(vec![5])));
        let nothing = |link| {
            let next = flows.next(link);
            async {
                tokio::select! { biased; _ = next => false, () = std::future::ready(()) => true }
            }
        };
        assert!(nothing(1).await && nothing(2).await && nothing(3).await);

        flows.leave(1);
        let ToClient::Live { link, bytes, .. } = decode(&flows.next(2).await.bytes).unwrap() else {
            panic!("流した文を消す知らせではない");
        };
        assert!(link == 1 && bytes.is_empty());
    }
}
