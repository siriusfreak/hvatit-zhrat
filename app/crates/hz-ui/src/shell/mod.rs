//! The shell (DESIGN.md §2): the route guard, the four tabs and the «+» key, the stack of pushed screens,
//! sheets over a scrim, the dock and the toast, the safe-area insets, and the narrow (phone) / wide layout.

pub mod back;
pub mod nav;
pub mod routes;

use std::{collections::HashMap, rc::Rc};

use gpui::{
    Animation, AnimationExt as _, AnyElement, AnyView, App, AppContext as _, Context, ElementId,
    Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Window, div, prelude::FluentBuilder as _, px, svg,
};

use crate::{
    components::{
        chrome::{TabItem, dock, tab_bar},
        overlay::{scrim, sheet, toast},
        row, text,
    },
    design::{self, COLUMN_W, DOCK, Look, NARROW, TAB_BAR, look},
    keyboard, marks, motion,
    platform::{SimulatedChrome, insets},
    screens,
    stores::{Gate, Stores},
};
use nav::{Nav, Navigated};
use routes::{Route, Sheet, Tab};

/// What every screen gets: the stores and the navigation.
#[derive(Clone)]
pub struct Env {
    pub stores: Stores,
    pub nav: Entity<Nav>,
}

/// Where a toast starts under the status bar on the screens with their buttons at the bottom: under the header.
const TOAST_TOP: f32 = 70.;

/// The root view: picks the screen for the session's gate and the navigation, and frames it.
pub struct AppView {
    env: Env,
    views: HashMap<Route, AnyView>,
    sheets: HashMap<Sheet, AnyView>,
    /// The window this view belongs to: drawn in another one, it is the screenshot of «Сообщить о проблеме».
    main: gpui::AnyWindowHandle,
    /// The route a screenshot draws (ADR-0006 §4; `screens::feedback::capture`).
    pub(crate) capture: Option<Route>,
    /// The route and the sheet of the last frame: another one takes the focus (and the keyboard) from the old.
    shown: Option<(Route, Option<Sheet>)>,
    /// What the status bar was last told: light glyphs.
    light_glyphs: Option<bool>,
    _subs: Vec<Subscription>,
}

impl AppView {
    pub fn new(env: Env, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let s = &env.stores;
        let mut subs = vec![
            cx.observe(&env.nav, |this: &mut Self, nav, cx| {
                // Whatever closed the sheet (Back, the scrim, its cross): a weight that was not saved is gone.
                if nav.read(cx).sheet().is_none() {
                    this.env.stores.meals.update(cx, |m, _| {
                        m.choosing = None;
                        m.new_item = None;
                    });
                }
                cx.notify()
            }),
            cx.observe(&s.session, |_, _, cx| cx.notify()),
            cx.observe(&s.toasts, |_, _, cx| cx.notify()),
            // The badge and the dock follow the inbox.
            cx.observe(&s.inbox, |_, _, cx| cx.notify()),
            // The shake's question (S46b) is drawn here, over any screen.
            cx.observe(&s.feedback, |_, _, cx| cx.notify()),
            cx.observe_window_appearance(window, |_, window, cx| {
                design::follow(window.appearance(), cx)
            }),
        ];
        // Held confirmations, of «Нашлось» and «Сегодня», go out when the person navigates away (§9.12).
        let (inbox, today) = (s.inbox.clone(), s.today.clone());
        subs.push(cx.subscribe(&env.nav, move |_, _, _: &Navigated, cx| {
            crate::motion::drop_flights();
            inbox.update(cx, |i, cx| i.flush(cx));
            today.update(cx, |t, cx| t.flush(cx));
        }));
        // …and when the app goes to the background (the phones report it as the window's deactivation): held
        // confirmations and meal deletions are sent before the process may be suspended.
        let (inbox, meals, today) = (s.inbox.clone(), s.meals.clone(), s.today.clone());
        subs.push(cx.observe_window_activation(window, move |_, window, cx| {
            if !window.is_window_active() {
                inbox.update(cx, |i, cx| i.flush(cx));
                meals.update(cx, |m, cx| m.flush(cx));
                today.update(cx, |t, cx| t.flush(cx));
            }
        }));
        // The sheet of «Сообщить о проблеме» opens and closes for its store (after a shake, a refused report).
        let nav = env.nav.clone();
        subs.push(cx.subscribe(
            &s.feedback,
            move |_, _, ev: &crate::screens::feedback::store::FeedbackEvent, cx| {
                use crate::screens::feedback::store::FeedbackEvent as E;
                nav.update(cx, |n, cx| match ev {
                    E::OpenSheet => n.open_sheet(Sheet::Feedback, cx),
                    E::CloseSheet => {
                        if n.sheet() == Some(&Sheet::Feedback) {
                            n.close_sheet(cx)
                        }
                    }
                })
            },
        ));
        design::follow(window.appearance(), cx);
        let main = window.window_handle();
        // Android's Back, a computer's Escape: before any field or component takes the key.
        let e = env.clone();
        subs.push(cx.intercept_keystrokes(move |ev, window, cx| {
            if ev.keystroke.key != "escape"
                || ev.keystroke.modifiers.modified()
                || window.window_handle() != main
            {
                return;
            }
            cx.stop_propagation();
            if !keyboard::returned(window, cx) {
                back::press(&e, window, cx);
            }
        }));
        let view = cx.entity().downgrade();
        cx.set_global(crate::screens::feedback::capture::CaptureRoot { view, window: main });
        Self {
            env,
            views: HashMap::new(),
            sheets: HashMap::new(),
            main,
            capture: None,
            shown: None,
            light_glyphs: None,
            _subs: subs,
        }
    }

