//! 資料のページに入れる画像。
//!
//! 縮めた画像をこの端末に残し、クラウドを使っていれば、封をして置き場に上げる。ほかの端末の画像は、画面に出たときに
//! 取ってきて、この端末にも残す。文書には、[`pick`] の返す番号だけを入れる。
//!
//! 画像は、初めに入れた文書（作品か本棚）が消えるまで残す。ほかの文書でも使っていれば、[`draw`] がその文書の分も
//! 控えるので、どちらも消えるまで残る。ページから外しただけの画像は、消さない。

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt,
    sync::Arc,
    time::Duration,
};

use async_channel::{Receiver, Sender};
use egpui::{
    ActiveTheme,
    page_editor::{CropArea, ImageSize, PageImage, PictureView},
};
use fuminel_core::{Id, State, new_id};
use fuminel_protocol::{Doc, IMAGE, Image, ImageAnswer, ToServer};
use gpui::{
    App, AsyncApp, Bounds, Corners, Entity, EntityId, FutureExt, Global, ImageFrame, IntoElement,
    ObjectFit, ParentElement, Pixels, RenderImage, SharedString, Size, Styled, Task, Window,
    canvas, div, point, prelude::FluentBuilder, px, size,
};
use web_time::Instant;

use crate::{
    cloud::{self, Cloud, Unsent},
    host::{self, Picked, Request, Written},
};

/// 縮めたあとの、長い辺の画素。
pub(crate) const SIDE: u32 = 2048;
/// 画像を残す名前の頭。後ろに番号を付ける。
pub(crate) const PLACE: &str = "image/";
/// まだクラウドに送っていない印を残す名前の頭。後ろに番号を付ける。クラウドを使っていなくても残し、あとで使い
/// 始めたときに送る。
pub(crate) const UNSENT: &str = "image-unsent/";
/// 初めに入れた文書のほかの文書でも使っている印を残す名前の頭。後ろに、番号と、その文書の番号を付ける。
pub(crate) const USED: &str = "image-used/";
/// 印の中身。
const MARK: [u8; 1] = [1];
/// 出せなかった画像と、送れなかった画像を、もう一度試すまでの長さ。
const AGAIN: Duration = Duration::from_secs(15);
/// 容量がいっぱいで送れなかったか、同じ端末のほかの画面が送っているはずの画像を、試すまでの長さ。
const LATER: Duration = Duration::from_secs(60);
/// サーバーの返事と、置き場とのやり取りを待つ長さ。
const PATIENCE: Duration = Duration::from_secs(20);
const MOVING: Duration = Duration::from_secs(120);
/// 同時に下ろす数。
const TAKING: usize = 4;
/// これより長くかかるときだけ、読んでいることを文で出す。
const SLOW: Duration = Duration::from_millis(300);
/// 画面のこれだけ外にある画像も、先に読む。
const NEAR: f32 = 400.;
/// 画素にしたものを、画面に出ていなくても持っておく大きさ。
const HELD: usize = 96 << 20;
/// 封をすると増える大きさより、少し多め。
const SEAL: u64 = 8 << 10;

/// 文書に入れる番号。場所を先に空けておけるように、大きさも入れる。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Key {
    image: Image,
    width: u32,
    height: u32,
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}-{}x{}", self.image, self.width, self.height)
    }
}

impl Key {
    fn parse(key: &str) -> Option<Self> {
        let (image, size) = key.split_once('-')?;
        let (width, height) = size.split_once('x')?;
        let side = |side: &str| side.parse().ok().filter(|side| (1..=SIDE).contains(side));
        Some(Self {
            image: parse(image)?,
            width: side(width)?,
            height: side(height)?,
        })
    }
}

/// 番号の、名前に使う形を読む。
fn parse(name: &str) -> Option<Image> {
    let plain = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    if name.len() != 32 || !name.bytes().all(plain) {
        return None;
    }
    let (doc, id) = name.split_at(16);
    Some(Image {
        doc: Doc::from_str_radix(doc, 16).ok()?,
        id: u64::from_str_radix(id, 16).ok()?,
    })
}

/// 画面に出したことのある画像。
struct Shown {
    stage: Stage,
    /// 最後に画面に出た時刻。
    seen: Instant,
    /// 読み終えたら描き直す所。
    views: BTreeSet<EntityId>,
}

