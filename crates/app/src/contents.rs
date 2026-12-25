//! 作品の章と話と資料。文書の中身から、画面に出す形を作る。

use std::{cell::OnceCell, collections::HashMap};

use fuminel_core::{Field, Id, Parent, Replica, State};
use gpui::SharedString;

/// 章と話と資料に共通のもの。
#[derive(PartialEq)]
pub(crate) struct Entry {
    pub id: Id,
    pub title: SharedString,
    /// 本文を書き換えられない。章に掛けると、中の話すべてに効く。
    pub locked: bool,
    /// 通読のときに出さない。通読は、まだ無い。
    pub hidden: bool,
    pub pinned: bool,
}

impl Entry {
    fn new(id: Id, state: &State) -> Self {
        let title = state.text(id, Field::Title).cloned();
        Self {
            id,
            title: title.map(SharedString::from).unwrap_or_default(),
            locked: state.flag(id, Field::Locked),
            hidden: state.flag(id, Field::Hidden),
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

/// 題と本文だけの、自由に書けるもの。本文は、開いた欄が文書から読む。
#[derive(PartialEq)]
pub(crate) struct Material {
    pub entry: Entry,
    /// 入っているカテゴリ。空なら、どこにも入っていない。
    pub category: SharedString,
}

impl Material {
    pub fn name(&self) -> SharedString {
        if self.entry.title.is_empty() {
            "無題の資料".into()
        } else {
            self.entry.title.clone()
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
    /// 足した順に並べる。
    pub materials: Vec<Material>,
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

    fn fill(&mut self, state: &State, mut episode: impl FnMut(Id) -> Episode) {
        let children = state.children();
        let of = |parent| children.get(&parent).into_iter().flatten().copied();
        self.chapters = of(Parent::Root)
            .map(|id| Chapter {
                entry: Entry::new(id, state),
                episodes: of(Parent::Node(id)).map(&mut episode).collect(),
            })
            .collect();
        let materials = of(Parent::Materials).map(|id| {
            let category = state.text(id, Field::Category).cloned();
            Material {
                entry: Entry::new(id, state),
                category: category.map(SharedString::from).unwrap_or_default(),
            }
        });
        self.materials = materials.collect();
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
        let materials = self.materials.iter().map(|m| (m.entry.id, m.name()));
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
        let materials = self.materials.iter().map(|material| &material.entry);
        self.entries().chain(materials).find(|entry| entry.id == id)
    }

    /// 資料か。
    pub fn is_material(&self, id: Id) -> bool {
        self.materials.iter().any(|m| m.entry.id == id)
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
        let material = || {
            let mut materials = self.materials.iter();
            materials.find(|m| m.entry.id == id).map(Material::name)
        };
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

    /// 話か資料が一覧にある。
    pub fn has(&self, id: Id) -> bool {
        self.has_episode(id) || self.materials.iter().any(|m| m.entry.id == id)
    }
}
