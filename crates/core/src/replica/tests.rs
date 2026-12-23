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
    for (name, bytes) in old.take_dirty().0 {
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
        assert_eq!(b.split().count(), 0);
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

/// 選んでいない版、ロックした本文、ゴミ箱を、いまの見え方のまま送り直す。何度直しても増えない。
#[test]
fn a_restart_keeps_every_version_and_what_is_shown() {
    let look = |replica: &Replica| {
        let mut versions = versions(replica);
        versions.iter_mut().for_each(|versions| versions.sort());
        let versions: Vec<Vec<String>> = versions
            .iter()
            .map(|versions| versions.iter().map(|text| text.to_string()).collect())
            .collect();
        let mut scraps: Vec<_> = replica.state().scraps().map(|(_, s)| s.clone()).collect();
        scraps.sort_by(|a, b| a.text.cmp(&b.text));
        (replica.text(EPISODE), versions, scraps)
    };
    for (locked, unlocked_later) in [(false, false), (true, false), (true, true)] {
        let (mut server, mut a, mut b) = pair("海\n空");
        type_text(&mut a, "青い海\n空");
        type_text(&mut b, "赤い海\n空");
        server.take(&mut a);
        server.take(&mut b);
        server.give(&mut a);
        let (id, keep) = a
            .split()
            .map(|(id, p)| (id, p.versions[0].seq))
            .next()
            .unwrap();
        a.choose(id, keep);
        type_text(&mut a, "青い海\n夜の空");
        if locked {
            a.set(EPISODE, Field::Locked, Some(Value::Flag(true)));
        }
        server.take(&mut a);
        type_text(&mut b, "赤い海\n朝の空\n川");
        server.take(&mut b);
        server.give(&mut a);
        if unlocked_later {
            a.set(EPISODE, Field::Locked, None);
        }
        for replica in [&mut a, &mut b] {
            let (before, is_locked) = (look(replica), replica.state().locked(EPISODE));
            for _ in 0..3 {
                replica.restart();
                let mut server = Server::default();
                while replica.is_pending() {
                    server.take(replica);
                }
                let after = look(replica);
                // ロックを外したあとの「段落が無い」という版は、選ぶ前でも文のほうが見える。
                if is_locked || !locked {
                    assert_eq!(after.0, before.0);
                }
                assert_eq!((after.1, after.2), (before.1.clone(), before.2.clone()));
                assert_eq!(replica.state().locked(EPISODE), is_locked);
            }
        }
    }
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
    assert_eq!(a.replica.split().count(), 0);
}

#[test]
fn the_same_paragraph_in_two_tabs_is_not_lost() {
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
    assert_eq!(versions(&b.replica), [["青い海", "赤い海"]]);
    // 消すのと書くのがぶつかったら、書いたほうを残す。
    let (mut disk, mut a, mut b) = tabs("海\n空");
    type_text(&mut a.replica, "海");
    type_text(&mut b.replica, "海\n青空");
    disk.tell(&mut a, &mut b);
    assert_eq!(b.replica.text(EPISODE), "海\n青空");
}

/// 変換の途中の画面は、ほかの画面が書いた文をまだ見せていない。
#[test]
fn a_composing_tab_does_not_write_over_the_other_tab() {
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
            assert_eq!(versions(&tab.replica), [["青い海", "赤い海だ"]]);
        }
    }
}

