//! Photos (DESIGN.md §9.21): raster only, never text on a photo. A [`PhotoSource`] delivers the bytes of a
//! photo by its key at a maximum edge (the API's `GetPhoto(key, max_edge)`: 320 for lists, 1280 for the viewer);
//! [`Photos`] is the window-wide memory cache that asks for each `(key, edge)` once and redraws when it arrives;
//! [`PhotoTile`] draws one: a `subtle` block while loading, the `image` icon when it failed, the photo with
//! `ObjectFit::Cover` and the tile's radii when it is there (and a 1 px `line` border in the dark theme, so dark
//! photos do not melt into the navy). [`PhotoTile::round`] is the round one with the rim.

use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

use futures::future::BoxFuture;
use gpui::{
    App, AppContext as _, BorrowAppContext as _, Corners, Global, Image, ImageFormat, IntoElement,
    ObjectFit, ParentElement, Pixels, RenderOnce, SharedString, Styled, StyledImage as _, Window,
    div, img, prelude::FluentBuilder as _, px,
};

use crate::{
    design::{RIM_GAP, RIM_PIC, TAB, look},
    icons::{Ic, icon},
};

/// Thumbnails in lists and cards.
pub const THUMB: u32 = 320;
/// The meal header and the viewer.
pub const FULL: u32 = 1280;

/// Encoded image bytes (JPEG/PNG/WebP from the API; SVG for generated mock pictures).
#[derive(Clone, Debug, PartialEq)]
pub struct PhotoBytes {
    pub format: ImageFormat,
    pub bytes: Vec<u8>,
}

/// Where photos come from: the API (`CaptureService.GetPhoto`) in the app, generated pictures in the mock.
pub trait PhotoSource: Send + Sync + 'static {
    /// The photo `key` scaled to fit `max_edge` pixels.
    fn fetch(&self, key: &str, max_edge: u32) -> BoxFuture<'static, anyhow::Result<PhotoBytes>>;
}

/// What a tile shows right now.
#[derive(Clone)]
pub enum PhotoState {
    Loading,
    Ready(Arc<Image>),
    Failed,
}

enum Slot {
    Loading,
    Ready {
        image: Arc<Image>,
        bytes: usize,
    },
    /// When it failed: a tile drawn after [`FAILED_RETRY`] asks again (offline at start, a server hiccup).
    Failed(Instant),
}

/// A failed photo is asked for again by the next draw after this long (or at once by [`Photos::retry_failed`]:
/// a pull to refresh, the app back in the foreground, the network back).
pub const FAILED_RETRY: Duration = Duration::from_secs(60);

type Key = (SharedString, u32);

/// The memory cache of encoded photos, a gpui global. Decoded frames live in gpui's own image cache and are
/// dropped with the entry ([`Image::remove_asset`]).
pub struct Photos {
    source: Arc<dyn PhotoSource>,
    slots: HashMap<Key, Slot>,
    order: VecDeque<Key>,
    bytes: usize,
    budget: usize,
    pending: usize,
}

impl Global for Photos {}

impl Photos {
    /// 24 MB of encoded thumbnails is a few hundred photos.
    pub const DEFAULT_BUDGET: usize = 24 << 20;

    pub fn new(source: Arc<dyn PhotoSource>) -> Self {
        Self {
            source,
            slots: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            budget: Self::DEFAULT_BUDGET,
            pending: 0,
        }
    }

    /// Installs (or replaces) the window-wide source; the cache starts empty.
    pub fn install(source: Arc<dyn PhotoSource>, cx: &mut App) {
        cx.set_global(Photos::new(source));
        cx.refresh_windows();
    }

    /// Requests still on their way (the gallery waits for zero before a shot).
    pub fn pending(cx: &App) -> usize {
        cx.try_global::<Photos>().map(|p| p.pending).unwrap_or(0)
    }

    /// The state of `(key, edge)`; starts the request when nobody asked for it yet.
    pub fn state(key: &str, edge: u32, cx: &mut App) -> PhotoState {
        if !cx.has_global::<Photos>() {
            return PhotoState::Failed;
        }
        // A card without a photo (a text draft) draws the placeholder; nobody is asked.
        if key.is_empty() {
            return PhotoState::Failed;
        }
        let k: Key = (SharedString::from(key.to_string()), edge);
        let (state, start) = cx.update_global::<Photos, _>(|p, _| match p.slots.get(&k) {
            Some(Slot::Ready { image, .. }) => {
                let image = image.clone();
                p.touch(&k);
                (PhotoState::Ready(image), false)
            }
            Some(Slot::Loading) => (PhotoState::Loading, false),
            Some(Slot::Failed(at)) if at.elapsed() < FAILED_RETRY => (PhotoState::Failed, false),
            // Never asked, or failed a while ago: (again) on its way.
            Some(Slot::Failed(_)) | None => {
                p.slots.insert(k.clone(), Slot::Loading);
                p.pending += 1;
                (PhotoState::Loading, true)
            }
        });
        if start {
            let fut = cx.global::<Photos>().source.fetch(key, edge);
            let task = cx.background_spawn(fut);
            cx.spawn(async move |cx| {
                let res = task.await;
                cx.update(|cx| {
                    if cx.has_global::<Photos>() {
                        cx.update_global::<Photos, _>(|p, cx| p.finish(k, res, cx));
                    }
                    cx.refresh_windows();
                });
            })
            .detach();
        }
        state
    }

