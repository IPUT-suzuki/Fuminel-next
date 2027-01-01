//! 縦書きで書く欄。横書きの `egpui::TextInput` と同じように使う。
//!
//! 字の位置は [`typeset`] で決める。見えている段落をすぐに組み、残りは1コマに少しずつ組む。
//! まだ組んでいない段落の行の数は、字の数から見積もる。

use std::{f32::consts::FRAC_PI_2, ops::Range, time::Duration};

use egpui::{
    ActiveTheme, PanelNote, PopupMenuItem, TextHistory, TextMenuAction,
    ruby::{self, Shown},
    scrollbar::{self, Scrollbar},
    text_input::script_run_at,
    text_menu,
};
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ClipboardItem, ClipboardKind, ContentMask, Context,
    CursorStyle, ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, GlyphId, Hitbox, HitboxBehavior, Hsla, KeyDownEvent, LongPressEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent, ScrollHandle,
    ScrollSource, SharedString, Subscription, Task, TextAlign, TextRun, TouchPhase, UTF16Selection,
    Window, canvas, div, fill, font, point, prelude::*, px, radians, size,
};
use web_time::Instant;

use crate::{
    display::{Display, Face, Loading},
    rare, title,
    typeset::{Paragraph, family, typeset},
};

/// 1行の字数の下限。
const LEAST_COLUMNS: usize = 4;
/// 行の前と後ろの余白の下限。ぶら下げた「。」とカーソルが入る幅。
const EDGE: f32 = 20.;
/// 終わりの行の後ろの余白。
const AFTER: f32 = 80.;
/// カーソルの行を送って見せるときの、面の端からのすき間。
const KEEP: f32 = 8.;
/// 見えていない段落を、1コマに組む時間。
const BUDGET: Duration = Duration::from_millis(6);
/// 傍点の大きさと、行の升目の右端からの離れ。字の大きさに対する割合。
const DOT: f32 = 0.2;
const BESIDE: f32 = 0.22;
const BLINK: Duration = Duration::from_millis(500);

/// 本文の1段落。
struct Slot {
    text: String,
    /// ルビと傍点の記号を除いた文。
    shown: Shown,
    /// 本文の中の始まり（バイト）。
    start: usize,
    /// 記号を除いた本文の中の始まりと、長さ（UTF-16）。
    units: usize,
    width: usize,
    /// 本文の中の、始まりの行の番号。
    line: usize,
    /// 行の数。組むまでは見積もり。
    lines: usize,
    laid: Option<Paragraph>,
}

impl Slot {
    /// `marked` は、この段落の中の、変換の途中の範囲。
    fn new(text: &str, marked: Option<&Range<usize>>) -> Self {
        let shown = Shown::new(text, marked);
        Self {
            text: text.to_owned(),
            start: 0,
            units: 0,
            width: shown.text().encode_utf16().count(),
            shown,
            line: 0,
            lines: 1,
            laid: None,
        }
    }

    /// 1文字後ろ。段落の終わりでは、次の段落の始まり。
    fn after(&self, at: usize) -> usize {
        let (text, at) = (self.shown.text(), self.shown.to_shown(at));
        match text[at..].chars().next() {
            Some(c) => self.shown.to_text(at + c.len_utf8()),
            None => self.text.len() + 1,
        }
    }

    /// 1文字前。
    fn before(&self, at: usize) -> usize {
        let (text, at) = (self.shown.text(), self.shown.to_shown(at));
        self.shown
            .to_text(text.floor_char_boundary(at.saturating_sub(1)))
    }
}

/// 段落の始まりの位置と行の番号を、前から数え直す。
fn number(slots: &mut [Slot], columns: usize) {
    let (mut start, mut units, mut line) = (0, 0, 0);
    for slot in slots {
        slot.lines = match &slot.laid {
            Some(laid) => laid.lines.len(),
            None => slot.shown.text().chars().count().div_ceil(columns).max(1),
        };
        (slot.start, slot.units, slot.line) = (start, units, line);
        start += slot.text.len() + 1;
        units += slot.width + 1;
        line += slot.lines;
    }
}

/// 記号を除いた UTF-16 の位置を、バイトの位置に直す。字の途中なら、その字の始まり。
fn to_bytes(slots: &[Slot], at: usize) -> usize {
    let slot = &slots[slots.partition_point(|slot| slot.units <= at) - 1];
    let mut units = slot.units;
    let mut chars = slot.shown.text().char_indices();
    let found = chars.find(|(_, c)| {
        units += c.len_utf16();
        units > at
    });
    let at = found.map_or(slot.shown.text().len(), |(at, _)| at);
    slot.start + slot.shown.to_text(at)
}

/// バイトの位置を、記号を除いた UTF-16 の位置に直す。
fn to_units(slots: &[Slot], at: usize) -> usize {
    let slot = &slots[slots.partition_point(|slot| slot.start <= at) - 1];
    let at = slot.shown.to_shown(at - slot.start);
    slot.units + slot.shown.text()[..at].encode_utf16().count()
}

/// `text` の `range` を `new` に替えたあとの、`start` から始まる `index` 番目の段落の番号。
fn moved_slot(
    text: &str,
    (index, start): (usize, usize),
    range: &Range<usize>,
    new: &str,
) -> usize {
    let breaks = |text: &str| text.matches('\n').count();
    // 段落の始まりに改行までを足すと、その段落は1つ後ろになる。
    let before = range.start < start || range.end == start && new.ends_with('\n');
    match before {
        true => index - breaks(&text[range.start..range.end.min(start)]) + breaks(new),
        false => index,
    }
}

/// この欄で書き始めた。
pub(crate) struct Focused;

/// 名前の欄で、Enter か、終わりの行で ← を押した。
pub(crate) struct Finished;

type MenuItems = Box<dyn Fn(&str, Range<usize>, &App) -> Vec<PopupMenuItem>>;

