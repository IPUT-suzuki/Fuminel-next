//! フォルダの中の資料を、書いてある項目を列にして並べる一覧表。
//!
//! 見せるだけで、何も残さない。中身を変えるときは、行を押して資料を開く。

use std::collections::HashMap;

use egpui::{
    DataTable, DataTableColumn, DataTableRow, PanelNote,
    data_table::{CellValue, ColumnWidth, Density, RowId, Sort},
};
use fuminel_core::Id;
use gpui::{
    Context, Entity, EventEmitter, MouseButton, SharedString, Subscription, Window, div,
    prelude::*, px,
};

use crate::{
    display::Face,
    outline::{Outline, Revised},
    page, rare,
    vertical::Focused,
};

/// 列の幅を、これより狭くしない。入りきらなければ、横に送る。
const COLUMN: f32 = 150.;
/// 一度に出す行の数。残りは「続きを見る」で出す。
const ROWS: usize = 100;
/// 資料名の列。項目の列の鍵は、頭に `ITEM` を付けて、これと分ける。
const NAME: &str = "name";
const ITEM: &str = "item:";

/// 資料に書いてある、項目の名前と中身。
type Items = Vec<(SharedString, SharedString)>;

#[derive(Clone, PartialEq)]
struct Row {
    id: Id,
    name: SharedString,
    items: Items,
}

impl DataTableRow for Row {
    fn id(&self) -> RowId {
        self.id.into()
    }

    fn value(&self, key: &str) -> CellValue {
        let Some(item) = key.strip_prefix(ITEM) else {
            return self.name.clone().into();
        };
        let mut items = self.items.iter();
        items
            .find(|(name, _)| name == item)
            .map(|(_, value)| value.clone())
            .into()
    }
}

pub(crate) struct Table {
    folder: Id,
    outline: Entity<Outline>,
    table: Entity<DataTable<Row>>,
    /// 表に出している行と、項目の列。
    rows: Vec<Row>,
    columns: Vec<SharedString>,
    /// 読んだ項目と、そのときの文の版。
    read: HashMap<Id, (u64, Items)>,
    _changed: Subscription,
}

impl EventEmitter<Focused> for Table {}

impl Table {
    pub fn new(
        folder: Id,
        outline: Entity<Outline>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let changed = cx.subscribe_in(&outline, window, |table, _, _: &Revised, window, cx| {
            table.follow(window, cx)
        });
        let mut read = HashMap::new();
        let rows = Self::read(folder, &outline, &mut read, cx);
        let columns = columns(&rows);
        let table = Self::table(&outline, &rows, &columns, None, window, cx);
        Self {
            folder,
            outline,
            table,
            rows,
            columns,
            read,
            _changed: changed,
        }
    }

    /// 開いているフォルダ。
    pub fn folder(&self) -> Id {
        self.folder
    }

    /// フォルダの中の資料を、その中のフォルダの分も、一覧の順に読む。
    fn read(
        folder: Id,
        outline: &Entity<Outline>,
        read: &mut HashMap<Id, (u64, Items)>,
        cx: &Context<Self>,
    ) -> Vec<Row> {
        let outline = outline.read(cx);
        let (contents, replica) = (outline.contents(), outline.document().read(cx).replica());
        let mut before = std::mem::take(read);
        let materials = contents.materials.iter().filter(|m| !m.folder);
        let inside = materials.filter(|material| contents.is_under(material.entry.id, folder));
        inside
            .map(|material| {
                let id = material.entry.id;
                let revision = replica.text_revision(id);
                let kept = before.remove(&id).filter(|(at, _)| *at == revision);
                let new = || (revision, page::items(&replica.text(id)));
                let kept = kept.unwrap_or_else(new);
                let items = kept.1.clone();
                read.insert(id, kept);
                Row {
                    id,
                    name: material.name(),
                    items,
                }
            })
            .collect()
    }

    fn table(
        outline: &Entity<Outline>,
        rows: &[Row],
        columns: &[SharedString],
        sort: Option<Sort>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<DataTable<Row>> {
        let name = DataTableColumn::new(NAME, "資料名")
            .primary(true)
            .width(ColumnWidth::Fr(1.));
        let items = columns
            .iter()
            .map(|item| DataTableColumn::new(format!("{ITEM}{item}"), item.clone()));
        let columns: Vec<_> = std::iter::once(name).chain(items).collect();
        let outline = outline.clone();
        cx.new(|cx| {
            DataTable::new("materials-table", rows.to_vec(), columns, window, cx)
                .selectable(false)
                .search_placeholder("絞り込む")
                .labels(|labels| {
                    labels.count = |count| format!("{count}件");
                    labels.no_results = "資料がありません".into();
                    labels.empty = "このフォルダに資料を入れると、ここに並びます。".into();
                    labels.no_matches = |typed| format!("「{typed}」に当たる資料はありません。");
                    labels.clear_search = "絞り込みをやめる".into();
                    labels.showing = |shown, total| format!("{total}件のうち{shown}件");
                    labels.show_more = |count| format!("続きの{count}件を見る");
                })
                .default_sort(sort)
                .density(Density::Compact)
                .page_size(ROWS)
                .wrap_rows()
                // 狭い面でも、見比べられるように表のまま出す。
                .card_breakpoint(px(0.))
                .on_row_click(move |row: &Row, _, cx| {
                    let id = row.id;
                    outline.update(cx, |outline, cx| outline.select(id, false, cx));
                })
        })
    }

    /// 資料が変わったら、表に写す。
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = Self::read(self.folder, &self.outline, &mut self.read, cx);
        if rows == self.rows {
            return;
        }
        let columns = columns(&rows);
        if columns == self.columns {
            self.table
                .update(cx, |table, cx| table.set_rows(rows.clone(), cx));
        } else {
            // 列は後から変えられないので、作り直して、並べ方を引き継ぐ。
            let sort = self.table.read(cx).current_sort().cloned();
            let sort = sort.filter(|sort| {
                let item = sort.key.strip_prefix(ITEM);
                item.is_none_or(|item| columns.iter().any(|column| column == item))
            });
            self.table = Self::table(&self.outline, &rows, &columns, sort, window, cx);
        }
        self.rows = rows;
        self.columns = columns;
        cx.notify();
    }
}

/// どれかの資料にある項目の名前を、初めに出てくる順に。
fn columns(rows: &[Row]) -> Vec<SharedString> {
    let mut columns: Vec<SharedString> = Vec::new();
    for (name, _) in rows.iter().flat_map(|row| &row.items) {
        if !columns.contains(name) {
            columns.push(name.clone());
        }
    }
    columns
}

impl Render for Table {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bare = self.columns.is_empty() && !self.rows.is_empty();
        let note = bare.then(|| {
            PanelNote::new("資料に「/」で「項目」を入れると、その項目がここの列になります。")
        });
        div()
            .id("table")
            .size_full()
            .overflow_scroll()
            .font(rare::full_font(Face::Gothic, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(Focused)),
            )
            .child(
                div()
                    .w_full()
                    .min_w(px(COLUMN * (self.columns.len() + 1) as f32))
                    .p(px(24.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(self.table.clone())
                    .children(note),
            )
    }
}