    /// The picture of `(key, edge)` when it is here already; asks nobody for it.
    fn ready(key: &str, edge: u32, cx: &App) -> Option<Arc<Image>> {
        let p = cx.try_global::<Photos>()?;
        match p.slots.get(&(SharedString::from(key.to_string()), edge)) {
            Some(Slot::Ready { image, .. }) => Some(image.clone()),
            _ => None,
        }
    }

    /// Forgets a failed photo so the next draw asks again (pull to refresh).
    pub fn retry_failed(cx: &mut App) {
        if cx.has_global::<Photos>() {
            cx.update_global::<Photos, _>(|p, _| {
                p.slots.retain(|_, s| !matches!(s, Slot::Failed(_)))
            });
            cx.refresh_windows();
        }
    }

    fn touch(&mut self, k: &Key) {
        if let Some(i) = self.order.iter().position(|x| x == k) {
            let k = self.order.remove(i).expect("position is valid");
            self.order.push_back(k);
        }
    }

    fn finish(&mut self, k: Key, res: anyhow::Result<PhotoBytes>, cx: &mut App) {
        self.pending = self.pending.saturating_sub(1);
        if !matches!(self.slots.get(&k), Some(Slot::Loading)) {
            return; // replaced meanwhile
        }
        match res {
            Ok(p) => {
                let bytes = p.bytes.len();
                self.slots.insert(
                    k.clone(),
                    Slot::Ready {
                        image: Arc::new(Image::from_bytes(p.format, p.bytes)),
                        bytes,
                    },
                );
                self.order.push_back(k);
                self.bytes += bytes;
                self.evict(cx);
            }
            Err(e) => {
                log::warn!("photo {} @{}: {e:#}", k.0, k.1);
                self.slots.insert(k, Slot::Failed(Instant::now()));
            }
        }
    }

    fn evict(&mut self, cx: &mut App) {
        while self.bytes > self.budget && self.order.len() > 1 {
            let Some(old) = self.order.pop_front() else {
                break;
            };
            if let Some(Slot::Ready { image, bytes }) = self.slots.remove(&old) {
                self.bytes = self.bytes.saturating_sub(bytes);
                image.remove_asset(cx);
            }
        }
    }
}

/// A photo tile: give it a size (or let it grow), corner radii and optionally a dimmed opacity.
#[derive(IntoElement)]
pub struct PhotoTile {
    key: SharedString,
    edge: u32,
    width: Option<Pixels>,
    height: Pixels,
    grow: bool,
    corners: Corners<Pixels>,
    opacity: f32,
    chip: Option<SharedString>,
    ring: bool,
}

impl PhotoTile {
    pub fn new(key: impl Into<SharedString>, size: f32) -> Self {
        Self {
            key: key.into(),
            edge: THUMB,
            width: Some(px(size)),
            height: px(size),
            grow: false,
            corners: Corners::all(px(crate::design::R_LG)),
            opacity: 1.0,
            chip: None,
            ring: false,
        }
    }

    /// The round photo of «Эмаль» (`.pic`): a white gap and the cobalt rim around it. `size` is the photo's; the
    /// rim lies outside its box and takes `RIM_GAP + RIM_PIC` (4,5) more on every side: leave that room (a
    /// parent that clips would cut it).
    pub fn round(key: impl Into<SharedString>, size: f32) -> Self {
        Self {
            ring: true,
            ..Self::new(key, size).radius(size / 2.)
        }
    }

    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = Some(px(width));
        self.height = px(height);
        self
    }

    /// Equal shares of a strip: the width grows, the height is fixed.
    pub fn grow(mut self, height: f32) -> Self {
        self.grow = true;
        self.width = None;
        self.height = px(height);
        self
    }

    pub fn radius(mut self, r: f32) -> Self {
        self.corners = Corners::all(px(r));
        self
    }

    pub fn corners(mut self, corners: Corners<Pixels>) -> Self {
        self.corners = corners;
        self
    }

    pub fn edge(mut self, edge: u32) -> Self {
        self.edge = edge;
        self
    }

    /// 55 % for photos of drafts still in flight.
    pub fn opacity(mut self, o: f32) -> Self {
        self.opacity = o;
        self
    }

    /// An opaque `photo_chip` at the bottom right («2», «+3»).
    pub fn chip(mut self, label: impl Into<SharedString>) -> Self {
        self.chip = Some(label.into());
        self
    }
}