pub(crate) struct VerticalText {
    focus: FocusHandle,
    text: String,
    history: TextHistory,
    selection: Range<usize>,
    /// カーソルが選んだ範囲の始まりにある。
    reversed: bool,
    /// 変換の途中の範囲。
    marked: Option<Range<usize>>,
    /// 折り返した所のカーソルを、前の行の終わりに出す。
    at_end: bool,
    /// 行を移っている間に保つ、行の始まりからの長さ。
    goal: Option<f32>,
    placeholder: SharedString,
    /// 読むだけで、書き換えられない。選んで写すことはできる。
    read_only: bool,
    font_size: f32,
    pitch: f32,
    face: Face,
    /// `face` を読み込み終えて組んだ。
    loaded: bool,
    /// 1行の字数の上限。
    measure: usize,
    /// 名前の欄。改行を入れず、長さは本文に合わせ、本文と一緒に送られる。
    titles: bool,
    /// 本文の前に並べる名前。
    heading: Option<Entity<Self>>,
    /// 面の右端の余白。
    margin: f32,
    /// はじめの行の前の長さ。余白と、名前と、境目の線。
    before: f32,
    slots: Vec<Slot>,
    columns: usize,
    bounds: Bounds<Pixels>,
    /// 始まり（右の端）から左へ送った長さ。
    scroll: f32,
    /// スクロールバーに渡す、左から測った位置。
    bar: ScrollHandle,
    /// 前に `bar` へ入れた位置。違っていれば、つまみが動かされた。
    bar_at: Pixels,
    /// 次に描くとき、カーソルの行が見える所まで送る。
    follow: bool,
    selecting: bool,
    /// 長押しで、はじめに選んだ字。
    held: Range<usize>,
    /// 右クリックのメニューを開いている所。
    menu: Option<Point<Pixels>>,
    menu_items: Option<MenuItems>,
    cursor_visible: bool,
    blink: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<Focused> for VerticalText {}
impl EventEmitter<Finished> for VerticalText {}

impl Focusable for VerticalText {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl VerticalText {
    pub fn new(
        value: &str,
        cursor: usize,
        display: Display,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let subscriptions = [
            cx.on_focus(&focus, window, |this, _, cx| {
                this.start_blink(cx);
                cx.emit(Focused);
            }),
            cx.on_blur(&focus, window, |this, _, cx| {
                this.blink = None;
                this.selecting = false;
                this.end_marked();
                // 描いている間の知らせは届かないので、描き終えてから、確定した変換を知らせる。
                let this = cx.entity();
                cx.defer(move |cx| this.update(cx, |_, cx| cx.notify()));
            }),
        ];
        let mut this = Self {
            focus,
            text: value.to_owned(),
            history: TextHistory::new(value),
            selection: cursor..cursor,
            reversed: false,
            marked: None,
            at_end: false,
            goal: None,
            placeholder: SharedString::default(),
            read_only: false,
            font_size: display.text_size().into(),
            pitch: display.line_height().into(),
            face: display.face(),
            loaded: display.loading(display.face()) == Loading::Done,
            measure: display.measure as usize,
            titles: false,
            heading: None,
            margin: 0.,
            before: 0.,
            slots: Vec::new(),
            columns: LEAST_COLUMNS,
            bounds: Bounds::default(),
            scroll: 0.,
            bar: ScrollHandle::new(),
            bar_at: px(0.),
            follow: false,
            selecting: false,
            held: 0..0,
            menu: None,
            menu_items: None,
            cursor_visible: true,
            blink: None,
            _subscriptions: subscriptions,
        };
        this.split();
        this
    }

    /// 名前を書く欄。本文より大きな字で、[`Self::set_heading`] で本文の前に並べる。
    pub fn title(display: Display, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::new("", 0, display, window, cx);
        this.titles = true;
        this.set_display(display, cx);
        this
    }

    pub fn set_heading(&mut self, heading: Option<Entity<Self>>) {
        self.heading = heading;
    }

    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn set_placeholder(
        &mut self,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.placeholder = placeholder.into();
        cx.notify();
    }

    /// 右クリックのメニューの上に足すもの。文と、選んでいる所を渡す。
    pub fn menu_items(
        mut self,
        items: impl Fn(&str, Range<usize>, &App) -> Vec<PopupMenuItem> + 'static,
    ) -> Self {
        self.menu_items = Some(Box::new(items));
        self
    }

    /// 次に描くとき、カーソルの行が見える所まで送る。
    pub fn reveal(&mut self) {
        self.follow = true;
    }

    /// 面の右端の余白を決める。
    pub fn set_margin(&mut self, margin: Pixels) {
        self.margin = margin.into();
    }

    /// 字の大きさなどを替えて、組み直す。見ている所は動かさない。組み方に関わらないものなら、描き直すだけにする。
    pub fn set_display(&mut self, display: Display, cx: &mut Context<Self>) {
        cx.notify();
        let size = f32::from(display.text_size());
        let (size, pitch) = match self.titles {
            true => (size * title::SIZE, size * title::SIZE * title::LINE_HEIGHT),
            false => (size, display.line_height().into()),
        };
        let (face, measure) = (display.face(), display.measure as usize);
        let loaded = display.loading(face) == Loading::Done;
        let now = (
            self.font_size,
            self.pitch,
            self.face,
            self.loaded,
            self.measure,
        );
        if now == (size, pitch, face, loaded, measure) {
            return;
        }
        let top = self.top_line();
        self.font_size = size;
        self.pitch = pitch;
        self.face = face;
        self.loaded = loaded;
        self.measure = measure;
        self.slots.iter_mut().for_each(|slot| slot.laid = None);
        self.number();
        self.keep_top(top);
    }

    pub fn set_read_only(&mut self, read_only: bool, cx: &mut Context<Self>) {
        if self.read_only != read_only {
            self.read_only = read_only;
            self.end_marked();
            cx.notify();
        }
    }

    pub fn value(&self) -> &str {
        &self.text
    }

    /// かな漢字変換の途中か。
    pub fn is_composing(&self) -> bool {
        self.marked.is_some()
    }

    pub fn cursor(&self) -> usize {
        if self.reversed {
            self.selection.start
        } else {
            self.selection.end
        }
    }

    /// ほかの所で変わった部分を写す。カーソルは周りの文についていき、元に戻す対象にはしない。
    pub fn replace_range(&mut self, range: Range<usize>, new: &str, cx: &mut Context<Self>) {
        let moved = |at: usize| match at <= range.start {
            true => at,
            false => range.start + new.len() + at.saturating_sub(range.end),
        };
        self.selection = moved(self.selection.start)..moved(self.selection.end);
        let (index, past) = self.top_line();
        let start = self.slots[index].start;
        let index = moved_slot(&self.text, (index, start), &range, new);
        self.text.replace_range(range.clone(), new);
        self.history.record_foreign(range, new);
        self.split();
        self.keep_top((index.min(self.slots.len() - 1), past));
        cx.notify();
    }

    pub fn history(&self) -> &TextHistory {
        &self.history
    }