    pub fn env(&self) -> &Env {
        &self.env
    }

    fn view(&mut self, route: &Route, window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        if let Some(v) = self.views.get(route) {
            return v.clone();
        }
        let v = screens::build(route, &self.env, window, cx);
        self.views.insert(route.clone(), v.clone());
        v
    }

    fn sheet_view(&mut self, s: &Sheet, window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        if let Some(v) = self.sheets.get(s) {
            return v.clone();
        }
        let v = screens::build_sheet(s, &self.env, window, cx);
        self.sheets.insert(s.clone(), v.clone());
        v
    }

    /// A meal's photo reaches up under the clock.
    fn photo_under_status_bar(&self, route: &Route, cx: &App) -> bool {
        match route {
            Route::Meal { id } => {
                let meals = self.env.stores.meals.read(cx);
                meals.meal(*id).is_some_and(|m| !m.photos.is_empty())
            }
            _ => false,
        }
    }

    /// Keeps the views of the tab roots, the stack and the gate; drops the rest (their scroll positions with them).
    fn prune(&mut self, current: &Route, cx: &App) {
        let nav = self.env.nav.read(cx);
        let keep: Vec<Route> = Tab::ALL
            .iter()
            .map(|t| t.root())
            .chain(nav.stack().iter().cloned())
            .chain([current.clone()])
            .collect();
        self.views.retain(|r, _| keep.contains(r));
        let sheet = nav.sheet().cloned();
        self.sheets.retain(|s, _| Some(s) == sheet.as_ref());
    }

    fn tabs(&self, active: Tab, cx: &App) -> Vec<TabItem> {
        let open = self.env.stores.inbox.read(cx).open_now();
        let icon = |t: Tab| match t {
            Tab::Today => crate::icons::Ic::House,
            Tab::Inbox => crate::icons::Ic::Images,
            Tab::Charts => crate::icons::Ic::ChartColumn,
            Tab::Bank => crate::icons::Ic::PiggyBank,
        };
        Tab::ALL
            .iter()
            .map(|&t| {
                let badge = if t == Tab::Inbox { open } else { 0 };
                let a11y = if t == Tab::Inbox && open > 0 {
                    format!(
                        "{}, {}",
                        t.label(),
                        crate::fmt::count(open as i64, crate::fmt::words::DRAFTS)
                    )
                } else {
                    t.label().to_string()
                };
                TabItem {
                    id: t.id(),
                    icon: icon(t),
                    label: t.label(),
                    active: t == active,
                    badge,
                    a11y: a11y.into(),
                }
            })
            .collect()
    }
}