impl RenderOnce for PhotoTile {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let state = Photos::state(&self.key, self.edge, cx);
        let c = self.corners;
        let tile_ratio = match self.width {
            Some(w) if self.height > px(0.) => f32::from(w) / f32::from(self.height),
            _ => 8.,
        };
        let mut outer = div().relative().flex_none().h(self.height);
        outer = match self.width {
            Some(w) => outer.w(w),
            None => outer,
        };
        if self.grow {
            outer = outer.flex_1().min_w_0();
        }
        let corners = |d: gpui::Div| {
            d.rounded_tl(c.top_left)
                .rounded_tr(c.top_right)
                .rounded_bl(c.bottom_left)
                .rounded_br(c.bottom_right)
        };
        let body = match state {
            PhotoState::Ready(image) => img(image)
                .size_full()
                // taffy keeps a leaf at least `width / aspect_ratio` tall and `img` takes the photo's own ratio:
                // a square photo would make a 108 × 76 tile square. The tile's ratio keeps it at its height (a
                // growing tile has no width yet: 8 : 1 is wider than any strip tile).
                .aspect_ratio(tile_ratio)
                .object_fit(ObjectFit::Cover)
                .rounded_tl(c.top_left)
                .rounded_tr(c.top_right)
                .rounded_bl(c.bottom_left)
                .rounded_br(c.bottom_right)
                .into_any_element(),
            PhotoState::Loading => corners(div().size_full().bg(p.subtle)).into_any_element(),
            PhotoState::Failed => corners(
                div()
                    .size_full()
                    .bg(p.subtle)
                    .flex()
                    .items_center()
                    .justify_center(),
            )
            .child(icon(Ic::Image, 20., p.ink3))
            .into_any_element(),
        };
        outer
            // Not a shadow with a spread: gpui keeps the box's radius there and the ring comes out square.
            .when(self.ring, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset(px(-(RIM_GAP + RIM_PIC)))
                        .rounded_full()
                        .bg(p.surface)
                        .border(px(RIM_PIC))
                        .border_color(p.rim),
                )
            })
            .child(div().size_full().opacity(self.opacity).child(body))
            .when(p.dark && !self.ring, |d| {
                d.child(corners(
                    div().absolute().inset_0().border_1().border_color(p.line),
                ))
            })
            .when_some(self.chip, |d, label| {
                // On a small tile (≤ 52, the collecting group's 48) the board's chip is 20 tall, 3 from the edges.
                let (h, inset, pad) = if self.height <= px(52.) {
                    (20., 3., 6.)
                } else {
                    (24., 4., 8.)
                };
                d.child(
                    l.role(div(), TAB.sized(12., h))
                        .absolute()
                        .right(px(inset))
                        .bottom(px(inset))
                        .h(px(h))
                        .px(px(pad))
                        .rounded(px(h / 2.))
                        .bg(p.photo_chip)
                        .text_color(p.photo_label)
                        .flex()
                        .items_center()
                        .child(label),
                )
            })
    }
}

/// A photo that fills its parent (`.relative()`, any size the layout gives it): the big picture of a card. The
/// thumbnail stands in until the large one is there, and stays when that fails (offline).
#[derive(IntoElement)]
pub struct PhotoFill {
    key: SharedString,
    corners: Corners<Pixels>,
    opacity: f32,
}

impl PhotoFill {
    pub fn new(key: impl Into<SharedString>) -> Self {
        Self {
            key: key.into(),
            corners: Corners::default(),
            opacity: 1.,
        }
    }

    /// Radii of the two upper corners.
    pub fn round_top(mut self, r: f32) -> Self {
        self.corners.top_left = px(r);
        self.corners.top_right = px(r);
        self
    }

    pub fn opacity(mut self, o: f32) -> Self {
        self.opacity = o;
        self
    }
}

impl RenderOnce for PhotoFill {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = look(cx).p;
        let full = Photos::state(&self.key, FULL, cx);
        // Asked for only while the large one is on its way; once there it stays under it while gpui decodes that.
        let thumb = match full {
            PhotoState::Ready(_) => Photos::ready(&self.key, THUMB, cx).map(PhotoState::Ready),
            _ => Some(Photos::state(&self.key, THUMB, cx)),
        };
        let c = self.corners;
        let ground = div()
            .absolute()
            .inset_0()
            .rounded_tl(c.top_left)
            .rounded_tr(c.top_right)
            .bg(p.subtle);
        let missing =
            matches!(full, PhotoState::Failed) && matches!(thumb, Some(PhotoState::Failed));
        let layers = [thumb, Some(full)].into_iter().flatten().filter_map(|s| {
            let PhotoState::Ready(image) = s else {
                return None;
            };
            Some(
                img(image)
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .rounded_tl(c.top_left)
                    .rounded_tr(c.top_right),
            )
        });
        if missing {
            return ground.flex().items_center().justify_center().child(icon(
                Ic::Image,
                28.,
                p.ink3,
            ));
        }
        ground.child(
            div()
                .absolute()
                .inset_0()
                .opacity(self.opacity)
                .children(layers),
        )
    }
}

