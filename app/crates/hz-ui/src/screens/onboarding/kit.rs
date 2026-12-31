//! What the entry, onboarding, settings and admin screens share (DESIGN.md §9, boards 04, 05, 07, 08): the page
//! frame (a top bar with the back label of the screen underneath and the step dots, a scrolling column whose last
//! block sits at the bottom of the screen), promise rows, the bottom block of actions, settings rows and section
//! groups, the time chip, the app icon and the other apps' marks, and the modal layer of dialogs.

use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, ClickEvent, Div, ElementId, Entity, Image,
    ImageFormat, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window,
    anchored, deferred, div, img, point, prelude::FluentBuilder as _, px,
};

use crate::{
    components::{
        Action, OnClick,
        chrome::{FADE, fade, step_dots, top_bar},
        col,
        overlay::scrim,
        row, section_title,
        surface::{group, section},
        text,
    },
    design::{
        BASE, BODY, CAPTION, CAPTION_M, LABEL, Look, R_GROUP, REDUCED, Role as TextRole,
        SECTION_ABOVE, SECTION_BELOW,
    },
    icons::{Ic, icon},
    keyboard::{self, fields_in_view},
    marks,
    platform::insets,
    screens::settings::account::{AccountStore, Os, Step},
    shell::{Env, routes::Route},
    stores::Gate,
};

/// The account store of the window.
pub fn account(env: &Env) -> Entity<AccountStore> {
    env.stores.account.clone()
}

/// «Настройки», «Люди»: how a screen is named on the back button of the screen above it.
pub fn short_name(route: &Route) -> &'static str {
    match route {
        Route::Today => t!("Сегодня", "Today"),
        Route::Inbox => t!("Нашлось", "Found"),
        Route::Charts => t!("Графики", "Charts"),
        Route::Bank => t!("Банк", "Bank"),
        Route::Settings => t!("Настройки", "Settings"),
        Route::AdminUsers => t!("Люди", "People"),
        Route::AdminFeedback => t!("Отзывы", "Reports"),
        Route::Receipts => t!("Чеки", "Receipts"),
        _ => t!("Назад", "Back"),
    }
}

/// The back label of `me`: the name of the screen under it in the stack; «Назад» inside the onboarding (a step
/// goes back to the step before it).
pub fn back_label(env: &Env, me: &Route, cx: &App) -> SharedString {
    if env.stores.account.read(cx).onboarding.active {
        return t!("Назад", "Back").into();
    }
    let nav = env.nav.read(cx);
    let stack = nav.stack();
    match stack.iter().rposition(|r| r == me) {
        // A screen with a screen under it names that one.
        Some(i) if i > 0 => short_name(&stack[i - 1]).into(),
        // Straight over a tab (a deep link, a notification): its parent by design (S33 «‹ Настройки»).
        _ => me.back_label().into(),
    }
}

/// The «‹ back» of a screen that may be an onboarding step: [`back_label`] and [`back_action`], except on the first
/// screen of a running onboarding, the one with no step under it (the consent was given before, the app restarted
/// half-way). Popping that one would leave the person on «Сегодня» with the other steps undone, as if the
/// onboarding were over; its own «Не сейчас» / «Начать с чистого листа» moves on. While access is pending a
/// pushed S04 keeps it: it returns to S02.
pub fn back(env: &Env, me: &Route, cx: &App) -> Option<(SharedString, Action)> {
    let first_step = env.stores.account.read(cx).onboarding.active
        && env.stores.session.read(cx).gate == Gate::Ready
        && !env.nav.read(cx).pushed_over_another(me);
    (!first_step).then(|| (back_label(env, me, cx), back_action(env)))
}

/// Back: closes a sheet first, then pops the screen.
pub fn back_action(env: &Env) -> Action {
    let nav = env.nav.clone();
    Rc::new(move |_, cx| {
        nav.update(cx, |n, cx| {
            n.back(cx);
        });
    })
}

/// The step dots of the onboarding in the right slot of the top bar (1 of 6 … 6 of 6).
pub fn dots(l: &Look, step: Step) -> AnyElement {
    step_dots(l, step.number(), Step::TOTAL).into_any_element()
}

/// The top bar 44: «‹ back», a centred title, the right slot (dots, «Выйти», an icon button).
pub fn top(
    l: &Look,
    back: Option<(SharedString, Action)>,
    title: &str,
    right: Option<AnyElement>,
) -> Div {
    top_bar(l, back, title, right)
}

