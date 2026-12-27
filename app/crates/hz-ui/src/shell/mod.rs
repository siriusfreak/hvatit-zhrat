//! The shell (DESIGN.md §2): the route guard, the four tabs and the flat «+» key, the stack of pushed screens,
//! sheets over a scrim, the dock and the toast, the safe-area insets, and the narrow (phone) / wide layout.

pub mod nav;
pub mod routes;

use std::{collections::HashMap, rc::Rc};

use gpui::{
    Animation, AnimationExt as _, AnyElement, AnyView, App, AppContext as _, Context, ElementId,
    Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Window, div, px, svg,
};

use crate::{
    components::{
        chrome::{TabItem, dock, tab_bar},
        overlay::{scrim, sheet, toast},
        row, text,
    },
    design::{self, COLUMN_W, DOCK, Look, NARROW, TAB_BAR, look},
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

/// The root view: picks the screen for the session's gate and the navigation, and frames it.
pub struct AppView {
    env: Env,
    views: HashMap<Route, AnyView>,
    sheets: HashMap<Sheet, AnyView>,
    _subs: Vec<Subscription>,
}

impl AppView {
    pub fn new(env: Env, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let s = &env.stores;
        let mut subs = vec![
            cx.observe(&env.nav, |_, _, cx| cx.notify()),
            cx.observe(&s.session, |_, _, cx| cx.notify()),
            cx.observe(&s.toasts, |_, _, cx| cx.notify()),
            // The badge and the dock follow the inbox.
            cx.observe(&s.inbox, |_, _, cx| cx.notify()),
            cx.observe_window_appearance(window, |_, window, cx| {
                design::follow(window.appearance(), cx)
            }),
        ];
        // Held confirmations go out when the person navigates away (§9.12).
        let inbox = s.inbox.clone();
        subs.push(cx.subscribe(&env.nav, move |_, _, _: &Navigated, cx| {
            inbox.update(cx, |i, cx| i.flush(cx))
        }));
        // …and when the app goes to the background (the phones report it as the window's deactivation): held
        // confirmations and meal deletions are sent before the process may be suspended.
        let (inbox, meals) = (s.inbox.clone(), s.meals.clone());
        subs.push(cx.observe_window_activation(window, move |_, window, cx| {
            if !window.is_window_active() {
                inbox.update(cx, |i, cx| i.flush(cx));
                meals.update(cx, |m, cx| m.flush(cx));
            }
        }));
        design::follow(window.appearance(), cx);
        design::detect_small_caps(window, cx);
        Self {
            env,
            views: HashMap::new(),
            sheets: HashMap::new(),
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
) -> [AnyElement; 2] {
    let fg = if light_glyphs { gpui::white() } else { l.p.ink };
    let bar = div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(top))
        .child(
            row()
                .absolute()
                .left(px(46.))
                .right(px(30.))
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
                        .w(px(124.))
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
        let route = self.env.nav.read(cx).current(gate);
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
            .cloned();
        self.prune(&route, cx);
        let view = self.view(&route, window, cx);
        let tab = route.tab();
        let full_bleed = route.full_bleed();
        let dock_el = screens::dock(&route, &self.env, window, cx);
        let has_dock = dock_el.is_some();
        let bottom_bar = if tab.is_some() {
            TAB_BAR + ins.bottom
        } else if full_bleed {
            0.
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
                ins.bottom,
                move |i, _, cx| nav.update(cx, |n, cx| n.select(Tab::ALL[i], cx)),
                move |_, _, cx| nav_add.update(cx, |n, cx| n.open_sheet(Sheet::Add, cx)),
            ));
        } else if !full_bleed {
            frame = frame.child(div().flex_none().h(px(ins.bottom)));
        }

        // The toast: 12 above the tab bar / dock / home area, 16 from the sides.
        let toast_el = self.env.stores.toasts.read(cx).current().cloned().map(|t| {
            let undo = t
                .undo
                .then(|| {
                    t.duration
                        .map(|d| (gpui::ElementId::Name(format!("toast-{}", t.id).into()), d))
                })
                .flatten();
            let action = t.action.map(|a| {
                let run = a.run.clone();
                let on_click: crate::components::OnClick = Box::new(move |_, w, cx| run(w, cx));
                (a.label, on_click)
            });
            let bottom = bottom_bar + if has_dock { DOCK } else { 0. } + 12.;
            div()
                .absolute()
                .left(px(16.))
                .right(px(16.))
                .bottom(px(bottom))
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
                    Animation::new(design::SHEET_OPEN).with_easing(gpui::ease_out_quint()),
                    |d, t| d.bottom(px(-480. * (1. - t))),
                ));
            }
        }

        if let Some(chrome) = cx.try_global::<SimulatedChrome>().cloned() {
            frame = frame.children(simulated_chrome(
                &l,
                &chrome.time,
                ins.top,
                ins.bottom,
                route.light_status_bar(),
            ));
        }

        let narrow = window.viewport_size().width < px(NARROW);
        let app = div()
            .id("app")
            .size_full()
            .bg(p.bg)
            .font_family(design::UI_FONT)
            .text_color(p.ink);
        if narrow {
            app.child(frame)
        } else {
            // Wide windows (desktop, tablets): the phone layout in a centred column on the tablecloth.
            app.flex()
                .justify_center()
                .child(div().h_full().w_full().max_w(px(COLUMN_W)).child(frame))
        }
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
