use super::*;
use crate::{Mirror, Paragraph};

const EPISODE: Id = 10;

/// サーバーの代わり。届いた順に番号を付けて、みんなに配る。
#[derive(Default)]
struct Server {
    log: Vec<(Id, u64, Batch)>,
    /// クラウドの部分と、替えたときの番号。
    parts: BTreeMap<String, (u64, Option<Vec<u8>>)>,
    /// この番号までの変更は、もう配らない。
    base: u64,
}

impl Server {
    /// 番号を付ける。もう受け取っていれば、何もしない。
    fn push(&mut self, replica: &mut Replica) {
        let me = replica.me;
        let last = self.log.iter().rfind(|(by, ..)| *by == me);
        let last = last.map_or(0, |(_, count, _)| *count);
        if let Some((count, batch)) = replica.outgoing()
            && count == last + 1
        {
            self.log.push((me, count, batch.clone()));
        }
    }

    fn take(&mut self, replica: &mut Replica) {
        self.give(replica);
        self.push(replica);
        self.give(replica);
    }

    /// まだ届いていない変更を、すべて届ける。
    fn give(&self, replica: &mut Replica) {
        while self.give_one(replica) {}
    }

    fn give_one(&self, replica: &mut Replica) -> bool {
        let seq = replica.seq() + 1;
        if seq <= self.base {
            let parts = self.parts.iter().filter(|(_, (at, _))| *at >= seq);
            let parts = parts.map(|(name, (_, bytes))| (name.clone(), bytes.clone()));
            replica.adopt(self.base, parts.collect::<Vec<_>>()).unwrap();
            return true;
        }
        let Some((by, count, batch)) = self.log.get(seq as usize - 1) else {
            return false;
        };
        replica.receive(batch, *by, *count, seq).unwrap();
        true
    }

    /// クラウドの部分を、`replica` の確定した中身に替える。
    fn compact(&mut self, replica: &mut Replica) {
        if replica.base() == self.base && replica.seq() > self.base {
            let seq = replica.seq();
            for (name, bytes) in replica.snapshot() {
                self.parts.insert(name, (seq, bytes));
            }
            self.base = seq;
            replica.rebased(seq);
        }
    }
}

fn type_text(replica: &mut Replica, text: &str) {
    let shown = replica.lines(EPISODE);
    replica.edit(EPISODE, &shown, text);
}

/// 同じ文から始める、2台の端末。
fn pair(text: &str) -> (Server, Replica, Replica) {
    let (mut server, mut a, mut b) = (Server::default(), Replica::new(1), Replica::new(2));
    a.add(EPISODE, Parent::Root);
    type_text(&mut a, text);
    server.take(&mut a);
    server.give(&mut b);
    (server, a, b)
}

/// つなぎ直して、離れている間の続きを受け取る。
fn come_back(server: &Server, replica: &mut Replica) {
    let before = replica.clone();
    server.give(replica);
    replica.set_aside(&before);
}

/// バージョンごとの、わけと、話 `of` の文。古いものを先に並べる。
fn versions(replica: &Replica, of: Id) -> Vec<(Why, String)> {
    let state = replica.state();
    let mut versions: Vec<_> = state.snapshots().collect();
    versions.sort_by_key(|(id, each)| (each.at, *id));
    let text = |id| {
        let inside = state.at_version(id).unwrap();
        let texts: Vec<_> = inside
            .paragraphs(of)
            .map(|(_, p)| p.text.to_string())
            .collect();
        texts.join("\n")
    };
    versions
        .into_iter()
        .map(|(id, each)| (each.why, text(id)))
        .collect()
}

#[test]
fn text_goes_in_and_out() {
    let (mut server, mut replica) = (Server::default(), Replica::new(1));
    for text in [
        "海",
        "海\n空",
        "\n海\n空",
        "海が\n\n光る\n空",
        "空",
        "",
        "\n\n",
    ] {
        type_text(&mut replica, text);
        assert_eq!(replica.text(EPISODE), text);
        server.take(&mut replica);
        assert_eq!(replica.text(EPISODE), text);
    }
}

#[test]
fn different_paragraphs_come_together() {
    let (mut server, mut a, mut b) = pair("海\n空\n山");
    type_text(&mut a, "青い海\n空\n山");
    type_text(&mut b, "海\n空\n山\n川");
    server.take(&mut a);
    server.take(&mut b);
    server.give(&mut a);
    assert_eq!(a.text(EPISODE), "青い海\n空\n山\n川");
    assert_eq!(a.state(), b.state());
}

/// どちらもつながっているときは、あとから届いたほうが残る。バージョンは作らない。
#[test]
fn what_arrives_later_wins() {
    let (mut server, mut a, mut b) = pair("海\n空");
    type_text(&mut a, "青い海\n空");
    type_text(&mut b, "赤い海\n空\n川");
    server.take(&mut b);
    server.take(&mut a);
    server.give(&mut b);
    assert_eq!(a.text(EPISODE), "青い海\n空\n川");
    assert_eq!(a.state(), b.state());
    assert_eq!(a.state().snapshots().count(), 0);
}

/// 離れて書いている間にオンラインが進んでいたら、オンラインに合わせ、書いた分は丸ごとバージョンに移す。
#[test]
fn what_was_written_away_goes_into_a_version() {
    for (sent, compacted) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut server, mut a, mut b) = pair("海\n空");
        type_text(&mut a, "海\n空\n山");
        server.take(&mut a);
        if compacted {
            server.compact(&mut a);
        }
        type_text(&mut b, "赤い海\n空");
        if sent {
            b.outgoing();
        }
        type_text(&mut b, "赤い海\n空\n川");
        come_back(&server, &mut b);
        assert_eq!(b.text(EPISODE), "海\n空\n山");
        let written = [(Why::Offline, "赤い海\n空\n川".to_owned())];
        assert_eq!(versions(&b, EPISODE), written);
        while b.is_pending() {
            server.take(&mut b);
        }
        server.give(&mut a);
        assert_eq!(a.state(), b.state());
        assert_eq!(versions(&a, EPISODE), written);
        assert_eq!(b.confirmed, b.view);
    }
}

/// オンラインが進んでいなければ、そのまま続ける。
#[test]
fn what_was_written_away_goes_on_when_nothing_else_came() {
    let (mut server, mut a, mut b) = pair("海");
    // 送ったものは受け取られていて、返事だけが届いていない。
    type_text(&mut b, "赤い海");
    server.push(&mut b);
    type_text(&mut b, "赤い海\n川");
    come_back(&server, &mut b);
    assert!(b.is_pending());
    server.take(&mut b);
    // 書いていなければ、受け取るだけ。
    come_back(&server, &mut a);
    assert_eq!((&*a.text(EPISODE), a.state()), ("赤い海\n川", b.state()));
    // どちらも同じ文にしていた。
    type_text(&mut a, "青い海");
    type_text(&mut b, "青い海");
    server.take(&mut a);
    come_back(&server, &mut b);
    assert!(!b.is_pending());
    assert_eq!(b.state().snapshots().count(), 0);
}