/// A screen of the frame: the top bar, then a scrolling column that runs on under the home indicator, as the
/// board's screens do (the shell keeps that area free under pushed screens, so the column reaches into it).
/// `body` carries its own padding; its last child (the bottom block, with `mt_auto`) sits at the end of the
/// screen while the content is shorter.
pub fn screen(id: &str, l: &Look, top: Div, body: Div, cx: &App) -> Div {
    let home = insets(cx).bottom;
    let id = ElementId::Name(format!("{id}-scroll").into());
    col()
        .size_full()
        .bg(l.p.bg)
        .child(top)
        .child(fields_in_view(
            id,
            div()
                .flex_1()
                .min_h_0()
                .mb(px(-home))
                .child(body.min_h_full()),
        ))
}

/// A [`screen`] whose actions (`foot`, a [`bottom`]) are always in sight: the column scrolls over them and fades into
/// the ground, however short the phone or large the text.
pub fn screen_with(id: &str, l: &Look, top: Div, body: Div, foot: Div, cx: &App) -> Div {
    let home = if keyboard::is_up(cx) {
        0.
    } else {
        insets(cx).bottom
    };
    let id = ElementId::Name(format!("{id}-scroll").into());
    col()
        .size_full()
        .bg(l.p.bg)
        .child(top)
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(fields_in_view(
                    id,
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(body.flex_none().min_h_full().pb(px(FADE))),
                ))
                .child(fade(l.p.bg)),
        )
        .child(foot.flex_none().mb(px(-home)))
}

/// The actions of a [`screen_with`] and a caption, `pad_b` above the screen's bottom edge as on the board, never
/// closer to it than the home area + 6; a phone without a home area gives less, over the keyboard less still.
pub fn bottom(cx: &App, inset_x: f32, pad_b: f32) -> Div {
    let home = insets(cx).bottom;
    let pad_b = if keyboard::is_up(cx) {
        10.
    } else if home > 0. {
        pad_b.max(home + 6.)
    } else {
        pad_b.min(24.)
    };
    col().gap(px(8.)).pt(px(8.)).px(px(inset_x)).pb(px(pad_b))
}

/// The bottom padding of a scrolling list on a [`screen`]: the last row clears the home area by `pad_b` (40 on
/// the board).
pub fn list_end(cx: &App, pad_b: f32) -> f32 {
    pad_b.max(insets(cx).bottom + 6.)
}

/// A centred caption under the actions (`CAPTION` `ink3`, 12 from the sides).
pub fn note(l: &Look, s: impl Into<SharedString>) -> Div {
    text(l, CAPTION, l.p.ink3, s).px(px(12.)).text_center()
}

/// [`note`] where its size lets it be: under the actions, or with large text at the end of the words that scroll
/// (`foot`: which of the two places asks).
pub fn note_at(l: &Look, s: impl Into<SharedString>, foot: bool) -> Option<Div> {
    (foot != l.large_text()).then(|| note(l, s))
}

/// What the page says about the system's health dialog on this phone, or that there is none.
pub fn health_words(os: Os, available: bool) -> &'static str {
    match (os, available) {
        (Os::Android, true) => t!(
            "В окне Health Connect каждое разрешение — свой переключатель.",
            "In the Health Connect dialog each permission has its own switch."
        ),
        (Os::Android, false) => t!(
            "Health Connect на этом телефоне недоступен.",
            "Health Connect isn't available on this phone."
        ),
        (_, true) => t!(
            "В окне системы каждое разрешение — свой переключатель.",
            "In the system dialog each permission has its own switch."
        ),
        (_, false) => t!(
            "Здоровье на этом телефоне недоступно.",
            "Health isn't available on this phone."
        ),
    }
}

/// A tertiary action centred under the primary one («Не сейчас», «Без уведомлений»).
pub fn centred(el: impl IntoElement) -> Div {
    row().justify_center().child(el)
}

