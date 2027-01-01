//! 作品の章と話と資料。文書の中身から、画面に出す形を作る。

use std::{
    cell::OnceCell,
    collections::{HashMap, HashSet},
};

use egpui::ruby;
use fuminel_core::{Field, Id, Parent, Replica, State};
use gpui::SharedString;

/// 章と話と資料に共通のもの。
#[derive(Clone, PartialEq)]
pub(crate) struct Entry {
    pub id: Id,
    pub title: SharedString,
    /// 本文を書き換えられない。章かフォルダに掛けると、中のものすべてに効く。
    pub locked: bool,
    pub pinned: bool,
}

impl Entry {
    fn new(id: Id, state: &State) -> Self {
        let title = state.text(id, Field::Title).cloned();
        Self {
            id,
            title: title.map(SharedString::from).unwrap_or_default(),
            locked: state.flag(id, Field::Locked),
            pinned: state.flag(id, Field::Pinned),
        }
    }

    /// 一覧に出す名前。付けていなければ、`kind` を付けて「無題の話」のように呼ぶ。
    fn name(&self, kind: &str) -> SharedString {
        match self.title.is_empty() {
            true => format!("無題の{kind}").into(),
            false => self.title.clone(),
        }
    }
}

/// 章と、その中の話。章の外の話は、章の無い、1話だけのものにする。
struct Group {
    chapter: Option<Entry>,
    episodes: Vec<Episode>,
}

/// 目次に並べる、章か話。
pub(crate) struct Line<'a> {
    pub entry: &'a Entry,
    pub name: SharedString,
    pub chapter: bool,
    /// 話が入っている章。章の外の話と、章には無い。
    pub within: Option<Id>,
}

struct Episode {
    entry: Entry,
    text: SharedString,
    /// 本文が変わったかを見分ける番号。
    revision: u64,
    /// ルビを除いた字数。使うときに数え、本文が変わるまで使い回す。
    count: OnceCell<usize>,
}

impl Episode {
    fn count(&self) -> usize {
        let count = || {
            let text = ruby::plain(&self.text);
            text.chars().filter(|c| !c.is_whitespace()).count()
        };
        *self.count.get_or_init(count)
    }
}

/// 自由に書ける資料か、資料を入れるフォルダ。本文は、開いた欄が文書から読む。
#[derive(Clone, PartialEq)]
pub(crate) struct Material {
    pub entry: Entry,
    pub folder: bool,
    /// 入っているフォルダ。
    pub within: Option<Id>,
    /// いくつのフォルダの中にあるか。
    pub depth: usize,
}

impl Material {
    pub fn name(&self) -> SharedString {
        let kind = if self.folder {
            "フォルダ"
        } else {
            "資料"
        };
        self.entry.name(kind)
    }
}

#[derive(Default)]
pub(crate) struct Contents {
    /// 章と、章の外の話を、並び順に。
    groups: Vec<Group>,
    /// 資料とフォルダ。フォルダのすぐ後ろに、その中のものを並べる。
    pub materials: Vec<Material>,
    /// 資料のテンプレート。どの作品でも同じもので、本棚の文書に持つ。
    pub templates: Vec<Material>,
}

impl Contents {
    pub fn new(replica: &Replica) -> Self {
        let mut contents = Self::default();
        contents.update(replica);
        contents
    }

    /// バージョンの中身から作る。
    pub fn of_version(state: &State) -> Self {
        let episode = |id| {
            let lines = state.paragraphs(id).map(|(_, line)| &*line.text);
            Episode {
                entry: Entry::new(id, state),
                text: lines.collect::<Vec<_>>().join("\n").into(),
                revision: 0,
                count: OnceCell::new(),
            }
        };
        let mut contents = Self::default();
        contents.fill(state, episode);
        contents
    }

