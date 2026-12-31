//! The screenshot of «Сообщить о проблеме» (ADR-0006 §4), drawn by the app itself.
//!
//! The phone shells install an [`Offscreen`] (gpui-mobile's `offscreen` feature): it opens an invisible window of
//! the main window's size and scale whose root is the same [`crate::shell::AppView`] entity, draws one frame and
//! hands back its pixels. The view knows it is drawn offscreen (another window than its own) and draws the route
//! asked for ([`set_route`]: the screen under Settings, or the current one after a shake) without sheets, toasts,
//! dialogs or the shake's question. The pixels become a JPEG of ≤ 1080 px on the short side.
//!
//! Without an offscreen renderer (the desktop, an error, a blank frame) the system's picture is asked for through
//! the bridge (`app.screenshot`, [`hz_core::platform::System::screenshot`]); without that there is no screenshot.

use std::rc::Rc;

use gpui::{
    AnyView, AnyWindowHandle, App, AppContext as _, Global, Pixels, Size, Task, WeakEntity,
    WindowAppearance,
};

use crate::shell::{AppView, routes::Route};

/// The short side of the JPEG (px).
pub const SHORT_SIDE: u32 = 1080;
/// JPEG quality (0–100).
pub const QUALITY: u8 = 80;

/// What an [`Offscreen`] is asked to draw.
pub struct OffscreenArgs {
    pub root: AnyView,
    pub size: Size<Pixels>,
    pub scale: f32,
    pub appearance: WindowAppearance,
}

/// RGBA pixels: width, height, bytes.
pub type Rgba = (u32, u32, Vec<u8>);

/// The phone shell's offscreen renderer.
pub type Offscreen = Rc<dyn Fn(OffscreenArgs, &mut App) -> Task<anyhow::Result<Rgba>>>;

struct OffscreenGlobal(Offscreen);
impl Global for OffscreenGlobal {}

/// The root view the screenshot draws, and its own window.
pub(crate) struct CaptureRoot {
    pub view: WeakEntity<AppView>,
    pub window: AnyWindowHandle,
}
impl Global for CaptureRoot {}

/// The shell installs its offscreen renderer (iOS, Android).
pub fn install(f: Offscreen, cx: &mut App) {
    cx.set_global(OffscreenGlobal(f));
}

/// A screenshot: JPEG or PNG bytes and the size.
#[derive(Clone, Debug, PartialEq)]
pub struct Captured {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Every pixel the same colour: the frame was not drawn.
pub fn blank(rgba: &[u8]) -> bool {
    let (px, _) = rgba.as_chunks::<4>();
    let Some(first) = px.first() else {
        return true;
    };
    px.iter().all(|p| p == first)
}

/// RGBA → JPEG, scaled down to [`SHORT_SIDE`].
pub fn encode(w: u32, h: u32, rgba: Vec<u8>) -> anyhow::Result<Captured> {
    let img = image::RgbaImage::from_raw(w, h, rgba)
        .ok_or_else(|| anyhow::anyhow!("the pixels do not match {w}×{h}"))?;
    let img = image::DynamicImage::ImageRgba8(img);
    let short = w.min(h);
    let img = if short > SHORT_SIDE {
        let k = SHORT_SIDE as f32 / short as f32;
        img.resize(
            (w as f32 * k).round() as u32,
            (h as f32 * k).round() as u32,
            image::imageops::FilterType::Triangle,
        )
    } else {
        img
    };
    let rgb = img.to_rgb8();
    let (width, height) = (rgb.width(), rgb.height());
    let mut bytes = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, QUALITY).encode_image(&rgb)?;
    Ok(Captured {
        bytes,
        width,
        height,
    })
}

/// The route the next offscreen frame draws.
fn set_route(route: Option<Route>, cx: &mut App) -> Option<(AnyView, AnyWindowHandle)> {
    let root = cx.try_global::<CaptureRoot>()?;
    let (view, window) = (root.view.clone(), root.window);
    let view = view.upgrade()?;
    view.update(cx, |v, _| v.capture = route);
    Some((view.into(), window))
}