enum Stage {
    Loading(Instant),
    Ready(Arc<RenderImage>),
    /// 出せないわけと、次に試す時刻。
    Failed(&'static str, Instant),
}

struct Images {
    shown: HashMap<Image, Shown>,
    /// 初めに入れた文書のほかで使っている画像と、クラウドに伝えた接続。
    used: HashMap<(Doc, Image), Option<u64>>,
    /// まだ送っていない画像と、送ってよくなる時刻。
    unsent: BTreeMap<Image, Instant>,
    /// 1枚ずつ送る。
    sending: bool,
    full: bool,
    /// 終わりに見た接続。
    link: Option<u64>,
    /// 同時に下ろす数だけ入っている札。
    taking: (Sender<()>, Receiver<()>),
}

impl Global for Images {}

pub(crate) fn init(cx: &mut App) {
    let taking = async_channel::bounded(TAKING);
    for _ in 0..TAKING {
        let _ = taking.0.try_send(());
    }
    cx.set_global(Images {
        shown: HashMap::new(),
        used: HashMap::new(),
        unsent: BTreeMap::new(),
        sending: false,
        full: false,
        link: None,
        taking,
    });
    // クラウドを使い始めたら、残っていた画像を送る。
    cx.observe_new(|_: &mut Cloud, _, cx| {
        let cloud = cx.entity();
        let reading = host::read(UNSENT, cx);
        let app: &mut App = cx;
        app.observe(&cloud, |_, cx| follow(cx)).detach();
        app.spawn(async move |cx| {
            let marks = reading.await.unwrap_or_default();
            cx.update(|cx| {
                let left = marks.iter().filter_map(|(name, _)| unsent(name));
                let left: Vec<_> = left.map(|image| (image, Instant::now())).collect();
                cx.global_mut::<Images>().unsent = left.into_iter().collect();
                follow(cx);
            });
        })
        .detach();
    })
    .detach();
}

/// 送っていない印の名前から、番号を読む。
fn unsent(name: &str) -> Option<Image> {
    parse(name.strip_prefix(UNSENT)?)
}

// --- 足す ---

/// 利用者に画像を選んでもらい、縮めて残し、ページの文に入れる番号を返す。やめたら `None`、失敗したら、利用者に
/// 見せる文を返す。
///
/// `document` は、画像を入れる作品の番号。本棚の文書なら `LIBRARY`。押したときにすぐ呼ばないと、選ぶ窓が開かない
/// ことがある。
pub(crate) fn pick(
    document: Id,
    incoming: Option<Request<Option<Picked>>>,
    cx: &mut App,
) -> Task<Result<Option<String>, SharedString>> {
    let refusal = |size: u64, cx: &App| cloud::get(cx)?.read(cx).refuses_image(size);
    if let Some(refusal) = refusal(0, cx) {
        return Task::ready(Err(refusal.into()));
    }
    let picking = incoming.unwrap_or_else(|| host::get(cx).pick_image(SIDE));
    cx.spawn(async move |cx| {
        let picked = picking
            .await
            .map_err(|_| "この画像は読めませんでした。JPEG や PNG などの画像を選んでください。")?;
        let Some(picked) = picked else {
            return Ok(None);
        };
        let size = picked.bytes.len() as u64 + SEAL;
        if size > IMAGE {
            return Err("画像が大きすぎて、足せません。".into());
        }
        if let Some(refusal) = cx.update(|cx| refusal(size, cx)) {
            return Err(refusal.into());
        }
        let image = Image {
            doc: document,
            id: new_id(),
        };
        let place = format!("{PLACE}{image}");
        let parts = vec![
            (place.clone(), Some(picked.bytes)),
            (format!("{UNSENT}{image}"), Some(MARK.to_vec())),
        ];
        let writing = cx.update(|cx| host::write(parts, (place, None), cx));
        if writing.await != Ok(true) {
            return Err("この端末に、画像を残せませんでした。".into());
        }
        cx.update(|cx| {
            let images = cx.global_mut::<Images>();
            images.unsent.insert(image, Instant::now());
            follow(cx);
        });
        let key = Key {
            image,
            width: picked.width,
            height: picked.height,
        };
        Ok(Some(key.to_string()))
    })
}

// --- 描く ---

const DEFAULT_PERCENT: u8 = 75;

/// 資料とテンプレートに共通の空枠。75%のときだけ印を省く。
pub(crate) const SIZES: &[ImageSize] = &[
    ImageSize {
        suffix: "#p25",
        percent: 25,
    },
    ImageSize {
        suffix: "#p50",
        percent: 50,
    },
    ImageSize {
        suffix: "",
        percent: DEFAULT_PERCENT,
    },
    ImageSize {
        suffix: "#p100",
        percent: 100,
    },
];

/// 画像の後ろの印は、その画像を置いた欄に対する幅の割合。空枠にも同じ印を使う。
pub(crate) fn slot_percent(suffix: &str) -> Option<u8> {
    if suffix.is_empty() {
        return Some(DEFAULT_PERCENT);
    }
    let width = suffix.strip_prefix("#p")?.parse().ok()?;
    (20..=100).contains(&width).then_some(width)
}

fn picture(text: &str) -> Option<(Key, u8)> {
    let text = text.split_once("#c").map_or(text, |(base, _)| base);
    let (id, suffix) = text.split_at(text.find('#').unwrap_or(text.len()));
    Some((Key::parse(id)?, slot_percent(suffix)?))
}

pub(crate) fn percent(text: &str) -> Option<u8> {
    slot_percent(text).or_else(|| picture(text).map(|(_, percent)| percent))
}

pub(crate) fn resized(text: &str, percent: Option<u8>) -> String {
    let id = text.split('#').next().unwrap_or(text);
    let crop = text.find("#c").map_or("", |at| &text[at..]);
    match percent {
        Some(p) if p != DEFAULT_PERCENT => format!("{id}#p{p}{crop}"),
        _ => format!("{id}{crop}"),
    }
}

/// 元画像の各辺を1万分の1まで記録する。画像そのものとほかの貼り付け先には触れない。
pub(crate) fn cropped(text: &str, area: CropArea) -> String {
    let base = text.split_once("#c").map_or(text, |(base, _)| base);
    let [l, t, r, b] = [area.left, area.top, area.right, area.bottom]
        .map(|x| (x.clamp(0., 1.) * 10000.).round() as u16);
    if (l, t, r, b) == (0, 0, 10000, 10000) || l >= r || t >= b {
        return base.to_owned();
    }
    format!("{base}#c{l},{t},{r},{b}")
}

fn crop_area(text: &str) -> Option<CropArea> {
    let (_, coords) = text.split_once("#c")?;
    let mut parts = coords.split(',');
    let mut edge = || {
        parts
            .next()?
            .parse::<u16>()
            .ok()
            .filter(|n| *n <= 10000)
            .map(|n| f32::from(n) / 10000.)
    };
    let area = CropArea {
        left: edge()?,
        top: edge()?,
        right: edge()?,
        bottom: edge()?,
    };
    (parts.next().is_none() && area.left < area.right && area.top < area.bottom).then_some(area)
}

/// 表示する範囲に合わせて元画像を動かし、枠からはみ出した分だけを隠す。
fn crop_bounds(
    bounds: Bounds<Pixels>,
    area: CropArea,
    ratio: f32,
) -> (Bounds<Pixels>, Bounds<Pixels>) {
    let width = bounds.size.width.min(bounds.size.height * ratio);
    let height = width / ratio;
    let visible = Bounds::new(
        bounds.origin
            + point(
                (bounds.size.width - width) / 2.,
                (bounds.size.height - height) / 2.,
            ),
        size(width, height),
    );
    let full = size(
        width / (area.right - area.left),
        height / (area.bottom - area.top),
    );
    let origin = visible.origin - point(full.width * area.left, full.height * area.top);
    (visible, Bounds::new(origin, full))
}

fn inline(room: Pixels, percent: u8, ratio: f32) -> Size<Pixels> {
    // 極端に縦長でも、1枚が画面を何十枚も占めないようにする。
    let width = room * (f32::from(percent) / 100.);
    fit(size(width, room * 3.), ratio)
}

fn fit(room: Size<Pixels>, ratio: f32) -> Size<Pixels> {
    let width = room.width.min(room.height * ratio);
    // 極端に細長い画像でも押せる広さを確保する。画像自体は Contain で枠内に収める。
    size(
        width.max(px(44.)).min(room.width),
        (width / ratio).max(px(44.)).min(room.height),
    )
}

/// 画面に出たときに読み、読めるまでは枠と文を出す。拡大時は画面に画像全体を収める。
/// 初めに入れた文書と違えば、その文書でも使っていると控える。
pub(crate) fn draw(
    document: Id,
    text: &str,
    mode: PictureView,
    window: &mut Window,
    cx: &mut App,
) -> PageImage {
    let theme = cx.theme();
    let (border, back, muted) = (theme.border, theme.surface_raised, theme.text_muted);
    let frame = |text: Option<&'static str>| {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .rounded(px(4.))
            .border_1()
            .border_color(border)
            .bg(back)
            .text_size(px(13.))
            .text_color(muted)
            .children(text)
    };
    let Some((key, percent)) = picture(text) else {
        let text = frame(Some("画像の番号が正しくありません"));
        return PageImage {
            width: match mode {
                PictureView::Inline(width) => width,
                _ => px(240.),
            },
            height: px(80.),
            crop: None,
            content: div().w_full().h(px(80.)).child(text).into_any_element(),
        };
    };
    let area = crop_area(text).unwrap_or(CropArea::FULL);
    let original = key.width as f32 / key.height as f32;
    let ratio = original * (area.right - area.left) / (area.bottom - area.top);
    let dimensions = match mode {
        PictureView::Inline(width) => inline(width, percent, ratio),
        PictureView::Preview => fit(
            window
                .viewport_size()
                .map(|side| (side - px(48.)).max(px(1.))),
            original,
        ),
        PictureView::Crop(room) => {
            let width = room.width.min(room.height * original);
            size(width, width / original)
        }
    };
    let (image, view) = (key.image, window.current_view());
    note_use(document, image, cx);
    let shown = cx.global_mut::<Images>().shown.get_mut(&image);
    let stage = shown.map(|shown| {
        shown.views.insert(view);
        &shown.stage
    });
    let (ready, text) = match stage {
        None => (None, None),
        Some(Stage::Loading(since)) => {
            let slow = since.elapsed() >= SLOW;
            (None, slow.then_some("画像を読み込んでいます"))
        }
        Some(Stage::Ready(image)) => (Some(image.clone()), None),
        Some(Stage::Failed(why, _)) => (None, Some(*why)),
    };
    let missing = ready.is_none();
    let picture = canvas(
        move |bounds, window, cx| {
            if window
                .content_mask()
                .bounds
                .intersects(&bounds.dilate(px(NEAR)))
            {
                see(image, view, cx);
            }
        },
        move |bounds, (), window, _| {
            if let Some(image) = ready {
                // 描けないのは、画面が無くなったときだけ。
                let (bounds, picture) =
                    if matches!(mode, PictureView::Inline(_)) && area != CropArea::FULL {
                        crop_bounds(bounds, area, ratio)
                    } else {
                        (bounds, ObjectFit::Contain.get_bounds(bounds, image.size(0)))
                    };
                let _ = window.paint_image(bounds, picture, Corners::all(px(6.)), image, 0, false);
            }
        },
    );
    let content = div()
        .relative()
        .w(dimensions.width)
        .h(dimensions.height)
        .when(missing, |place| place.child(frame(text)))
        .child(picture.absolute().inset_0().size_full())
        .into_any_element();
    PageImage {
        width: dimensions.width,
        height: dimensions.height,
        crop: (!missing).then_some(area),
        content,
    }
}