/// Generated pictures for the mock data: the board's top-down food illustrations (SVG), rendered by gpui at the
/// requested edge. Keys are `mock:<name>`.
pub struct MockPhotos;

pub const MOCK_PHOTOS: &[(&str, &[u8])] = &[
    (
        "borscht",
        include_bytes!("../assets/mock/photos/borscht.svg"),
    ),
    (
        "appshot",
        include_bytes!("../assets/mock/photos/appshot.svg"),
    ),
    ("bottle", include_bytes!("../assets/mock/photos/bottle.svg")),
    ("bread", include_bytes!("../assets/mock/photos/bread.svg")),
    (
        "buckwheat",
        include_bytes!("../assets/mock/photos/buckwheat.svg"),
    ),
    (
        "cappuccino",
        include_bytes!("../assets/mock/photos/cappuccino.svg"),
    ),
    ("cat", include_bytes!("../assets/mock/photos/cat.svg")),
    ("doc", include_bytes!("../assets/mock/photos/doc.svg")),
    ("glass", include_bytes!("../assets/mock/photos/glass.svg")),
    ("eclair", include_bytes!("../assets/mock/photos/eclair.svg")),
    ("menu", include_bytes!("../assets/mock/photos/menu.svg")),
    ("mug", include_bytes!("../assets/mock/photos/mug.svg")),
    (
        "oatmeal",
        include_bytes!("../assets/mock/photos/oatmeal.svg"),
    ),
    (
        "receipt",
        include_bytes!("../assets/mock/photos/receipt.svg"),
    ),
    ("salad", include_bytes!("../assets/mock/photos/salad.svg")),
    ("scale", include_bytes!("../assets/mock/photos/scale.svg")),
    ("screen", include_bytes!("../assets/mock/photos/screen.svg")),
    ("sunset", include_bytes!("../assets/mock/photos/sunset.svg")),
    (
        "syrniki",
        include_bytes!("../assets/mock/photos/syrniki.svg"),
    ),
];

/// The key of a mock picture.
pub fn mock_key(name: &str) -> SharedString {
    format!("mock:{name}").into()
}

impl PhotoSource for MockPhotos {
    fn fetch(&self, key: &str, max_edge: u32) -> BoxFuture<'static, anyhow::Result<PhotoBytes>> {
        let found = key
            .strip_prefix("mock:")
            .and_then(|n| MOCK_PHOTOS.iter().find(|(name, _)| *name == n));
        let res = match found {
            None => Err(anyhow::anyhow!("no mock photo {key}")),
            Some((_, svg)) => {
                // gpui rasterises SVG images at twice their intrinsic size: half the edge comes out at the edge.
                let half = (max_edge / 2).max(16);
                let text = String::from_utf8_lossy(svg).replacen(
                    "width=\"160\" height=\"160\"",
                    &format!("width=\"{half}\" height=\"{half}\""),
                    1,
                );
                Ok(PhotoBytes {
                    format: ImageFormat::Svg,
                    bytes: text.into_bytes(),
                })
            }
        };
        Box::pin(async move { res })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_photos_are_sized_to_the_edge() {
        let got = futures::executor::block_on(MockPhotos.fetch("mock:borscht", 320)).unwrap();
        assert_eq!(got.format, ImageFormat::Svg);
        let s = String::from_utf8(got.bytes).unwrap();
        assert!(
            s.starts_with("<svg") && s.contains("width=\"160\" height=\"160\""),
            "{}",
            &s[..120]
        );
        let big = futures::executor::block_on(MockPhotos.fetch("mock:syrniki", 1280)).unwrap();
        assert!(
            String::from_utf8(big.bytes)
                .unwrap()
                .contains("width=\"640\" height=\"640\"")
        );
        assert!(futures::executor::block_on(MockPhotos.fetch("mock:nothing", 320)).is_err());
        assert!(futures::executor::block_on(MockPhotos.fetch("borscht", 320)).is_err());
    }

    #[test]
    fn every_mock_photo_is_a_standalone_svg() {
        for (name, svg) in MOCK_PHOTOS {
            let s = std::str::from_utf8(svg).unwrap();
            assert!(
                s.starts_with(
                    "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"160\" height=\"160\""
                ),
                "{name}"
            );
            assert!(s.contains(&format!("href=\"#p-{name}\"")), "{name}");
        }
    }
}