/// 離れている間に自分で残したか消したバージョンは、書いた分がバージョンに移っても変わらない。
#[test]
fn versions_made_away_stay() {
    let (mut server, mut a, mut b) = pair("海");
    let old = b.keep();
    server.take(&mut b);
    server.give(&mut a);
    type_text(&mut a, "青い海");
    server.take(&mut a);
    b.set_now(1);
    b.forget(old);
    type_text(&mut b, "赤い海");
    b.keep();
    b.set_now(2);
    type_text(&mut b, "赤い海\n川");
    come_back(&server, &mut b);
    while b.is_pending() {
        server.take(&mut b);
    }
    server.give(&mut a);
    assert_eq!(a.state(), b.state());
    let kept = [
        (Why::Asked, "赤い海".to_owned()),
        (Why::Offline, "赤い海\n川".to_owned()),
    ];
    assert_eq!(versions(&a, EPISODE), kept);
}

#[test]
fn only_the_newest_versions_from_away_are_kept() {
    let (mut server, mut a, mut b) = pair("海");
    let asked = b.keep();
    for turn in 1..=30 {
        type_text(&mut a, &format!("青い海{turn}"));
        server.take(&mut a);
        b.set_now(turn);
        type_text(&mut b, &format!("赤い海{turn}"));
        come_back(&server, &mut b);
        while b.is_pending() {
            server.take(&mut b);
        }
        server.give(&mut a);
    }
    assert_eq!(a.state(), b.state());
    let texts = versions(&a, EPISODE);
    assert_eq!((texts.len(), &*texts[1].1), (21, "赤い海11"));
    assert!(a.state().at_version(asked).is_some());
    // 使っていない文は残さない。
    assert!(a.state().blobs.len() <= 21);
}

/// 時計の遅れた端末が移したばかりの分も、いっぱいだからといって消さない。
#[test]
fn a_new_version_stays_even_when_the_clock_is_behind() {
    let (mut server, mut a, mut b) = pair("海");
    let mut late = Replica::new(3);
    for turn in 1..=21 {
        let writer = if turn == 21 { &mut late } else { &mut b };
        server.give(writer);
        type_text(&mut a, &format!("青い海{turn}"));
        server.take(&mut a);
        writer.set_now(if turn == 21 { 1 } else { 100 + turn });
        type_text(writer, &format!("赤い海{turn}"));
        come_back(&server, writer);
        while writer.is_pending() {
            server.take(writer);
        }
        server.give(&mut a);
    }
    let texts = versions(&a, EPISODE);
    assert_eq!((texts.len(), &*texts[0].1), (20, "赤い海21"));
}

#[test]
fn writing_wins_over_deleting() {
    for writer_first in [true, false] {
        let (mut server, mut a, mut b) = pair("海\n空");
        type_text(&mut a, "海\n青い空");
        type_text(&mut b, "海");
        let (first, second) = if writer_first {
            (&mut a, &mut b)
        } else {
            (&mut b, &mut a)
        };
        server.take(first);
        server.take(second);
        server.give(first);
        assert_eq!(
            (&*a.text(EPISODE), &*b.text(EPISODE)),
            ("海\n青い空", "海\n青い空")
        );
    }
}

#[test]
fn a_locked_text_is_kept() {
    let (mut server, mut a, mut b) = pair("海\n空");
    a.set(EPISODE, Field::Locked, Some(Value::Flag(true)));
    type_text(&mut b, "青い海\n空\n川");
    server.take(&mut a);
    server.take(&mut b);
    server.give(&mut a);
    assert_eq!((&*a.text(EPISODE), a.state()), ("海\n空", b.state()));
    // ロックの前に送った分は、そのまま入る。
    let (mut server, mut a, mut b) = pair("海");
    type_text(&mut b, "青い海");
    server.take(&mut b);
    a.set(EPISODE, Field::Locked, Some(Value::Flag(true)));
    server.take(&mut a);
    assert_eq!(a.text(EPISODE), "青い海");
}

#[test]
fn a_field_shown_before_the_change_arrived_does_not_undo_it() {
    let (mut server, mut a, mut b) = pair("海\n空");
    // b は変換の途中で、a の変更をまだ画面に出していない。
    let shown = b.lines(EPISODE);
    type_text(&mut a, "青い海\n空");
    server.take(&mut a);
    server.give(&mut b);
    b.edit(EPISODE, &shown, "海\n空と山");
    assert_eq!(b.text(EPISODE), "青い海\n空と山");
    b.edit(EPISODE, &shown, "赤い海\n空と山");
    server.take(&mut b);
    assert_eq!(b.text(EPISODE), "赤い海\n空と山");
}

/// 同じ文を見せている欄どうしが、互いの変更を写し合う。
#[test]
fn a_field_follows_what_others_wrote() {
    let (mut server, mut a, mut b) = pair("海\n空\n山");
    let (mut left, mut right) = (Mirror::new(EPISODE, &a), Mirror::new(EPISODE, &b));
    left.write("青い海\n空\n山\n川", &mut a);
    right.write("海\n山", &mut b);
    server.take(&mut a);
    server.take(&mut b);
    server.give(&mut a);
    let mut text = right.text().to_owned();
    for edit in right.follow(&b) {
        text.replace_range(edit.range, &edit.new);
    }
    left.follow(&a);
    assert_eq!((left.text(), &*text), ("青い海\n山\n川", "青い海\n山\n川"));
    assert!(left.follow(&a).is_empty());
}

#[test]
fn fields_take_the_last_value_and_keep_the_others() {
    let (mut server, mut a, mut b) = pair("海");
    a.set(EPISODE, Field::Title, Some(Value::Text("朝".into())));
    b.set(EPISODE, Field::Title, Some(Value::Text("夜".into())));
    b.set(EPISODE, Field::Pinned, Some(Value::Flag(true)));
    server.take(&mut b);
    server.take(&mut a);
    server.give(&mut b);
    for replica in [&a, &b] {
        assert_eq!(
            replica
                .state()
                .text(EPISODE, Field::Title)
                .unwrap()
                .as_ref(),
            "朝"
        );
        assert!(replica.state().flag(EPISODE, Field::Pinned));
    }
}

#[test]
fn a_part_that_cannot_be_read_is_told() {
    let broken = [("fields".to_owned(), vec![FORMAT, 200])];
    assert_eq!(
        Replica::load(1, broken).err(),
        Some(Unreadable("fields".into()))
    );
    let newer = [("meta".to_owned(), vec![FORMAT + 1, 0])];
    assert!(Replica::load(1, newer).is_err());
}

/// ほかの画面が残したものを読めなくても、見えている文は消えない。
#[test]
fn what_cannot_be_followed_changes_nothing() {
    let (_, mut a, _) = pair("海\n空");
    a.take_dirty();
    let mut fields = a.part("fields").unwrap();
    let text = a.part(&text_part(EPISODE)).unwrap();
    fields[0] = FORMAT + 1;
    let before = (a.confirmed.clone(), a.lasts.clone());
    let parts = [
        ("lasts".to_owned(), None),
        (text_part(EPISODE), Some(text)),
        ("fields".to_owned(), Some(fields)),
    ];
    assert!(!a.follow(&parts));
    assert_eq!((a.confirmed.clone(), a.lasts.clone()), before);
    assert_eq!(a.text(EPISODE), "海\n空");
}