/// The screenshot of `route` (the screen under Settings, or the current one): drawn offscreen, else the
/// system's; None without either.
pub fn capture(route: Route, cx: &mut App) -> Task<Option<Captured>> {
    let offscreen = cx.try_global::<OffscreenGlobal>().map(|g| g.0.clone());
    let system = crate::platform::platform(cx).map(|p| p.system.clone());
    let drawn: Option<Task<anyhow::Result<Rgba>>> = offscreen.and_then(|f| {
        let (root, window) = set_route(Some(route.clone()), cx)?;
        let (size, scale, appearance) = cx
            .update_window(window, |_, w, _| {
                (w.viewport_size(), w.scale_factor(), w.appearance())
            })
            .ok()?;
        Some(f(
            OffscreenArgs {
                root,
                size,
                scale,
                appearance,
            },
            cx,
        ))
    });
    cx.spawn(async move |cx| {
        if let Some(task) = drawn {
            let res = task.await;
            let _ = cx.update(|cx| set_route(None, cx));
            match res {
                Ok((w, h, rgba)) if !blank(&rgba) => {
                    let out = cx
                        .background_executor()
                        .spawn(async move { encode(w, h, rgba) })
                        .await;
                    match out {
                        Ok(c) => {
                            log::info!("feedback: screenshot {}×{} drawn", c.width, c.height);
                            return Some(c);
                        }
                        Err(e) => log::warn!("feedback: the screenshot was not encoded: {e}"),
                    }
                }
                Ok(_) => log::info!("feedback: the offscreen frame is blank"),
                Err(e) => log::info!("feedback: no offscreen screenshot: {e}"),
            }
        }
        let system = system?;
        let shot = hz_core::rt::on_rt(async move {
            system
                .screenshot(
                    hz_core::feedback::SHOT_EDGE,
                    hz_core::feedback::SHOT_QUALITY,
                )
                .await
        })
        .await;
        match shot {
            Ok(s) => {
                let path = s.path.clone();
                let bytes = cx
                    .background_executor()
                    .spawn(async move { std::fs::read(&path) })
                    .await
                    .ok()?;
                let _ = std::fs::remove_file(&s.path);
                log::info!("feedback: the system's screenshot {}×{}", s.width, s.height);
                Some(Captured {
                    bytes,
                    width: s.width,
                    height: s.height,
                })
            }
            Err(e) => {
                log::info!("feedback: no screenshot ({:?})", e.code);
                None
            }
        }
    })
}

/// The root of the offscreen window the shells open: gpui-component's `Root` around the shared view.
pub fn offscreen_root(
    root: AnyView,
    window: &mut gpui::Window,
    cx: &mut App,
) -> gpui::Entity<gpui_component::Root> {
    cx.new(|cx| gpui_component::Root::new(root, window, cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blank_frame_is_no_screenshot() {
        assert!(blank(&[]));
        assert!(blank(&[1, 2, 3, 255, 1, 2, 3, 255]));
        assert!(!blank(&[1, 2, 3, 255, 1, 2, 4, 255]));
    }

    #[test]
    fn a_frame_becomes_a_jpeg_of_the_short_side() {
        let (w, h) = (1290u32, 2796u32);
        let mut rgba = vec![200u8; (w * h * 4) as usize];
        rgba[0] = 0;
        let c = encode(w, h, rgba).unwrap();
        assert_eq!(c.width, SHORT_SIDE);
        assert_eq!(
            c.height,
            (h as f32 * SHORT_SIDE as f32 / w as f32).round() as u32
        );
        assert_eq!(&c.bytes[..2], &[0xFF, 0xD8]);
        let small = encode(2, 2, vec![9; 16]).unwrap();
        assert_eq!((small.width, small.height), (2, 2));
    }
}