    /// 文書の中身に合わせる。変わっていない本文は、作り直さない。
    ///
    /// 並びか名前か印が変わったら `true`。本文だけなら `false`。
    pub fn update(&mut self, replica: &Replica) -> bool {
        let state = replica.state();
        let before = std::mem::take(&mut self.groups);
        let mut texts: HashMap<Id, (SharedString, u64, OnceCell<usize>)> = HashMap::new();
        let mut entries = Vec::new();
        for group in before {
            let chapter = group.chapter.as_ref().map(|chapter| chapter.id);
            entries.extend(group.chapter.map(|entry| (true, None, entry)));
            for episode in group.episodes {
                let kept = (episode.text, episode.revision, episode.count);
                texts.insert(episode.entry.id, kept);
                entries.push((false, chapter, episode.entry));
            }
        }
        let episode = |id| {
            let revision = replica.text_revision(id);
            let kept = texts.remove(&id).filter(|(_, at, _)| *at == revision);
            let new = || (replica.text(id).into(), revision, OnceCell::new());
            let (text, revision, count) = kept.unwrap_or_else(new);
            Episode {
                entry: Entry::new(id, state),
                text,
                revision,
                count,
            }
        };
        let before = std::mem::take(&mut self.materials);
        self.fill(state, episode);
        let entries = entries
            .iter()
            .map(|(chapter, within, entry)| (*chapter, *within, entry));
        !self.entries().eq(entries) || self.materials != before
    }

    /// 本棚の文書の、テンプレートに合わせる。変わったら `true`。
    pub fn update_templates(&mut self, shelf: &State) -> bool {
        let ids = shelf.children().remove(&Parent::Materials);
        let templates = ids.into_iter().flatten().map(|id| Material {
            entry: Entry::new(id, shelf),
            folder: false,
            within: None,
            depth: 0,
        });
        let before = std::mem::replace(&mut self.templates, templates.collect());
        self.templates != before
    }

    fn fill(&mut self, state: &State, mut episode: impl FnMut(Id) -> Episode) {
        let children = state.children();
        let of = |parent| children.get(&parent).into_iter().flatten().copied();
        self.groups = of(Parent::Root)
            .map(|id| match state.flag(id, Field::Episode) {
                true => Group {
                    chapter: None,
                    episodes: vec![episode(id)],
                },
                false => Group {
                    chapter: Some(Entry::new(id, state)),
                    episodes: of(Parent::Node(id)).map(&mut episode).collect(),
                },
            })
            .collect();
        let shelf = |within: Option<Id>, depth: usize| {
            let parent = within.map_or(Parent::Materials, Parent::Folder);
            let mut found: Vec<Material> = of(parent)
                .map(|id| Material {
                    entry: Entry::new(id, state),
                    folder: state.flag(id, Field::Folder),
                    within,
                    depth,
                })
                .collect();
            found.reverse();
            found
        };
        // 2台が互いの中に移して輪になったフォルダも、いちばん上に出す。
        let lost = children.keys().filter_map(|parent| match parent {
            Parent::Folder(id) => Some(*id),
            _ => None,
        });
        let mut lost: Vec<Id> = lost.collect();
        let mut left = shelf(None, 0);
        let mut seen = HashSet::new();
        loop {
            while let Some(material) = left.pop() {
                let id = material.entry.id;
                if seen.insert(id) {
                    if material.folder {
                        left.extend(shelf(Some(id), material.depth + 1));
                    }
                    self.materials.push(material);
                }
            }
            let Some(id) = lost.pop() else { break };
            if !seen.contains(&id) {
                left.push(Material {
                    entry: Entry::new(id, state),
                    folder: true,
                    within: None,
                    depth: 0,
                });
            }
        }
    }

    /// すべての章と話を、上から順に。章かどうかと、入っている章を付ける。
    fn entries(&self) -> impl Iterator<Item = (bool, Option<Id>, &Entry)> {
        self.groups.iter().flat_map(|group| {
            let chapter = group.chapter.as_ref();
            let within = chapter.map(|chapter| chapter.id);
            let episodes = group.episodes.iter();
            let episodes = episodes.map(move |episode| (false, within, &episode.entry));
            chapter
                .map(|entry| (true, None, entry))
                .into_iter()
                .chain(episodes)
        })
    }