/// 3台がでたらめに書き、止まり、読み直し、好きなときに送り受けても、
/// 終わりには同じ中身になる。
#[test]
fn any_order_of_syncing_ends_in_the_same_state() {
    for seed in 0..2000_u64 {
        let mut state = seed;
        let mut random = move |below: usize| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize % below
        };
        let mut server = Server::default();
        let mut replicas: Vec<Replica> = (1..=3).map(Replica::new).collect();
        let mut disks: Vec<BTreeMap<String, Vec<u8>>> = vec![BTreeMap::new(); 3];
        let mut old_disks = disks.clone();
        replicas[0].add(EPISODE, Parent::Root);
        for step in 0..120 {
            let who = random(3);
            let replica = &mut replicas[who];
            match random(14) {
                0..=4
                    if replica.state().place(EPISODE).is_some()
                        && !replica.state().locked(EPISODE) =>
                {
                    let mut lines: Vec<String> = replica
                        .text(EPISODE)
                        .split('\n')
                        .map(str::to_owned)
                        .collect();
                    let at = random(lines.len());
                    match random(4) {
                        0 => lines.insert(at, format!("新{who}-{step}")),
                        1 if lines.len() > 1 => drop(lines.remove(at)),
                        _ => lines[at] = format!("{who}-{step}"),
                    }
                    let text = lines.join("\n");
                    type_text(replica, &text);
                    assert_eq!(replica.text(EPISODE), text, "種 {seed}");
                }
                5 if random(3) == 0 => {
                    replica.keep();
                }
                5 => {
                    let ids: Vec<Id> = replica.state().snapshots().map(|(id, _)| id).collect();
                    match (ids.get(random(ids.len() + 1)), random(4)) {
                        (Some(id), 0) => replica.forget(*id),
                        (Some(id), 1) => replica.restore_version(*id, None),
                        (Some(id), _) => replica.restore_version(*id, Some(EPISODE)),
                        _ => {}
                    }
                }
                6 if random(3) == 0 => {
                    let locked = replica.state().locked(EPISODE);
                    replica.set(EPISODE, Field::Locked, Some(Value::Flag(!locked)));
                }
                7 => {
                    // 残してあるものから読み直す。
                    if random(4) == 0 {
                        old_disks[who] = disks[who].clone();
                    }
                    let (parts, count) = replica.take_dirty();
                    replica.saved(count);
                    for (name, bytes) in parts {
                        match bytes {
                            Some(bytes) => disks[who].insert(name, bytes),
                            None => disks[who].remove(&name),
                        };
                    }
                    let again = Replica::load(replica.me, disks[who].clone()).unwrap();
                    assert_eq!(again.state(), replica.state(), "種 {seed}");
                    assert_eq!(again.confirmed, replica.confirmed, "種 {seed}");
                    *replica = again;
                }
                8 if random(3) == 0 => come_back(&server, replica),
                8 | 9 => drop(server.give_one(replica)),
                10 => {
                    server.compact(replica);
                    let base = server.base;
                    for replica in &mut replicas {
                        // つながっている端末には、替わったことが伝わる。
                        if random(2) == 0 && replica.seq() >= base {
                            replica.rebased(base);
                        }
                    }
                }
                11 if random(8) == 0 => {
                    // 端末の中身が、前の状態に戻る。
                    disks[who] = old_disks[who].clone();
                    *replica = Replica::load(replica.me, disks[who].clone()).unwrap();
                }
                _ => server.push(replica),
            }
        }
        for _ in 0..60 {
            replicas.iter_mut().for_each(|replica| {
                server.give(replica);
                server.take(replica);
            });
        }
        replicas.iter_mut().for_each(|replica| server.give(replica));
        // 初めてつないだ端末も、同じ中身になる。
        replicas.push(Replica::new(4));
        server.give(&mut replicas[3]);
        for replica in &replicas {
            assert_eq!(replica.state(), replicas[0].state(), "種 {seed}");
            assert_eq!(replica.confirmed, replica.view, "種 {seed}");
            assert_eq!(replica.lasts, replicas[0].lasts, "種 {seed}");
        }
    }
}

#[test]
fn a_hole_in_what_arrives_is_told() {
    let (mut server, mut a, mut b) = pair("海");
    for text in ["空", "山"] {
        type_text(&mut a, text);
        server.take(&mut a);
    }
    let (by, count, batch) = server.log[2].clone();
    assert_eq!(b.receive(&batch, by, count, 3), Err(Gap));
    assert_eq!(b.receive(&batch, by, count, 2), Err(Gap));
    server.give(&mut b);
    assert_eq!(b.text(EPISODE), "山");
}

/// 送った返事を受け取る前に外され、新しい番号で加わり直した。前の番号で書いたものは、消えも二重にもならない。
#[test]
fn what_an_old_number_wrote_goes_on_under_a_new_one() {
    for compacted in [false, true] {
        let (mut server, mut a, mut b) = pair("海");
        type_text(&mut a, "青い海");
        server.push(&mut a);
        type_text(&mut a, "青い海\n空");
        server.give(&mut b);
        type_text(&mut b, "青い海と船");
        server.take(&mut b);
        if compacted {
            server.compact(&mut b);
        }
        let parts = a.part_names().into_iter();
        let kept = parts.chain(["sent", "closed", "open", "meta", "cloud"].map(String::from));
        let kept: Vec<_> = kept
            .filter_map(|name| Some((name.clone(), a.part(&name)?)))
            .collect();
        let mut again = Replica::load(3, kept).unwrap();
        while again.is_pending() {
            server.take(&mut again);
        }
        server.give(&mut b);
        assert_eq!(again.state(), b.state());
        assert_eq!(b.text(EPISODE), "青い海と船\n空");
    }
}

/// クラウドの中身が、控えから前の状態に戻った。端末にあるものを送り直して、元に戻す。
#[test]
fn a_cloud_that_went_back_is_filled_again() {
    let (mut server, mut a, mut b) = pair("海");
    type_text(&mut a, "青い海");
    type_text(&mut b, "赤い海");
    server.take(&mut a);
    server.take(&mut b);
    server.give(&mut a);
    a.keep();
    type_text(&mut a, "赤い海\n空");
    server.take(&mut a);
    server.give(&mut b);
    server.log.truncate(1);
    type_text(&mut a, "赤い海\n空\n山");
    for replica in [&mut a, &mut b] {
        replica.restart();
        while replica.is_pending() {
            server.take(replica);
        }
    }
    server.give(&mut a);
    assert_eq!(a.state(), b.state());
    assert_eq!(a.text(EPISODE), "赤い海\n空\n山");
    assert_eq!(versions(&a, EPISODE), [(Why::Asked, "赤い海".into())]);
}