/// つながっていない間に、3つの画面が同じ段落を書いても、どれも選べる。
#[test]
fn tabs_that_wrote_the_same_paragraph_offline_keep_every_version() {
    let (mut disk, mut a, mut b) = tabs("海");
    let mut c = disk.open();
    let mut server = Server::default();
    server.take(&mut a.replica);
    disk.tell(&mut a, &mut b);
    disk.reload(&mut c);
    for (tab, text) in [(&mut a, "青い海"), (&mut b, "赤い海"), (&mut c, "黒い海")] {
        type_text(&mut tab.replica, text);
        disk.save(tab);
    }
    let mut tab = disk.open();
    let all = ["青い海", "赤い海", "黒い海"];
    assert_eq!(versions(&tab.replica), [all]);
    let mut other = Replica::new(2);
    while tab.replica.is_pending() {
        assert_eq!(versions(&tab.replica), [all]);
        server.take(&mut tab.replica);
        disk.save(&mut tab);
        tab = disk.open();
    }
    server.give(&mut other);
    assert_eq!(versions(&other), [all]);
    assert_eq!(other.state(), tab.replica.state());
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
    c.replica.restore(9, &draft, []).unwrap();
    assert_eq!(count(&c), 21);
    disk.save(&mut b);
    let mut c = disk.open();
    c.replica.restore(9, &draft, []).unwrap();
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
    b.replica.restore(9, &draft, []).unwrap();
    assert_eq!(b.replica.text(EPISODE), "海と空\n山");
    // 2つの画面が同じ控えを戻しても、増えない。
    let mut c = disk.open();
    c.replica.restore(9, &draft, []).unwrap();
    disk.save(&mut b);
    disk.save(&mut c);
    assert_eq!(versions(&disk.open().replica), [["海と空"], ["山"]]);
    // 残っていたものは飛ばす。そのあとでほかの画面が書き替えていても、古い文は戻らない。
    let (mut disk, mut d, _) = tabs("海");
    for (name, bytes) in parts {
        disk.parts.extend(bytes.map(|bytes| (name, bytes)));
    }
    disk.reload(&mut d);
    type_text(&mut d.replica, "川");
    d.replica.restore(9, &draft, []).unwrap();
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
        assert_eq!(tab.replica.restore(9, &draft, []), Some((2, true)));
        assert_eq!(tab.replica.restore(9, &draft, []), Some((2, false)));
    }
    // 控えたものは、続きを書いても書き替わらない。
    type_text(&mut a.replica, "海と空と山");
    add(&mut a, 5);
    disk.save(&mut b);
    disk.save(&mut c);
    assert_eq!(count(&disk.open()), 10);
    let draft = a.replica.draft().unwrap();
    let mut d = disk.open();
    assert_eq!(d.replica.restore(9, &draft, []), Some((2, true)));
    disk.save(&mut d);
    disk.save(&mut a);
    disk.reload(&mut b);
    for tab in [&a, &b, &disk.open()] {
        assert_eq!(versions(&tab.replica), [["海と空と山"]]);
        assert_eq!(count(tab), 15);
    }
    assert_eq!(disk.open().replica.restore(9, &draft, []), Some((0, false)));
}

/// ほかの画面が引き取った分だけを残しても、自分の番号は戻らず、そのあとに書いたものが消えない。
#[test]
fn a_mark_that_is_behind_does_not_turn_the_count_back() {
    let (mut disk, mut a, mut b) = tabs("海\n空");
    type_text(&mut a.replica, "青い海\n空");
    let draft = a.replica.draft().unwrap();
    b.replica.restore(9, &draft, []).unwrap();
    type_text(&mut a.replica, "青い海\n青い空");
    disk.tell(&mut b, &mut a);
    disk.tell(&mut a, &mut b);
    type_text(&mut a.replica, "青い海\n青い空\n山");
    disk.tell(&mut b, &mut a);
    disk.reload(&mut a);
    disk.save(&mut a);
    assert_eq!(disk.open().replica.text(EPISODE), "青い海\n青い空\n山");
}

