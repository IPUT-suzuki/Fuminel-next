//! この端末に残っている、作品の写しと鍵。ログアウトするときや、別のアカウントに替わるときに、利用者が選べば消す。

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use fuminel_sync::doc_of;
use gpui::AsyncApp;

use crate::{
    cloud::{self, SYNCED},
    host::{self, NOBODY, OTHERS},
    images::{PLACE, UNSENT, USED},
    login::{self, Kept},
    notices::PAST,
};

/// アカウントごとに残すもの。文書と、文書と一緒に残すものと、前のお知らせと、画像。
const PREFIXES: [&str; 8] = [
    "library/", "work-", "summary/", SYNCED, PAST, PLACE, UNSENT, USED,
];
/// 消したあとに、ほかの画面が残し終えて開き直すのを待つ長さ。
const REOPENED: Duration = Duration::from_secs(1);
/// ほかの画面が書き戻していたら、消し直す回数。
const TRIES: usize = 3;

/// 選んだアカウントの、残っているもの。
pub(crate) struct Remains {
    /// 中身の名前の頭。
    shelves: Vec<String>,
    /// 鍵のあるアカウントの名前。
    accounts: Vec<String>,
    /// クラウドに送っていない文がある。消すと戻せないことを、利用者に伝える。
    pub unsent: bool,
}

/// 名前の頭ごとの、作品の写しと、送っていない文があるか。
type Shelves = BTreeMap<String, bool>;

/// 名前を、アカウントごとの頭と、残りに分ける。
fn split(name: &str) -> Option<(&str, &str)> {
    let at = match name.starts_with(OTHERS) {
        true => name.find('/')? + 1,
        false => 0,
    };
    let (shelf, rest) = name.split_at(at);
    let ours = PREFIXES.iter().any(|prefix| rest.starts_with(prefix));
    ours.then_some((shelf, rest))
}

/// 名前の頭の無い本棚の持ち主を、起動するときに確かめ、中身と同じ所に残す。だれのものでもなければ `None`。
pub(crate) async fn find_owner(cx: &AsyncApp) -> Result<Option<String>, String> {
    if let Some(owner) = host::kept_owner(cx).await? {
        return Ok(Some(owner));
    }
    let owner = match host::owner(cx).await? {
        Some(owner) => owner,
        None => {
            let names = cx.update(|cx| host::get(cx).names()).await?;
            let has = |prefix: &str| names.iter().any(|name| name.starts_with(prefix));
            if !has(SYNCED) {
                return Ok(None);
            }
            // 同期した本棚なのに、持ち主の記録だけが消えている。鍵があって、自分の本棚がほかに無いアカウントが
            // 1つだけなら、その人のもの。分からなければ、だれにも渡さない。
            let kept = Kept::read(cx).await?;
            let mut mine = kept
                .accounts()
                .filter(|name| !has(&format!("{OTHERS}{name}/")));
            match (mine.next(), mine.next()) {
                (Some(owner), None) => owner.to_owned(),
                _ => NOBODY.to_owned(),
            }
        }
    };
    host::set_owner(&owner, None, cx).await.map(Some)
}

/// 残っている写しを、すべて調べる。
async fn scan(cx: &AsyncApp) -> Result<Shelves, String> {
    let (reading, drafts) = cx.update(|cx| {
        let host = host::get(cx);
        (host.names(), host.jotted(""))
    });
    let names = reading.await?;
    // 頭ごとの、文書の番号。
    let mut docs: BTreeMap<String, BTreeSet<u64>> = BTreeMap::new();
    // 送っていない画像のある頭。
    let mut unsent = BTreeSet::new();
    for (shelf, rest) in names.iter().filter_map(|name| split(name)) {
        if rest.starts_with(UNSENT) {
            unsent.insert(shelf);
        }
        let docs = docs.entry(shelf.to_owned()).or_default();
        docs.extend(rest.split_once('/').and_then(|(name, _)| doc_of(name)));
    }
    let mut shelves = Shelves::new();
    for (shelf, mut docs) in docs {
        let prefix = format!("{shelf}{SYNCED}");
        let notes = cx.update(|cx| host::get(cx).read(&prefix)).await?;
        for (name, bytes) in notes {
            if let Some((doc, at)) = cloud::read_note(&name[shelf.len()..], &bytes)
                && !at.pending
            {
                docs.remove(&doc);
            }
        }
        // 記録の無い文書も、送っていないものとして扱う。
        let left = !docs.is_empty() || unsent.contains(&*shelf);
        shelves.insert(shelf, left);
    }
    for (shelf, _) in drafts.iter().filter_map(|(name, _)| split(name)) {
        shelves.insert(shelf.to_owned(), true);
    }
    Ok(shelves)
}

