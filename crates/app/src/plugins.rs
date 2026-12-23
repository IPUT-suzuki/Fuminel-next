//! 同梱するプラグインと、この端末でのオンとオフ。

use std::{collections::BTreeSet, rc::Rc};

use fuminel_plugin::{Access, Contributions, Manifest, Plan, Plugin, access};
use gpui::{App, Context, Entity, Global, Subscription, Window};

use crate::{document::Document, host, items::WorkItems};

/// オンにしているプラグインの id を残す名前。
pub(crate) const ENABLED: &str = "enabled-plugins";

/// 同じ端末のほかの画面が、オンかオフを変えた。
pub(crate) struct Switched;

impl Global for Switched {}

fn enabled(cx: &App) -> BTreeSet<String> {
    // id をコンマで並べて残す。
    let enabled = host::get(cx).load(ENABLED).unwrap_or_default();
    let enabled = enabled.split(',').filter(|id| !id.is_empty());
    enabled.map(str::to_owned).collect()
}

#[derive(Clone)]
pub(crate) struct Entry {
    plugin: Rc<dyn Plugin>,
    pub access: Access,
}

impl Entry {
    pub fn manifest(&self) -> &'static Manifest {
        self.plugin.manifest()
    }

    /// 作品の執筆画面に差し込むもの。オフなら空。
    pub fn contribute(
        &self,
        document: &Entity<Document>,
        window: &mut Window,
        cx: &mut App,
    ) -> Contributions {
        match self.access {
            Access::Off => Contributions::default(),
            access => {
                let items = WorkItems {
                    document: document.clone(),
                    plugin: self.manifest().id.into(),
                    access,
                };
                self.plugin.activate(Rc::new(items), access, window, cx)
            }
        }
    }
}

pub(crate) struct Plugins {
    entries: Vec<Entry>,
    /// 知らない id も残す。新しい版で足したプラグインの設定を、古い版で消さないため。
    enabled: BTreeSet<String>,
    pub plan: Plan,
    _switched: Subscription,
}

impl Plugins {
    pub fn new(plugins: Vec<Rc<dyn Plugin>>, cx: &mut Context<Self>) -> Self {
        let entry = |plugin| Entry {
            plugin,
            access: Access::Off,
        };
        let mut plugins = Self {
            entries: plugins.into_iter().map(entry).collect(),
            enabled: enabled(cx),
            // 契約の確認は、アカウントを作るときにサーバーとつなぐ。
            plan: Plan::Free,
            _switched: cx.observe_global::<Switched>(|plugins, cx| {
                plugins.enabled = enabled(cx);
                plugins.refresh();
                cx.notify();
            }),
        };
        plugins.refresh();
        plugins
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn set_enabled(&mut self, id: &'static str, on: bool, cx: &mut Context<Self>) {
        if on {
            self.enabled.insert(id.to_owned());
        } else {
            self.enabled.remove(id);
        }
        let ids: Vec<_> = self.enabled.iter().map(String::as_str).collect();
        host::get(cx).save(ENABLED, &ids.join(","));
        self.refresh();
        cx.notify();
    }

    fn refresh(&mut self) {
        for entry in &mut self.entries {
            let manifest = entry.manifest();
            entry.access = access(self.enabled.contains(manifest.id), manifest.tier, self.plan);
        }
    }
}
