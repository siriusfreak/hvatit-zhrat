//! Pull to refresh, one for «Сегодня» and «Нашлось»: a touch pan down while the scroll area is at its top pulls the
//! arrow after the finger at half its speed; released past [`TRIGGER`] it asks again, and the spinner stays until the
//! answer.

use gpui::{
    AnyElement, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    ScrollEvent, ScrollSource, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, TouchPhase, px,
};

use super::{row, spinner};
use crate::{
    design::Look,
    icons::{Ic, icon},
};

const TRIGGER: f32 = 56.;
const MAX: f32 = 80.;
/// The height of the spinner's row.
const WAITING: f32 = 44.;

#[derive(Default)]
pub struct Pull {
    y: f32,
    /// A touch pan goes on (its momentum after the release does not pull).
    on: bool,
}

/// What the screen does after a scroll event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pulled {
    Nothing,
    /// The indicator moved.
    Redraw,
    /// Released far enough.
    Refresh,
}

impl Pull {
    pub fn on_scroll(&mut self, ev: &ScrollEvent, at_top: bool) -> Pulled {
        if ev.source != ScrollSource::Touch {
            return Pulled::Nothing;
        }
        self.pan(
            ev.touch_phase,
            ev.delta.pixel_delta(px(20.)).y.as_f32(),
            at_top,
        )
    }

    fn pan(&mut self, phase: TouchPhase, dy: f32, at_top: bool) -> Pulled {
        let before = self.y;
        match phase {
            TouchPhase::Started => {
                self.on = true;
                self.y = 0.;
            }
            TouchPhase::Moved if self.on => {}
            TouchPhase::Ended if self.on => {
                self.on = false;
                self.y = 0.;
                return if before >= TRIGGER {
                    Pulled::Refresh
                } else {
                    Pulled::Redraw
                };
            }
            TouchPhase::Cancelled => {
                self.on = false;
                self.y = 0.;
                return Pulled::Redraw;
            }
            _ => return Pulled::Nothing,
        }
        if dy > 0. && at_top {
            self.y = (self.y + dy * 0.5).min(MAX);
        } else if dy < 0. {
            self.y = (self.y + dy).max(0.);
        }
        if self.y == before {
            Pulled::Nothing
        } else {
            Pulled::Redraw
        }
    }

    /// The row above the content, `what` naming the wait for the screen reader: the arrow (in `accent_ink` once a
    /// release would refresh), then the spinner.
    pub fn view(
        &self,
        l: &Look,
        id: &'static str,
        refreshing: bool,
        what: &'static str,
    ) -> Option<Stateful<Div>> {
        let p = l.p;
        let h = if refreshing { WAITING } else { self.y };
        (h > 0.).then(|| {
            let inner: AnyElement = if refreshing {
                spinner(l, SharedString::from(format!("{id}-spin")), 22., p.ink3).into_any_element()
            } else {
                let c = if self.y >= TRIGGER {
                    p.accent_ink
                } else {
                    p.ink3
                };
                icon(Ic::RefreshCw, 20., c).into_any_element()
            };
            row()
                .id(id)
                .h(px(h))
                .flex_none()
                .justify_center()
                .overflow_hidden()
                .role(Role::Status)
                .aria_label(if refreshing {
                    what
                } else {
                    t!("Отпусти, чтобы обновить", "Release to refresh")
                })
                .child(inner)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TouchPhase::{Ended, Moved, Started};

    #[test]
    fn a_long_pull_at_the_top_refreshes_and_a_short_one_does_not() {
        let mut p = Pull::default();
        p.pan(Started, 0., true);
        assert_eq!(p.pan(Moved, 100., true), Pulled::Redraw);
        assert_eq!(p.pan(Ended, 0., true), Pulled::Redraw, "50 is not enough");
        assert_eq!(p.pan(Moved, 200., true), Pulled::Nothing, "momentum");
        p.pan(Started, 0., true);
        p.pan(Moved, 120., true);
        assert_eq!(p.pan(Ended, 0., true), Pulled::Refresh);
        assert_eq!(p.y, 0.);
    }

    #[test]
    fn nothing_pulls_in_the_middle_of_the_text_and_a_push_takes_it_back() {
        let mut p = Pull::default();
        p.pan(Started, 0., false);
        assert_eq!(p.pan(Moved, 200., false), Pulled::Nothing);
        p.pan(Moved, 120., true);
        p.pan(Moved, -10., true);
        assert_eq!(p.y, 50.);
        assert_eq!(p.pan(TouchPhase::Cancelled, 0., true), Pulled::Redraw);
        assert_eq!(p.y, 0.);
    }
}
