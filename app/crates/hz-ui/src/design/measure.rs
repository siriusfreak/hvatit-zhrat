//! Text measured before it is laid out, for a layout that depends on whether it fits.

use gpui::{LineFragment, TextRun, Window, px};

use super::{Look, Role};

/// The width of `s` in one line.
pub fn width(l: &Look, role: Role, s: &str, window: &Window) -> f32 {
    let r = l.resolve(role);
    let run = TextRun {
        len: s.len(),
        font: r.font(),
        color: l.p.ink,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().layout_line(s, r.size, &[run], None);
    f32::from(line.width)
}

/// The lines `s` takes when it wraps at `width`.
pub fn lines(l: &Look, role: Role, s: &str, width: f32, window: &Window) -> usize {
    let r = l.resolve(role);
    let mut wrapper = window.text_system().line_wrapper(r.font(), r.size);
    let breaks = wrapper
        .wrap_line(
            &[LineFragment::text(s)],
            px(width.max(1.)),
            Default::default(),
        )
        .count();
    breaks + 1
}