    /// 同じ文の履歴を引き継ぐ。
    pub fn set_history(&mut self, history: TextHistory) {
        if history.text() == self.text {
            self.history = history;
        }
    }

    /// 変換の途中の文を、そのまま確定する。
    fn end_marked(&mut self) {
        if self.marked.take().is_some() {
            self.split();
        }
        self.record();
    }

    /// 選び終えた字があり、ほかのことをしていないか。選んだ字に使うボタンを出してよいとき。
    pub fn has_settled_selection(&self) -> bool {
        !self.selection.is_empty()
            && !self.selecting
            && self.menu.is_none()
            && self.marked.is_none()
    }

    pub fn selected_range(&self) -> Range<usize> {
        self.selection.clone()
    }

    /// 利用者の編集として、`range` を記号ごと `new` に替える。`select` なら、替えた所を選ぶ。
    pub fn edit(&mut self, range: Range<usize>, new: &str, select: bool, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        self.history.end_step();
        let end = range.start + new.len();
        let start = if select { range.start } else { end };
        self.text.replace_range(range, new);
        self.marked = None;
        self.split();
        self.goal = None;
        self.at_end = false;
        self.record();
        self.select(start, end, cx);
    }

    /// 本文の見えている面。
    pub fn view(&self) -> Bounds<Pixels> {
        self.bounds
    }

    /// 本文の範囲の、はじめの行での場所。
    pub fn bounds_of(&mut self, range: Range<usize>, cx: &mut App) -> Bounds<Pixels> {
        self.range_bounds(range, cx)
    }

    /// 変換が終わっていれば、書いた分を履歴に入れる。
    fn record(&mut self) {
        if self.marked.is_none() {
            self.history.record(&self.text);
        }
    }

    /// 終わりの編集を元に戻す。`redo` なら、戻したものをやり直す。
    pub fn undo(&mut self, redo: bool, cx: &mut Context<Self>) {
        if self.read_only || self.marked.is_some() {
            return;
        }
        let selection = match redo {
            true => self.history.redo(),
            false => self.history.undo(),
        };
        if let Some(selection) = selection {
            self.text = self.history.text().to_owned();
            self.split();
            self.at_end = false;
            self.goal = None;
            self.select(selection.start, selection.end, cx);
        }
    }

    // --- 段落 ---

    /// 本文を段落に分け直す。変わっていない段落は、組んだものを使い続ける。記号を変換している途中の段落は、作り直す。
    fn split(&mut self) {
        let mut before = std::mem::take(&mut self.slots);
        let texts: Vec<&str> = self.text.split('\n').collect();
        let same = |(text, slot): &(&&str, &Slot)| **text == slot.text && !slot.shown.is_partial();
        let head = texts.iter().zip(&before).take_while(same).count();
        let tail = texts[head..]
            .iter()
            .rev()
            .zip(before[head..].iter().rev())
            .take_while(same)
            .count();
        let after = before.split_off(before.len() - tail);
        before.truncate(head);
        let new = &texts[head..texts.len() - tail];
        let mut start = texts[..head]
            .iter()
            .map(|text| text.len() + 1)
            .sum::<usize>();
        for text in new {
            let end = start + text.len();
            let marked = self.marked.as_ref();
            let marked = marked.filter(|marked| start <= marked.start && marked.end <= end);
            let marked = marked.map(|marked| marked.start - start..marked.end - start);
            before.push(Slot::new(text, marked.as_ref()));
            start = end + 1;
        }
        before.extend(after);
        self.slots = before;
        self.number();
    }

    fn number(&mut self) {
        number(&mut self.slots, self.columns);
    }

    fn slot_of(&self, at: usize) -> usize {
        self.slots.partition_point(|slot| slot.start <= at) - 1
    }

    fn slot_with_line(&self, line: usize) -> usize {
        self.slots.partition_point(|slot| slot.line <= line) - 1
    }

    fn line_count(&self) -> usize {
        self.slots.last().map_or(0, |slot| slot.line + slot.lines)
    }

    /// 段落を組む。もう組んであれば `false`。
    fn lay(&mut self, index: usize, cx: &mut App) -> bool {
        let slot = &mut self.slots[index];
        if slot.laid.is_some() {
            return false;
        }
        slot.laid = Some(typeset(
            &slot.shown,
            self.font_size,
            self.columns,
            self.face,
            cx,
        ));
        true
    }

    /// 段落を組んで返す。
    fn laid(&mut self, index: usize, cx: &mut App) -> (&Slot, &Paragraph) {
        if self.lay(index, cx) {
            let top = self.top_line();
            self.number();
            self.keep_top(top);
        }
        let slot = &self.slots[index];
        // `lay` が必ず入れる。
        (slot, slot.laid.as_ref().expect("組んだ段落"))
    }

    /// 面の端に見えている行。組んで行の数が変わっても、同じ所を見せ続けるために使う。
    fn top_line(&self) -> (usize, f32) {
        let line = (self.scroll - self.before).max(0.) / self.pitch;
        let index = self.slot_with_line(line as usize);
        (
            index,
            self.scroll - self.slots[index].line as f32 * self.pitch,
        )
    }

    fn keep_top(&mut self, (index, past): (usize, f32)) {
        self.scroll = self.slots[index].line as f32 * self.pitch + past;
    }

    // --- 位置 ---

    /// 行のはじめの、上の端。
    fn top(&self) -> Pixels {
        if self.titles {
            return self.bounds.top() + px(EDGE);
        }
        let length = self.columns as f32 * self.font_size;
        self.bounds.top() + ((self.bounds.size.height - px(length)) / 2.).max(px(0.))
    }

    /// 行の升目の、右の端。
    fn right(&self, line: usize) -> Pixels {
        let gap = (self.pitch - self.font_size) / 2.;
        self.bounds.right() - px(self.before + line as f32 * self.pitch + gap - self.scroll)
    }

    fn width(&self) -> f32 {
        let after = if self.titles { 0. } else { AFTER };
        self.before + self.line_count() as f32 * self.pitch + after
    }

    fn longest_scroll(&self) -> f32 {
        (self.width() - f32::from(self.bounds.size.width)).max(0.)
    }

    /// 行の `along` の範囲を覆う、太さ `thickness` の四角。
    fn cell(&self, line: usize, along: Range<f32>, thickness: f32) -> Bounds<Pixels> {
        let over = (thickness - self.font_size) / 2.;
        Bounds::new(
            point(
                self.right(line) - px(self.font_size + over),
                self.top() + px(along.start),
            ),
            size(px(thickness), px(along.end - along.start)),
        )
    }

