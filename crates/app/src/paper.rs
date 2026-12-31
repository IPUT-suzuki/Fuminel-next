//! 資料のページを書く欄と、リンク先を選ぶ窓。
//!
//! 見た目は、設定の「表示」に関わらず、いつも同じにする。

use egpui::{
    ActiveTheme, Icon, ListRow, PageEditor, PageEditorEvent, PanelNote, TextInput, TextInputEvent,
    form::Input,
};
use fuminel_core::Id;
use fuminel_plugin::fold;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Global, Pixels, Point,
    SharedString, Subscription, WeakEntity, Window, div, prelude::*, px, relative,
};

use crate::{
    Picked, Request,
    assets::NOTEBOOK,
    display::Face,
    frame::is_compact,
    images, notices,
    outline::{Outline, row_name},
    page, rare,
    vertical::Focused,
};

/// 資料の字の大きさ、行の高さ（字の大きさの何倍か）、ページの幅。
const TEXT_SIZE: f32 = 15.;
const LINE_HEIGHT: f32 = 1.7;
const WIDTH: f32 = 720.;

/// 資料の見た目の、ページの欄。`document` は、ページのある文書の番号。
pub(crate) fn editor(
    document: Id,
    window: &mut Window,
    cx: &mut Context<PageEditor>,
) -> PageEditor {
    let top = if is_compact(window) { 20. } else { 40. };
    PageEditor::new(window, cx)
        .text_size(px(TEXT_SIZE))
        .line_height(relative(LINE_HEIGHT))
        .max_width(px(WIDTH))
        .padding(px(top), px(120.))
        .image_sizes(images::SIZES)
        .image_resizing(images::percent, images::resized)
        .interactive_image(move |key, width, window, cx| {
            images::draw(document, key, width, window, cx)
        })
}

/// リンク先を選んでいる窓。
struct Linking {
    search: Entity<TextInput>,
    _events: Subscription,
}

pub(crate) struct Paper {
    id: Id,
    /// ページのある文書の番号。
    document: Id,
    outline: Entity<Outline>,
    editor: Entity<PageEditor>,
    /// 欄に出ているページを、文にしたもの。
    shown: String,
    linking: Option<Linking>,
    _events: Subscription,
}

/// 貼り付けは入力中の資料、ドロップはその位置に見えている資料だけが受け取る。
#[derive(Default)]
struct Papers(Vec<WeakEntity<Paper>>);
impl Global for Papers {}

/// ファイルは受け取れる欄が決まってから読み始める。
pub fn receive_image(
    at: Option<Point<Pixels>>,
    read: impl FnOnce(u32) -> Request<Option<Picked>>,
    cx: &mut App,
) -> bool {
    let Some(window) = cx.windows().first().copied() else {
        return false;
    };
    window
        .update(cx, |_, window, cx| {
            let papers = cx.default_global::<Papers>().0.clone();
            for paper in papers.into_iter().filter_map(|p| p.upgrade()) {
                let editor = paper.read(cx).editor.clone();
                if let Some(request) =
                    editor.update(cx, |editor, cx| editor.receive_image(at, window, cx))
                {
                    let incoming = read(images::SIDE);
                    paper.update(cx, |paper, cx| {
                        paper.pick_image(request, Some(incoming), cx)
                    });
                    return true;
                }
            }
            false
        })
        .unwrap_or(false)
}

impl EventEmitter<Focused> for Paper {}

impl Focusable for Paper {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl Paper {
    pub fn new(
        id: Id,
        outline: Entity<Outline>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let document = outline.read(cx).document_of(id).read(cx).doc();
        let weak = cx.weak_entity();
        let papers = &mut cx.default_global::<Papers>().0;
        papers.retain(|paper| paper.upgrade().is_some());
        papers.push(weak);
        let editor = cx.new(|cx| {
            let editor = editor(document, window, cx);
            let editor = if document == fuminel_sync::LIBRARY {
                editor
            } else {
                editor.simple_image_slot()
            };
            editor
                .live_markdown(egpui::page_editor::MarkdownLabels {
                    list: "リスト".into(),
                    style: "装飾".into(),
                    bold: "太字".into(),
                    strike: "取り消し線".into(),
                    link: "リンク".into(),
                    back: "戻る".into(),
                })
                .placeholder("書き始めるか、/ で挿入")
        });
        let events = cx.subscribe_in(&editor, window, |paper, _, event, window, cx| match event {
            PageEditorEvent::Change | PageEditorEvent::Blur => cx.notify(),
            PageEditorEvent::Focus => cx.emit(Focused),
            PageEditorEvent::OpenLink(target) => paper.follow(target, cx),
            PageEditorEvent::PickLink => paper.pick_link(window, cx),
            PageEditorEvent::FillImage(request) => paper.pick_image(*request, None, cx),
            _ => {}
        });
        let mut paper = Self {
            id,
            document,
            outline,
            editor,
            shown: String::new(),
            linking: None,
            _events: events,
        };
        paper.set_text(text, cx);
        paper
    }