/// A promise row: a 40 round `subtle` tile with an `accent_ink` icon 20, the line in `BODY` and an optional
/// caption in `ink3` under it.
pub fn promise(l: &Look, ic: Ic, title: &str, sub: Option<&str>) -> Div {
    let p = l.p;
    row()
        .when(sub.is_some(), |d| d.items_start())
        .gap(px(14.))
        .child(
            div()
                .size(px(40.))
                .flex_none()
                .rounded(px(20.))
                .bg(p.subtle)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(ic, 20., p.accent_ink)),
        )
        .child(
            col()
                .flex_1()
                .min_w_0()
                .when(sub.is_some(), |d| d.pt(px(2.)))
                .child(text(l, BODY, p.ink, title.to_string()))
                .children(sub.map(|s| text(l, CAPTION, p.ink3, s.to_string()))),
        )
}

/// A settings row as the board draws it: min height 52 (the screens that want 56 or 64 say so), padding 0 16, gap
/// 12, no vertical padding (a three-line row is as tall as its text); a leading
/// icon 20 `ink2` or an element (avatar), title 15/20 `ink`, subtitle 13/18 `ink3`, a value («дано», a tag), trailing
/// controls, an optional chevron 18 `ink3`. Rows after the first draw their top hairline; the first and the last
/// round their own corners inside the group's, so a pressed row does not poke out of it. From text scale 1,2 the
/// value moves under the title (§4.4, §9.5); controls stay at the end. Danger rows: icon and title in `bad_ink`.
pub struct SRow {
    id: ElementId,
    icon: Option<Ic>,
    leading: Option<AnyElement>,
    title: SharedString,
    title_role: TextRole,
    title_color: Option<gpui::Hsla>,
    sub: Option<SharedString>,
    value: Option<AnyElement>,
    value_words: Option<SharedString>,
    trailing: Vec<AnyElement>,
    below: Option<AnyElement>,
    chevron: bool,
    danger: bool,
    min_h: Option<f32>,
    first: bool,
    last: bool,
    dim: bool,
    mark: Option<String>,
    a11y: Option<SharedString>,
    on_click: Option<OnClick>,
}

/// The corner radius of a row's own background at the ends of a group: the group's radius inside its 1 px edge.
pub const R_ROW_END: f32 = R_GROUP;

