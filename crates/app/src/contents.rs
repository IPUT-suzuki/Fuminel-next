//! 作品の章と話と資料。文書の中身から、画面に出す形を作る。

use std::{
    cell::OnceCell,
    collections::{HashMap, HashSet},
};

use fuminel_core::{Field, Id, Parent, Replica, State};
use gpui::SharedString;

/// 章と話と資料に共通のもの。
#[derive(Clone, PartialEq)]
pub(crate) struct Entry {
    pub id: Id,
    pub title: SharedString,
    /// 本文を書き換えられない。章に掛けると、中の話すべてに効く。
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
}

pub(crate) struct Chapter {
    pub entry: Entry,
    pub episodes: Vec<Episode>,
}

pub(crate) struct Episode {
    pub entry: Entry,
    pub text: SharedString,
    /// 本文が変わったかを見分ける番号。
    revision: u64,
    /// 字数。使うときに数え、本文が変わるまで使い回す。
    count: OnceCell<usize>,
}

impl Episode {
    fn count(&self) -> usize {
        let count = || self.text.chars().filter(|c| !c.is_whitespace()).count();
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
        match (self.entry.title.is_empty(), self.folder) {
            (true, true) => "無題のフォルダ".into(),
            (true, false) => "無題の資料".into(),
            _ => self.entry.title.clone(),
        }
    }
}

/// 名前を付けていなければ、並び順の番号で呼ぶ。
pub(crate) fn chapter_name(index: usize, chapter: &Chapter) -> SharedString {
    name(&chapter.entry.title, index, "章")
}

/// 話の番号は、章をまたいで続ける。
pub(crate) fn episode_name(index: usize, episode: &Episode) -> SharedString {
    name(&episode.entry.title, index, "話")
}

fn name(title: &SharedString, index: usize, unit: &str) -> SharedString {
    if title.is_empty() {
        format!("第{}{unit}", index + 1).into()
    } else {
        title.clone()
    }
}

#[derive(Default)]
pub(crate) struct Contents {
    pub chapters: Vec<Chapter>,
    /// 資料とフォルダ。フォルダのすぐ後ろに、その中のものを並べる。同じ所では、フォルダを先に、足した順に並べる。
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
        let before = std::mem::take(&mut self.chapters);
        let mut texts: HashMap<Id, (SharedString, u64, OnceCell<usize>)> = HashMap::new();
        let mut entries = Vec::new();
        for chapter in before {
            entries.push(chapter.entry);
            for episode in chapter.episodes {
                let kept = (episode.text, episode.revision, episode.count);
                texts.insert(episode.entry.id, kept);
                entries.push(episode.entry);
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
        !self.entries().eq(&entries) || self.materials != before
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
        self.chapters = of(Parent::Root)
            .map(|id| Chapter {
                entry: Entry::new(id, state),
                episodes: of(Parent::Node(id)).map(&mut episode).collect(),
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
            found.sort_by_key(|material| !material.folder);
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

    /// すべての章と話を、上から順に。
    fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.chapters.iter().flat_map(|chapter| {
            let episodes = chapter.episodes.iter().map(|episode| &episode.entry);
            std::iter::once(&chapter.entry).chain(episodes)
        })
    }

    /// 話の、名前と本文。
    pub fn episodes(&self) -> impl Iterator<Item = (Id, SharedString, &SharedString)> {
        let episodes = self.chapters.iter().flat_map(|c| &c.episodes).enumerate();
        episodes.map(|(index, episode)| {
            let name = episode_name(index, episode);
            (episode.entry.id, name, &episode.text)
        })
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
        let episodes = self.chapters.iter().flat_map(|c| &c.episodes);
        episodes.map(Episode::count).sum()
    }

    pub fn entry(&self, id: Id) -> Option<&Entry> {
        let material = || Some(&self.material(id)?.entry);
        self.entries()
            .find(|entry| entry.id == id)
            .or_else(material)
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

    /// 一覧に出す名前。
    pub fn name(&self, id: Id) -> SharedString {
        let chapter = self
            .chapters
            .iter()
            .enumerate()
            .find(|(_, chapter)| chapter.entry.id == id)
            .map(|(index, chapter)| chapter_name(index, chapter));
        let episode = || {
            self.episodes()
                .find(|(episode, ..)| *episode == id)
                .map(|(_, name, _)| name)
        };
        let material = || self.material(id).map(Material::name);
        chapter
            .or_else(episode)
            .or_else(material)
            .unwrap_or_default()
    }

    /// 話の本文を書き換えられない。
    pub fn locked(&self, id: Id) -> bool {
        self.chapters.iter().any(|chapter| {
            let mut episodes = chapter.episodes.iter();
            episodes.any(|e| e.entry.id == id && (e.entry.locked || chapter.entry.locked))
        })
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
        assert_eq!(look(&replica), [(2, 0), (4, 1), (5, 2), (3, 1), (1, 0)]);
        let contents = Contents::new(&replica);
        assert!(contents.is_under(5, 2) && !contents.is_under(2, 4) && contents.has(2));

        let place = Value::Place(Parent::Folder(4), Order::between(None, None));
        replica.set(2, Field::Place, Some(place));
        let mut ids: Vec<Id> = look(&replica).iter().map(|(id, _)| *id).collect();
        ids.sort();
        assert_eq!(ids, [1, 2, 3, 4, 5]);
    }
}