/// 画面に出た。まだなら読む。
fn see(image: Image, view: EntityId, cx: &mut App) {
    let now = Instant::now();
    if let Some(shown) = cx.global_mut::<Images>().shown.get_mut(&image) {
        shown.seen = now;
        if !matches!(shown.stage, Stage::Failed(_, next) if next <= now) {
            return;
        }
        shown.stage = Stage::Loading(now);
    } else {
        let shown = Shown {
            stage: Stage::Loading(now),
            seen: now,
            views: BTreeSet::from([view]),
        };
        cx.global_mut::<Images>().shown.insert(image, shown);
    }
    cx.spawn(async move |cx| {
        let read = read(image, cx).await;
        cx.update(|cx| {
            let failed = read.is_err();
            let stage = match read {
                Ok(read) => Stage::Ready(read),
                Err(why) => Stage::Failed(why, Instant::now() + AGAIN),
            };
            if let Some(shown) = cx.global_mut::<Images>().shown.get_mut(&image) {
                shown.stage = stage;
            }
            let_go(cx);
            redraw(image, cx);
            if failed {
                redraw_after(AGAIN, image, cx);
            }
        });
    })
    .detach();
    redraw_after(SLOW, image, cx);
}

fn redraw(image: Image, cx: &mut App) {
    let shown = cx.global_mut::<Images>().shown.get_mut(&image);
    // 描いたら、また入る。
    let views = shown.map(|shown| std::mem::take(&mut shown.views));
    for view in views.into_iter().flatten() {
        cx.notify(view);
    }
}