impl SRow {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon: None,
            leading: None,
            title: title.into(),
            title_role: BODY.sized(15., 20.),
            title_color: None,
            sub: None,
            value: None,
            value_words: None,
            trailing: vec![],
            below: None,
            chevron: false,
            danger: false,
            min_h: None,
            first: false,
            last: false,
            dim: false,
            mark: None,
            a11y: None,
            on_click: None,
        }
    }

    pub fn icon(mut self, ic: Ic) -> Self {
        self.icon = Some(ic);
        self
    }

    pub fn leading(mut self, el: impl IntoElement) -> Self {
        self.leading = Some(el.into_any_element());
        self
    }

    pub fn title_role(mut self, r: TextRole) -> Self {
        self.title_role = r;
        self
    }

    pub fn title_color(mut self, c: gpui::Hsla) -> Self {
        self.title_color = Some(c);
        self
    }

    pub fn subtitle(mut self, s: impl Into<SharedString>) -> Self {
        self.sub = Some(s.into());
        self
    }

    pub fn subtitle_opt(mut self, s: Option<impl Into<SharedString>>) -> Self {
        self.sub = s.map(Into::into);
        self
    }

    /// A value in `LABEL` `ink3` («дано», «ещё 8»): at the end of the row, under the title from text scale 1,2. It is
    /// also read with the title.
    pub fn value_text(mut self, s: impl Into<SharedString>) -> Self {
        self.value_words = Some(s.into());
        self
    }

    /// A value drawn by the caller (an access tag): placed as [`Self::value_text`].
    pub fn value(mut self, el: impl IntoElement) -> Self {
        self.value = Some(el.into_any_element());
        self
    }

    /// A control at the end of the row (a toggle, buttons, a badge, a time chip): it stays there at every scale.
    pub fn trailing(mut self, el: impl IntoElement) -> Self {
        self.trailing.push(el.into_any_element());
        self
    }

    /// A full-width line under the row's own (the theme's segmented control at large text), 16 from the sides.
    pub fn below(mut self, el: impl IntoElement) -> Self {
        self.below = Some(el.into_any_element());
        self
    }

    pub fn chevron(mut self) -> Self {
        self.chevron = true;
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    pub fn min_h(mut self, h: f32) -> Self {
        self.min_h = Some(h);
        self
    }

    /// Where the row sits in its group ([`rows`] sets it).
    pub fn ends(mut self, e: Ends) -> Self {
        self.first = e.first;
        self.last = e.last;
        self
    }

    /// Switched off by a master toggle above it: the row's own icon, texts, value and chevron at 40 %; its controls
    /// show their own disabled state (each thing dimmed once, §9.7). Give a dimmed row no `on_click`.
    pub fn dim(mut self, dim: bool) -> Self {
        self.dim = dim;
        self
    }

    pub fn mark(mut self, name: impl Into<String>) -> Self {
        self.mark = Some(name.into());
        self
    }

    pub fn a11y(mut self, s: impl Into<SharedString>) -> Self {
        self.a11y = Some(s.into());
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }

    pub fn render(self, l: &Look) -> Stateful<Div> {
        let p = l.p;
        let large = l.large_text();
        // Dimmed: the row's own parts at 40 %, once each (its controls dim themselves).
        let dim = self.dim;
        let fade = move |c: gpui::Hsla| if dim { c.opacity(0.4) } else { c };
        let faded = move |el: AnyElement| {
            if dim {
                div().flex_none().opacity(0.4).child(el).into_any_element()
            } else {
                el
            }
        };
        let (title_c, icon_c) = if self.danger {
            (p.bad_ink, p.bad_ink)
        } else {
            (self.title_color.unwrap_or(p.ink), p.ink2)
        };
        let min_h = self.min_h.unwrap_or(52.);
        let label = self
            .a11y
            .clone()
            .unwrap_or_else(|| match &self.value_words {
                Some(v) => format!("{}, {v}", self.title).into(),
                None => self.title.clone(),
            });
        let value = match (self.value, self.value_words) {
            (Some(el), _) => Some(faded(el)),
            (None, Some(s)) => Some(
                text(l, LABEL, fade(p.ink3), s)
                    .when(!large, |d| d.flex_none().whitespace_nowrap())
                    .into_any_element(),
            ),
            (None, None) => None,
        };
        let (value_under, value_end) = if large { (value, None) } else { (None, value) };
        let texts = col()
            .flex_1()
            .min_w_0()
            .child(text(l, self.title_role, fade(title_c), self.title))
            .children(self.sub.map(|s| text(l, CAPTION, fade(p.ink3), s)))
            // A row keeps a tag at its own width.
            .children(value_under.map(|v| row().pt(px(2.)).child(v)));
        let leading = self.leading.map(faded);
        let clickable = self.on_click.is_some();
        let line = row()
            .gap(px(12.))
            .min_h(px(min_h))
            .py(px(8.))
            .when_some(self.icon, |d, ic| d.child(icon(ic, 20., fade(icon_c))))
            .children(leading)
            .child(texts)
            .children(value_end)
            .children(self.trailing)
            .when(self.chevron && !self.danger, |d| {
                d.child(icon(Ic::ChevronRight, 18., fade(p.ink3)))
            });
        let body = match self.below {
            None => line.px(px(16.)),
            Some(el) => col()
                .px(px(16.))
                .child(line)
                .child(div().w_full().pb(px(12.)).child(el)),
        };
        body.id(self.id)
            .relative()
            .when(!self.first, |d| d.border_t_1().border_color(p.line))
            // The pressed fill stays inside the group's rounded edge.
            .when(self.first, |d| d.rounded_t(px(R_ROW_END)))
            .when(self.last, |d| d.rounded_b(px(R_ROW_END)))
            .when(clickable, |d| {
                d.cursor_pointer()
                    .role(Role::Button)
                    .aria_label(label)
                    .active(move |s| s.bg(p.subtle))
            })
            .when_some(self.on_click, |d, f| d.on_click(f))
            .when_some(self.mark, |d, m| d.child(marks::mark(m)))
    }
}

/// Where a row sits in its group: the first draws no hairline above it, the first and the last round their own
/// background inside the group's corners.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ends {
    pub first: bool,
    pub last: bool,
}

impl Ends {
    /// Row `i` of `n`.
    pub fn of(i: usize, n: usize) -> Self {
        Self {
            first: i == 0,
            last: i + 1 == n,
        }
    }
}

