//! S40 · Заставка (DESIGN.md §15): the plate mark 168 pt on `bg`, no text, no animation; in the dark theme the
//! plate is a shade cooler and casts a black shadow. It sits where the native launch screen puts it
//! (centred under the status bar, a little above the middle), so the hand-over to gpui's first frame does not
//! jump; it covers the moments the stored session is still being restored.

use std::{cell::RefCell, sync::Arc};

use gpui::{
    Context, Image, ImageFormat, IntoElement, ObjectFit, ParentElement as _, Render, Styled as _,
    StyledImage as _, Window, div, img, px,
};

use crate::{components::col, design::look, platform::insets, shell::Env};

/// The plate of the launch screen (`app/icon/splash-mark.svg`, the light icon's plate).
const MARK: &str = include_str!("../../../../../icon/splash-mark.svg");

/// The size of the mark and the room the board leaves under it.
pub const MARK_PT: f32 = 168.;
const BOTTOM_ROOM: f32 = 60.;

/// The light plate → the evening's: still white enamel, dimmed (the Android splash draws one plate for both).
const DARK: [(&str, &str); 5] = [
    ("#FFFFFF", "#EDF1FA"),
    ("#EEF3F8", "#CDD7E6"),
    ("#D9E2EB", "#C3CFDF"),
    ("#F1F5F9", "#DAE2EE"),
    ("#121B33", "#000000"),
];

/// The mark as an SVG: served at 252 (gpui draws SVG pictures at twice their size: 504 px, crisp at 3×).
pub fn mark_svg(dark: bool) -> String {
    let mut s = MARK.replacen(
        "width=\"1024\" height=\"1024\"",
        "width=\"252\" height=\"252\"",
        1,
    );
    if dark {
        for (from, to) in DARK {
            s = s.replace(from, to);
        }
    }
    s
}

thread_local! {
    static MARKS: RefCell<[Option<Arc<Image>>; 2]> = const { RefCell::new([None, None]) };
}

fn mark(dark: bool) -> Arc<Image> {
    MARKS.with(|m| {
        m.borrow_mut()[dark as usize]
            .get_or_insert_with(|| {
                Arc::new(Image::from_bytes(
                    ImageFormat::Svg,
                    mark_svg(dark).into_bytes(),
                ))
            })
            .clone()
    })
}

pub struct SplashScreen;

impl SplashScreen {
    pub fn new(_env: Env, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self
    }
}

impl Render for SplashScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = look(cx).p;
        let top = insets(cx).top;
        col()
            .size_full()
            .bg(p.bg)
            .child(div().flex_none().h(px(top)))
            .child(
                col()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .pb(px(BOTTOM_ROOM))
                    .child(
                        img(mark(p.dark))
                            .size(px(MARK_PT))
                            .object_fit(ObjectFit::Contain),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dark_mark_is_the_dark_plate() {
        let light = mark_svg(false);
        assert!(light.contains("width=\"252\" height=\"252\""));
        assert!(light.contains("#EEF3F8") && !light.contains("#CDD7E6"));
        let dark = mark_svg(true);
        for (from, to) in DARK {
            assert!(!dark.contains(from) && dark.contains(to), "{from} → {to}");
        }
        assert!(
            dark.contains("#298C61") && dark.contains("#223E94"),
            "the herb arc and the rim stay"
        );
    }
}