/// `wait` のあとも出せていなければ、描き直す。
fn redraw_after(wait: Duration, image: Image, cx: &mut App) {
    let timer = cx.background_executor().timer(wait);
    cx.spawn(async move |cx| {
        timer.await;
        cx.update(|cx| {
            let shown = cx.global::<Images>().shown.get(&image);
            if shown.is_some_and(|shown| !matches!(shown.stage, Stage::Ready(_))) {
                redraw(image, cx);
            }
        });
    })
    .detach();
}

/// 画面に出ていない画像の画素を、古い順に手放す。また出たときに、この端末から読み直す。
fn let_go(cx: &mut App) {
    let size = |image: &RenderImage| image.as_bytes(0).map_or(0, <[u8]>::len);
    let images = cx.global_mut::<Images>();
    let mut ready: Vec<_> = images
        .shown
        .iter()
        .filter_map(|(image, shown)| match &shown.stage {
            Stage::Ready(pixels) => Some((shown.seen, *image, size(pixels))),
            _ => None,
        })
        .collect();
    ready.sort_by_key(|(seen, ..)| std::cmp::Reverse(*seen));
    let mut held = 0;
    let mut old = Vec::new();
    for (seen, image, size) in ready {
        held += size;
        if held > HELD && seen.elapsed() > AGAIN {
            old.extend(images.shown.remove(&image));
        }
    }
    for shown in old {
        if let Stage::Ready(pixels) = shown.stage {
            cx.drop_image(pixels, None);
        }
        for view in shown.views {
            cx.notify(view);
        }
    }
}

