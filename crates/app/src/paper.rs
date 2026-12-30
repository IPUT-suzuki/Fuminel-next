//! 資料のページを書く欄と、リンク先を選ぶ窓。
//!
//! 見た目は、設定の「表示」に関わらず、いつも同じにする。

use egpui::{
    ActiveTheme, Block, BlockKind, Icon, IconButton, IconName, ListRow, PageEditor,
    PageEditorEvent, PanelNote, TextInput, TextInputEvent, chart::SegmentedControl, form::Input,
};
use fuminel_core::Id;
use fuminel_plugin::fold;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, SharedString,
    Subscription, Window, div, prelude::*, px, relative,
};

use crate::{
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
        .image(move |key, window, cx| images::draw(document, key, window, cx))
}

/// リンク先を選んでいる窓。
struct Linking {
    search: Entity<TextInput>,
    _events: Subscription,
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    Edit,
    Preview,
    Markdown,
}

struct Reader {
    view: View,
    page: Entity<PageEditor>,
    _events: Subscription,
}

pub(crate) struct Paper {
    id: Id,
    /// ページのある文書の番号。
    document: Id,
    outline: Entity<Outline>,
    editor: Entity<PageEditor>,
    reader: Option<Reader>,
    _title: Subscription,
    /// 欄に出ているページを、文にしたもの。
    shown: String,
    linking: Option<Linking>,
    _events: Subscription,
}

impl EventEmitter<Focused> for Paper {}

impl Focusable for Paper {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.visible().focus_handle(cx)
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
        let template = outline.read(cx).contents().is_template(id);
        let document = outline.read(cx).document_of(id).read(cx).doc();
        let editor = cx.new(|cx| {
            editor(document, window, cx)
                .padding(px(0.), px(120.))
                .hint_editing(template)
                .placeholder("ここに書く")
        });
        let events = cx.subscribe_in(&editor, window, |paper, _, event, window, cx| match event {
            PageEditorEvent::Change => {
                paper.refresh(cx);
                cx.notify();
            }
            PageEditorEvent::Blur => cx.notify(),
            PageEditorEvent::Focus => cx.emit(Focused),
            PageEditorEvent::OpenLink(target) => paper.follow(target, cx),
            PageEditorEvent::PickLink => paper.pick_link(window, cx),
            PageEditorEvent::FillImage(request) => paper.pick_image(*request, window, cx),
            _ => {}
        });
        let mut title = outline.read(cx).name(id);
        let changed = cx.observe(&outline, move |paper, outline, cx| {
            let name = outline.read(cx).name(id);
            if name != title {
                title = name;
                paper.refresh(cx);
            }
        });
        let mut paper = Self {
            reader: None,
            _title: changed,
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
            .editor
            .update(cx, |editor, cx| editor.start_at_first_hint(cx));
        paper
    }

