//! The soft keyboard and the text fields (DESIGN.md §9.8). gpui inputs raise no keyboard on iOS, and gpui's scroll
//! containers do not bring a focused input into view, so both are here, once for every field:
//!
//! - **What is drawn decides.** A field wraps its chrome in [`SoftField::soft_field`]; while it has the focus, each
//!   frame says so, and the end of the frame ([`end`]) compares that with what the keyboard was last asked for. Focus
//!   and Blur events are not used: a field that takes the focus as it is built (its sheet is for writing) gets no Focus
//!   event, a dropped one no Blur, and two fields' events come in the order they were made.
//! - **A tap asks again.** The system may have put the keyboard away under a field that kept the focus. The whole
//!   chrome is the field: its padding and unit take the tap too.
//! - **In view.** [`fields_in_view`] scrolls its container until the focused field is over the keyboard: when it takes
//!   the focus, when the window shrinks, when its text or caret changes, and when the page around it pushed it out.
//!   A field the person scrolled away stays away until they type. Of a field taller than the room, the caret's line.
//! - **Return.** The phones' keyboards type a line break; in a field of one line [`press_return`] makes it Enter.
//!   Android's comes as the key gpui-mobile knows for the end of a text (`escape`, also its key for Back):
//!   [`return_coming`] tells them apart, [`returned`] presses Enter.
//! - **Away.** A tap on nothing in particular, or a drag of the content down, takes the focus from the field.
//!   Controls with [`KeepsKeyboard::keeps_keyboard`] do not: the page would move under a finger that taps twice.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, Bounds, Canvas, DispatchPhase, Div, ElementId, Entity, FocusHandle,
    Focusable as _, InteractiveElement, IntoElement, Keystroke, MouseButton, MouseDownEvent,
    ParentElement, Pixels, RenderOnce, ScrollEvent, ScrollHandle, ScrollSource, SharedString, Size,
    StatefulInteractiveElement as _, Styled, TouchPhase, WeakFocusHandle, Window, canvas, div,
    point, px, size,
};
use gpui_component::input::{InputState, TextareaState};
use hz_core::platform::KeyboardKind;

use crate::{
    design::Look,
    marks,
    platform::{self, KEYBOARD_INSET},
};

/// Room kept around the focused field: its halo and a little air over the keyboard.
const MARGIN: f32 = 10.;
/// The content follows a finger this far down before the keyboard goes away.
const PULL: f32 = 36.;
/// With less room than this over the keyboard (a small phone), or with large text, a sheet's header scrolls with its
/// middle; the action stays.
const PIN_HEADER: f32 = 360.;
/// The keyboard is on its way for this long after it was asked for; without an inset by then there is none (the person
/// put it away with Back or its own key, or types on a keyboard of keys).
const COMING: Duration = Duration::from_millis(600);

/// The field that has the focus and the layout it wants.
#[derive(Clone, PartialEq)]
struct Want<F> {
    field: F,
    kind: KeyboardKind,
}

/// What the platform is asked at the end of a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ask {
    Show(KeyboardKind),
    Hide,
}

/// `before`: what the keyboard was last asked for. Another field asks again even for the same layout: the hand-over
/// resets the composition of the old one.
fn ask<F: PartialEq>(before: Option<&Want<F>>, now: Option<&Want<F>>) -> Option<Ask> {
    match (before, now) {
        (None, None) => None,
        (Some(a), Some(b)) if a == b => None,
        (_, Some(b)) => Some(Ask::Show(b.kind)),
        (Some(_), None) => Some(Ask::Hide),
    }
}

/// Top and bottom, in the window.
type Span = (f32, f32);

fn span(b: Bounds<Pixels>) -> Span {
    (f32::from(b.top()), f32::from(b.bottom()))
}

/// How far the content of a scroll container moves so that `target` is inside `port`; one taller than the container
/// shows its end.
fn nudge(port: Span, target: Span) -> f32 {
    if target.1 > port.1 || target.1 - target.0 > port.1 - port.0 {
        port.1 - target.1
    } else if target.0 < port.0 {
        port.0 - target.0
    } else {
        0.
    }
}

