//! The screenshot of «Сообщить о проблеме» drawn by the app itself (ADR-0006 §4): gpui-mobile's offscreen window
//! of the main window's size and scale around the same root view, one frame, its pixels. hz-ui encodes them and
//! falls back to the system's picture (`app.screenshot`) when this fails or comes out blank.

use std::rc::Rc;

use gpui::{App, Task};
use gpui_mobile::offscreen::OffscreenWindow;
use hz_ui::screens::feedback::capture::{self, OffscreenArgs, Rgba};

pub(crate) fn install(cx: &mut App) {
    capture::install(Rc::new(draw), cx);
}

fn draw(args: OffscreenArgs, cx: &mut App) -> Task<anyhow::Result<Rgba>> {
    let OffscreenArgs {
        root,
        size,
        scale,
        appearance,
    } = args;
    let opened = OffscreenWindow::open(size, scale, appearance, cx, move |window, cx| {
        capture::offscreen_root(root, window, cx)
    });
    let win = match opened {
        Ok(w) => w,
        Err(e) => return Task::ready(Err(e)),
    };
    cx.spawn(async move |cx| {
        // `render` drives the window's own frame callback: outside any update, as gpui-mobile asks.
        let image = win.render(size);
        cx.update(|cx| win.close(cx));
        let image = image?;
        Ok((image.width(), image.height(), image.into_raw()))
    })
}
