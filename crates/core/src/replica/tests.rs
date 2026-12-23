use super::*;
use crate::Mirror;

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

fn versions(replica: &Replica) -> Vec<Vec<&str>> {
    let paragraphs = replica.state().paragraphs(EPISODE);
    paragraphs
        .map(|(_, p)| {
            p.versions
                .iter()
                .map(|v| v.text.as_deref().unwrap_or("無"))
                .collect()
        })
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
    assert_eq!(a.split().count(), 0);
}

#[test]
fn the_same_paragraph_keeps_both_and_each_goes_on_writing() {
    let (mut server, mut a, mut b) = pair("海");
    type_text(&mut a, "青い海");
    type_text(&mut b, "赤い海");
    server.take(&mut a);
    server.take(&mut b);
    // それぞれ、自分が書いた版を見続けて、その続きを書く。
    type_text(&mut b, "赤い海だ");
    type_text(&mut a, "青い海だ");
    server.take(&mut b);
    server.take(&mut a);
    server.give(&mut b);
    assert_eq!(
        (&*a.text(EPISODE), &*b.text(EPISODE)),
        ("青い海だ", "赤い海だ")
    );
    assert_eq!(versions(&a), [["青い海だ", "赤い海だ"]]);
    assert_eq!(a.state(), b.state());

    let (id, paragraph) = b.split().next().unwrap();
    let keep = paragraph.versions[1].seq;
    b.choose(id, keep);
    assert_eq!(b.split().count(), 0);
    server.take(&mut b);
    server.give(&mut a);
    assert_eq!(a.text(EPISODE), "赤い海だ");
    let scraps: Vec<_> = a.state().scraps().map(|(_, scrap)| &*scrap.text).collect();
    assert_eq!(scraps, ["青い海だ"]);
}

#[test]
fn what_was_written_after_the_choice_is_not_thrown_away() {
    let (mut server, mut a, mut b) = pair("海");
    type_text(&mut a, "青い海");
    type_text(&mut b, "赤い海");
    server.take(&mut a);
    server.take(&mut b);
    server.give(&mut a);
    let (id, paragraph) = a.split().next().unwrap();
    let keep = paragraph.versions[0].seq;
    type_text(&mut b, "赤い海と空");
    server.take(&mut b);
    a.choose(id, keep);
    server.take(&mut a);
    assert_eq!(versions(&a), [["青い海", "赤い海と空"]]);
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
fn a_locked_text_is_kept_and_late_writing_is_put_beside_it() {
    let (mut server, mut a, mut b) = pair("海\n空");
    a.set(EPISODE, Field::Locked, Some(Value::Flag(true)));
    type_text(&mut b, "青い海");
    type_text(&mut b, "青い海\n川");
    server.take(&mut a);
    server.take(&mut b);
    server.give(&mut a);
    for replica in [&a, &b] {
        assert_eq!(replica.text(EPISODE), "海\n空");
        assert_eq!(versions(replica)[0], ["海", "青い海"]);
    }
    // ロックの前に送った分は、そのまま入る。
    let (mut server, mut a, mut b) = pair("海");
    type_text(&mut b, "青い海");
    server.take(&mut b);
    a.set(EPISODE, Field::Locked, Some(Value::Flag(true)));
    server.take(&mut a);
    assert_eq!(versions(&a), [["青い海"]]);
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
    assert_eq!(versions(&b), [vec!["青い海", "赤い海"], vec!["空と山"]]);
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
                0..=4 if !replica.state().locked(EPISODE) => {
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
                    // 版が2つある段落を消すと、もう片方の版が出る。確定した中身にだけ2つあるときや、
                    // 選んだ版がもう無かったときも同じ。
                    let ops = || replica.open.ops.iter().map(key);
                    let split = replica.split().next().is_some()
                        || replica
                            .confirmed
                            .paragraphs
                            .values()
                            .any(Paragraph::is_split)
                        || ops().collect::<BTreeSet<_>>().len() < ops().count();
                    type_text(replica, &text);
                    assert!(split || replica.text(EPISODE) == text, "種 {seed}");
                }
                5 => {
                    let split = replica.split().next();
                    if let Some((id, keep)) =
                        split.map(|(id, p)| (id, p.versions[random(p.versions.len())].seq))
                    {
                        replica.choose(id, keep);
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
                    for (name, bytes) in replica.take_dirty() {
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
        for _ in 0..3 {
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

/// クラウドにつなぐ前に書いたものは、つないだときにすべて送る。
#[test]
fn what_was_written_before_the_cloud_is_sent() {
    let mut old = Replica::new(1);
    old.add(EPISODE, Parent::Root);
    type_text(&mut old, "海\n空");
    old.set(EPISODE, Field::Locked, Some(Value::Flag(true)));
    let mut disk: BTreeMap<_, _> = BTreeMap::new();
    let batch = std::mem::take(&mut old.open);
    old.confirm(&batch, 1, 1);
    for (name, bytes) in old.take_dirty() {
        if let Some(bytes) = bytes.filter(|_| !matches!(&*name, "lasts" | "cloud")) {
            disk.insert(name, bytes);
        }
    }
    let mut new = Replica::load(1, disk).unwrap();
    let (mut server, mut other) = (Server::default(), Replica::new(2));
    assert_eq!((new.seq(), new.is_pending()), (0, true));
    server.take(&mut new);
    server.give(&mut other);
    assert_eq!(other.text(EPISODE), "海\n空");
    assert!(other.state().locked(EPISODE));
    assert_eq!(other.split().count(), 0);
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

/// クラウドの中身が、控えから前の状態に戻った。端末にあるものを送り直して、元に戻す。
#[test]
fn a_cloud_that_went_back_is_filled_again() {
    let (mut server, mut a, mut b) = pair("海");
    type_text(&mut a, "青い海");
    type_text(&mut b, "赤い海");
    server.take(&mut a);
    server.take(&mut b);
    let (id, keep) = b
        .split()
        .map(|(id, p)| (id, p.versions[0].seq))
        .next()
        .unwrap();
    b.choose(id, keep);
    server.take(&mut b);
    server.give(&mut a);
    type_text(&mut a, "青い海\n空");
    server.take(&mut a);
    server.give(&mut b);
    server.log.truncate(1);
    type_text(&mut a, "青い海\n空\n山");
    for replica in [&mut a, &mut b] {
        replica.restart();
        server.take(replica);
        server.take(replica);
    }
    server.give(&mut a);
    assert_eq!(a.state(), b.state());
    assert_eq!(a.lines(EPISODE).len(), 3);
    let texts: Vec<_> = a.state().scraps().map(|(_, scrap)| &*scrap.text).collect();
    assert!(texts.contains(&"赤い海"));
    let kept = versions(&a).concat();
    for text in ["青い海", "空", "山"] {
        assert!(kept.contains(&text));
    }
}