    /// 本文の位置の、行の番号と、行の始まりからの長さ。
    fn place(&mut self, at: usize, end: bool, cx: &mut App) -> (usize, f32) {
        let index = self.slot_of(at);
        let (slot, laid) = self.laid(index, cx);
        let at = at - slot.start;
        let line = laid.line_at(at, end);
        (slot.line + line, laid.along(line, at))
    }

    /// 行の、`along` にいちばん近い本文の位置と、それが折り返した行の終わりか。
    fn offset_on(&mut self, line: usize, along: f32, cx: &mut App) -> (usize, bool) {
        let index = self.slot_with_line(line);
        let (slot, laid) = self.laid(index, cx);
        let local = (line - slot.line.min(line)).min(laid.lines.len() - 1);
        let at = laid.lines[local].nearest(along);
        let next = laid.lines.get(local + 1);
        let end = next.is_some_and(|next| next.range.start == at);
        (slot.start + at, end)
    }

    fn offset_at(&mut self, position: Point<Pixels>, cx: &mut App) -> (usize, bool) {
        let across = f32::from(self.bounds.right() - position.x) - self.before + self.scroll;
        let line = (across / self.pitch).max(0.) as usize;
        let along = f32::from(position.y - self.top());
        self.offset_on(line.min(self.line_count() - 1), along, cx)
    }

    fn range_bounds(&mut self, range: Range<usize>, cx: &mut App) -> Bounds<Pixels> {
        let end = range.is_empty() && self.at_end && range.start == self.cursor();
        let (line, from) = self.place(range.start, end, cx);
        // 幅の無い範囲は、折り返した所でもカーソルの形で答える。形が変わると、変換を受ける欄の向きまで変わる。
        if range.is_empty() {
            return self.cell(line, from..from + 1., self.font_size);
        }
        let (last, to) = self.place(range.end, true, cx);
        // いくつもの行にまたがるときは、はじめの行だけを答える。
        let to = if last == line {
            to.max(from + 1.)
        } else {
            from + self.font_size
        };
        self.cell(line, from..to, self.font_size)
    }

    // --- 編集 ---

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.follow = true;
        if self.blink.is_some() {
            self.start_blink(cx);
        }
        cx.notify();
    }