impl Remains {
    /// 鍵も残っている。消すと、もう一度使うには承認か復元コードが要ることを、利用者に伝える。
    pub fn has_keys(&self) -> bool {
        !self.accounts.is_empty()
    }

    /// `which` に当たるアカウントのもの。`which` には、アカウントの名前と、鍵もあるかを渡す。
    pub async fn find(
        which: impl Fn(&str, bool) -> bool,
        cx: &AsyncApp,
    ) -> Result<Option<Self>, String> {
        let kept = Kept::read(cx).await?;
        let owner = host::owner(cx).await?;
        let mut shelves = scan(cx).await?;
        shelves.retain(|shelf, _| {
            let account = match shelf.strip_prefix(OTHERS) {
                Some(shelf) => Some(shelf.trim_end_matches('/')),
                // 持ち主が決まっていなければ、次に入るアカウントが引き継ぐ。
                None => owner.as_deref(),
            };
            account.is_some_and(|name| which(name, kept.accounts().any(|each| each == name)))
        });
        let accounts = kept.accounts().filter(|name| which(name, true));
        let accounts: Vec<_> = accounts.map(str::to_owned).collect();
        let unsent = shelves.values().any(|unsent| *unsent);
        let shelves: Vec<_> = shelves.into_keys().collect();
        let found = !shelves.is_empty() || !accounts.is_empty();
        Ok(found.then_some(Self {
            shelves,
            accounts,
            unsent,
        }))
    }

    /// すべて消す。ほかの画面が書き戻していないことまで確かめる。消せなければ、わけを返す。
    ///
    /// 送っていない文があると伝えていなかったのに見つかったら、消さない。
    pub async fn erase(&self, cx: &AsyncApp) -> Result<(), String> {
        let failed = |_| "この端末から、作品の写しを消せませんでした".to_owned();
        for _ in 0..TRIES {
            let mut left = scan(cx).await.map_err(failed)?;
            left.retain(|shelf, _| self.shelves.contains(shelf));
            if left.is_empty() {
                if self.shelves.iter().any(String::is_empty) {
                    // ほかのアカウントが、消した所を自分のものとして使い始めないようにする。
                    let owner = host::owner(cx).await.map_err(failed)?;
                    host::set_owner(NOBODY, owner, cx).await.map_err(failed)?;
                }
                let forgetting = login::forget_others(&self.accounts, cx).await;
                return forgetting.map_err(|_| "この端末から、鍵を消せませんでした".into());
            }
            if !self.unsent && left.values().any(|unsent| *unsent) {
                return Err(
                    "まだクラウドに送っていない文が見つかったので、作品の写しを消しませんでした"
                        .into(),
                );
            }
            let names = left.keys().flat_map(|shelf| {
                let name = move |prefix| format!("{shelf}{prefix}");
                PREFIXES.into_iter().map(name)
            });
            let erasing = cx.update(|cx| host::get(cx).erase(names.collect()));
            erasing.await.map_err(failed)?;
            cx.update(|cx| {
                let host = host::get(cx);
                // 送っていない文は無いはずなら、いまある控えは、調べたあとに書かれたもの。次に見つけて、残す。
                let drafts = match self.unsent {
                    true => host.jotted(""),
                    false => Vec::new(),
                };
                for (name, _) in drafts {
                    if split(&name).is_some_and(|(shelf, _)| left.contains_key(shelf)) {
                        host.jot(&name, None);
                    }
                }
                host.reopen_others();
            });
            cx.background_executor().timer(REOPENED).await;
        }
        Err(failed(String::new()))
    }
}