/// ロックした本文も、バージョンも、消した印も、そのまま送り直す。何度直しても増えない。
#[test]
fn a_restart_keeps_everything() {
    let (mut server, mut a, mut b) = pair("海\n空");
    a.add(20, Parent::Root);
    a.edit(20, &[], "消す文");
    a.keep();
    a.delete(20);
    a.set(EPISODE, Field::Locked, Some(Value::Flag(true)));
    type_text(&mut b, "赤い海\n空");
    while a.is_pending() {
        server.take(&mut a);
    }
    server.take(&mut b);
    let look = |replica: &Replica| {
        let state = replica.state();
        let snapshots = state.snapshots.clone();
        (
            replica.text(EPISODE),
            snapshots,
            state.blobs.clone(),
            state.fields.clone(),
        )
    };
    let before = look(&b);
    for _ in 0..3 {
        b.restart();
        let mut server = Server::default();
        while b.is_pending() {
            server.take(&mut b);
        }
        assert_eq!(look(&b), before);
    }
}

/// 大きな作品を送り直すときは、一度に送れる大きさに分ける。
#[test]
fn a_restart_sends_a_large_work_in_pieces() {
    let long = "長い文を書く".repeat(20);
    let text = vec![&*long; 40].join("\n");
    let (_, mut a, _) = pair(&text);
    a.restart();
    let mut server = Server::default();
    while a.is_pending() {
        server.take(&mut a);
    }
    assert!(server.log.len() > 5);
    let largest = server.log.iter().map(|(.., batch)| pack(batch).len());
    assert!(largest.max().unwrap() <= PIECE + 100);
    let mut b = Replica::new(2);
    server.give(&mut b);
    assert_eq!((b.text(EPISODE), b.state()), (text, a.state()));
}

// --- バージョン ---

const CHAPTER: Id = 1;

/// 章の中に、文の入った話が2つある作品。
fn work() -> (Server, Replica, Replica) {
    let (mut server, mut a, mut b) = (Server::default(), Replica::new(101), Replica::new(102));
    a.add(CHAPTER, Parent::Root);
    a.set(CHAPTER, Field::Title, Some(Value::Text("旅立ち".into())));
    for (id, text) in [(11, "海の話"), (12, "空の話")] {
        a.add(id, Parent::Node(CHAPTER));
        a.edit(id, &[], text);
    }
    server.take(&mut a);
    server.give(&mut b);
    (server, a, b)
}

fn settle(server: &mut Server, replicas: [&mut Replica; 2]) {
    let [a, b] = replicas;
    while a.is_pending() || b.is_pending() {
        server.take(a);
        server.take(b);
    }
    server.give(a);
    server.give(b);
    assert_eq!(a.state(), b.state());
    assert_eq!(a.confirmed, a.view);
}

/// 消しても、バージョンは作らない。消した直後は、手元の写しから戻せる。
#[test]
fn deleting_keeps_no_version_and_can_be_undone() {
    let (mut server, mut a, mut b) = work();
    let before = a.state().children();
    let deleted = a.delete(CHAPTER).unwrap();
    settle(&mut server, [&mut a, &mut b]);
    assert!(b.state().children().is_empty() && b.state().snapshots().count() == 0);
    a.undelete(deleted.clone());
    a.undelete(deleted);
    settle(&mut server, [&mut a, &mut b]);
    assert_eq!(b.state().children(), before);
    assert_eq!([11, 12].map(|id| b.text(id)), ["海の話", "空の話"]);
    let title = b.state().text(CHAPTER, Field::Title);
    assert_eq!(title.map(|title| &**title), Some("旅立ち"));

    // 話を消したあとで章も消していたら、章も戻す。
    let deleted = a.delete(11).unwrap();
    b.delete(CHAPTER);
    settle(&mut server, [&mut a, &mut b]);
    a.undelete(deleted);
    settle(&mut server, [&mut a, &mut b]);
    assert_eq!(b.text(11), "海の話");
    assert!(b.state().erased(12) && b.state().place(CHAPTER).is_some());
    assert_eq!(b.state().snapshots().count(), 0);
}

/// フォルダは、中のフォルダと資料ごと消え、丸ごと戻る。
#[test]
fn a_folder_goes_and_comes_back_with_everything_inside() {
    let (mut server, mut a, mut b) = work();
    for (id, parent) in [
        (20, Parent::Materials),
        (21, Parent::Folder(20)),
        (22, Parent::Folder(21)),
    ] {
        a.add(id, parent);
        if id < 22 {
            a.set(id, Field::Folder, Some(Value::Flag(true)));
        }
    }
    a.edit(22, &[], "左利き");
    let version = a.keep();
    let before = a.state().children();
    let deleted = a.delete(20).unwrap();
    settle(&mut server, [&mut a, &mut b]);
    assert!([20, 21, 22].iter().all(|id| b.state().erased(*id)));
    a.undelete(deleted);
    settle(&mut server, [&mut a, &mut b]);
    assert_eq!(
        (b.state().children(), b.text(22)),
        (before.clone(), "左利き".into())
    );

    // 中のものを消したあとでフォルダも消していたら、入っていたフォルダも戻す。
    let deleted = a.delete(22).unwrap();
    b.delete(20);
    settle(&mut server, [&mut a, &mut b]);
    a.undelete(deleted);
    settle(&mut server, [&mut a, &mut b]);
    assert_eq!(
        (b.state().children(), b.text(22)),
        (before, "左利き".into())
    );

    // 消されたフォルダに入れたら、フォルダが戻る。
    a.delete(20);
    settle(&mut server, [&mut a, &mut b]);
    a.add(23, Parent::Folder(21));
    settle(&mut server, [&mut a, &mut b]);
    assert!(b.state().flag(21, Field::Folder));
    assert_eq!(b.state().place(21).unwrap().0, &Parent::Materials);
    // バージョンの資料だけを戻しても、フォルダの中に戻る。
    a.restore_version(version, Some(22));
    settle(&mut server, [&mut a, &mut b]);
    assert_eq!(b.state().place(22).unwrap().0, &Parent::Folder(21));
}

/// 離れて話を消すか、消された話に書いていた。どちらも、オンラインに合わせる。
#[test]
fn deleting_and_writing_away_follow_the_cloud() {
    let (mut server, mut a, mut b) = work();
    a.delete(11);
    server.take(&mut a);
    let shown = b.lines(11);
    b.edit(11, &shown, "海の話\n続き");
    b.delete(12);
    come_back(&server, &mut b);
    settle(&mut server, [&mut a, &mut b]);
    assert!(a.state().erased(11) && !a.state().erased(12));
    assert_eq!(versions(&a, 11), [(Why::Offline, "海の話\n続き".into())]);
    let (version, _) = a.state().snapshots().next().unwrap();
    a.restore_version(version, Some(11));
    settle(&mut server, [&mut a, &mut b]);
    assert_eq!(b.text(11), "海の話\n続き");
}