/// What of a field has to be seen: all of it with its message, or the caret's line where that does not fit.
fn part(port: Span, field: Span, caret: Option<Span>) -> Span {
    match caret {
        Some(caret) if field.1 - field.0 > port.1 - port.0 => caret,
        _ => field,
    }
}

/// The focused field in its scroll container, as of the last frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Place {
    /// The field's top in the content, its height, the container's height: what only the layout changes.
    layout: (i32, i32, i32),
    /// The container's scroll offset.
    offset: f32,
    /// In view, or on its way there: the person has not scrolled it away.
    kept: bool,
}

/// One frame of a container with the focused field: how far its content has to move, and the place to remember.
/// `ask`: the field took the focus, its text changed, the window did. Otherwise only the layout brings it back: a
/// field that was in view and would still be, had the page around it not changed.
fn follow(
    before: Option<Place>,
    port: Span,
    field: Span,
    caret: Option<Span>,
    offset: f32,
    ask: bool,
) -> (f32, Place) {
    let round = |v: f32| v.round() as i32;
    let layout = (
        round(field.0 - port.0 - offset),
        round(field.1 - field.0),
        round(port.1 - port.0),
    );
    let part = part(port, field, caret);
    let inside = |by: f32| part.0 + by >= port.0 - 1. && part.1 + by <= port.1 + 1.;
    let pushed = before.is_some_and(|b| {
        b.kept && b.layout != layout && !inside(0.) && {
            // Scrolled at the same time: by as much as the layout moved it, or by the finger?
            let scrolled = offset - b.offset;
            scrolled.abs() < 1. || !inside(-scrolled)
        }
    });
    let mut dy = 0.;
    if ask || pushed {
        // Less air where there is little room.
        let air = ((port.1 - port.0 - (part.1 - part.0)) / 2.).clamp(0., MARGIN);
        dy = nudge(port, (part.0 - air, part.1 + air));
        if dy.abs() < 1. {
            dy = 0.;
        }
    }
    let place = Place {
        layout,
        offset: offset + dy,
        kept: ask || pushed || inside(0.),
    };
    (dy, place)
}

/// The focused field as drawn in this frame, for the scroll container around it.
#[derive(Clone, Copy)]
struct Drawn {
    bounds: Bounds<Pixels>,
    caret: Option<Span>,
    ask: bool,
}

/// What the focused field was last asked into view at.
#[derive(Clone, PartialEq)]
struct Seen {
    field: FocusHandle,
    window: Size<Pixels>,
    keyboard: i32,
    text: SharedString,
    caret: usize,
}

#[derive(Default)]
struct Soft {
    /// The focused field of the frame being drawn.
    now: Option<Want<FocusHandle>>,
    asked: Option<Want<FocusHandle>>,
    /// When the keyboard was last asked to come up.
    at: Option<Instant>,
    seen: Option<Seen>,
    /// The focused field, until its scroll container takes it.
    drawn: Option<Drawn>,
    /// The focused field has one line: Return is Enter.
    single: bool,
    /// The next frame brings the focused field into view, whatever moved it.
    reveal: bool,
    /// The [`spot`] the next frame brings into view.
    spot: Option<&'static str>,
    /// The press under way landed on a field or on a control that keeps the keyboard.
    taken: bool,
    /// How far the finger has dragged the content down.
    pull: f32,
}

thread_local! {
    static SOFT: RefCell<Soft> = RefCell::default();
}

fn soft<R>(f: impl FnOnce(&mut Soft) -> R) -> R {
    SOFT.with(|s| f(&mut s.borrow_mut()))
}