    fn start_blink(&mut self, cx: &mut Context<Self>) {
        self.cursor_visible = true;
        self.blink = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK).await;
                let blinked = this.update(cx, |this, cx| {
                    this.cursor_visible = !this.cursor_visible;
                    cx.notify();
                });
                if blinked.is_err() {
                    break;
                }
            }
        }));
    }

    fn select(&mut self, anchor: usize, cursor: usize, cx: &mut Context<Self>) {
        self.selection = anchor.min(cursor)..anchor.max(cursor);
        self.reversed = cursor < anchor;
        self.changed(cx);
    }

    fn move_to(&mut self, at: usize, end: bool, extend: bool, cx: &mut Context<Self>) {
        let anchor = match (extend, self.reversed) {
            (false, _) => at,
            (true, true) => self.selection.end,
            (true, false) => self.selection.start,
        };
        self.at_end = end;
        self.goal = None;
        self.history.end_step();
        self.select(anchor, at, cx);
    }

    /// `range` を `new` に替え、カーソルをその後ろに置く。
    fn replace(&mut self, range: Range<usize>, new: &str, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        self.put(range, new, false);
        self.record();
        self.changed(cx);
    }

    /// ルビと傍点の記号が半分だけ残らないように、`range` を `new` に替える。`marked` なら、変換の途中の文にする。
    fn put(&mut self, range: Range<usize>, new: &str, marked: bool) {
        self.goal = None;
        self.at_end = false;
        let edit = ruby::edit(&self.text, range, new);
        self.text.replace_range(edit.range, &edit.new);
        self.selection = edit.put.end..edit.put.end;
        self.reversed = false;
        self.marked = marked.then_some(edit.put);
        self.split();
    }

    /// 改行をそろえる。名前には入れない。
    fn clean(&self, text: &str) -> String {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        match self.titles {
            true => text.replace('\n', " "),
            false => text,
        }
    }

    fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        self.replace(self.selection.clone(), &self.clean(text), cx);
    }

    fn next(&mut self, at: usize, cx: &mut App) -> usize {
        let index = self.slot_of(at);
        let (slot, laid) = self.laid(index, cx);
        match laid.next_boundary(at - slot.start) {
            Some(next) => slot.start + next,
            // 段落の終わりか、組めなかった段落。
            None => slot.start + slot.after(at - slot.start),
        }
    }

    fn previous(&mut self, at: usize, cx: &mut App) -> usize {
        let index = self.slot_of(at);
        let (slot, laid) = self.laid(index, cx);
        match laid.previous_boundary(at - slot.start) {
            Some(previous) => slot.start + previous,
            None if at == slot.start => at.saturating_sub(1),
            None => slot.start + slot.before(at - slot.start),
        }
    }

    fn word_at(&mut self, at: usize, cx: &mut App) -> Range<usize> {
        let index = self.slot_of(at);
        let (slot, laid) = self.laid(index, cx);
        match laid.word_at(at - slot.start) {
            Some(word) => slot.start + word.start..slot.start + word.end,
            None => at..at,
        }
    }

    /// 前か後ろへ、1文字か1語動いた所。
    fn step(&mut self, forward: bool, by_word: bool, cx: &mut App) -> usize {
        let cursor = self.cursor();
        let near = if forward {
            self.next(cursor, cx)
        } else {
            self.previous(cursor, cx)
        };
        match (by_word, forward) {
            (false, _) => near,
            (true, true) => self.word_at(cursor, cx).end.max(near),
            (true, false) => {
                let word = self.word_at(near, cx);
                if word.is_empty() { near } else { word.start }
            }
        }
    }

    /// 前か後ろの行へ移る。
    fn move_line(&mut self, forward: bool, extend: bool, cx: &mut Context<Self>) {
        let (line, along) = self.place(self.cursor(), self.at_end, cx);
        let along = self.goal.unwrap_or(along);
        let (at, end) = match (forward, line) {
            (false, 0) => (0, false),
            (true, line) if line + 1 >= self.line_count() => (self.text.len(), false),
            (true, line) => self.offset_on(line + 1, along, cx),
            (false, line) => self.offset_on(line - 1, along, cx),
        };
        self.move_to(at, end, extend, cx);
        self.goal = Some(along);
    }

    fn on_last_line(&mut self, cx: &mut App) -> bool {
        let (line, _) = self.place(self.cursor(), self.at_end, cx);
        line + 1 >= self.line_count()
    }

    /// 行の始まりか終わりへ移る。
    fn move_to_edge(&mut self, forward: bool, extend: bool, cx: &mut Context<Self>) {
        let (line, _) = self.place(self.cursor(), self.at_end, cx);
        let index = self.slot_with_line(line);
        let (slot, laid) = self.laid(index, cx);
        let range = &laid.lines[line - slot.line].range;
        let at = slot.start + if forward { range.end } else { range.start };
        self.move_to(at, forward, extend, cx);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // 並べた名前の欄で打たれたキー。
        if !self.focus.is_focused(window) {
            return;
        }
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let (shift, secondary) = (modifiers.shift, modifiers.secondary(cx));
        let mac = cx.platform_info().is_mac();
        let by_word = if mac {
            modifiers.alt
        } else {
            modifiers.control
        };
        // 変換の途中では、これらのキーは変換が使う。
        if self.marked.is_some() && !secondary {
            return;
        }
        match key {
            "tab" => {
                egpui::focus::tab(event, window, cx);
                return;
            }
            "enter" if self.titles => cx.emit(Finished),
            "enter" if !secondary => self.insert("\n", cx),
            "up" | "down" if mac && secondary => self.move_to_edge(key == "down", shift, cx),
            "up" | "down" => {
                let forward = key == "down";
                let at = match (shift || self.selection.is_empty(), forward) {
                    (true, _) => self.step(forward, by_word, cx),
                    (false, true) => self.selection.end,
                    (false, false) => self.selection.start,
                };
                self.move_to(at, false, shift, cx);
            }
            "left" if self.titles && !shift && self.on_last_line(cx) => cx.emit(Finished),
            "left" | "right" => self.move_line(key == "left", shift, cx),
            "home" if secondary => self.move_to(0, false, shift, cx),
            "end" if secondary => self.move_to(self.text.len(), false, shift, cx),
            "home" | "end" => self.move_to_edge(key == "end", shift, cx),
            "backspace" | "delete" => {
                let mut range = self.selection.clone();
                if range.is_empty() {
                    let at = self.step(key == "delete", by_word, cx);
                    range = range.start.min(at)..range.end.max(at);
                }
                self.replace(range, "", cx);
            }
            "z" if secondary => self.undo(shift, cx),
            "y" if secondary && !mac => self.undo(true, cx),
            "a" if secondary => self.select(0, self.text.len(), cx),
            "c" | "x" if secondary => self.copy(key == "x", cx),
            "v" if secondary => {
                // ブラウザではここで読めない。キーを止めずに任せると、`replace_text_in_range` で届く。
                let Some(text) = cx
                    .read_clipboard(ClipboardKind::Standard)
                    .and_then(|item| item.text())
                else {
                    return;
                };
                self.insert(&text, cx);
            }
            // 文字は `replace_text_in_range` で届く。
            _ => return,
        }
        cx.stop_propagation();
    }

    /// 選んでいる字を写す。`cut` なら、本文から消す。
    fn copy(&mut self, cut: bool, cx: &mut Context<Self>) {
        if self.selection.is_empty() || cut && self.read_only {
            return;
        }
        let text = ruby::copied(&self.text, self.selection.clone());
        cx.write_clipboard(ClipboardKind::Standard, ClipboardItem::new_string(text));
        if cut {
            self.insert("", cx);
        }
    }

    // --- 右クリックのメニュー ---

    /// メニューを開く。選んでいる字の上でなければ、カーソルも移す。
    fn open_menu(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.record();
        let (at, end) = self.offset_at(event.position, cx);
        let selected = &self.selection;
        if selected.is_empty() || !(selected.start..=selected.end).contains(&at) {
            self.move_to(at, end, false, cx);
        }
        self.menu = Some(event.position);
        // 押したときに焦点を取る外側の枠に、渡さない。
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    fn render_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let enabled = |action| match action {
            TextMenuAction::Cut => !self.selection.is_empty() && !self.read_only,
            TextMenuAction::Copy => !self.selection.is_empty(),
            TextMenuAction::Paste => !self.read_only,
            TextMenuAction::SelectAll => !self.text.is_empty(),
        };
        let (chosen, closed) = (cx.entity(), cx.entity());
        let on_select = move |action, _: &mut Window, cx: &mut App| {
            chosen.update(cx, |this, cx| match action {
                TextMenuAction::Cut => this.copy(true, cx),
                TextMenuAction::Copy => this.copy(false, cx),
                TextMenuAction::Paste => this.paste(cx),
                TextMenuAction::SelectAll => this.select(0, this.text.len(), cx),
            })
        };
        let on_close = move |_: &mut Window, cx: &mut App| {
            closed.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
            })
        };
        let at = self.menu?;
        let more = self.menu_items.as_ref();
        let more = more.map(|items| items(&self.text, self.selection.clone(), cx));
        let more = more.unwrap_or_default();
        Some(text_menu(at, more, enabled, on_select, on_close, cx))
    }

    /// メニューからの貼り付け。ブラウザは、利用者に許可を聞いてから渡すことがある。
    fn paste(&mut self, cx: &mut Context<Self>) {
        let read = cx.read_clipboard_async(ClipboardKind::Standard);
        cx.spawn(async move |this, cx| {
            let Ok(Some(item)) = read.await else { return };
            let Some(text) = item.text() else { return };
            this.update(cx, |this, cx| this.insert(&text, cx)).ok();
        })
        .detach();
    }

    // --- マウスと指 ---

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        if !self.read_only {
            window.request_virtual_keyboard();
        }
        // ブラウザの変換は、押しても続くことがある。変換の途中の範囲は、終わるまで持ち続ける。
        self.record();
        let (at, end) = self.offset_at(event.position, cx);
        match event.click_count {
            2 => {
                let word = self.word_at(at, cx);
                self.select(word.start, word.end, cx);
            }
            3.. => {
                // 段落。改行は含めない。
                let start = self.text[..at].rfind('\n').map_or(0, |found| found + 1);
                let end = self.text[at..]
                    .find('\n')
                    .map_or(self.text.len(), |found| at + found);
                self.select(start, end, cx);
            }
            _ => {
                self.selecting = true;
                self.move_to(at, end, event.modifiers.shift, cx);
            }
        }
    }

    /// 長押しした所の、同じ種類の字の続きを選び、指を動かしたら、そこまで延ばす。
    fn hold(&mut self, event: &LongPressEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (at, _) = self.offset_at(event.position, cx);
        match event.phase {
            TouchPhase::Started => {
                window.focus(&self.focus, cx);
                self.record();
                self.history.end_step();
                self.selecting = true;
                let slot = &self.slots[self.slot_of(at)];
                let run = script_run_at(slot.shown.text(), slot.shown.to_shown(at - slot.start));
                let whole = |at| slot.start + slot.shown.to_text(at);
                self.held = whole(run.start)..whole(run.end);
                self.select(self.held.start, self.held.end, cx);
            }
            TouchPhase::Moved if at < self.held.start => self.select(self.held.end, at, cx),
            TouchPhase::Moved => self.select(self.held.start, at.max(self.held.end), cx),
            _ => {
                self.selecting = false;
                cx.notify();
            }
        }
    }

    fn on_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        // 名前は、本文と一緒に送られる。
        if self.titles {
            return;
        }
        let delta = event
            .delta
            .pixel_delta(px(self.pitch), window.viewport_size());
        let forward = if event.source == ScrollSource::Touch {
            // 勢いを指で止めただけのときに、押したことにしない。
            window.prevent_default();
            delta.x
        } else {
            // 縦のホイールも、行の進む向きに送る。
            delta.x - delta.y
        };
        let scroll = (self.scroll + f32::from(forward)).clamp(0., self.longest_scroll());
        // 動かないときに描き直すと、指の勢いがいつまでも終わらない。
        if scroll != self.scroll {
            self.scroll = scroll;
            self.follow = false;
            window.invalidate_character_coordinates();
            cx.notify();
        }
        cx.stop_propagation();
    }

    // --- 描く ---

    /// 名前を、1行の長さを `length` にして組む。並べるのに要る幅を返す。
    fn fit(&mut self, length: f32, cx: &mut App) -> f32 {
        let columns = ((length / self.font_size) as usize).max(LEAST_COLUMNS);
        if columns != self.columns {
            self.columns = columns;
            self.slots.iter_mut().for_each(|slot| slot.laid = None);
        }
        for index in 0..self.slots.len() {
            self.lay(index, cx);
        }
        self.number();
        self.width()
    }

    /// 本文の前に並べる名前と、境目の線。`arrange` のあとで、本文と同じコマの中に置く。
    fn place_heading(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let heading = self.heading.clone()?;
        let length = px(self.columns as f32 * self.font_size);
        let width = px(self.before - self.margin - title::GAPS.1);
        let right = self.bounds.right() - px(self.margin - self.scroll);
        let origin = point(right - width, self.top() - px(EDGE));
        if right <= self.bounds.left() || origin.x >= self.bounds.right() {
            return None;
        }
        let line = div()
            .absolute()
            .left_0()
            .top(px(EDGE))
            .w(px(1.))
            .h(length)
            .bg(cx.theme().border);
        let mut heading = div()
            .relative()
            .w(width)
            .h(length + px(EDGE * 2.))
            .block_mouse_except_scroll()
            .child(heading)
            .child(line)
            .into_any_element();
        let room = size(AvailableSpace::MaxContent, AvailableSpace::MaxContent);
        heading.prepaint_as_root(origin, room, window, cx);
        Some(heading)
    }

    /// 面の大きさに合わせて、見えている段落とカーソルの段落を組み、送る位置を決める。
    fn arrange(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.width();
        // つまみが動かされていたら、それに合わせる。
        let moved = self.bar.offset().x - self.bar_at;
        if moved.abs() > px(0.5) {
            self.scroll += f32::from(moved);
            self.follow = false;
        }
        self.bounds = bounds;
        let room = f32::from(bounds.size.height) - EDGE * 2.;
        // 名前の長さは、本文が `fit` で決める。
        let columns = match self.titles {
            true => self.columns,
            false => ((room / self.font_size) as usize).clamp(LEAST_COLUMNS, self.measure),
        };
        if columns != self.columns {
            let top = self.top_line();
            self.columns = columns;
            self.slots.iter_mut().for_each(|slot| slot.laid = None);
            self.number();
            self.keep_top(top);
            // 書いている間は、行の長さが変わってもカーソルを見失わない。
            self.follow |= self.focus.is_focused(window);
        }
        let length = self.columns as f32 * self.font_size;
        self.before = self.margin;
        if let Some(heading) = &self.heading {
            let width = heading.update(cx, |heading, cx| heading.fit(length, cx));
            self.before += width + title::GAPS.0 + title::GAPS.1;
        }
        if std::mem::take(&mut self.follow) {
            let (line, _) = self.place(self.cursor(), self.at_end, cx);
            let near = self.before + line as f32 * self.pitch;
            let width = f32::from(bounds.size.width);
            self.scroll = self
                .scroll
                .max(near + self.pitch + KEEP - width)
                .min((near - KEEP).max(0.));
            // 始めの行では、余白まで見せる。
            if line == 0 {
                self.scroll = 0.;
            }
            window.invalidate_character_coordinates();
        }
        loop {
            self.scroll = self.scroll.clamp(0., self.longest_scroll());
            let top = self.top_line();
            let mut laid = false;
            for index in self.visible() {
                laid |= self.lay(index, cx);
            }
            if !laid {
                break;
            }
            self.number();
            self.keep_top(top);
        }
        let rest = self.lay_more(cx);
        self.scroll = self.scroll.clamp(0., self.longest_scroll());
        self.bar_at = px(self.scroll - self.longest_scroll());
        self.bar.set_offset(point(self.bar_at, px(0.)));
        if rest || self.width() != was {
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
    }

    /// 見えていない段落を、時間を区切って組む。残っていれば `true`。
    fn lay_more(&mut self, cx: &mut App) -> bool {
        let started = Instant::now();
        let top = self.top_line();
        let mut laid = false;
        let mut rest = false;
        for index in 0..self.slots.len() {
            if self.slots[index].laid.is_some() {
                continue;
            }
            if started.elapsed() > BUDGET {
                rest = true;
                break;
            }
            laid |= self.lay(index, cx);
        }
        if laid {
            self.number();
            self.keep_top(top);
        }
        rest
    }

    /// 面に見えている段落。
    fn visible(&self) -> Range<usize> {
        let lines = self.visible_lines();
        self.slot_with_line(lines.start)..self.slot_with_line(lines.end) + 1
    }

    fn visible_lines(&self) -> Range<usize> {
        let first = (self.scroll - self.before) / self.pitch;
        let last = first + f32::from(self.bounds.size.width) / self.pitch;
        first.max(0.) as usize..last.max(0.) as usize + 1
    }

    fn paint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let theme = cx.theme().clone();
        let focused = self.menu.is_some() || self.focus.is_focused(window);
        for bounds in self.bands(self.selection.clone(), self.pitch) {
            window.paint_quad(fill(bounds, theme.accent.opacity(0.25)));
        }
        if let Some(marked) = self.marked.clone() {
            for bounds in self.bands(marked, self.font_size) {
                // 変換の途中の線は、行の右に引く。
                let line = Bounds::new(
                    point(bounds.right() + px(2.), bounds.top()),
                    size(px(1.), bounds.size.height),
                );
                window.paint_quad(fill(line, theme.text_primary));
            }
        }
        if self.text.is_empty() {
            let placeholder = Slot::new(&self.placeholder, None);
            let empty = typeset(
                &placeholder.shown,
                self.font_size,
                self.columns,
                self.face,
                cx,
            );
            let slot = Slot {
                lines: empty.lines.len(),
                laid: Some(empty),
                ..placeholder
            };
            self.paint_slot(&slot, theme.text_muted, window, cx);
        } else {
            for slot in &self.slots[self.visible()] {
                self.paint_slot(slot, theme.text_primary, window, cx);
            }
        }
        if focused && !self.read_only && self.selection.is_empty() && self.cursor_visible {
            let (line, along) = self.place(self.cursor(), self.at_end, cx);
            let caret = self.cell(line, along..along + 1., self.font_size * 1.3);
            window.paint_quad(fill(caret, theme.text_primary));
        }
    }

    /// 見えている行の中で、本文の範囲を覆う四角。
    fn bands(&self, range: Range<usize>, thickness: f32) -> Vec<Bounds<Pixels>> {
        let mut bands = Vec::new();
        if range.is_empty() {
            return bands;
        }
        for slot in &self.slots[self.visible()] {
            let Some(laid) = &slot.laid else { continue };
            for (index, line) in laid.lines.iter().enumerate() {
                let start = range.start.max(slot.start + line.range.start);
                let end = range.end.min(slot.start + line.range.end);
                if start < end {
                    let along =
                        laid.along(index, start - slot.start)..laid.along(index, end - slot.start);
                    bands.push(self.cell(slot.line + index, along, thickness));
                }
            }
        }
        bands
    }

    fn paint_slot(&self, slot: &Slot, color: Hsla, window: &mut Window, cx: &mut App) {
        let Some(laid) = &slot.laid else { return };
        let font_id = window.text_system().resolve_font(&font(family(self.face)));
        let shown = self.visible_lines();
        for (index, line) in laid.lines.iter().enumerate() {
            let index = slot.line + index;
            if !shown.contains(&index) {
                continue;
            }
            let origin = point(self.right(index), self.top());
            // 描けない字があっても、ほかの字は描く。
            for glyph in &line.glyphs {
                let turn = if glyph.rotated { FRAC_PI_2 } else { 0. };
                let _ = window.paint_glyph_rotated(
                    origin + point(px(-glyph.across), px(glyph.along)),
                    font_id,
                    GlyphId(glyph.id),
                    px(glyph.size),
                    color,
                    radians(turn),
                );
            }
            for dash in &line.dashes {
                // 前後の字に付かないよう、両端を少し空ける。
                let gap = self.font_size * 0.07;
                let dash = dash.start + gap..dash.end - gap;
                // 太さが場所によって変わらないよう、画素にそろえる。
                let mut dash = self.cell(index, dash, 1.);
                dash.origin.x = dash.origin.x.round();
                window.paint_quad(fill(dash, color));
            }
            for dot in &line.dots {
                let width = self.font_size * DOT;
                let at = point(self.font_size * BESIDE - width / 2., dot - width / 2.);
                let dot = Bounds::new(origin + at.map(px), size(px(width), px(width)));
                window.paint_quad(fill(dot, color).corner_radii(px(width / 2.)));
            }
            for missing in &line.missing {
                let text = &missing.text;
                if text.starts_with(char::is_control) {
                    continue;
                }
                let run = TextRun {
                    len: text.len(),
                    font: rare::full_font(self.face, cx),
                    color,
                    ..TextRun::default()
                };
                let size = px(missing.size);
                let shaped = window.text_system().shape_line(
                    SharedString::from(text.clone()),
                    size,
                    &[run],
                    None,
                );
                let at = origin
                    + point(
                        px(-missing.middle) - shaped.width / 2.,
                        px(missing.along + (missing.length - missing.size) / 2.),
                    );
                let _ = shaped.paint(at, size, TextAlign::Left, None, window, cx);
            }
        }
    }

    /// 選んでいる間は、面の外に出ても受ける。
    fn listen(&self, area: &Hitbox, window: &mut Window, cx: &mut Context<Self>) {
        // 勢いで送られている間に面の外へ置いた指は、ふつうの指として扱う。
        window.insert_fling_hitbox(area);
        let (this, pressed) = (cx.entity(), area.clone());
        window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
            let started = event.phase == TouchPhase::Started;
            if !phase.bubble() || started && !pressed.is_hovered(window) {
                return;
            }
            this.update(cx, |this, cx| {
                if started || this.selecting {
                    window.prevent_default();
                    this.hold(event, window, cx);
                }
            });
        });
        if !self.selecting {
            return;
        }
        let this = cx.entity();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if !phase.bubble() {
                return;
            }
            this.update(cx, |this, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    let (at, end) = this.offset_at(event.position, cx);
                    this.move_to(at, end, true, cx);
                } else {
                    this.selecting = false;
                    cx.notify();
                }
            });
        });
        let this = cx.entity();
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
            if phase.capture() {
                this.update(cx, |this, cx| {
                    this.selecting = false;
                    cx.notify();
                });
            }
        });
    }

    // --- 変換に答える ---

    fn bytes_of(&self, range: Range<usize>) -> Range<usize> {
        to_bytes(&self.slots, range.start)..to_bytes(&self.slots, range.end)
    }

    fn units_of(&self, range: Range<usize>) -> Range<usize> {
        to_units(&self.slots, range.start)..to_units(&self.slots, range.end)
    }

    /// 書き換える範囲。指定が無ければ、変換の途中の範囲か、選んでいる範囲。
    fn target(&self, range: Option<Range<usize>>) -> Range<usize> {
        match (range, &self.marked) {
            (Some(range), _) => self.bytes_of(range),
            (None, Some(marked)) => marked.clone(),
            (None, None) => self.selection.clone(),
        }
    }
}