#[test]
fn a_whole_version_is_restored_and_undone() {
    let (mut server, mut a, mut b) = work();
    let version = a.keep();
    let before = a.state().children();
    let shown = a.lines(11);
    a.edit(11, &shown, "書き直した話");
    a.delete(12);
    a.add(13, Parent::Node(CHAPTER));
    a.edit(13, &[], "足した話");
    a.set(CHAPTER, Field::Title, None);
    a.set(13, Field::Locked, Some(Value::Flag(true)));
    a.set(13, Field::Wrote(1), Some(Value::Number(5)));
    let after = a.state().children();
    let undo = a.keep();
    a.restore_version(version, None);
    // 残す前に、ほかの画面に合わせても変わらない。
    let look = |replica: &Replica| [11, 12, 13].map(|id| replica.text(id));
    // ロックした話は、そのまま残る。
    assert_eq!(look(&a), ["海の話", "空の話", "足した話"]);
    settle(&mut server, [&mut a, &mut b]);
    assert_eq!(look(&b), ["海の話", "空の話", "足した話"]);
    b.set(13, Field::Locked, None);
    b.restore_version(version, None);
    assert_eq!(b.state().children(), before);
    assert_eq!(look(&b), ["海の話", "空の話", ""]);
    b.restore_version(undo, None);
    settle(&mut server, [&mut a, &mut b]);
    assert_eq!(look(&a), ["書き直した話", "", "足した話"]);
    assert_eq!(a.state().children(), after);
}

/// フォルダのロックは、その中のフォルダの資料にも効き、作品ごと戻しても残る。
#[test]
fn a_locked_folder_keeps_everything_inside() {
    let (mut server, mut a, mut b) = work();
    let version = a.keep();
    let lock = |replica: &mut Replica, on: bool| {
        replica.set(20, Field::Locked, on.then_some(Value::Flag(true)))
    };
    for (id, parent) in [
        (20, Parent::Materials),
        (21, Parent::Folder(20)),
        (22, Parent::Folder(21)),
    ] {
        a.add(id, parent);
    }
    a.edit(22, &[], "左利き");
    lock(&mut a, true);
    settle(&mut server, [&mut a, &mut b]);
    assert!(b.state().locked(22));
    let shown = b.lines(22);
    b.edit(22, &shown, "右利き");
    b.restore_version(version, None);
    settle(&mut server, [&mut a, &mut b]);
    assert_eq!((a.text(22), b.text(22)), ("左利き".into(), "左利き".into()));
    assert_eq!(b.state().place(22).unwrap().0, &Parent::Folder(21));

    lock(&mut b, false);
    let shown = b.lines(22);
    b.edit(22, &shown, "右利き");
    settle(&mut server, [&mut a, &mut b]);
    assert_eq!(a.text(22), "右利き");
}

/// 変わっていない話は、いくつものバージョンで使い回し、最後のバージョンを消したら残さない。
#[test]
fn unchanged_episodes_are_shared_and_forgotten() {
    let (mut server, mut a, mut b) = work();
    let first = a.keep();
    let shown = a.lines(11);
    a.edit(11, &shown, "青い海の話");
    let second = a.keep();
    settle(&mut server, [&mut a, &mut b]);
    assert_eq!(b.state().blobs.len(), 3);
    server.compact(&mut a);
    // 部分から読んでも、同じになる。
    let mut new = Replica::new(103);
    server.give(&mut new);
    assert_eq!(new.state(), a.state());
    a.forget(first);
    a.forget(second);
    settle(&mut server, [&mut a, &mut b]);
    assert!(b.state().blobs.is_empty() && b.has_erased());
    server.compact(&mut a);
    let mut new = Replica::new(104);
    server.give(&mut new);
    assert_eq!(new.state(), a.state());
}

// --- 同じ端末の、いくつもの画面 ---

/// 端末に残したものと、最後に残した回数。画面は、続きのときだけ残せる。
#[derive(Default)]
struct Disk {
    parts: BTreeMap<String, Vec<u8>>,
    stamp: u64,
}

struct Tab {
    replica: Replica,
    stamp: u64,
}

impl Disk {
    fn open(&self) -> Tab {
        Tab {
            replica: Replica::load(1, self.parts.clone()).unwrap(),
            stamp: self.stamp,
        }
    }

    /// 残す。ほかの画面が先に残していたら、合わせてからもう一度残す。残した部分を返す。
    fn save(&mut self, tab: &mut Tab) -> Vec<Part> {
        let (mut parts, mut count) = tab.replica.take_dirty();
        if tab.stamp != self.stamp {
            self.reload(tab);
            (parts, count) = tab.replica.take_dirty();
        }
        tab.replica.saved(count);
        for (name, bytes) in parts.clone() {
            match bytes {
                Some(bytes) => self.parts.insert(name, bytes),
                None => self.parts.remove(&name),
            };
        }
        self.stamp += 1;
        tab.stamp = self.stamp;
        parts
    }

    fn reload(&self, tab: &mut Tab) {
        tab.replica.reload(self.parts.clone()).unwrap();
        tab.stamp = self.stamp;
    }

    /// `from` が残したものを、`to` に知らせる。
    fn tell(&mut self, from: &mut Tab, to: &mut Tab) {
        let before = self.stamp;
        let parts = self.save(from);
        if to.stamp == before && to.replica.follow(&parts) {
            to.stamp = self.stamp;
        } else {
            self.reload(to);
        }
    }
}

/// 同じ文から始める、2つの画面。
fn tabs(text: &str) -> (Disk, Tab, Tab) {
    let mut disk = Disk::default();
    let mut a = disk.open();
    a.replica.add(EPISODE, Parent::Root);
    type_text(&mut a.replica, text);
    disk.save(&mut a);
    let b = disk.open();
    (disk, a, b)
}

#[test]
fn tabs_write_together() {
    let (mut disk, mut a, mut b) = tabs("海\n空");
    let seen = b.replica.text_revision(EPISODE);
    type_text(&mut a.replica, "青い海\n空");
    type_text(&mut b.replica, "海\n空\n山");
    disk.tell(&mut a, &mut b);
    assert_eq!(b.replica.text(EPISODE), "青い海\n空\n山");
    assert_ne!(b.replica.text_revision(EPISODE), seen);
    disk.tell(&mut b, &mut a);
    assert_eq!(a.replica.text(EPISODE), "青い海\n空\n山");
}

#[test]
fn the_same_paragraph_in_two_tabs_takes_the_last() {
    let (mut disk, mut a, mut b) = tabs("海");
    let mut server = Server::default();
    server.take(&mut a.replica);
    disk.tell(&mut a, &mut b);
    type_text(&mut a.replica, "青い海");
    // 打ち続けた変更は1つにまとまり、見ていた版は初めのもののまま。
    type_text(&mut b.replica, "赤い");
    type_text(&mut b.replica, "赤い海");
    a.replica.outgoing();
    disk.tell(&mut a, &mut b);
    assert_eq!(b.replica.text(EPISODE), "赤い海");
    while b.replica.is_pending() {
        server.take(&mut b.replica);
    }
    assert_eq!(b.replica.text(EPISODE), "赤い海");
    // 消すのと書くのがぶつかったら、書いたほうを残す。
    let (mut disk, mut a, mut b) = tabs("海\n空");
    type_text(&mut a.replica, "海");
    type_text(&mut b.replica, "海\n青空");
    disk.tell(&mut a, &mut b);
    assert_eq!(b.replica.text(EPISODE), "海\n青空");
}