    /// ほかの所で変わった文を、欄に写す。
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |editor, cx| editor.set_blocks(page::read(text), cx));
        self.shown = self.text(cx);
    }

    fn text(&self, cx: &App) -> String {
        page::write(self.editor.read(cx).blocks())
    }

    /// 欄で書いて変わった文。前に受け取ってから変わっていなければ `None`。
    pub fn written(&mut self, cx: &App) -> Option<String> {
        let text = self.text(cx);
        let before = std::mem::replace(&mut self.shown, text);
        (self.shown != before).then(|| self.shown.clone())
    }

    pub fn is_composing(&self, cx: &App) -> bool {
        self.editor.read(cx).is_composing()
    }

    pub fn undo(&self, redo: bool, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| match redo {
            true => editor.redo(cx),
            false => editor.undo(cx),
        });
    }

    pub fn can_undo(&self, cx: &App) -> (bool, bool) {
        let editor = self.editor.read(cx);
        (editor.can_undo(), editor.can_redo())
    }

    /// リンク先を選ぶ窓を開いている。
    pub fn is_asking(&self) -> bool {
        self.linking.is_some()
    }

    /// 書いていて、字を選んでいる。飾りを付けるキーを、ほかの操作より先に使う。
    pub fn is_selecting(&self, window: &Window, cx: &App) -> bool {
        let editor = self.editor.read(cx);
        editor.is_focused(window) && editor.has_selection()
    }

    /// リンク先の資料かアドレスを開く。
    fn follow(&self, target: &str, cx: &mut Context<Self>) {
        if is_address(target) {
            cx.open_url(target);
        } else {
            let id = if let Some(name) = target.strip_prefix("wiki:") {
                let contents = self.outline.read(cx).contents();
                contents
                    .materials
                    .iter()
                    .find(|m| !m.folder && m.name() == name)
                    .map(|m| m.entry.id)
            } else {
                Id::from_str_radix(target, 16).ok()
            };
            let Some(id) = id else { return };
            self.outline.update(cx, |outline, cx| {
                // もう消した資料は開けない。
                if outline.has(id) {
                    outline.select(id, false, cx);
                }
            });
        }
    }

    /// 画像を選んでもらい、押した枠に入れる。
    fn pick_image(
        &mut self,
        request: u64,
        incoming: Option<Request<Option<Picked>>>,
        cx: &mut Context<Self>,
    ) {
        self.outline
            .update(cx, |outline, cx| outline.refuse_image(None, cx));
        let picking = images::pick(self.document, incoming, cx);
        cx.spawn(async move |paper, cx| {
            let picked = picking.await;
            let _ = paper.update(cx, |paper, cx| match picked {
                Ok(Some(key)) => paper
                    .editor
                    .update(cx, |editor, cx| editor.fill_image(request, key, cx)),
                Ok(None) => {}
                Err(why) => paper
                    .outline
                    .update(cx, |outline, cx| outline.refuse_image(Some(why), cx)),
            });
        })
        .detach();
    }

    fn pick_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let search = cx.new(|cx| {
            TextInput::new(window, cx).placeholder("資料の名前か、https:// で始まるアドレス")
        });
        // 焦点は、窓が開いたときに移し、閉じたときにページへ戻す。
        let events = cx.subscribe(&search, |paper, _, event, cx| match event {
            TextInputEvent::Enter => {
                if let Some((target, _)) = paper.places(cx).into_iter().next() {
                    paper.link(&target, cx);
                }
            }
            TextInputEvent::Change => cx.notify(),
            _ => {}
        });
        self.linking = Some(Linking {
            search,
            _events: events,
        });
        cx.notify();
    }

    /// 選んでいる字を、`target` へのリンクにする。
    fn link(&mut self, target: &str, cx: &mut Context<Self>) {
        self.linking = None;
        let label = Id::from_str_radix(target, 16)
            .ok()
            .map(|id| self.outline.read(cx).name(id))
            .unwrap_or_else(|| target.to_owned().into());
        self.editor
            .update(cx, |editor, cx| editor.insert_link(target, &label, cx));
        cx.notify();
    }

    /// 打った字に当たるリンク先と、その名前。
    fn places(&self, cx: &App) -> Vec<(String, SharedString)> {
        let Some(linking) = &self.linking else {
            return Vec::new();
        };
        let typed = linking.search.read(cx).value().trim();
        if is_address(typed) {
            return vec![(typed.to_owned(), format!("{typed} を開く").into())];
        }
        let query = fold(typed);
        let contents = self.outline.read(cx).contents();
        let materials = contents.materials.iter();
        let materials = materials.filter(|m| !m.folder && m.entry.id != self.id);
        let found = materials.filter(|material| fold(&material.name()).contains(&query));
        found
            .map(|material| (format!("{:x}", material.entry.id), material.name()))
            .collect()
    }

    fn link_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().text_muted;
        let places = self.places(cx);
        let empty = places
            .is_empty()
            .then(|| PanelNote::new("当たる資料はありません。"));
        let rows = places.into_iter().enumerate().map(|(at, (target, name))| {
            ListRow::new(("place", at))
                .child(Icon::path(NOTEBOOK).size(px(14.)).color(muted))
                .child(row_name(name))
                .on_click(cx.listener(move |paper, _, _, cx| paper.link(&target, cx)))
        });
        let body = self.linking.as_ref().map(|linking| {
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("リンク先を選ぶ"),
                )
                .child(Input::new(&linking.search))
                .child(
                    div()
                        .id("places")
                        .max_h(px(260.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .text_size(px(13.))
                        .children(rows)
                        .children(empty),
                )
        });
        notices::dialog("link", body.is_some(), 420., cx)
            .on_open_change(cx.listener(|paper, open: &bool, _, cx| {
                if !open {
                    paper.linking = None;
                    cx.notify();
                }
            }))
            .children(body)
    }
}

/// ブラウザで開いてよいアドレスか。
fn is_address(target: &str) -> bool {
    let after = ["https://", "http://"]
        .iter()
        .find_map(|head| target.strip_prefix(head));
    after.is_some_and(|after| !after.is_empty() && !after.contains(char::is_whitespace))
}

impl Render for Paper {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .font(rare::full_font(Face::Gothic, cx))
            .text_color(cx.theme().text_primary)
            .flex()
            .flex_col()
            .child(div().min_h_0().flex_1().child(self.editor.clone()))
            .child(self.link_dialog(cx))
    }
}