    /// 目次に並べる章と話を、上から順に。
    pub fn lines(&self) -> impl Iterator<Item = Line<'_>> {
        self.entries().map(|(chapter, within, entry)| Line {
            entry,
            name: entry.name(if chapter { "章" } else { "話" }),
            chapter,
            within,
        })
    }

    /// 話の、名前と本文。
    pub fn episodes(&self) -> impl Iterator<Item = (Id, SharedString, &SharedString)> {
        let episodes = self.groups.iter().flat_map(|group| &group.episodes);
        episodes.map(|episode| {
            let entry = &episode.entry;
            (entry.id, entry.name("話"), &episode.text)
        })
    }

    /// 章の、id と深さと名前。
    pub fn chapters(&self) -> Vec<(Id, usize, SharedString)> {
        let chapters = self.lines().filter(|line| line.chapter);
        chapters.map(|line| (line.entry.id, 0, line.name)).collect()
    }

    /// フォルダの、id と深さと名前。
    pub fn folders(&self) -> Vec<(Id, usize, SharedString)> {
        let folders = self.materials.iter().filter(|material| material.folder);
        let folders = folders.map(|folder| (folder.entry.id, folder.depth, folder.name()));
        folders.collect()
    }

    /// 話と資料の文を、名前を付けて1つにつなげる。
    pub fn plain(&self, replica: &Replica) -> String {
        let episodes = self.episodes().map(|(id, name, _)| (id, name));
        let materials = self.materials.iter().filter(|m| !m.folder);
        let materials = materials.map(|m| (m.entry.id, m.name()));
        let texts = episodes.chain(materials);
        let texts = texts.map(|(id, name)| format!("■ {name}\n\n{}\n", replica.text(id)));
        texts.collect::<Vec<_>>().join("\n")
    }

    /// 話の字数の合計。空白は数えない。
    pub fn count(&self) -> usize {
        let episodes = self.groups.iter().flat_map(|group| &group.episodes);
        episodes.map(Episode::count).sum()
    }

    pub fn entry(&self, id: Id) -> Option<&Entry> {
        let material = || Some(&self.material(id)?.entry);
        let mut entries = self.entries().map(|(.., entry)| entry);
        entries.find(|entry| entry.id == id).or_else(material)
    }

    /// 資料かフォルダかテンプレート。
    pub fn material(&self, id: Id) -> Option<&Material> {
        let mut materials = self.materials.iter().chain(&self.templates);
        materials.find(|material| material.entry.id == id)
    }

    pub fn is_template(&self, id: Id) -> bool {
        self.templates.iter().any(|m| m.entry.id == id)
    }

    /// 資料かテンプレートか。フォルダは入れない。
    pub fn is_material(&self, id: Id) -> bool {
        self.material(id).is_some_and(|material| !material.folder)
    }

    pub fn is_folder(&self, id: Id) -> bool {
        self.material(id).is_some_and(|material| material.folder)
    }

    /// `id` が、`folder` か、その中にあるか。
    pub fn is_under(&self, id: Id, folder: Id) -> bool {
        let up = |id: &Id| self.material(*id)?.within;
        std::iter::successors(Some(id), up).any(|id| id == folder)
    }

    /// 入っている章かフォルダ。いちばん上にあれば `None`。
    pub fn parent(&self, id: Id) -> Option<Id> {
        let mut entries = self.entries();
        match entries.find(|(.., entry)| entry.id == id) {
            Some((_, within, _)) => within,
            None => self.material(id)?.within,
        }
    }

    /// 章かフォルダなら、それ自身。話か資料なら、入っている章かフォルダ。
    pub fn holder(&self, id: Id) -> Option<Id> {
        match self.is_chapter(id) || self.is_folder(id) {
            true => Some(id),
            false => self.parent(id),
        }
    }

    /// 一覧に出す名前。
    pub fn name(&self, id: Id) -> SharedString {
        let mut lines = self.lines();
        let line = lines.find(|line| line.entry.id == id);
        line.map(|line| line.name)
            .or_else(|| self.material(id).map(Material::name))
            .unwrap_or_default()
    }

    pub fn is_chapter(&self, id: Id) -> bool {
        let mut chapters = self
            .groups
            .iter()
            .filter_map(|group| group.chapter.as_ref());
        chapters.any(|chapter| chapter.id == id)
    }

    /// 話か資料の本文を書き換えられない。
    pub fn locked(&self, id: Id) -> bool {
        let mut each = std::iter::successors(Some(id), |id| self.parent(*id));
        each.any(|id| self.entry(id).is_some_and(|entry| entry.locked))
    }

    /// 話が一覧にある。
    pub fn has_episode(&self, id: Id) -> bool {
        self.episodes().any(|(episode, ..)| episode == id)
    }

    /// 話か資料かフォルダが一覧にある。どれも、執筆面に開ける。
    pub fn has(&self, id: Id) -> bool {
        self.has_episode(id) || self.material(id).is_some()
    }
}