/// A radio row as the board draws it (§9.7 PAL, the time zones): min height 50, padding 0 16, gap 12, a 22 radio
/// (off: 2 px `field` edge; on: a 6 px `accent` ring around `surface`), the title 15/20, an optional subtitle
/// 13/18 `ink3`; the selected row on `accent_tint`, rounded at the group's ends. `id` is also its e2e mark
/// («targets-pal-1»).
pub fn radio(
    l: &Look,
    id: &str,
    title: AnyElement,
    sub: Option<SharedString>,
    selected: bool,
    ends: Ends,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let p = l.p;
    let dot = if selected {
        div()
            .size(px(22.))
            .rounded(px(11.))
            .bg(p.surface)
            .border(px(6.))
            .border_color(p.accent)
    } else {
        div()
            .size(px(22.))
            .rounded(px(11.))
            .border_2()
            .border_color(p.field)
    };
    row()
        .id(ElementId::Name(id.to_string().into()))
        .relative()
        .min_h(px(50.))
        .px(px(16.))
        .when(l.large_text(), |d| d.py(px(8.)))
        .gap(px(12.))
        .when(!ends.first, |d| d.border_t_1().border_color(p.line))
        .when(ends.first, |d| d.rounded_t(px(R_ROW_END)))
        .when(ends.last, |d| d.rounded_b(px(R_ROW_END)))
        .when(selected, |d| d.bg(p.accent_tint))
        .cursor_pointer()
        .role(Role::RadioButton)
        .aria_selected(selected)
        .child(dot.flex_none())
        .child(
            col()
                .flex_1()
                .min_w_0()
                .child(
                    l.role(div(), BODY.sized(15., 20.))
                        .text_color(p.ink)
                        .child(title),
                )
                .children(sub.map(|s| text(l, CAPTION, p.ink3, s))),
        )
        .child(marks::mark(id.to_string()))
        .on_click(on_click)
}

/// A list group of rows (radius 18, hairlines between rows); each row learns where it sits.
pub fn rows(l: &Look, rows: Vec<SRow>) -> Div {
    let n = rows.len();
    group(l).children(
        rows.into_iter()
            .enumerate()
            .map(|(i, r)| r.ends(Ends::of(i, n)).render(l)),
    )
}

/// A section header and its group in a column with gap 8 (Settings, Reminders): 2 apart as on the board
/// (18 above the header, 8 under it).
pub fn sectioned(l: &Look, title: &str, right: Option<AnyElement>, body: impl IntoElement) -> Div {
    sectioned_in(l, 8., title, right, body)
}

/// The same in a column with another gap: the board pulls the group 6 up under its header (`margin-top: -6px`), so the
/// two are `column_gap − 6` apart (4 in the admin screens' gap-10 column).
pub fn sectioned_in(
    l: &Look,
    column_gap: f32,
    title: &str,
    right: Option<AnyElement>,
    body: impl IntoElement,
) -> Div {
    col()
        .gap(px((column_gap - 6.).max(0.)))
        .child(section(l, title, right))
        .child(body)
}

/// A section whose header carries a note in `CAPTION` `ink3` («если ещё не записано»): at the right of the header
/// as on the board; from text scale 1,2 on its own line under it, so neither is cut (§4.4).
pub fn sectioned_noted(
    l: &Look,
    column_gap: f32,
    title: &str,
    note: &str,
    body: impl IntoElement,
) -> Div {
    let note_el = text(l, CAPTION, l.p.ink3, note.to_string());
    if !l.large_text() {
        return sectioned_in(
            l,
            column_gap,
            title,
            Some(note_el.whitespace_nowrap().into_any_element()),
            body,
        );
    }
    col()
        .gap(px((column_gap - 6.).max(0.)))
        .child(
            col()
                .pt(px(SECTION_ABOVE))
                .pb(px(SECTION_BELOW))
                .px(px(4.))
                .gap(px(2.))
                .child(section_title(l, title))
                .child(note_el),
        )
        .child(body)
}

/// A time chip («9:00», «22:30–7:30»): `subtle`, 34 tall, radius 16, 13/18 Medium `ink`; 44 hit area.
pub fn time_chip(
    l: &Look,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    mark: Option<String>,
    on_click: Option<OnClick>,
) -> Stateful<Div> {
    let p = l.p;
    let label = label.into();
    let clickable = on_click.is_some();
    div()
        .id(id)
        .relative()
        .flex_none()
        .py(px(5.))
        .my(px(-5.))
        .when(clickable, |d| {
            d.cursor_pointer()
                .role(Role::Button)
                .aria_label(tf!("Время: {label}", "Time: {label}"))
        })
        .child(
            l.role(row(), CAPTION_M)
                .h(px(34.))
                .px(px(12.))
                .rounded(px(16.))
                .bg(p.subtle)
                .text_color(p.ink)
                .whitespace_nowrap()
                .child(label.clone()),
        )
        .when_some(on_click, |d, f| {
            d.on_click(move |ev, w, cx| {
                cx.stop_propagation();
                f(ev, w, cx)
            })
        })
        .when_some(mark, |d, m| d.child(marks::mark(m)))
}