/// 変換の途中の画面は、ほかの画面が書いた文をまだ見せていない。
#[test]
fn a_composing_tab_goes_on_with_what_it_wrote() {
    for sent in [false, true] {
        let (mut disk, mut a, mut b) = tabs("海");
        let mut server = Server::default();
        server.take(&mut a.replica);
        disk.tell(&mut a, &mut b);
        let mut composing = Mirror::new(EPISODE, &b.replica);
        type_text(&mut a.replica, "青い海");
        if sent {
            server.take(&mut a.replica);
        }
        disk.tell(&mut a, &mut b);
        composing.write("赤い海", &mut b.replica);
        composing.write("赤い海だ", &mut b.replica);
        disk.tell(&mut b, &mut a);
        for tab in [&a, &b, &disk.open()] {
            assert_eq!(tab.replica.text(EPISODE), "赤い海だ");
        }
        while b.replica.is_pending() {
            server.take(&mut b.replica);
        }
        assert_eq!(b.replica.text(EPISODE), "赤い海だ");
    }
}

/// 同じ1時間に2つの画面で書いた字数は、足し合わさる。何度重ね直しても、増えない。
#[test]
fn counts_of_two_tabs_are_added_up() {
    let hour = Field::Wrote(2026122223);
    let (mut disk, mut a, mut b) = tabs("海");
    let count = |tab: &Tab| tab.replica.state().number(1, hour).unwrap_or(0);
    let add = |tab: &mut Tab, more: u64| {
        let sum = tab.replica.state().number(1, hour).unwrap_or(0) + more;
        tab.replica.set(1, hour, Some(Value::Number(sum)));
    };
    // 前の版が残した字数からも続けられる。
    add(&mut a, 10);
    disk.save(&mut a);
    disk.reload(&mut b);
    add(&mut a, 3);
    add(&mut b, 5);
    disk.save(&mut a);
    disk.reload(&mut b);
    assert_eq!(count(&b), 18);
    // 重ね直したあとに書き足し、残す前に、もう一度重ね直す。
    add(&mut b, 2);
    add(&mut a, 1);
    disk.save(&mut a);
    disk.reload(&mut b);
    disk.reload(&mut b);
    assert_eq!(count(&b), 21);
    // 閉じた画面の控えから戻しても、残っていた分は増えない。
    let draft = b.replica.draft().unwrap();
    let mut c = disk.open();
    c.replica.restore(&draft, []).unwrap();
    assert_eq!(count(&c), 21);
    disk.save(&mut b);
    let mut c = disk.open();
    c.replica.restore(&draft, []).unwrap();
    assert_eq!(count(&c), 21);
    assert_eq!(c.replica.state().wrote().count(), 1);
}

/// 残し終える前に閉じた画面の変更を、控えから戻す。
#[test]
fn a_draft_brings_back_what_was_not_saved() {
    let (mut disk, mut a, _) = tabs("海");
    type_text(&mut a.replica, "海と空");
    let (parts, _) = a.replica.take_dirty();
    type_text(&mut a.replica, "海と空\n山");
    let draft = a.replica.draft().unwrap();
    // 1つも残らなかったとき。
    let mut b = disk.open();
    b.replica.restore(&draft, []).unwrap();
    assert_eq!(b.replica.text(EPISODE), "海と空\n山");
    // 2つの画面が同じ控えを戻しても、増えない。
    let mut c = disk.open();
    c.replica.restore(&draft, []).unwrap();
    disk.save(&mut b);
    disk.save(&mut c);
    assert_eq!(disk.open().replica.text(EPISODE), "海と空\n山");
    // 残っていたものは飛ばす。そのあとでほかの画面が書き替えていても、古い文は戻らない。
    let (mut disk, mut d, _) = tabs("海");
    for (name, bytes) in parts {
        disk.parts.extend(bytes.map(|bytes| (name, bytes)));
    }
    disk.reload(&mut d);
    type_text(&mut d.replica, "川");
    d.replica.restore(&draft, []).unwrap();
    disk.save(&mut d);
    assert_eq!(disk.open().replica.text(EPISODE), "川\n山");
}

/// 控えを引き取られた画面が、まだ開いていて書き続ける。どの画面が先に残しても、1つも消えず、2度重ならない。
#[test]
fn what_is_added_after_a_draft_was_taken_is_not_lost() {
    let hour = Field::Wrote(2026122223);
    let count = |tab: &Tab| tab.replica.state().number(1, hour).unwrap_or(0);
    let add = |tab: &mut Tab, more: u64| {
        let sum = tab.replica.state().number(1, hour).unwrap_or(0) + more;
        tab.replica.set(1, hour, Some(Value::Number(sum)));
    };
    let (mut disk, mut a, mut b) = tabs("海");
    let mut c = disk.open();
    add(&mut a, 10);
    type_text(&mut a.replica, "海と空");
    let draft = a.replica.draft().unwrap();
    for tab in [&mut b, &mut c] {
        assert_eq!(tab.replica.restore(&draft, []), Some((2, true)));
        assert_eq!(tab.replica.restore(&draft, []), Some((2, false)));
    }
    // 控えたものは、続きを書いても書き替わらない。
    type_text(&mut a.replica, "海と空と山");
    add(&mut a, 5);
    disk.save(&mut b);
    disk.save(&mut c);
    assert_eq!(count(&disk.open()), 10);
    let draft = a.replica.draft().unwrap();
    let mut d = disk.open();
    assert_eq!(d.replica.restore(&draft, []), Some((2, true)));
    disk.save(&mut d);
    disk.save(&mut a);
    disk.reload(&mut b);
    for tab in [&a, &b, &disk.open()] {
        assert_eq!(tab.replica.text(EPISODE), "海と空と山");
        assert_eq!(count(tab), 15);
    }
    assert_eq!(disk.open().replica.restore(&draft, []), Some((0, false)));
}

/// ほかの画面が引き取った分だけを残しても、自分の番号は戻らず、そのあとに書いたものが消えない。
#[test]
fn a_mark_that_is_behind_does_not_turn_the_count_back() {
    let (mut disk, mut a, mut b) = tabs("海\n空");
    type_text(&mut a.replica, "青い海\n空");
    let draft = a.replica.draft().unwrap();
    b.replica.restore(&draft, []).unwrap();
    type_text(&mut a.replica, "青い海\n青い空");
    disk.tell(&mut b, &mut a);
    disk.tell(&mut a, &mut b);
    type_text(&mut a.replica, "青い海\n青い空\n山");
    disk.tell(&mut b, &mut a);
    disk.reload(&mut a);
    disk.save(&mut a);
    assert_eq!(disk.open().replica.text(EPISODE), "青い海\n青い空\n山");
}

/// 開いている間に、端末に残したものがブラウザに消された。
#[test]
fn everything_can_be_written_again() {
    let (_, mut a, _) = tabs("海\n空");
    let mut server = Server::default();
    server.take(&mut a.replica);
    type_text(&mut a.replica, "青い海\n空");
    a.replica.mark_all_dirty();
    let mut disk = Disk::default();
    a.stamp = disk.stamp;
    disk.save(&mut a);
    let b = disk.open();
    assert_eq!(b.replica.confirmed, a.replica.confirmed);
    assert_eq!(b.replica.state(), a.replica.state());
    assert_eq!((b.replica.seq(), &b.replica.lasts), (1, &a.replica.lasts));
}