impl EntityInputHandler for VerticalText {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.bytes_of(range);
        *adjusted = Some(self.units_of(range.clone()));
        let slots = self.slot_of(range.start)..self.slot_of(range.end) + 1;
        let shown = self.slots[slots].iter().map(|slot| {
            let within = |at: usize| {
                let at = at.saturating_sub(slot.start).min(slot.text.len());
                slot.shown.to_shown(at)
            };
            &slot.shown.text()[within(range.start)..within(range.end)]
        });
        Some(shown.collect::<Vec<_>>().join("\n"))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.units_of(self.selection.clone()),
            reversed: self.reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.clone().map(|marked| self.units_of(marked))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.end_marked();
        self.changed(cx);
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace(self.target(range), &self.clean(text), cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.target(range);
        let text = self.clean(text);
        if self.read_only {
            return;
        }
        // 変換の途中の文は、履歴に入れない。
        self.put(range, &text, !text.is_empty());
        if text.is_empty() {
            self.record();
            return self.changed(cx);
        }
        self.changed(cx);
        let start = self.marked.as_ref().map(|marked| marked.start);
        if let Some((selected, start)) = selected.zip(start) {
            let base = self.units_of(start..start).start;
            let selected = self.bytes_of(base + selected.start..base + selected.end);
            self.select(selected.start, selected.end, cx);
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.bytes_of(range);
        Some(self.range_bounds(range, cx))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let (at, _) = self.offset_at(position, cx);
        Some(self.units_of(at..at).start)
    }
}

impl Render for VerticalText {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let long = Scrollbar::shown(&self.bar, false);
        let surface = canvas(
            {
                let this = this.clone();
                move |bounds, window, cx| {
                    this.update(cx, |this, cx| this.arrange(bounds, window, cx));
                    let area = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                    let heading = window
                        .with_content_mask(Some(ContentMask { bounds }), |window| {
                            this.update(cx, |this, cx| this.place_heading(window, cx))
                        });
                    (area, heading)
                }
            },
            move |bounds, (area, heading), window, cx| {
                if !this.read(cx).read_only {
                    let focus = this.read(cx).focus.clone();
                    let input = ElementInputHandler::new(bounds, this.clone());
                    window.handle_input(&focus, input, cx);
                }
                this.update(cx, |this, cx| this.listen(&area, window, cx));
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    this.update(cx, |this, cx| this.paint(window, cx));
                    if let Some(mut heading) = heading {
                        heading.paint(window, cx);
                    }
                });
            },
        );
        let waiting = match Display::get(cx).loading(self.face) {
            Loading::Done => None,
            Loading::Failed => {
                Some("書体を読み込めませんでした。つながったら、もう一度読み込みます。")
            }
            Loading::NotYet | Loading::Now => Some("書体を読み込んでいます…"),
        };
        if let Some(waiting) = waiting {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(PanelNote::new(waiting));
        }
        div()
            .relative()
            .size_full()
            // 本文と同じ幅の空の面。スクロールバーに、本文の長さを伝える。
            .child(
                div()
                    .id("length")
                    .absolute()
                    .size_full()
                    .overflow_x_scroll()
                    .track_scroll(&self.bar)
                    .child(div().h_full().flex_none().w(px(self.width()))),
            )
            .child(
                div()
                    .id("text")
                    .absolute()
                    .size_full()
                    .track_focus(&self.focus)
                    .cursor(CursorStyle::IBeamCursorForVerticalLayout)
                    .on_key_down(cx.listener(Self::on_key_down))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::open_menu))
                    .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                        if !window.default_prevented() && this.focus.is_focused(window) {
                            window.blur(cx);
                        }
                    }))
                    .on_scroll(cx.listener(Self::on_scroll))
                    .child(surface.size_full()),
            )
            .when(long, |view| {
                view.child(Scrollbar::new("text-bar".into(), &self.bar, false).min_thumb(32.))
            })
            .child(scrollbar::watch_overflow(
                "text-bar".into(),
                &self.bar,
                false,
                long,
                window,
                cx,
            ))
            .children(self.render_menu(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_paragraph_in_view_is_found_after_edits_before_it() {
        // 見ているのは「う」。
        let (text, top) = ("あ\nい\nう\nえ", (2, 8));
        let moved = |range, new| moved_slot(text, top, &range, new);
        assert_eq!(moved(4..4, "か\nき\n"), 4);
        assert_eq!(moved(8..8, "か\n"), 3);
        assert_eq!(moved(4..8, ""), 1);
        assert_eq!(moved(0..3, "か"), 2);
        // 見ている段落の中と、その後ろでは変わらない。
        assert_eq!(moved(8..8, "か"), 2);
        assert_eq!(moved(8..12, ""), 2);
        assert_eq!(moved(12..12, "か\n"), 2);
    }

    #[test]
    fn places_are_told_in_both_units() {
        for text in ["", "海", "a海\n𠮷野\n\n😀い\n"] {
            let mut slots: Vec<Slot> = text.split('\n').map(|text| Slot::new(text, None)).collect();
            number(&mut slots, 4);
            let mut units = 0;
            for (at, c) in text.char_indices() {
                assert_eq!(to_units(&slots, at), units);
                for inside in units..units + c.len_utf16() {
                    assert_eq!(to_bytes(&slots, inside), at);
                }
                units += c.len_utf16();
            }
            assert_eq!(to_units(&slots, text.len()), units);
            assert_eq!(to_bytes(&slots, units), text.len());
            assert_eq!(to_bytes(&slots, units + 9), text.len());
        }
    }

    #[test]
    fn places_pass_over_the_signs_of_ruby() {
        let text = "a\n青｜海《うみ》だ";
        let mut slots: Vec<Slot> = text.split('\n').map(|text| Slot::new(text, None)).collect();
        number(&mut slots, 4);
        let word = text.find('｜').unwrap();
        let after = text.find('だ').unwrap();
        assert_eq!((to_units(&slots, word), to_units(&slots, after)), (3, 4));
        assert_eq!((to_bytes(&slots, 3), to_bytes(&slots, 4)), (word, after));
        assert_eq!(to_units(&slots, text.len()), 5);
    }
}