/// A dialog over the whole window (§9.10): the scrim, and the card centred; drawn after everything else. The scrim
/// tap is «Отмена».
pub fn modal(
    l: &Look,
    window: &Window,
    id: &str,
    on_dismiss: Action,
    card: impl IntoElement,
) -> AnyElement {
    let vp = window.viewport_size();
    let dismiss = on_dismiss.clone();
    let layer = div()
        .relative()
        .w(vp.width)
        .h(vp.height)
        .child(scrim(l, move |_, w, cx| dismiss(w, cx)))
        .child(card)
        .child(crate::shell::back::layer(on_dismiss));
    let fade = Animation::new(if l.reduce_motion { REDUCED } else { BASE });
    deferred(
        anchored()
            .position(point(px(0.), px(0.)))
            .child(layer.with_animation(
                ElementId::Name(format!("modal-{id}").into()),
                fade,
                |d, t| d.opacity(t),
            )),
    )
    .with_priority(2)
    .into_any_element()
}

// ---------------------------------------------------------------- pictures

thread_local! {
    static PICTURES: RefCell<HashMap<String, Arc<Image>>> = RefCell::new(HashMap::new());
}

/// An SVG picture made once per process (the app icon, other apps' marks, the illustration photos).
fn picture(key: &str, make: impl FnOnce() -> String) -> Arc<Image> {
    PICTURES.with(|m| {
        m.borrow_mut()
            .entry(key.to_string())
            .or_insert_with(|| Arc::new(Image::from_bytes(ImageFormat::Svg, make().into_bytes())))
            .clone()
    })
}

/// The app icon set is drawn at 1 024; gpui rasterises SVG pictures at twice their intrinsic size, so it is
/// served at 96 (192 px: crisp at 64 pt on a 3× phone) instead of a 2 048 px texture.
fn sized(svg: &str, from: u32, to: u32) -> String {
    svg.replacen(
        &format!("width=\"{from}\" height=\"{from}\""),
        &format!("width=\"{to}\" height=\"{to}\""),
        1,
    )
}

const ICON_SVG: &str = include_str!("../../../../../icon/icon.svg");

/// The app icon «Надкусанная тарелка» as the home screen shows it, `size` pt with the given corner radius.
pub fn app_icon(size: f32, radius: f32) -> gpui::Img {
    img(picture("app-icon", || sized(ICON_SVG, 1024, 96)))
        .size(px(size))
        .flex_none()
        .rounded(px(radius))
        .object_fit(ObjectFit::Cover)
}