#[test]
fn the_same_text_does_not_clash() {
    let (mut server, mut a, mut b) = pair("海");
    type_text(&mut a, "青い海");
    type_text(&mut b, "青い海");
    server.take(&mut a);
    server.take(&mut b);
    type_text(&mut b, "青い海だ");
    server.take(&mut b);
    server.take(&mut a);
    assert_eq!((a.state(), &*a.text(EPISODE)), (b.state(), "青い海だ"));
}

/// 容量のために断られたあとで消した文は、順番を待つまとまりがあっても送らない。
#[test]
fn what_was_refused_shrinks_even_with_a_queue() {
    let long = "長い文".repeat(100);
    let (mut server, mut a, mut b) = pair("海\n川");
    type_text(&mut a, &format!("海\n川\n{long}\n{long}"));
    a.outgoing();
    type_text(&mut a, &format!("青い海\n川\n{long}\n{long}"));
    a.close();
    type_text(&mut a, "青い海\n川\n短い文");
    let before = a.state().paragraphs.clone();
    a.unsend(false);
    let texts = |paragraphs: &BTreeMap<Id, Paragraph>| -> Vec<_> {
        paragraphs.values().map(|p| p.text.clone()).collect()
    };
    assert_eq!(texts(&a.state().paragraphs), texts(&before));
    assert!(a.outgoing().unwrap().1.to_bytes().len() < 200);
    while a.is_pending() {
        server.take(&mut a);
    }
    server.give(&mut b);
    assert_eq!(b.text(EPISODE), "青い海\n川\n短い文");
    assert_eq!(a.state(), b.state());
}

/// 容量のために断られたあとで話とバージョンを消すと、その文を送らずに済む。バージョンを残していれば送る。
#[test]
fn what_was_refused_and_deleted_is_not_sent() {
    let (mut server, mut a, mut b) = work();
    let long = "長い文".repeat(100);
    a.edit(11, &[], &long);
    a.outgoing();
    let version = a.keep();
    a.delete(11);
    a.unsend(false);
    let size = |replica: &Replica| replica.sent().map_or(0, |sent| sent.to_bytes().len());
    assert!(size(&a) > long.len());
    assert!(a.state().at_version(version).is_some());
    a.forget(version);
    a.unsend(true);
    a.outgoing();
    assert!(size(&a) < 200);
    settle(&mut server, [&mut a, &mut b]);
    assert!(b.state().erased(11) && b.state().snapshots().count() == 0);
}

/// 3台が同じような文を書き、断られ、戻しても、端末どうしで食い違わない。順番を待つまとまりがあるときに
/// 断られたものを直しても、見え方は変わらない。
#[test]
fn refused_batches_and_the_same_texts_end_in_the_same_state() {
    let mut shrunk = 0;
    for seed in 0..1500_u64 {
        let mut state = seed;
        let mut random = move |below: usize| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize % below
        };
        let mut server = Server::default();
        let mut replicas: Vec<Replica> = (1..=3).map(Replica::new).collect();
        replicas[0].add(EPISODE, Parent::Root);
        let mut shown: Vec<Vec<Line>> = vec![Vec::new(); 3];
        for step in 0..80 {
            let who = random(3);
            let replica = &mut replicas[who];
            replica.set_now(step);
            match random(12) {
                0..=4 => {
                    // ときどき、前に見せていた文から書く。
                    if random(2) > 0 {
                        shown[who] = replica.lines(EPISODE);
                    }
                    let lines = shown[who].iter().map(|line| line.text.to_string());
                    let mut lines: Vec<String> = lines.collect();
                    let at = random(lines.len() + 1);
                    let text = "文".repeat(random(9) + 1);
                    match random(3) {
                        0 => lines.insert(at, text),
                        1 if at < lines.len() => drop(lines.remove(at)),
                        _ if at < lines.len() => lines[at] = text,
                        _ => {}
                    }
                    let lines = lines.join("\n");
                    replica.edit(EPISODE, &shown[who], &lines);
                }
                5 if random(4) == 0 => replica.close(),
                6 if random(20) == 0 => {
                    let locked = replica.state().locked(EPISODE);
                    replica.set(EPISODE, Field::Locked, Some(Value::Flag(!locked)));
                }
                7 => drop(replica.outgoing()),
                8 => {
                    // 断られた。受け取られていたのに、返事が届いていないこともある。
                    // ほかの端末の空の段落だけは、消したものに含まれることがある。
                    let look = |replica: &Replica| -> Vec<String> {
                        let text = replica.text(EPISODE);
                        let lines = text.split('\n').filter(|line| !line.is_empty());
                        lines.map(str::to_owned).collect()
                    };
                    let (before, queued) = (look(replica), replica.has_queue());
                    let size = replica.sent.as_ref().map_or(0, Batch::len);
                    replica.unsend(random(2) == 0);
                    assert!(!queued || look(replica) == before, "種 {seed}");
                    let left = replica.sent.as_ref().map_or(0, Batch::len);
                    shrunk += usize::from(queued && left < size);
                }
                9 => drop(server.give_one(replica)),
                _ => server.push(replica),
            }
        }
        for _ in 0..60 {
            replicas.iter_mut().for_each(|replica| server.take(replica));
        }
        replicas.iter_mut().for_each(|replica| server.give(replica));
        for replica in &replicas {
            assert!(!replica.is_pending(), "種 {seed}");
            assert_eq!(replica.confirmed, replica.view, "種 {seed}");
            assert_eq!(replica.state(), replicas[0].state(), "種 {seed}");
        }
    }
    assert!(shrunk > 5, "{shrunk}");
}

#[test]
fn tabs_and_devices_come_to_the_same_text() {
    for seed in 1..=300u64 {
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut random = |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 33) as usize % below
        };
        let (mut disk, a, b) = tabs("海\n空\n山");
        let mut tabs = [a, b];
        let (mut server, mut other) = (Server::default(), Replica::new(2));
        // もう書き替えない段落。1つも無くならない。
        let mut kept = Vec::new();
        for step in 0..120 {
            let who = random(3);
            let replica = match who {
                2 => &mut other,
                who => &mut tabs[who].replica,
            };
            match random(8) {
                0..=2 => {
                    let text = replica.text(EPISODE);
                    let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
                    let at = random(lines.len());
                    let free = !lines[at].starts_with('残');
                    match random(3) {
                        0 => {
                            kept.push(format!("残{who}-{step}"));
                            lines.insert(at, kept[kept.len() - 1].clone());
                        }
                        1 if free && lines.len() > 1 => drop(lines.remove(at)),
                        _ if free => lines[at] = format!("{who}-{step}"),
                        _ => {}
                    }
                    type_text(replica, &lines.join("\n"));
                }
                3 => drop(server.give_one(replica)),
                4 if who < 2 => {
                    // 送るまとまりを残し終えてから送る。返事が届く前に、画面が閉じることもある。
                    replica.outgoing();
                    disk.save(&mut tabs[who]);
                    if tabs[who].replica.sent().is_some() {
                        server.push(&mut tabs[who].replica);
                    }
                }
                4 => server.take(replica),
                5 | 6 if who < 2 => {
                    let [a, b] = &mut tabs;
                    match who {
                        0 => disk.tell(a, b),
                        _ => disk.tell(b, a),
                    }
                }
                _ if who < 2 && random(3) == 0 => {
                    disk.save(&mut tabs[who]);
                    tabs[who] = disk.open();
                }
                _ => {}
            }
        }
        let [a, b] = &mut tabs;
        disk.tell(a, b);
        disk.tell(b, a);
        for _ in 0..40 {
            server.give(&mut a.replica);
            a.replica.outgoing();
            disk.tell(a, b);
            server.take(&mut a.replica);
            server.take(&mut other);
        }
        server.give(&mut a.replica);
        disk.tell(a, b);
        assert!(!a.replica.is_pending(), "種 {seed}");
        assert_eq!(a.replica.state(), b.replica.state(), "種 {seed}");
        assert_eq!(a.replica.state(), other.state(), "種 {seed}");
        let text = other.text(EPISODE);
        for line in kept {
            assert!(text.contains(&line), "種 {seed}：{line} が無い");
        }
    }
}