/// この端末に残してあるものを読む。無ければ、クラウドから下ろす。
async fn read(image: Image, cx: &AsyncApp) -> Result<Arc<RenderImage>, &'static str> {
    let bytes = match kept(image, cx).await {
        Some(bytes) => bytes,
        None => download(image, cx).await?,
    };
    let broken = "画像を開けません";
    let decoding = cx.update(|cx| host::get(cx).decode_image(bytes));
    let pixels = decoding.await.map_err(|_| broken)?;
    let frame = ImageFrame {
        image: pixels,
        delay: Duration::ZERO,
    };
    Ok(Arc::new(RenderImage::from_frames([frame])))
}

async fn kept(image: Image, cx: &AsyncApp) -> Option<Vec<u8>> {
    let reading = cx.update(|cx| host::read(&format!("{PLACE}{image}"), cx));
    let kept = reading.await.ok()?;
    kept.into_iter().next().map(|(_, bytes)| bytes)
}

async fn download(image: Image, cx: &AsyncApp) -> Result<Vec<u8>, &'static str> {
    let cloud = cx.update(|cx| cloud::get(cx));
    let cloud = cloud.ok_or("この端末に、画像がありません")?;
    let (back, taking) = cx.update(|cx| cx.global::<Images>().taking.clone());
    let _ = taking.recv().await;
    let taken = take(image, &cloud, cx).await;
    let _ = back.try_send(());
    let bytes = taken?;
    let place = format!("{PLACE}{image}");
    // 残せなくても、見ることはできる。
    let parts = vec![(place.clone(), Some(bytes.clone()))];
    let _ = cx.update(|cx| host::write(parts, (place, None), cx)).await;
    Ok(bytes)
}

async fn take(image: Image, cloud: &Entity<Cloud>, cx: &AsyncApp) -> Result<Vec<u8>, &'static str> {
    let failed = "いまは、画像を読み込めません";
    let answer = ask(image, ToServer::Download { image }, cloud, cx).await;
    let url = match answer.ok_or("つながっていないので、画像を出せません")? {
        ImageAnswer::Get(url) => url,
        ImageAnswer::Missing => return Err("画像が、まだ届いていません"),
        _ => return Err(failed),
    };
    let getting = cx.update(|cx| host::get(cx).get(&url));
    let got = getting.with_timeout(MOVING, cx.background_executor()).await;
    match got {
        Ok(Ok((200, sealed))) => {
            let opened = cloud.read_with(cx, |cloud, _| cloud.open_image(image, &sealed));
            opened.ok_or("画像を開けません")
        }
        _ => Err(failed),
    }
}

/// サーバーに頼み、返事を待つ。つながっていないか、途中で切れたら `None`。
async fn ask(
    image: Image,
    message: ToServer,
    cloud: &Entity<Cloud>,
    cx: &AsyncApp,
) -> Option<ImageAnswer> {
    let answer = cloud.update(&mut cx.clone(), |cloud, _| cloud.ask_image(image, &message))?;
    let answer = answer.recv();
    let answer = answer.with_timeout(PATIENCE, cx.background_executor());
    answer.await.ok()?.ok()
}