/// «84.1» on the scale's display in Rubik Medium 15, as outlines: the SVG renderer only knows the system fonts,
/// and the reading must look the same on every phone (`tools/fonts` Rubik-Medium.ttf, middle at 61, baseline 47).
const SCALE_READING: &str = "M49.36 47.15Q48.37 47.15 47.59 46.91Q46.81 46.67 46.28 46.23Q45.75 45.8 45.47 45.21Q45.19 44.63 45.19 43.91Q45.19 43.04 45.63 42.40Q46.06 41.76 46.74 41.42Q46.20 41.07 45.88 40.53Q45.57 39.99 45.57 39.27Q45.57 38.40 46.01 37.75Q46.45 37.1 47.30 36.72Q48.15 36.35 49.36 36.35Q50.58 36.35 51.42 36.71Q52.26 37.08 52.69 37.73Q53.13 38.39 53.13 39.26Q53.13 39.98 52.83 40.52Q52.53 41.06 51.99 41.42Q52.69 41.75 53.11 42.40Q53.53 43.05 53.53 43.92Q53.53 44.87 53.05 45.59Q52.56 46.32 51.62 46.73Q50.68 47.15 49.36 47.15ZM49.36 45.59Q49.95 45.59 50.42 45.38Q50.89 45.18 51.17 44.81Q51.45 44.43 51.45 43.92Q51.45 43.4 51.17 43.03Q50.89 42.66 50.42 42.46Q49.95 42.26 49.36 42.26Q48.79 42.26 48.31 42.46Q47.83 42.66 47.56 43.03Q47.28 43.4 47.28 43.92Q47.28 44.43 47.56 44.81Q47.83 45.18 48.31 45.38Q48.79 45.59 49.36 45.59ZM49.36 40.77Q49.87 40.76 50.28 40.58Q50.70 40.4 50.94 40.08Q51.19 39.77 51.19 39.35Q51.19 38.91 50.95 38.59Q50.71 38.26 50.30 38.08Q49.89 37.91 49.36 37.91Q48.84 37.91 48.42 38.08Q48.01 38.26 47.78 38.59Q47.55 38.91 47.55 39.35Q47.55 39.78 47.78 40.09Q48.01 40.41 48.42 40.59Q48.84 40.77 49.36 40.77ZM60.03 47.0Q59.88 47.0 59.77 46.89Q59.67 46.79 59.67 46.64V44.72H54.90Q54.75 44.72 54.64 44.61Q54.54 44.51 54.54 44.36V43.34Q54.54 43.25 54.58 43.12Q54.63 42.99 54.70 42.89L59.14 36.75Q59.34 36.5 59.70 36.5H61.33Q61.48 36.5 61.59 36.60Q61.69 36.71 61.69 36.86V42.95H63.03Q63.19 42.95 63.30 43.04Q63.40 43.14 63.40 43.31V44.36Q63.40 44.51 63.30 44.61Q63.19 44.72 63.04 44.72H61.69V46.64Q61.69 46.79 61.59 46.89Q61.48 47.0 61.33 47.0ZM56.64 43.01H59.71V38.67ZM65.05 47.0Q64.90 47.0 64.80 46.89Q64.69 46.79 64.69 46.64V45.15Q64.69 44.99 64.80 44.88Q64.90 44.78 65.05 44.78H66.55Q66.70 44.78 66.81 44.88Q66.91 44.99 66.91 45.15V46.64Q66.91 46.79 66.81 46.89Q66.70 47.0 66.55 47.0ZM69.40 47.0Q69.24 47.0 69.13 46.89Q69.03 46.79 69.03 46.64V45.57Q69.03 45.41 69.13 45.31Q69.24 45.21 69.40 45.21H71.95V38.87L70.12 40.26Q69.99 40.35 69.85 40.33Q69.72 40.31 69.61 40.17L68.98 39.36Q68.89 39.23 68.91 39.08Q68.94 38.93 69.07 38.84L71.98 36.60Q72.07 36.53 72.16 36.51Q72.24 36.5 72.34 36.5H73.68Q73.83 36.5 73.93 36.60Q74.04 36.71 74.04 36.86V45.21H76.24Q76.41 45.21 76.51 45.31Q76.62 45.41 76.62 45.57V46.64Q76.62 46.79 76.51 46.89Q76.41 47.0 76.24 47.0Z";

/// The scale's reading as outlines instead of text in a font the SVG renderer does not have.
fn outline_reading(svg: &str) -> String {
    let Some(start) = svg.find("<text") else {
        return svg.to_string();
    };
    let Some(len) = svg[start..].find("</text>") else {
        return svg.to_string();
    };
    let end = start + len + "</text>".len();
    let fill = svg[start..end]
        .split("fill=\"")
        .nth(1)
        .and_then(|r| r.split('"').next())
        .unwrap_or("#9FE3B0");
    format!(
        "{}<path d=\"{SCALE_READING}\" fill=\"{fill}\"/>{}",
        &svg[..start],
        &svg[end..]
    )
}

/// The illustrations of S05–S07 are the board's drawn photos (bundled with the app: they show what the scan
/// does before any access to the person's photos exists).
pub fn art_photo(name: &str, size: f32, radius: f32) -> gpui::Img {
    let mut svg = crate::photo::MOCK_PHOTOS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, b)| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    if name == "scale" {
        svg = outline_reading(&svg);
    }
    // Drawn at 160; served at 96 (192 px, enough for an 80 pt tile at 2×–3×).
    img(picture(&format!("art-{name}"), || sized(&svg, 160, 96)))
        .size(px(size))
        .flex_none()
        .rounded(px(radius))
        .object_fit(ObjectFit::Cover)
}