    /// ほかの所で変わった文を、欄に写す。
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |editor, cx| editor.set_blocks(page::read(text), cx));
        self.shown = self.text(cx);
        self.refresh(cx);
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
        if self.reader.is_some() {
            return;
        }
        self.editor.update(cx, |editor, cx| match redo {
            true => editor.redo(cx),
            false => editor.undo(cx),
        });
    }

    pub fn can_undo(&self, cx: &App) -> (bool, bool) {
        if self.reader.is_some() {
            return (false, false);
        }
        let editor = self.editor.read(cx);
        (editor.can_undo(), editor.can_redo())
    }

    /// リンク先を選ぶ窓を開いている。
    pub fn is_asking(&self) -> bool {
        self.linking.is_some()
    }

    /// 書いていて、字を選んでいる。飾りを付けるキーを、ほかの操作より先に使う。
    pub fn is_selecting(&self, window: &Window, cx: &App) -> bool {
        let editor = self.visible().read(cx);
        editor.is_focused(window) && editor.has_selection()
    }

    /// リンク先の資料かアドレスを開く。
    fn follow(&self, target: &str, cx: &mut Context<Self>) {
        if is_address(target) {
            cx.open_url(target);
        } else if let Ok(id) = Id::from_str_radix(target, 16) {
            self.outline.update(cx, |outline, cx| {
                // もう消した資料は開けない。
                if outline.has(id) {
                    outline.select(id, false, cx);
                }
            });
        }
    }

    /// 画像を選んでもらい、押した枠に入れる。
    fn pick_image(&mut self, request: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.outline
            .update(cx, |outline, cx| outline.refuse_image(None, cx));
        let picking = images::pick(self.document, window, cx);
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
        self.editor
            .update(cx, |editor, cx| editor.set_link(target, cx));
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

impl Paper {
    fn visible(&self) -> &Entity<PageEditor> {
        self.reader.as_ref().map_or(&self.editor, |r| &r.page)
    }

    fn view(&self) -> View {
        self.reader.as_ref().map_or(View::Edit, |r| r.view)
    }

    // 表示用のページは書き込みと履歴から切り離す。変換中は切り替えない。
    fn show(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing(cx) || self.view() == view {
            return;
        }
        self.reader = (view != View::Edit).then(|| {
            let page = cx.new(|cx| {
                let mut page = editor(self.document, window, cx)
                    .padding(px(10.), px(80.))
                    .placeholder("");
                page.set_read_only(true, cx);
                page
            });
            let events = cx.subscribe(&page, |paper, _, event, cx| match event {
                PageEditorEvent::Focus => cx.emit(Focused),
                PageEditorEvent::OpenLink(target) => paper.follow(target, cx),
                _ => {}
            });
            Reader {
                view,
                page,
                _events: events,
            }
        });
        self.refresh(cx);
        self.visible().update(cx, |page, cx| page.focus(window, cx));
        cx.notify();
    }

    fn refresh(&self, cx: &mut Context<Self>) {
        let Some(reader) = &self.reader else { return };
        let sheet = page::preview::Sheet::new(self.editor.read(cx).blocks());
        let blocks = if reader.view == View::Preview {
            sheet.preview(&self.outline.read(cx).name(self.id))
        } else {
            sheet
                .markdown()
                .lines()
                .map(|s| Block::new(BlockKind::Text, s))
                .collect()
        };
        reader
            .page
            .update(cx, |page, cx| page.set_blocks(blocks, cx));
    }

    fn tools(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = self.view();
        let modes = SegmentedControl::new("paper-mode", view)
            .option(View::Edit, "編集")
            .option(View::Preview, "プレビュー")
            .option(View::Markdown, "MD")
            .on_change(cx.listener(|paper, mode: &View, window, cx| paper.show(*mode, window, cx)));
        let action = match view {
            View::Edit => IconButton::new("add-image", Icon::new(IconName::Image), "画像を挿入")
                .labeled(true)
                .keep_focus(true)
                .on_click(cx.listener(|paper, _, window, cx| {
                    paper.editor.update(cx, |editor, cx| {
                        let mut image = Block::new(BlockKind::Image { key: String::new() }, "");
                        // 白紙や項目の中では横に並べる。文章を書いているときは、その行の下に置く。
                        if editor.blocks() == [Block::default()]
                            || editor.part_width().is_some_and(|w| w > 0)
                        {
                            image.span = 1;
                        }
                        editor.focus(window, cx);
                        editor.insert_part(image, cx);
                    });
                }))
                .into_any_element(),
            View::Preview => div().into_any_element(),
            View::Markdown => div()
                .min_w_0()
                .truncate()
                .text_color(cx.theme().text_muted)
                .text_size(px(12.))
                .child("Markdown・読み取り専用")
                .into_any_element(),
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .w_full()
            .px(px(16.))
            .h(px(40.))
            .child(action)
            .child(modes)
    }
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
            .child(self.tools(cx))
            .child(div().min_h_0().flex_1().child(self.visible().clone()))
            .child(self.link_dialog(cx))
    }
}