// --- 送る ---

/// クラウドの様子が変わったので、できることを進める。
fn follow(cx: &mut App) {
    let Some(cloud) = cloud::get(cx) else { return };
    let link = cloud.read(cx).link();
    let images = cx.global_mut::<Images>();
    if images.link != link {
        images.link = link;
        if link.is_some() {
            // つながったので、出せなかったものを、すぐに読み直す。
            let now = Instant::now();
            let mut failed = Vec::new();
            for (image, shown) in &mut images.shown {
                if let Stage::Failed(_, next) = &mut shown.stage {
                    *next = now;
                    failed.push(*image);
                }
            }
            failed.into_iter().for_each(|image| redraw(image, cx));
        }
    }
    tell_uses(&cloud, link, cx);
    send_next(&cloud, cx);
}

/// ほかの文書でも使っている画像を、クラウドに伝える。届いたかは分からないので、つなぐたびに伝える。
fn tell_uses(cloud: &Entity<Cloud>, link: Option<u64>, cx: &mut App) {
    if link.is_none() {
        return;
    }
    let used = &cx.global::<Images>().used;
    let left = used.iter().filter(|(_, told)| **told != link);
    let left: Vec<_> = left.map(|(using, _)| *using).collect();
    for (doc, image) in left {
        if cloud.read(cx).has(doc) {
            cloud.read(cx).use_image(doc, image);
            cx.global_mut::<Images>().used.insert((doc, image), link);
        }
    }
}

/// 文書 `doc` で、ほかの文書の画像を使っている。
fn note_use(doc: Doc, image: Image, cx: &mut App) {
    let images = cx.global_mut::<Images>();
    if doc == image.doc || images.used.contains_key(&(doc, image)) {
        return;
    }
    images.used.insert((doc, image), None);
    let name = format!("{USED}{image}/{doc:016x}");
    let writing = host::write(vec![(name.clone(), Some(MARK.to_vec()))], (name, None), cx);
    cx.spawn(async move |cx| {
        let _ = writing.await;
        cx.update(follow);
    })
    .detach();
}

/// まだ送っていない画像を、1枚送る。終わったら、次を送る。
fn send_next(cloud: &Entity<Cloud>, cx: &mut App) {
    let images = cx.global::<Images>();
    let left = match (images.unsent.is_empty(), images.full) {
        (true, _) => Unsent::Nothing,
        (_, true) => Unsent::Full,
        _ => Unsent::Some,
    };
    let state = cloud.read(cx);
    let now = Instant::now();
    let next = images.unsent.iter().find(|(image, at)| {
        // 文書が先に無いと、サーバーは受け取らない。
        **at <= now && state.has(image.doc)
    });
    let next = next.map(|(image, _)| *image);
    let ready = !images.sending && state.is_connected();
    cloud.update(cx, |cloud, cx| cloud.set_unsent_images(left, cx));
    let Some(image) = next.filter(|_| ready) else {
        return;
    };
    cx.global_mut::<Images>().sending = true;
    let cloud = cloud.clone();
    cx.spawn(async move |cx| {
        let sent = upload(image, &cloud, cx).await;
        cx.update(|cx| {
            let images = cx.global_mut::<Images>();
            images.sending = false;
            images.full = sent == Err(Unsent::Full);
            if sent.is_ok() {
                images.unsent.remove(&image);
            } else {
                let wait = if images.full { LATER } else { AGAIN };
                put_off(image, wait, cx);
            }
            follow(cx);
        });
    })
    .detach();
}

/// 画像を、`wait` のあとに送る。
fn put_off(image: Image, wait: Duration, cx: &mut App) {
    let images = cx.global_mut::<Images>();
    images.unsent.insert(image, Instant::now() + wait);
    let timer = cx.background_executor().timer(wait);
    cx.spawn(async move |cx| {
        timer.await;
        cx.update(follow);
    })
    .detach();
}