/// Marks of other apps (S07 share sheet, S08 Health): fixed brand colours inside the pictures, the same in both
/// themes, never palette roles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Brand {
    /// Apple Health's heart on white.
    Health,
    Telegram,
    WhatsApp,
}

const SEND_SVG: &str = include_str!("../../../assets/icons/send.svg");
const MESSAGE_SVG: &str = include_str!("../../../assets/icons/message-circle.svg");
const HEART_SVG: &str = include_str!("../../../assets/icons/heart.svg");

/// The drawing of a Lucide icon (its children), stroked in `color`, optionally filled.
fn glyph(svg: &str, color: &str, fill: bool) -> String {
    let start = svg.find('>').map(|i| i + 1).unwrap_or(0);
    let end = svg.rfind("</svg>").unwrap_or(svg.len());
    let body = &svg[start..end];
    let fill = if fill { color } else { "none" };
    format!(
        "<g fill=\"{fill}\" stroke=\"{color}\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\">{body}</g>"
    )
}

fn brand_svg(b: Brand, size: u32) -> String {
    let (bg, fg, src, fill, glyph_px) = match b {
        Brand::Health => ("#FFFFFF", "#F2394D", HEART_SVG, true, 34.),
        Brand::Telegram => ("#3E7BC4", "#FFFFFF", SEND_SVG, false, 20.),
        Brand::WhatsApp => ("#4DAF6A", "#FFFFFF", MESSAGE_SVG, false, 20.),
    };
    // A tile of `size` pt with the glyph centred; drawn in tile units, served at 2×.
    let s = size as f32;
    let offset = (s - glyph_px) / 2.;
    let scale = glyph_px / 24.;
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{w}\" viewBox=\"0 0 {s} {s}\">\
         <rect width=\"{s}\" height=\"{s}\" fill=\"{bg}\"/>\
         <g transform=\"translate({offset} {offset}) scale({scale})\">{g}</g></svg>",
        w = size * 3 / 2,
        g = glyph(src, fg, fill),
    )
}

/// The tile of another app's mark, `size` pt with corner `radius`.
pub fn brand_tile(b: Brand, size: f32, radius: f32) -> gpui::Img {
    img(picture(&format!("brand-{b:?}-{size}"), || {
        brand_svg(b, size as u32)
    }))
    .size(px(size))
    .flex_none()
    .rounded(px(radius))
    .object_fit(ObjectFit::Cover)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_icon_is_served_small() {
        let s = sized(ICON_SVG, 1024, 96);
        assert!(
            s.contains("width=\"96\" height=\"96\"") && s.contains("viewBox=\"0 0 1024 1024\"")
        );
    }

    #[test]
    fn brand_marks_are_standalone_svgs() {
        for b in [Brand::Health, Brand::Telegram, Brand::WhatsApp] {
            let s = brand_svg(b, 48);
            assert!(
                s.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"72\""),
                "{s}"
            );
            assert!(s.contains("<path") || s.contains("<circle"), "{b:?}: {s}");
            assert!(s.ends_with("</svg>"));
        }
        assert!(brand_svg(Brand::Health, 64).contains("fill=\"#F2394D\""));
    }

    #[test]
    fn the_scale_reading_is_outlined() {
        let svg = crate::photo::MOCK_PHOTOS
            .iter()
            .find(|(n, _)| *n == "scale")
            .map(|(_, b)| String::from_utf8_lossy(b).into_owned())
            .unwrap();
        let out = outline_reading(&svg);
        assert!(!out.contains("<text") && out.contains(SCALE_READING));
        assert!(out.contains("fill=\"#9FE3B0\""));
        assert_eq!(outline_reading("<svg/>"), "<svg/>");
    }

    #[test]
    fn short_names_of_parents() {
        use crate::i18n::{Locale, with_locale};
        with_locale(Locale::Ru, || {
            assert_eq!(short_name(&Route::Settings), "Настройки");
            assert_eq!(short_name(&Route::AdminUsers), "Люди");
            assert_eq!(short_name(&Route::Today), "Сегодня");
            assert_eq!(short_name(&Route::Consent), "Назад");
        });
        with_locale(Locale::En, || {
            assert_eq!(short_name(&Route::Settings), "Settings");
            assert_eq!(short_name(&Route::AdminUsers), "People");
            assert_eq!(short_name(&Route::Consent), "Back");
        });
    }
}