/// 前の Fuminel が書いた控えと印も読む。終わりの変更は、控えたあとで書き足されていることがある。
#[test]
fn a_draft_of_the_old_fuminel_is_read() {
    const OLD: Id = 5;
    let (mut disk, mut a, _) = tabs("海\n空");
    let mut draft = |first: u64, texts: &[&str]| {
        for text in texts {
            type_text(&mut a.replica, text);
            // 1つにまとめない。
            a.replica.draft();
        }
        let unsaved = a.replica.unsaved.iter();
        let unsaved: Vec<_> = unsaved.map(|each| (&each.op, &each.seen)).collect();
        [&first.to_be_bytes()[..], &pack(&unsaved)].concat()
    };
    let mark = |count: u64| {
        let name = format!("{MARK}{OLD:016x}");
        [(name, count.to_be_bytes().to_vec())]
    };
    let one = draft(3, &["青い海\n空", "青い海\n青い空"]);
    let two = draft(3, &["青い海\n青い空と山"]);
    // すべて残っていれば、重ねない。1つ残っていれば、2つ目からを重ねる。
    let mut b = disk.open();
    assert_eq!(b.replica.restore(OLD, &one, mark(5)), Some((0, false)));
    assert_eq!(b.replica.restore(OLD, &one, mark(4)), Some((1, true)));
    assert_eq!(b.replica.text(EPISODE), "海\n青い空");
    // 引き取ったという前の印は、どこまでかを言っていないので、すべて重ねる。
    let mut b = disk.open();
    assert_eq!(
        b.replica.restore(OLD, &one, mark(u64::MAX)),
        Some((2, true))
    );
    disk.save(&mut b);
    let mut b = disk.open();
    assert_eq!(b.replica.restore(OLD, &two, []), Some((2, true)));
    disk.save(&mut b);
    assert_eq!(disk.open().replica.text(EPISODE), "青い海\n青い空と山");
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
fn versions_with_the_same_text_become_one() {
    let (mut server, mut a, mut b) = pair("海");
    type_text(&mut a, "青い海");
    type_text(&mut b, "赤い海");
    server.take(&mut a);
    server.take(&mut b);
    type_text(&mut b, "青い海");
    assert_eq!(versions(&b), [["青い海"]]);
    server.take(&mut b);
    server.take(&mut a);
    assert_eq!(a.state(), b.state());
    assert_eq!(a.split().count(), 0);
    // まとめる前に、もう片方が書き進めていたら、どちらも残す。
    let (mut server, mut a, mut b) = pair("海");
    type_text(&mut a, "青い海");
    type_text(&mut b, "赤い海");
    server.take(&mut a);
    server.take(&mut b);
    server.give(&mut a);
    type_text(&mut b, "青い海");
    type_text(&mut a, "青い海だ");
    server.take(&mut a);
    server.take(&mut b);
    server.take(&mut a);
    assert_eq!(a.state(), b.state());
    assert_eq!(versions(&a), [["青い海だ", "青い海"]]);
}

/// 容量のために断られたあとで消した文は、順番を待つまとまりがあっても送らない。
#[test]
fn what_was_refused_shrinks_even_with_a_queue() {
    let long = "長い文".repeat(100);
    let (mut server, mut a, mut b) = pair("海\n川");
    type_text(&mut a, &format!("海\n川\n{long}\n{long}"));
    a.outgoing();
    type_text(&mut a, &format!("青い海\n川\n{long}\n{long}"));
    // 変換の途中だった欄が、前に見せていた文を書き替える。
    let old = Line {
        text: "海".into(),
        ..a.lines(EPISODE)[0].clone()
    };
    a.write_line(EPISODE, &old, Some("赤い海".into()));
    assert!(a.has_queue());
    let shown = a.lines(EPISODE);
    a.write_line(EPISODE, &shown[2], None);
    a.write_line(EPISODE, &shown[3], Some("短い文".into()));
    let before: Vec<Vec<String>> = versions(&a)
        .iter()
        .map(|versions| versions.iter().map(|text| text.to_string()).collect())
        .collect();
    a.unsend();
    assert_eq!(versions(&a), before);
    assert!(a.outgoing().unwrap().1.to_bytes().len() < 200);
    while a.is_pending() {
        server.take(&mut a);
    }
    server.give(&mut b);
    assert_eq!(versions(&b), before);
    assert_eq!(a.state(), b.state());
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
        for _ in 0..80 {
            let who = random(3);
            let replica = &mut replicas[who];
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
                5 => {
                    let split = replica.split().next();
                    if let Some((id, keep)) =
                        split.map(|(id, p)| (id, p.versions[random(p.versions.len())].seq))
                    {
                        replica.choose(id, keep);
                    }
                }
                6 if random(20) == 0 => {
                    let locked = replica.state().locked(EPISODE);
                    replica.set(EPISODE, Field::Locked, Some(Value::Flag(!locked)));
                }
                7 => drop(replica.outgoing()),
                8 => {
                    // 断られた。受け取られていたのに、返事が届いていないこともある。
                    let look = |replica: &Replica| {
                        let versions = versions(replica).into_iter();
                        let own = |versions: Vec<&str>| versions.concat() + &versions.join("、");
                        versions.map(own).collect::<Vec<_>>()
                    };
                    let (before, queued) = (look(replica), replica.has_queue());
                    let size = replica.sent.as_ref().map_or(0, Batch::len);
                    replica.unsend();
                    assert!(!queued || look(replica) == before, "種 {seed}");
                    let left = replica.sent.as_ref().map_or(0, Batch::len);
                    shrunk += usize::from(queued && left < size);
                }
                9 => drop(server.give_one(replica)),
                _ => server.push(replica),
            }
        }
        for _ in 0..12 {
            replicas.iter_mut().for_each(|replica| server.take(replica));
        }
        replicas.iter_mut().for_each(|replica| server.give(replica));
        for replica in &replicas {
            assert!(!replica.is_pending(), "種 {seed}");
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

fn trash(replica: &mut Replica, id: Id) {
    replica.set(id, Field::Trashed, Some(Value::Text("名前".into())));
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

#[test]
fn only_what_is_in_the_trash_is_erased() {
    const CHAPTER: Id = 1;
    let (mut server, mut a, mut b) = pair("消す文");
    a.add(CHAPTER, Parent::Root);
    a.add(11, Parent::Node(CHAPTER));
    a.edit(11, &[], "章の話");
    assert!(!a.erase(EPISODE));
    trash(&mut a, EPISODE);
    trash(&mut a, CHAPTER);
    server.take(&mut a);
    server.take(&mut b);

    assert!(a.erase(EPISODE) && a.erase(CHAPTER));
    // 離れていた端末が、消したものに書いていた。
    type_text(&mut b, "あとから書いた文");
    for replica in [&mut a, &mut b] {
        server.take(replica);
    }
    server.take(&mut a);
    for replica in [&mut a, &mut b] {
        assert_eq!(replica.state().children().len(), 0);
        assert!(
            [EPISODE, CHAPTER, 11]
                .iter()
                .all(|id| replica.state().erased(*id))
        );
        for text in ["消す文", "章の話", "あとから書いた文", "名前"] {
            assert!(!is_left(replica, text), "{text}");
        }
        assert!(replica.has_erased());
    }
    server.compact(&mut a);
    assert!(!a.has_erased());
    assert!(server.parts.values().all(|(_, part)| {
        let part = part.as_deref().unwrap_or_default();
        !part.windows(9).any(|at| at == "消す文".as_bytes())
    }));
    // 控えから戻ったクラウドにも、消したことを伝える。
    b.restart();
    assert!(
        [EPISODE, CHAPTER, 11]
            .iter()
            .all(|id| b.state().erased(*id))
    );
}

#[test]
fn a_dropped_scrap_does_not_come_back() {
    let (mut server, mut a, mut b) = pair("海");
    type_text(&mut a, "空");
    type_text(&mut b, "山");
    server.take(&mut a);
    server.take(&mut b);
    let (id, keep) = b
        .split()
        .map(|(id, p)| (id, p.versions[0].seq))
        .next()
        .unwrap();
    b.choose(id, keep);
    let scrap = b.state().scraps().next().unwrap().0;
    b.drop_scrap(scrap);
    assert_eq!(b.state().scraps().count(), 0);
    server.take(&mut b);
    server.take(&mut a);
    assert_eq!((a.state().scraps().count(), a.state()), (0, b.state()));
    assert!(!is_left(&a, "山") && !is_left(&b, "山"));
}

#[test]
fn a_refused_batch_goes_out_with_what_was_erased_later() {
    let (mut server, mut a, mut b) = pair("海");
    trash(&mut a, EPISODE);
    server.take(&mut a);
    a.add(20, Parent::Root);
    a.edit(20, &[], "大きい文");
    trash(&mut a, 20);
    // 容量のために断られた。
    a.outgoing();
    assert!(a.erase(20) && a.erase(EPISODE));
    a.unsend();
    let (_, batch) = a.outgoing().unwrap();
    assert!(!batch.ops.iter().any(|op| matches!(op, Op::Write { .. })));
    server.take(&mut a);
    server.take(&mut b);
    assert!(!a.is_pending() && a.state() == b.state());
    assert!(b.state().erased(20) && b.state().erased(EPISODE));
}

/// 章と話を、3台がでたらめに足し、移し、捨て、戻し、消しても、終わりには同じ中身になる。
#[test]
fn erasing_in_any_order_ends_in_the_same_state() {
    const CHAPTERS: std::ops::Range<Id> = 1..4;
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
        for step in 0..100 {
            let replica = &mut replicas[random(3)];
            let ids: Vec<Id> = CHAPTERS.chain(10..18).collect();
            let id = ids[random(ids.len())];
            let place = |chapter: usize| Parent::Node(chapter as Id + CHAPTERS.start);
            let is_episode = !CHAPTERS.contains(&id);
            let lives = replica.state().place(id).is_some();
            match random(13) {
                0 | 1 if is_episode && !lives => {
                    replica.add(id, place(random(3)));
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
                5 | 6 if lives => trash(replica, id),
                7 if lives => replica.set(id, Field::Trashed, None),
                8 => drop(replica.erase(id)),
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
                11 => drop(server.give_one(replica)),
                _ => server.push(replica),
            }
        }
        for _ in 0..3 {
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
            // どの話も、章の中に見える。
            for parent in state.children().into_keys() {
                let Parent::Node(chapter) = parent else {
                    continue;
                };
                assert!(state.place(chapter).is_some(), "種 {seed} 章 {chapter}");
            }
        }
    }
    assert!(erased > 1000, "{erased}");
}
