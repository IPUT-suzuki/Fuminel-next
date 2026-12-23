use super::*;
use crate::Mirror;

const EPISODE: Id = 10;

/// サーバーの代わり。届いた順に番号を付けて、みんなに配る。
#[derive(Default)]
struct Server(Vec<(Id, Batch)>);

impl Server {
    fn take(&mut self, replica: &mut Replica) {
        self.give(replica);
        if let Some(batch) = replica.outgoing().cloned() {
            self.0.push((replica.me, batch));
        }
        self.give(replica);
    }

    /// まだ届いていない変更を、すべて届ける。
    fn give(&self, replica: &mut Replica) {
        while self.give_one(replica) {}
    }

    fn give_one(&self, replica: &mut Replica) -> bool {
        let seq = replica.seq() + 1;
        match self.0.get(seq as usize - 1) {
            None => false,
            Some((by, _)) if *by == replica.me => {
                replica.acknowledge(seq);
                true
            }
            Some((by, batch)) => {
                replica.receive(batch, *by, seq);
                true
            }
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
    let mut replica = Replica::new(1);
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
        replica.settle();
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
        replicas[0].add(EPISODE, Parent::Root);
        for step in 0..120 {
            let who = random(3);
            let replica = &mut replicas[who];
            match random(12) {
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
                    // 版が2つある段落を消すと、もう片方の版が出る。選んだ版が消されていたときも同じ。
                    let split = replica.split().next().is_some() || replica.open.chooses();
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
                _ => {
                    // 送ったあと、番号が決まるまでの間に書くことがある。
                    let sent = server
                        .0
                        .iter()
                        .skip(replica.seq() as usize)
                        .any(|(by, _)| *by == replica.me);
                    if !sent && let Some(batch) = replica.outgoing().cloned() {
                        server.0.push((replica.me, batch));
                    }
                }
            }
        }
        for _ in 0..3 {
            replicas.iter_mut().for_each(|replica| {
                server.give(replica);
                server.take(replica);
            });
        }
        replicas.iter_mut().for_each(|replica| server.give(replica));
        for replica in &replicas {
            assert_eq!(replica.state(), replicas[0].state(), "種 {seed}");
            assert_eq!(replica.confirmed, replica.view, "種 {seed}");
        }
    }
}