/// The status bar and home indicator the desktop draws in the insets (the phones have their own).
fn simulated_chrome(
    l: &Look,
    time: &str,
    top: f32,
    bottom: f32,
    light_glyphs: bool,
    width: f32,
) -> [AnyElement; 2] {
    let fg = if light_glyphs { gpui::white() } else { l.p.ink };
    // Drawn for a 390-wide phone; the gallery's narrower widths (375, 320) scale the sides and the island down
    // so the time and the glyphs do not run under it.
    let k = (width / 390.).min(1.);
    let bar = div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(top))
        .child(
            row()
                .absolute()
                .left(px(46. * k))
                .right(px(30. * k))
                .top(px(4.))
                .bottom_0()
                .justify_between()
                .child(text(l, design::BUTTON_M, fg, time.to_string()))
                .child(
                    svg()
                        .path("art/status-glyphs.svg")
                        .w(px(73.))
                        .h(px(13.))
                        .text_color(fg),
                ),
        )
        .child(
            div()
                .absolute()
                .top(px(11.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .w(px(124. * k))
                        .h(px(36.))
                        .rounded(px(18.))
                        .bg(gpui::black()),
                ),
        )
        .into_any_element();
    let home = div()
        .absolute()
        .bottom(px((bottom - 26.).max(4.)))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(div().w(px(134.)).h(px(5.)).rounded(px(3.)).bg(l.p.ink))
        .into_any_element();
    [bar, home]
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let ins = insets(cx);
        let gate = self.env.stores.session.read(cx).gate;
        // Drawn in a window of its own: the screenshot of a route, without sheets, toasts or dialogs.
        let offscreen = window.window_handle() != self.main;
        let route = match (&self.capture, offscreen) {
            (Some(r), true) => r.clone(),
            _ => self.env.nav.read(cx).current(gate),
        };
        // The login's sheets («Свой сервер», the invite entry) over S01 only; every other one inside the app.
        let sheet_route = self
            .env
            .nav
            .read(cx)
            .sheet()
            .filter(|s| match gate {
                Gate::Ready => !s.signed_out(),
                Gate::SignedOut => s.signed_out(),
                _ => false,
            })
            .filter(|_| !offscreen)
            .cloned();
        if !offscreen {
            self.prune(&route, cx);
        }
        let shown = (route.clone(), sheet_route.clone());
        let moved = !offscreen && self.shown.as_ref() != Some(&shown);
        let focus = window.focused(cx);
        let view = self.view(&route, window, cx);
        let tab = route.tab();
        let full_bleed = route.full_bleed();
        let dock_el = screens::dock(&route, &self.env, window, cx);
        let has_dock = dock_el.is_some();
        if !offscreen {
            let look = design::appearance(cx);
            let light = look.theme.is_dark(look.system) || self.photo_under_status_bar(&route, cx);
            if self.light_glyphs.replace(light) != Some(light)
                && let Some(p) = crate::platform::platform(cx)
            {
                p.system.status_bar(light);
            }
        }
        // No tab has a field of its own: over one the keyboard is a sheet's, or going away after the screen before.
        let rest = crate::platform::resting_insets(cx).bottom;
        let bottom_bar = if tab.is_some() {
            TAB_BAR + rest
        } else if route == Route::Tour {
            // Over the step dots: a toast from the screen before must not take the taps on «Дальше».
            screens::feedback::tour::foot_height(ins.bottom)
        } else {
            ins.bottom
        };

        let mut frame = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .overflow_hidden();
        if !full_bleed {
            frame = frame.child(div().flex_none().h(px(ins.top)));
        }
        frame = frame.child(div().flex_1().min_h_0().child(view));
        if let Some(d) = dock_el {
            frame = frame.child(dock(&l, d));
        }
        if let Some(active) = tab {
            let nav = self.env.nav.clone();
            let nav_add = self.env.nav.clone();
            frame = frame.child(tab_bar(
                &l,
                self.tabs(active, cx),
                rest,
                move |i, _, cx| nav.update(cx, |n, cx| n.select(Tab::ALL[i], cx)),
                move |_, _, cx| nav_add.update(cx, |n, cx| n.open_sheet(Sheet::Add, cx)),
            ));
        } else if !full_bleed {
            // The band of a draft reaches down to the edge.
            let band = matches!(route, Route::Draft { .. });
            frame = frame.child(
                div()
                    .flex_none()
                    .h(px(ins.bottom))
                    .when(band, |d| d.bg(p.surface)),
            );
        }

        // The toast: 12 above the tab bar / dock / home area, 16 from the sides; over the composer's band of a draft,
        // a meal and a recipe. «Нашлось» keeps its buttons at the bottom, and
        // «Сегодня» the row of water the toast speaks of: there it is under the header. What the header of «Нашлось» says
        // itself, with «Вернуть», is no toast at all.
        let in_header = matches!(route, Route::Inbox | Route::Today);
        let band = match route {
            Route::Draft { .. } => marks::last("S16-band"),
            Route::Meal { .. } => marks::last("S21-band"),
            Route::Recipe => marks::last("S41-band"),
            _ => None,
        }
        .map(|b| f32::from(window.viewport_size().height) - f32::from(b.top()));
        let toast_el = self
            .env
            .stores
            .toasts
            .read(cx)
            .current()
            .cloned()
            .filter(|_| !offscreen)
            .filter(|t| route != Route::Inbox || !self.env.stores.inbox.read(cx).says(t.id))
            .map(|t| {
                let undo = t
                    .undo
                    .then(|| {
                        let id = gpui::ElementId::Name(format!("toast-{}", t.id).into());
                        t.duration.map(|d| (id, d, t.since))
                    })
                    .flatten();
                let action = t.action.map(|a| {
                    let run = a.run.clone();
                    let on_click: crate::components::OnClick = Box::new(move |_, w, cx| run(w, cx));
                    (a.label, on_click)
                });
                let bottom = band.unwrap_or(bottom_bar + if has_dock { DOCK } else { 0. }) + 12.;
                div()
                    .absolute()
                    .left(px(16.))
                    .right(px(16.))
                    .when(in_header, |d| {
                        d.top(px(ins.top
                            + TOAST_TOP
                            + if l.large_text() { 16. } else { 0. }))
                    })
                    .when(!in_header, |d| d.bottom(px(bottom)))
                    .child(toast(&l, t.icon, t.text, action, undo))
                    .into_any_element()
            });
        frame = frame.children(toast_el);

        if let Some(s) = sheet_route {
            let content = self.sheet_view(&s, window, cx);
            let nav = self.env.nav.clone();
            let close: crate::components::Action =
                Rc::new(move |_, cx| nav.update(cx, |n, cx| n.close_sheet(cx)));
            let close2 = close.clone();
            let scrim_el = scrim(&l, move |_, w, cx| close(w, cx));
            let sheet_el = sheet(
                &l,
                (!s.own_header()).then(|| s.title()),
                ins.bottom,
                move |_, w, cx| close2(w, cx),
                content,
            );
            // §7: the scrim fades in (BASE), the sheet slides up (SHEET); with reduce motion both only fade.
            let key = format!("{s:?}");
            if l.reduce_motion {
                frame = frame.child(scrim_el.with_animation(
                    ElementId::Name(format!("scrim-{key}").into()),
                    Animation::new(design::REDUCED),
                    |d, t| d.opacity(t),
                ));
                frame = frame.child(sheet_el.with_animation(
                    ElementId::Name(format!("sheet-{key}").into()),
                    Animation::new(design::REDUCED),
                    |d, t| d.opacity(t),
                ));
            } else {
                frame = frame.child(scrim_el.with_animation(
                    ElementId::Name(format!("scrim-{key}").into()),
                    Animation::new(design::BASE),
                    |d, t| d.opacity(t),
                ));
                frame = frame.child(sheet_el.with_animation(
                    ElementId::Name(format!("sheet-{key}").into()),
                    Animation::new(design::SHEET_OPEN).with_easing(motion::ease_out),
                    |d, t| d.bottom(px(-480. * (1. - t))),
                ));
            }
        }

        // A field of the screen or the sheet that was left does not keep the keyboard over the new one; a view that
        // took the focus as it was built (a sheet for writing) has it.
        if moved {
            self.shown = Some(shown);
            if focus.is_some() && window.focused(cx) == focus {
                window.blur(cx);
            }
        }

        // S46b over everything: the shake's question.
        if !offscreen && gate == Gate::Ready {
            frame = frame.children(crate::screens::feedback::ask::overlay(&self.env, &l, cx));
        }

        if let Some(chrome) = cx.try_global::<SimulatedChrome>().cloned() {
            frame = frame.children(simulated_chrome(
                &l,
                &chrome.time,
                ins.top,
                ins.bottom,
                self.photo_under_status_bar(&route, cx),
                f32::from(window.viewport_size().width),
            ));
        }

        let narrow = window.viewport_size().width < px(NARROW);
        let app = div()
            .id("app")
            .relative()
            .size_full()
            .bg(p.bg)
            .font_family(design::UI_FONT)
            .text_color(p.ink)
            .when(!offscreen, |d| d.child(keyboard::begin()));
        // Photos on their way (§7), over everything, in window coordinates.
        let flying = if offscreen {
            Vec::new()
        } else {
            motion::flying(window, cx)
        };
        let app = if narrow {
            app.child(frame).children(flying)
        } else {
            // Wide windows (desktop, tablets): the phone layout in a centred column on the table.
            app.flex()
                .justify_center()
                .child(div().h_full().w_full().max_w(px(COLUMN_W)).child(frame))
                .children(flying)
        };
        app.when(!offscreen, |d| d.child(keyboard::end()))
    }
}

/// Builds the window's root from `stores`.
pub fn root(
    stores: Stores,
    nav: Entity<Nav>,
    window: &mut Window,
    cx: &mut App,
) -> (Entity<AppView>, Env) {
    let env = Env { stores, nav };
    let e = env.clone();
    (cx.new(|cx| AppView::new(e, window, cx)), env)
}