/// 1枚送り、残ったという返事を待って、送っていない印を消す。
async fn upload(image: Image, cloud: &Entity<Cloud>, cx: &AsyncApp) -> Result<(), Unsent> {
    let failed = Unsent::Some;
    // 作品ごと消したか、ほかの画面が送り終えて消したなら、もう無い。
    if let Some(bytes) = kept(image, cx).await {
        let sealed = cloud.read_with(cx, |cloud, _| cloud.seal_image(image, &bytes));
        let size = sealed.len() as u64;
        let answer = ask(image, ToServer::Upload { image, size }, cloud, cx).await;
        match answer.ok_or(failed)? {
            ImageAnswer::Kept => {}
            ImageAnswer::Put(url) => {
                let putting = cx.update(|cx| host::get(cx).put(&url, sealed));
                // 前に上げたところで切れていれば、もうあるので断られる。残ったかは、次の返事で分かる。
                let _ = putting.with_timeout(MOVING, cx.background_executor()).await;
                let answer = ask(image, ToServer::Uploaded { image }, cloud, cx).await;
                if answer != Some(ImageAnswer::Kept) {
                    return Err(failed);
                }
            }
            ImageAnswer::Full => return Err(Unsent::Full),
            _ => return Err(failed),
        }
    }
    let mark = format!("{UNSENT}{image}");
    let parts = vec![(mark.clone(), None)];
    let _ = cx
        .update(|cx| host::write(parts, (mark, Some(MARK.to_vec())), cx))
        .await;
    Ok(())
}

/// 同じ端末のほかの画面が、画像を足したか、送り終えた。足したほうが送れずに閉じたら、この画面が送る。
pub(crate) fn written(parts: &[Written], cx: &mut App) {
    if !cx.has_global::<Images>() {
        return;
    }
    let marks = parts.iter().filter(|(name, _)| name.contains(UNSENT));
    for (name, mark) in host::own(marks.cloned().collect(), cx) {
        match (unsent(&name), mark) {
            (Some(image), Some(_)) => put_off(image, LATER, cx),
            (Some(image), None) => {
                cx.global_mut::<Images>().unsent.remove(&image);
                follow(cx);
            }
            _ => {}
        }
    }
}

// --- 消す ---

/// 文書の文にある、文書 `doc` に初めに入れた画像。
pub(crate) fn found(doc: Doc, state: &State) -> BTreeSet<Image> {
    let start = format!("{doc:016x}");
    let found = state.texts().flat_map(|text| {
        let places = text.match_indices(&*start);
        places.filter_map(|(at, _)| parse(text.get(at..at + 32)?))
    });
    found.collect()
}

/// 消す文書の画像を残してある名前。ほかの文書でも使っているもの（`works` に並べたものと、控えたもの）は残す。
pub(crate) async fn names_of(works: Vec<(Id, BTreeSet<Image>)>, cx: &AsyncApp) -> Vec<String> {
    let names = cx.update(|cx| host::names(cx)).await.unwrap_or_default();
    to_erase(&works, &names)
}

fn to_erase(works: &[(Id, BTreeSet<Image>)], names: &[String]) -> Vec<String> {
    let erased = |doc: Doc| works.iter().any(|(id, _)| *id == doc);
    let uses = names.iter().filter_map(|name| {
        let (image, doc) = name.strip_prefix(USED)?.split_once('/')?;
        Some((parse(image)?, Doc::from_str_radix(doc, 16).ok()?))
    });
    let mut shared: BTreeSet<_> = works.iter().flat_map(|(_, images)| images).collect();
    let uses: Vec<_> = uses.collect();
    shared.extend(
        uses.iter()
            .filter(|(_, doc)| !erased(*doc))
            .map(|(image, _)| image),
    );
    let gone = |name: &&String| {
        if let Some(rest) = name.strip_prefix(USED) {
            let doc = rest
                .split_once('/')
                .map(|(_, doc)| Doc::from_str_radix(doc, 16));
            return matches!(doc, Some(Ok(doc)) if erased(doc));
        }
        let image = name.strip_prefix(PLACE).and_then(parse);
        let image = image.or_else(|| unsent(name));
        image.is_some_and(|image| erased(image.doc) && !shared.contains(&image))
    };
    names.iter().filter(gone).cloned().collect()
}

#[cfg(test)]
mod tests {
    use fuminel_core::{Parent, Replica};

    use super::*;

    const IMAGES: [Image; 2] = [
        Image { doc: 7, id: 1 },
        Image {
            doc: 7,
            id: u64::MAX,
        },
    ];