/// `text` が、まとまりか部分のどこかに読める形で残っているか。
fn is_left(replica: &Replica, text: &str) -> bool {
    let names = replica.part_names().into_iter();
    let local = ["sent", "closed", "open"].map(String::from);
    let mut parts = names.chain(local).filter_map(|name| replica.part(&name));
    parts.any(|part| {
        let mut windows = part.windows(text.len());
        windows.any(|at| at == text.as_bytes())
    })
}

/// バージョンに残さずに消したものは、どこにも残らない。
#[test]
fn what_is_deleted_is_not_left_anywhere() {
    let (mut server, mut a, mut b) = work();
    a.delete(CHAPTER);
    settle(&mut server, [&mut a, &mut b]);
    for replica in [&a, &b] {
        assert!(
            [CHAPTER, 11, 12]
                .iter()
                .all(|id| replica.state().erased(*id))
        );
        for text in ["海の話", "空の話", "旅立ち"] {
            assert!(!is_left(replica, text), "{text}");
        }
        assert!(replica.has_erased());
    }
    server.compact(&mut a);
    assert!(!a.has_erased());
    assert!(server.parts.values().all(|(_, part)| {
        let part = part.as_deref().unwrap_or_default();
        !part.windows(9).any(|at| at == "海の話".as_bytes())
    }));
    // 控えから戻ったクラウドにも、消したことを伝える。
    b.restart();
    assert!([CHAPTER, 11, 12].iter().all(|id| b.state().erased(*id)));
}

/// 章と話を、3台がでたらめに足し、移し、捨て、戻し、消しても、終わりには同じ中身になる。
#[test]
fn erasing_in_any_order_ends_in_the_same_state() {
    const CHAPTERS: std::ops::Range<Id> = 1..4;
    const FOLDERS: std::ops::Range<Id> = 30..33;
    let mut erased = 0;
    for seed in 0..1500_u64 {
        let mut state = seed;
        let mut random = move |below: usize| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize % below
        };
        let mut server = Server::default();
        let mut replicas: Vec<Replica> = (1..=3).map(|me| Replica::new(me + 100)).collect();
        CHAPTERS.for_each(|id| replicas[0].add(id, Parent::Root));
        let mut undo = None;
        for step in 0..100 {
            let replica = &mut replicas[random(3)];
            replica.set_now(step * 100_000);
            let ids: Vec<Id> = CHAPTERS
                .chain(10..18)
                .chain(FOLDERS)
                .chain(33..36)
                .collect();
            let id = ids[random(ids.len())];
            let place = |chapter: usize| Parent::Node(chapter as Id + CHAPTERS.start);
            let is_episode = (10..18).contains(&id);
            let is_material = id >= FOLDERS.start;
            // フォルダどうしを、互いの中に入れることもある。
            let shelf = |at: usize| match at {
                0 => Parent::Materials,
                at => Parent::Folder(at as Id - 1 + FOLDERS.start),
            };
            let lives = replica.state().place(id).is_some();
            match random(13) {
                0 | 1 if is_episode && !lives => {
                    replica.add(id, place(random(3)));
                }
                0 | 1 if is_material && !lives => {
                    replica.add(id, shelf(random(4)));
                    if FOLDERS.contains(&id) {
                        replica.set(id, Field::Folder, Some(Value::Flag(true)));
                    }
                }
                2 if is_material && lives => {
                    let place = Value::Place(shelf(random(4)), Order::between(None, None));
                    replica.set(id, Field::Place, Some(place));
                }
                2 if is_episode && lives => {
                    let order = Order::between(None, None);
                    let place = Value::Place(place(random(3)), order);
                    replica.set(id, Field::Place, Some(place));
                }
                3 | 4 if is_episode && lives => {
                    let shown = replica.lines(id);
                    replica.edit(id, &shown, &format!("{step}\n{seed}"));
                }
                5 if lives => {
                    let deleted = replica.delete(id).unwrap();
                    if random(2) > 0 {
                        undo = Some(deleted);
                    }
                }
                6 | 7 => {
                    let ids: Vec<Id> = replica.state().snapshots().map(|(id, _)| id).collect();
                    if let Some(version) = ids.get(random(ids.len() + 1)) {
                        replica.restore_version(*version, (random(2) > 0).then_some(id));
                    }
                }
                8 => match undo.take() {
                    Some(deleted) => replica.undelete(deleted),
                    None => drop(replica.keep()),
                },
                9 => {
                    let (parts, count) = replica.take_dirty();
                    replica.saved(count);
                    replica.mark_dirty(parts.into_iter().map(|(name, _)| name));
                    let names = replica.part_names().into_iter();
                    let local = ["meta", "cloud", "sent", "closed", "open"].map(String::from);
                    let names = names.chain(local);
                    let parts = names.filter_map(|name| Some((name.clone(), replica.part(&name)?)));
                    let again = Replica::load(replica.me, parts.collect::<Vec<_>>()).unwrap();
                    assert_eq!(again.state(), replica.state(), "種 {seed}");
                }
                10 => server.compact(replica),
                11 if random(3) == 0 => come_back(&server, replica),
                11 => drop(server.give_one(replica)),
                _ => server.push(replica),
            }
        }
        for _ in 0..60 {
            replicas.iter_mut().for_each(|replica| server.take(replica));
        }
        replicas.iter_mut().for_each(|replica| server.give(replica));
        replicas.push(Replica::new(104));
        server.give(&mut replicas[3]);
        for replica in &replicas {
            let state = replica.state();
            assert_eq!(state, replicas[0].state(), "種 {seed}");
            assert_eq!(replica.confirmed, replica.view, "種 {seed}");
            for (id, paragraph) in &state.paragraphs {
                assert!(!state.erased(paragraph.of), "種 {seed} 段落 {id}");
            }
            erased += CHAPTERS
                .chain(10..18)
                .filter(|id| state.erased(*id))
                .count();
            // どの話も章の中に、どの資料もフォルダの中に見える。
            for parent in state.children().into_keys() {
                let Some(holder) = parent.holder() else {
                    continue;
                };
                assert!(state.place(holder).is_some(), "種 {seed} {parent:?}");
            }
        }
    }
    assert!(erased > 1000, "{erased}");
}