/// The first child of the shell's root: a new frame, and the presses and drags that put the keyboard away. First, so
/// that its listeners run after everybody else's.
pub(crate) fn begin() -> Canvas<()> {
    canvas(
        |_, _, _| {
            soft(|s| {
                s.now = None;
                s.drawn = None;
            });
            crate::shell::back::frame();
        },
        |_, _, window, _| {
            window.on_mouse_event(|ev: &MouseDownEvent, phase, window, cx| match phase {
                DispatchPhase::Capture => soft(|s| s.taken = false),
                DispatchPhase::Bubble => {
                    let away = soft(|s| s.asked.is_some() && !s.taken);
                    if away && ev.button == MouseButton::Left {
                        window.blur(cx);
                    }
                }
            });
            window.on_mouse_event(|ev: &ScrollEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && ev.source == ScrollSource::Touch {
                    let dy = f32::from(ev.delta.pixel_delta(px(20.)).y);
                    if soft(|s| pulled(s, ev.touch_phase, dy)) {
                        window.blur(cx);
                    }
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// One step of a pan; true once the content was dragged down far enough to put the keyboard away.
fn pulled(s: &mut Soft, phase: TouchPhase, dy: f32) -> bool {
    if phase != TouchPhase::Moved || dy < 0. {
        s.pull = 0.;
        return false;
    }
    s.pull += dy;
    s.asked.is_some() && s.pull >= PULL
}

/// The last child of the shell's root: every field of the frame was drawn, the keyboard follows.
pub(crate) fn end() -> Canvas<()> {
    canvas(
        |_, _, cx| {
            let act = soft(|s| {
                let act = ask(s.asked.as_ref(), s.now.as_ref());
                s.asked = s.now.clone();
                if s.now.is_none() {
                    s.seen = None;
                }
                act
            });
            // After the frame: gpui-mobile's own request on Android (the default layout) comes at its end.
            match act {
                Some(Ask::Show(kind)) => {
                    show_soon(kind, cx);
                    // What made room for it takes its place back if it does not come.
                    cx.spawn(async move |cx| {
                        cx.background_executor().timer(COMING).await;
                        cx.update(|cx| cx.refresh_windows())
                    })
                    .detach();
                }
                Some(Ask::Hide) => cx.defer(|cx| {
                    RETURNS.forget();
                    platform::keyboard(cx, false, KeyboardKind::Default)
                }),
                None => {}
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_0()
}

fn show_soon(kind: KeyboardKind, cx: &mut App) {
    soft(|s| s.at = Some(Instant::now()));
    cx.defer(move |cx| {
        RETURNS.forget();
        platform::keyboard(cx, true, kind)
    });
}

/// The input inside a field's chrome.
pub trait FieldInput: 'static {
    fn focus(&self, cx: &App) -> FocusHandle;
    fn single_line(&self) -> bool;
    fn text(&self, cx: &App) -> SharedString;
    /// The caret's place in the text, and its line in the window.
    fn caret(&self, cx: &App) -> (usize, Option<Bounds<Pixels>>);
}

macro_rules! field_input {
    ($state:ty, $single:literal) => {
        impl FieldInput for Entity<$state> {
            fn focus(&self, cx: &App) -> FocusHandle {
                self.read(cx).focus_handle(cx)
            }

            fn single_line(&self) -> bool {
                $single
            }

            fn text(&self, cx: &App) -> SharedString {
                self.read(cx).value()
            }

            fn caret(&self, cx: &App) -> (usize, Option<Bounds<Pixels>>) {
                let s = self.read(cx);
                let line = s.prepaint_caret_geometry().map(|g| {
                    let b = g.cursor_bounds();
                    Bounds::new(
                        b.origin + g.scroll_offset(),
                        size(b.size.width, g.line_height()),
                    )
                });
                (s.cursor(), line)
            }
        }
    };
}

field_input!(InputState, true);
field_input!(TextareaState, false);

/// The keyboard over the window, which keeps its size on both phones: its height, or 0.
pub(crate) fn keyboard_inset(cx: &App) -> f32 {
    let bottom = platform::insets(cx).bottom;
    if bottom >= KEYBOARD_INSET { bottom } else { 0. }
}

/// The soft keyboard is up (or on its way): what is not needed for writing can leave its room to the text. Always
/// false with a keyboard of keys.
pub fn is_up(cx: &App) -> bool {
    keyboard_inset(cx) > 0.
        || (cfg!(any(target_os = "ios", target_os = "android"))
            && soft(|s| s.asked.is_some() && coming(s.at.map(|at| at.elapsed()))))
}

/// `asked`: how long ago the keyboard was asked to come up. The system may refuse, or take it down again under a field
/// that keeps the focus: only its inset says that it is there.
fn coming(asked: Option<Duration>) -> bool {
    asked.is_some_and(|t| t < COMING)
}

/// The chrome of a text field.
pub trait SoftField: InteractiveElement + ParentElement + Styled + Sized {
    /// Makes the whole chrome the field of `input`: a tap anywhere on it gives the input the focus and raises the
    /// keyboard, also when the input has the focus already. The last call of the chrome: it reads what was drawn
    /// before it.
    fn soft_field(self, input: &impl CloneInput, kind: KeyboardKind) -> Self {
        let (tap, drawn) = (input.clone(), input.clone());
        self.relative()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                if soft(|s| std::mem::replace(&mut s.taken, true)) {
                    // A button inside the chrome («Вставить», the mic).
                    return;
                }
                let focus = tap.focus(cx);
                if !focus.is_focused(window) {
                    focus.focus(window, cx);
                }
                // The keyboard may be away under a focused field. One that is up stays as it is: Android would start
                // the input anew under a tap that only moves the caret. Another field asks by itself (`end`).
                if keyboard_inset(cx) == 0. {
                    show_soon(kind, cx);
                }
            })
            .child(
                canvas(
                    move |bounds, window, cx| focused_at(bounds, &drawn, kind, window, cx),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
    }
}

impl<E: InteractiveElement + ParentElement + Styled> SoftField for E {}

/// [`FieldInput`] that can be kept by the chrome.
pub trait CloneInput: FieldInput + Clone {}

impl<I: FieldInput + Clone> CloneInput for I {}

fn focused_at(
    bounds: Bounds<Pixels>,
    input: &impl FieldInput,
    kind: KeyboardKind,
    window: &mut Window,
    cx: &App,
) {
    let field = input.focus(cx);
    if !field.is_focused(window) {
        return;
    }
    marks::record("focused-field", bounds);
    let (caret, line) = input.caret(cx);
    if let Some(line) = line {
        marks::record("focused-caret", line);
    }
    let seen = Seen {
        field: field.clone(),
        window: window.viewport_size(),
        keyboard: keyboard_inset(cx) as i32,
        text: input.text(cx),
        caret,
    };
    let ask = soft(|s| {
        s.now = Some(Want { field, kind });
        s.single = input.single_line();
        let ask = std::mem::take(&mut s.reveal) || s.seen.as_ref() != Some(&seen);
        s.seen = Some(seen);
        s.drawn = Some(Drawn {
            bounds,
            caret: line.map(span),
            ask,
        });
        ask
    });
    if ask {
        // For a list around the field, over the input's own request of this frame: the chrome, not the line in it.
        window.request_autoscroll(bounds.dilate(px(MARGIN)));
    }
}

/// The last child of a field's column (its chrome and the message under it): the message is brought into view with
/// the field.
pub fn field_with_note<I: CloneInput>(input: &I) -> impl IntoElement + use<I> {
    let input = input.clone();
    canvas(
        move |bounds, window, cx| {
            if input.focus(cx).is_focused(window) {
                soft(|s| {
                    if let Some(d) = &mut s.drawn {
                        d.bounds = d.bounds.union(&bounds);
                    }
                })
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// Gives `input` the focus and brings it into view, also when it has the focus already: the field a failed save
/// is about.
pub fn show_field(input: &impl FieldInput, window: &mut Window, cx: &mut App) {
    let focus = input.focus(cx);
    if !focus.is_focused(window) {
        focus.focus(window, cx);
    }
    soft(|s| s.reveal = true);
    window.refresh();
}

/// The last child of something to be answered that is not a text field (a choice): [`show_spot`] brings it into view.
/// Its parent must be `.relative()`.
pub fn spot(name: &'static str) -> Canvas<()> {
    canvas(
        move |bounds, _, _| {
            soft(|s| {
                if s.spot == Some(name) {
                    s.spot = None;
                    s.drawn = Some(Drawn {
                        bounds,
                        caret: None,
                        ask: true,
                    });
                }
            })
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// Brings the [`spot`] into view; the keyboard goes, it has nothing to do there.
pub fn show_spot(name: &'static str, window: &mut Window, cx: &mut App) {
    window.blur(cx);
    soft(|s| s.spot = Some(name));
    window.refresh();
}

/// Return of a software keyboard, which types a line break: Enter for a focused field of one line (a composer sends,
/// a field is done with). False: the break is the text's.
pub fn press_return(window: &mut Window, cx: &mut App) -> bool {
    let single = soft(|s| s.single.then(|| s.asked.as_ref().map(|w| w.field.clone())));
    let Some(Some(field)) = single else {
        return false;
    };
    if !field.is_focused(window) {
        return false;
    }
    enter(window, cx);
    true
}

/// The Returns of Android's keyboard on their way to gpui: as many of the next `escape`s are not Back, however late
/// they come (a slow frame holds them for seconds).
struct Returns(AtomicU32);

impl Returns {
    const fn new() -> Self {
        Self(AtomicU32::new(0))
    }

    fn announce(&self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }

    /// Whether this `escape` is one of them.
    fn take(&self) -> bool {
        self.0
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1))
            .is_ok()
    }

    /// gpui-mobile drops what is still queued when the keyboard gets another field, is asked for again or goes: no
    /// `escape` of theirs comes any more.
    fn forget(&self) {
        self.0.store(0, Ordering::Release);
    }
}

static RETURNS: Returns = Returns::new();

/// Android, any thread: an `escape` that follows is the keyboard's Return, not Back.
pub fn return_coming() {
    RETURNS.announce();
}

/// The `escape` of Android's Return: Enter, which is a line break in a text area. False: it was Back.
pub(crate) fn returned(window: &mut Window, cx: &mut App) -> bool {
    if !RETURNS.take() {
        return false;
    }
    window.defer(cx, |window, cx| {
        if !press_return(window, cx) && window.focused(cx).is_some() {
            enter(window, cx);
        }
    });
    true
}

fn enter(window: &mut Window, cx: &mut App) {
    window.dispatch_keystroke(
        Keystroke {
            key: "enter".into(),
            ..Keystroke::default()
        },
        cx,
    );
}

/// A control a field's work goes on with.
pub trait KeepsKeyboard: InteractiveElement + Sized {
    /// A tap on it leaves the focus and the keyboard where they are.
    fn keeps_keyboard(self) -> Self {
        self.on_mouse_down(MouseButton::Left, |_, _, _| soft(|s| s.taken = true))
    }
}

impl<E: InteractiveElement> KeepsKeyboard for E {}

/// Makes `container` a vertical scroll container that brings the focused field in it into view.
pub fn fields_in_view(id: impl Into<ElementId>, container: Div) -> FieldScroll {
    FieldScroll {
        id: id.into(),
        container,
        over: None,
    }
}

#[derive(IntoElement)]
pub struct FieldScroll {
    id: ElementId,
    container: Div,
    over: Option<gpui::Hsla>,
}

impl FieldScroll {
    /// Something stays right under it: while there is more to scroll its end fades into `ground`.
    pub fn fades(mut self, ground: gpui::Hsla) -> Self {
        self.over = Some(ground);
        self
    }
}

impl RenderOnce for FieldScroll {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        type Kept = (ScrollHandle, Rc<RefCell<Option<(WeakFocusHandle, Place)>>>);
        let (handle, place) = window
            .use_keyed_state((self.id.clone(), "fields"), cx, |_, _| Kept::default())
            .read(cx)
            .clone();
        let port = handle.clone();
        let over = self
            .over
            .map(|ground| crate::components::chrome::fade_more(ground, &handle));
        let scroll = self
            .container
            .on_children_prepainted(move |_, window, cx| {
                let Some((field, drawn)) = soft(|s| {
                    let field = s.now.as_ref().map(|w| w.field.downgrade());
                    Some((field, s.drawn.take()?))
                }) else {
                    return;
                };
                window.take_autoscroll();
                let before = place
                    .borrow()
                    .as_ref()
                    .filter(|(of, _)| Some(of) == field.as_ref())
                    .map(|(_, p)| *p);
                let offset = f32::from(port.offset().y);
                let (dy, now) = follow(
                    before,
                    span(port.bounds()),
                    span(drawn.bounds),
                    drawn.caret,
                    offset,
                    drawn.ask,
                );
                *place.borrow_mut() = field.map(|f| (f, now));
                if dy != 0. {
                    // The next frame clamps it to the content.
                    port.set_offset(port.offset() + point(px(0.), px(dy)));
                    window.defer(cx, |window, _| window.refresh());
                }
            })
            .id(self.id)
            .overflow_y_scroll()
            // Only up and down: sideways pans (the photos of a meal) never move the page.
            .restrict_scroll_to_axis()
            .track_scroll(&handle);
        match over {
            None => scroll.into_any_element(),
            Some(over) => div()
                .relative()
                .flex()
                .flex_col()
                .flex_shrink_1()
                .min_h_0()
                .child(scroll)
                .child(over)
                .into_any_element(),
        }
    }
}

/// A sheet with fields: its header and its action stay, the middle scrolls (with the keyboard up the action is right
/// over it). With little room (a small phone, a large text size) the header scrolls too; the action never does.
pub fn pinned_sheet(
    l: &Look,
    id: &'static str,
    header: Option<AnyElement>,
    body: Div,
    action: impl IntoElement,
    window: &Window,
    cx: &App,
) -> Div {
    let room = f32::from(window.viewport_size().height) - keyboard_inset(cx);
    let pin = room >= PIN_HEADER && !l.large_text();
    let header = header.map(|h| div().flex_none().child(h));
    let (fixed, scrolled) = if pin { (header, None) } else { (None, header) };
    div()
        .flex()
        .flex_col()
        .flex_shrink_1()
        .min_h_0()
        .children(fixed)
        .child(
            fields_in_view(
                id,
                div()
                    .flex_shrink_1()
                    .min_h_0()
                    // Room for a field's halo at the edges: the container clips it.
                    .m(px(-4.))
                    .p(px(4.))
                    .children(scrolled)
                    .child(body),
            )
            .fades(l.p.surface),
        )
        .child(div().flex_none().child(action))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn want(field: u8, kind: KeyboardKind) -> Option<Want<u8>> {
        Some(Want { field, kind })
    }

    #[test]
    fn the_keyboard_follows_the_focused_field() {
        use KeyboardKind::{Decimal, Default, Number};
        let none = None::<Want<u8>>;
        let ask = |a: &Option<Want<u8>>, b: &Option<Want<u8>>| ask(a.as_ref(), b.as_ref());
        assert_eq!(ask(&none, &none), None);
        assert_eq!(
            ask(&none, &want(1, Default)),
            Some(Ask::Show(Default)),
            "also a field focused as it was built"
        );
        assert_eq!(ask(&want(1, Default), &want(1, Default)), None);
        // Either way between two fields: a show, never a hide.
        assert_eq!(
            ask(&want(1, Number), &want(2, Decimal)),
            Some(Ask::Show(Decimal))
        );
        assert_eq!(
            ask(&want(2, Decimal), &want(1, Number)),
            Some(Ask::Show(Number))
        );
        assert_eq!(
            ask(&want(1, Default), &want(1, Number)),
            Some(Ask::Show(Number)),
            "the layout changes while it is up"
        );
        assert_eq!(
            ask(&want(1, Default), &none),
            Some(Ask::Hide),
            "blurred, or gone with its screen"
        );
    }

    #[test]
    fn a_keyboard_that_does_not_come_is_not_waited_for() {
        assert!(!coming(None));
        assert!(coming(Some(Duration::from_millis(100))));
        assert!(
            !coming(Some(Duration::from_secs(5))),
            "put away under a field that kept the focus"
        );
    }

    #[test]
    fn every_return_is_taken_once() {
        let r = Returns::new();
        assert!(!r.take(), "Back");
        r.announce();
        assert!(r.take());
        assert!(!r.take(), "the Back after it");
        // Two that waited for one slow frame.
        r.announce();
        r.announce();
        assert!(r.take() && r.take());
        assert!(!r.take());
        // One that went with its field: the next `escape` is Back.
        r.announce();
        r.forget();
        assert!(!r.take());
    }

    #[test]
    fn a_field_is_brought_over_the_keyboard() {
        assert_eq!(nudge((100., 500.), (200., 260.)), 0.);
        assert_eq!(nudge((100., 500.), (480., 540.)), -40.);
        assert_eq!(nudge((100., 500.), (60., 120.)), 40.);
        assert_eq!(
            nudge((100., 200.), (90., 260.)),
            -60.,
            "a tall one by its end"
        );
        assert_eq!(nudge((100., 200.), (20., 190.)), 10.);
    }

    /// Frames of one container: the page above the field, the scroll offset, what the person did.
    struct Page {
        port: Span,
        above: f32,
        height: f32,
        caret: Option<f32>,
        offset: f32,
        place: Option<Place>,
    }

    impl Page {
        fn frame(&mut self, ask: bool) -> f32 {
            let top = self.port.0 + self.offset + self.above;
            let caret = self.caret.map(|c| (top + c, top + c + 20.));
            let (dy, place) = follow(
                self.place,
                self.port,
                (top, top + self.height),
                caret,
                self.offset,
                ask,
            );
            self.offset += dy;
            self.place = Some(place);
            dy
        }

        fn field(&self) -> Span {
            let top = self.port.0 + self.offset + self.above;
            (top, top + self.height)
        }

        fn in_view(&self) -> bool {
            let f = self.field();
            f.0 >= self.port.0 && f.1 <= self.port.1
        }
    }

    fn page() -> Page {
        Page {
            port: (50., 350.),
            above: 600.,
            height: 48.,
            caret: None,
            offset: 0.,
            place: None,
        }
    }

    #[test]
    fn a_field_pushed_out_by_the_page_comes_back() {
        let mut p = page();
        assert_eq!(p.frame(true), -(600. + 48. + MARGIN - 300.));
        assert!(p.in_view());
        assert_eq!(p.frame(false), 0.);
        // The correction's card comes in above the composer, then grows with the answer.
        p.above += 186.;
        assert_eq!(p.frame(false), -186.);
        p.above += 40.;
        p.frame(false);
        assert!(p.in_view());
        assert_eq!(p.frame(false), 0., "at rest, no more moves");
        // It goes again: the field moves up, still in view, nothing to do.
        p.above -= 226.;
        assert!(p.in_view());
        assert_eq!(p.frame(false), 0.);
        // The container gets lower (a banner over it).
        p.port.1 -= 250.;
        p.frame(false);
        assert!(p.in_view());
    }

    #[test]
    fn a_field_scrolled_away_stays_away_until_its_text_changes() {
        let mut p = page();
        p.frame(true);
        p.offset += 200.;
        assert!(!p.in_view());
        assert_eq!(p.frame(false), 0.);
        // The page changes while the person reads elsewhere: their place stays.
        p.above += 100.;
        assert_eq!(p.frame(false), 0.);
        // Scrolled away in the very frame the page changed by a little.
        let mut q = page();
        q.frame(true);
        q.offset += 200.;
        q.above += 4.;
        assert_eq!(q.frame(false), 0.);
        // A letter typed.
        p.frame(true);
        assert!(p.in_view());
        // Back by hand counts as in view again.
        p.offset += 200.;
        p.frame(false);
        p.offset -= 200.;
        p.frame(false);
        p.above += 100.;
        p.frame(false);
        assert!(p.in_view());
    }

    #[test]
    fn a_tall_field_shows_the_line_of_the_caret() {
        let mut p = page();
        p.port = (50., 170.);
        p.above = 20.;
        p.height = 220.;
        p.caret = Some(4.);
        assert_eq!(p.frame(true), 0., "the first line is in view");
        p.caret = Some(190.);
        p.frame(true);
        let line = p.field().0 + 190.;
        assert!(line >= 50. && line + 20. <= 170., "{line}");
        p.caret = Some(4.);
        p.frame(true);
        let line = p.field().0 + 4.;
        assert!(line >= 50. && line + 20. <= 170., "{line}");
        // One that fits is shown whole, wherever its caret is.
        p.height = 90.;
        p.frame(true);
        assert!(p.in_view());
    }

    #[test]
    fn a_drag_down_puts_the_keyboard_away() {
        let run = |steps: &[f32]| {
            let mut s = Soft::default();
            // Any asked keyboard will do; without one nothing happens.
            assert!(!pulled(&mut s, TouchPhase::Moved, 100.));
            pulled(&mut s, TouchPhase::Started, 0.);
            steps.iter().fold(0., |_, dy| {
                pulled(&mut s, TouchPhase::Moved, *dy);
                s.pull
            })
        };
        assert!(run(&[20., 20.]) >= PULL);
        assert!(run(&[20., 10.]) < PULL);
        assert!(run(&[30., -2., 30.]) < PULL, "back up starts over");
    }
}