    #[test]
    fn picture_percentages_follow_the_column_and_keep_the_original() {
        let key = Key {
            image: IMAGES[1],
            width: 960,
            height: 480,
        };
        let base = key.to_string();
        for preset in SIZES {
            let text = format!("{base}{}", preset.suffix);
            assert_eq!(picture(&text), Some((key, preset.percent)));
            for id in [preset.suffix, &text] {
                let line = format!("!({id}) 港町");
                assert_eq!(crate::page::write(&crate::page::read(&line)), line);
            }
        }
        let text = resized(&base, Some(50));
        assert_eq!(picture(&text), Some((key, 50)));
        assert_eq!(resized(&text, None), base);
        assert_eq!(percent(&base), Some(75));
        assert_eq!(inline(px(720.), 50, 2.), size(px(360.), px(180.)));
        assert_eq!(inline(px(320.), 50, 2.), size(px(160.), px(80.)));
        assert_eq!(inline(px(320.), 75, 0.5), size(px(240.), px(480.)));
        for invalid in ["#invalid", "#p0", "#p101", "#p-1"] {
            assert_eq!(picture(&format!("{base}{invalid}")), None);
        }
        assert_eq!(fit(size(px(320.), px(600.)), 2.), size(px(320.), px(160.)));
    }

    #[test]
    fn cropping_and_resizing_keep_the_source_and_each_other() {
        let key = Key {
            image: IMAGES[0],
            width: 960,
            height: 480,
        };
        let base = key.to_string();
        let area = CropArea {
            left: 0.125,
            top: 0.,
            right: 0.625,
            bottom: 1.,
        };
        let text = cropped(&resized(&base, Some(35)), area);
        assert_eq!(text, format!("{base}#p35#c1250,0,6250,10000"));
        assert_eq!(picture(&text), Some((key, 35)));
        assert_eq!(crop_area(&resized(&text, None)), Some(area));
        assert_eq!(cropped(&text, CropArea::FULL), format!("{base}#p35"));
        let line = format!("!({text}) 港");
        assert_eq!(crate::page::write(&crate::page::read(&line)), line);
        let frame = Bounds::new(point(px(80.), px(50.)), size(px(200.), px(200.)));
        let (visible, source) = crop_bounds(frame, area, 1.);
        assert_eq!(visible, frame);
        assert_eq!(source.origin, point(px(30.), px(50.)));
        assert_eq!(source.size, size(px(400.), px(200.)));
        for bad in [
            "#c0,0,0,2",
            "#c4,1,3,7",
            "#c0,0,10001,200",
            "#c1,2",
            "#c1,2,3,4,5",
        ] {
            assert_eq!(crop_area(bad), None);
        }
    }

    #[test]
    fn a_key_is_read_back() {
        let key = Key {
            image: IMAGES[1],
            width: 2048,
            height: 1,
        };
        assert_eq!(&*key.to_string(), "0000000000000007ffffffffffffffff-2048x1");
        assert_eq!(Key::parse(&key.to_string()), Some(key));
        for broken in [
            "",
            "0000000000000007ffffffffffffffff",
            "0000000000000007ffffffffffffffff-0x1",
            "0000000000000007ffffffffffffffff-4096x1",
            "+000000000000007ffffffffffffffff-1x1",
            "あ000000000000007fffffffffffff-1x1",
        ] {
            assert_eq!(Key::parse(broken), None, "{broken}");
        }
    }

    #[test]
    fn images_used_in_the_text_are_found() {
        let mut replica = Replica::new(1);
        replica.add(5, Parent::Root);
        let text = format!("海\n!({}-10x20) 絵\n0000000000000007あ", IMAGES[0]);
        replica.edit(5, &[], &text);
        assert_eq!(found(7, replica.state()), BTreeSet::from([IMAGES[0]]));
        assert!(found(8, replica.state()).is_empty());
    }

    #[test]
    fn only_images_no_other_document_uses_are_erased() {
        let [a, b] = IMAGES;
        let other = Image { doc: 8, id: 1 };
        let names = [
            format!("{PLACE}{a}"),
            format!("{UNSENT}{a}"),
            format!("{PLACE}{b}"),
            format!("{PLACE}{other}"),
            format!("{USED}{b}/{:016x}", 9),
            format!("{USED}{other}/{:016x}", 7),
        ];
        let erase = |works: &[(Id, BTreeSet<Image>)]| to_erase(works, &names);
        let none = BTreeSet::new;
        // 9 の文書でも使っている `b` は残す。
        assert_eq!(erase(&[(7, none())]), [&*names[0], &names[1], &names[5]]);
        // 本棚でも使っている `a` も残す。
        assert_eq!(erase(&[(7, BTreeSet::from([a]))]), [&*names[5]]);
        let both = erase(&[(7, none()), (9, none())]);
        assert_eq!(both.len(), 5);
        // 7 の文書でも使っている `other` は、7 も消すときにだけ消す。
        assert!(erase(&[(8, none())]).is_empty());
        assert!(erase(&[(7, none()), (8, none())]).contains(&names[3]));
    }
}