#[cfg(test)]
mod tests {
    use fuminel_core::{Order, Value};

    use super::*;

    #[test]
    fn folders_that_hold_each_other_are_still_shown() {
        let mut replica = Replica::new(1);
        let mut add = |id: Id, parent: Parent, folder: bool| {
            replica.add(id, parent);
            replica.set(id, Field::Folder, folder.then_some(Value::Flag(true)));
        };
        add(1, Parent::Materials, false);
        add(2, Parent::Materials, true);
        add(3, Parent::Folder(2), false);
        add(4, Parent::Folder(2), true);
        add(5, Parent::Folder(4), false);
        let look = |replica: &Replica| -> Vec<(Id, usize)> {
            let contents = Contents::new(replica);
            let each = contents.materials.iter().map(|m| (m.entry.id, m.depth));
            each.collect()
        };
        assert_eq!(look(&replica), [(1, 0), (2, 0), (3, 1), (4, 1), (5, 2)]);
        let contents = Contents::new(&replica);
        assert!(contents.is_under(5, 2) && !contents.is_under(2, 4) && contents.has(2));

        let place = Value::Place(Parent::Folder(4), Order::between(None, None));
        replica.set(2, Field::Place, Some(place));
        let mut ids: Vec<Id> = look(&replica).iter().map(|(id, _)| *id).collect();
        ids.sort();
        assert_eq!(ids, [1, 2, 3, 4, 5]);
    }

    #[test]
    fn episodes_outside_chapters_keep_their_place() {
        let mut replica = Replica::new(1);
        replica.add(1, Parent::Root);
        replica.add(11, Parent::Node(1));
        replica.add(2, Parent::Root);
        replica.set(2, Field::Episode, Some(Value::Flag(true)));
        replica.add(3, Parent::Root);
        replica.add(31, Parent::Node(3));
        let mut contents = Contents::new(&replica);
        let look = |contents: &Contents| -> Vec<(Id, String, Option<Id>)> {
            let lines = contents.lines();
            let lines = lines.map(|line| (line.entry.id, line.name.to_string(), line.within));
            lines.collect()
        };
        let line = |id, name: &str, within| (id, name.to_owned(), within);
        let before = [
            line(1, "無題の章", None),
            line(11, "無題の話", Some(1)),
            line(2, "無題の話", None),
            line(3, "無題の章", None),
            line(31, "無題の話", Some(3)),
        ];
        assert_eq!(look(&contents), before);
        assert!(contents.has_episode(2) && !contents.is_chapter(2));

        // 章の終わりから、そのすぐ後ろの、章の外へ。並びは同じでも、変わったと分かる。
        replica.set(11, Field::Episode, Some(Value::Flag(true)));
        replica.put(11, Parent::Root, fuminel_core::Spot::After(1));
        assert!(contents.update(&replica));
        assert_eq!(look(&contents)[1], line(11, "無題の話", None));
    }
}
