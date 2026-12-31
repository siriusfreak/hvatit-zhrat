//! A card of the stack (DESIGN.md §9.12): the photo on top, the name and the number, what it is made of, the AI's
//! question with its answers. One layout for every status of a draft; what the person can do with it is
//! [`acts`], the same for the buttons under the deck, the swipes and their stamps.
//!
//! The photo takes the height the text leaves, down to [`PHOTO_MIN`] ([`PHOTO_TIGHT`] on a short screen). What is asked
//! and its answers are always whole at the bottom of the card; a text too tall for the rest scrolls over them. gpui cannot scale a div: a card deeper in the stack is a narrower frame around text of the full width, so
//! nothing reflows while it grows.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Div, ElementId, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use jiff::civil::Date;

use super::swipe::Allowed;
use crate::{
    components::{
        chips::{TagKind, answer_chip_delta, confidence, refinement_chip, tag, voice_chip},
        chrome::{FADE, fade_more_of},
        col,
        draft::{DraftAction, OnDraft, water_title},
        nowrap, pulse, row,
        surface::plate_art,
        text,
    },
    design::{
        BODY, BODY_M, BUTTON_L, CAPTION, CAPTION_M, H2_L, LABEL, Look, NUM_L, RIM, SECTION, sh2,
    },
    fmt::{self, NBSP},
    icons::{Ic, icon, icon_w},
    marks,
    model::draft::{Draft, Item, Status},
    motion::Odometer,
    photo::{PhotoFill, PhotoTile},
};

/// The radius of a card of the stack.
pub const R_DECK: f32 = 28.;
/// The photo gives its height to the text down to this.
pub const PHOTO_MIN: f32 = 72.;
/// The same on a short screen: enough for the tag on it.
pub const PHOTO_TIGHT: f32 = 48.;
/// The name keeps this much of the card whatever is asked under it: its two lines.
const HEAD_MIN: f32 = 64.;
const HEAD_SHORT: f32 = 52.;
/// Over the name and under the answers of such a card: a name of three lines fits.
const EDGE_BARE: f32 = 8.;
/// Side padding of the text.
const PAD: f32 = 18.;

// ---------------------------------------------------------------- what can be done with it

/// The button in the middle: the pencil, or a word where there is something else to open.
#[derive(Clone, Debug, PartialEq)]
pub enum Middle {
    Pencil(DraftAction),
    Word(&'static str, DraftAction),
}

/// The three buttons under the deck; the left one is also the swipe to the left, the main one the swipe to the right
/// (where [`Acts::swipe`] says so).
#[derive(Clone, Debug, PartialEq)]
pub struct Acts {
    pub left: Option<(&'static str, DraftAction)>,
    pub middle: Option<Middle>,
    /// None in the action: nothing to do yet, the button waits.
    pub main: (&'static str, Option<DraftAction>),
    pub swipe: Allowed,
}

pub fn acts(d: &Draft) -> Acts {
    let both = Allowed {
        right: true,
        left: true,
    };
    let left_only = Allowed {
        right: false,
        left: true,
    };
    let log = t!("Записать", "Log it");
    let not_food = t!("Не еда", "Not food");
    let pencil = Some(Middle::Pencil(DraftAction::Correct));
    match &d.status {
        Status::Ready if d.proposal.is_some() => Acts {
            left: Some((
                if d.water_only() {
                    t!("Не пил", "Didn't drink")
                } else {
                    not_food
                },
                DraftAction::NotFood,
            )),
            middle: pencil,
            main: (
                if d.confirm_error.is_some() {
                    t!("Повторить", "Retry")
                } else {
                    log
                },
                Some(DraftAction::Confirm),
            ),
            swipe: both,
        },
        Status::Edit { .. } if d.proposal.is_some() => Acts {
            left: Some((t!("Не надо", "Never mind"), DraftAction::NotFood)),
            middle: Some(Middle::Pencil(DraftAction::EditMore)),
            main: (t!("Сохранить", "Save"), Some(DraftAction::SaveEdit)),
            swipe: both,
        },
        Status::NeedsAnswer => Acts {
            left: Some((not_food, DraftAction::NotFood)),
            middle: None,
            main: (
                t!("Ответить словами", "Answer in words"),
                Some(DraftAction::Correct),
            ),
            swipe: left_only,
        },
        Status::Failed => Acts {
            left: Some((not_food, DraftAction::NotFood)),
            middle: pencil,
            main: (t!("Повторить", "Try again"), Some(DraftAction::Retry)),
            swipe: left_only,
        },
        Status::Receipt { .. } => Acts {
            left: Some((t!("Удалить", "Delete"), DraftAction::DeleteReceipt)),
            middle: Some(Middle::Word(
                t!("Открыть", "Open"),
                DraftAction::OpenReceipt,
            )),
            main: (t!("Понятно", "Got it"), Some(DraftAction::Dismiss)),
            swipe: Allowed {
                right: true,
                left: false,
            },
        },
        Status::NotFood { .. } => Acts {
            left: Some((t!("Скрыть", "Hide"), DraftAction::Hide)),
            middle: None,
            main: (t!("Это еда", "It's food"), Some(DraftAction::IsFood)),
            swipe: left_only,
        },
        Status::Collecting { .. } => Acts {
            left: None,
            middle: None,
            main: (
                t!("Отправить сейчас", "Send now"),
                Some(DraftAction::SendNow),
            ),
            swipe: Allowed::default(),
        },
        Status::WaitingNetwork => Acts {
            left: None,
            middle: None,
            main: (t!("Повторить", "Try again"), Some(DraftAction::RetryUpload)),
            swipe: Allowed::default(),
        },
        Status::Queued | Status::Processing { .. } | Status::Ready | Status::Edit { .. } => Acts {
            left: None,
            middle: None,
            main: (log, None),
            swipe: Allowed::default(),
        },
    }
}

// ---------------------------------------------------------------- words

/// «Обед · сегодня, 13:05–13:20», «Только что, 13:22».
pub fn when(d: &Draft, today: Date) -> String {
    let time = fmt::span(d.from, d.to);
    if d.just_now {
        return tf!("Только что, {time}", "Just now, {time}");
    }
    let s = format!(
        "{} · {}, {time}",
        d.meal.word(),
        fmt::day_label(d.day, today)
    );
    crate::design::sentence(&s)
}

/// «Борщ с говядиной 350 г, сметана 30 г, хлеб 60 г»; the amount alone when the one item is the title.
pub fn made_of(title: &str, items: &[Item]) -> String {
    if let [one] = items
        && one.name.eq_ignore_ascii_case(title.trim())
    {
        return one.amount_text();
    }
    items
        .iter()
        .enumerate()
        .map(|(i, it)| {
            let name = if i == 0 {
                it.name.clone()
            } else {
                crate::stores::lower_first(&it.name)
            };
            format!("{}{NBSP}{}", fmt::tie(&name), it.amount_text())
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// What an item on its way says in one line: (status, detail).
pub fn way_words(d: &Draft) -> (String, Option<String>) {
    let eta = |s: u32| (s > 0).then(|| tf!("≈{NBSP}{s}{NBSP}с", "≈{NBSP}{s}{NBSP}s"));
    match &d.status {
        Status::Collecting { send_in_min } => (
            tf!("Собираю {}", "Gathering {}", d.meal.word()),
            Some(tf!(
                "{} · отправлю через {}{NBSP}мин",
                "{} · sending in {}{NBSP}min",
                fmt::count(d.photo_count as i64, fmt::words::PHOTOS),
                send_in_min
            )),
        ),
        Status::WaitingNetwork => (
            tf!(
                "{} ждут сети",
                "{} waiting for a connection",
                fmt::count(d.photo_count as i64, fmt::words::PHOTOS)
            ),
            Some(
                t!(
                    "Уйдут сами, как появится связь. На телефоне целы.",
                    "They'll upload once you're back online. They're safe on your phone."
                )
                .into(),
            ),
        ),
        Status::Queued => (
            d.headline.clone().unwrap_or_else(|| {
                t!(
                    "В очереди, начну через минуту",
                    "Queued, starting in a minute"
                )
                .into()
            }),
            None,
        ),
        Status::Processing { status_line, eta_s } => (status_line.clone(), eta(*eta_s)),
        _ => (t!("Смотрю фото…", "Looking at the photos…").into(), eta(40)),
    }
}

/// The line over the deck: one draft says what is going on with it, several are counted.
pub fn way_line(v: &[Draft]) -> String {
    match v {
        [] => String::new(),
        [one] => match (&one.status, way_words(one)) {
            (Status::WaitingNetwork, (s, _)) | (_, (s, None)) => s,
            (Status::Collecting { send_in_min }, (s, _)) => tf!(
                "{s} · через {send_in_min}{NBSP}мин",
                "{s} · in {send_in_min}{NBSP}min"
            ),
            (_, (s, Some(eta))) => format!("{s} {eta}"),
        },
        many => {
            let waiting = many
                .iter()
                .filter(|d| d.status == Status::WaitingNetwork)
                .count();
            let n = many.len();
            if waiting == n {
                tf!("{n} ждут сети", "{n} waiting for a connection")
            } else {
                tf!("Ещё {n} в пути", "{n} more on the way")
            }
        }
    }
}

// ---------------------------------------------------------------- drawing

/// A tap on one of the card's photos: its place among them.
pub type OnPhoto = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// How a card is drawn.
pub struct CardArgs<'a> {
    pub d: &'a Draft,
    pub today: Date,
    pub on: &'a OnDraft,
    /// The card on top: it has the marks, the taps and the scroll.
    pub top: bool,
    /// The photo shown, and what a tap on another one does.
    pub photo: usize,
    pub on_photo: OnPhoto,
    /// The width of the top card, and how much narrower this one is on each side.
    pub width: f32,
    pub inset: f32,
    /// The scroll of the text when it is taller than the card.
    pub scroll: &'a ScrollHandle,
    /// How far the card is swiped (the stamps).
    pub offset: f32,
    /// How much of the text shows: 0 for a card under another one, whose edge would cut its lines.
    pub text: f32,
    /// A short screen or large text: the photo and the words take less.
    pub tight: bool,
    /// The shortest screens: a card that asks something has no photo and smaller words, so that the answers are whole.
    pub short: bool,
    /// «Записать все» is on the screen: what it leaves out says so.
    pub all: bool,
}

fn go(on: &OnDraft, a: DraftAction) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
    let on = on.clone();
    move |_, w, cx| on(a.clone(), w, cx)
}

impl CardArgs<'_> {
    /// All the room goes to what is asked.
    fn bare(&self) -> bool {
        self.short && self.d.question.is_some() && !super::deck::on_its_way(self.d)
    }
}

/// The card, filling its parent.
pub fn deck_card(l: &Look, a: CardArgs<'_>) -> Div {
    let p = l.p;
    let d = a.d;
    let id = ElementId::Name(format!("deck-{}", d.id).into());
    let Body { said, asked } = body(l, &a);
    let inner = || {
        col()
            .ml(px(-a.inset))
            .w(px(a.width - 2. * RIM))
            .px(px(PAD))
            .gap(px(if a.tight { 10. } else { 12. }))
    };
    let faint = a.text < 1.;
    let stamps = stamps(l, d, a.offset);
    div()
        .relative()
        .size_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(R_DECK))
        .bg(p.surface)
        .border(px(RIM))
        .border_color(p.rim)
        .when(!a.bare(), |s| s.child(photo_pane(l, &a, &id)))
        .child(
            // It gives way before the question does.
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_shrink(1000.)
                .min_h(px(if a.bare() { HEAD_SHORT } else { HEAD_MIN }))
                .when(faint, |s| s.opacity(a.text))
                .child(
                    div()
                        .id(ElementId::from((id.clone(), "text")))
                        .flex_shrink(1.)
                        .min_h_0()
                        .when(a.top, |s| s.overflow_y_scroll().track_scroll(a.scroll))
                        .restrict_scroll_to_axis()
                        .child(
                            inner()
                                .pt(px(if a.bare() {
                                    EDGE_BARE
                                } else if a.tight {
                                    10.
                                } else {
                                    14.
                                }))
                                .pb(px(if asked.is_empty() { 16. } else { 12. }))
                                .children(said),
                        ),
                )
                .when(a.top, |s| {
                    // Without a photo the name all but fills it.
                    let h = if a.bare() { 6. } else { FADE };
                    s.child(fade_more_of(h, p.surface, a.scroll))
                }),
        )
        .when(!asked.is_empty(), |s| {
            s.child(
                div()
                    .id(ElementId::from((id, "asked")))
                    .flex_shrink(1.)
                    .min_h_0()
                    .when(a.top, |s| s.overflow_y_scroll())
                    .restrict_scroll_to_axis()
                    .when(faint, |s| s.opacity(a.text))
                    .child(
                        inner()
                            .pb(px(if a.bare() {
                                EDGE_BARE
                            } else if a.tight {
                                12.
                            } else {
                                16.
                            }))
                            .children(asked),
                    ),
            )
        })
        .children(stamps)
}

/// The shadow and the shape under a card (a clipped element cuts its own shadow).
pub fn lifted(l: &Look) -> Div {
    div().rounded(px(R_DECK)).shadow(sh2(&l.p))
}

fn photo_pane(l: &Look, a: &CardArgs<'_>, id: &ElementId) -> AnyElement {
    let p = l.p;
    let d = a.d;
    let way = super::deck::on_its_way(d);
    let n = d.photos.len();
    let i = if n > 0 { a.photo % n } else { 0 };
    let picture: AnyElement = match d.photos.get(i) {
        Some(key) => {
            let fill = PhotoFill::new(key.clone())
                .round_top(R_DECK - RIM)
                .opacity(if way { 0.6 } else { 1. });
            let el = div().absolute().inset_0().child(fill);
            if way {
                pulse(l, ElementId::from((id.clone(), "looking")), el)
            } else {
                el.into_any_element()
            }
        }
        // Said or typed: nothing to show but the plate.
        None => div()
            .absolute()
            .inset_0()
            .rounded_t(px(R_DECK - RIM))
            .bg(p.subtle)
            .flex()
            .items_center()
            .justify_center()
            .child(plate_art(
                l,
                if d.water_only() {
                    Ic::GlassWater
                } else {
                    Ic::Utensils
                },
                84.,
            ))
            .into_any_element(),
    };
    div()
        .id(ElementId::from((id.clone(), "photo")))
        .relative()
        .flex_grow(1.)
        .flex_shrink(1.)
        .flex_basis(px(0.))
        .overflow_hidden()
        .min_h(px(match (a.tight, l.large_text()) {
            (false, _) => PHOTO_MIN,
            (true, false) => PHOTO_TIGHT,
            // The words need all of it.
            (true, true) => 0.,
        }))
        .child(picture)
        .when(matches!(d.status, Status::Processing { .. }), |s| {
            s.child(steam(l, ElementId::from((id.clone(), "steam"))))
        })
        .when(a.top, |s| {
            s.cursor_pointer()
                .role(Role::Button)
                .aria_label(match open_action(d) {
                    DraftAction::OpenReceipt => t!("Открыть чек", "Open the receipt"),
                    _ => t!("Открыть черновик", "Open the draft"),
                })
                .on_click(go(a.on, open_action(d)))
        })
        .child(
            row()
                .absolute()
                .left(px(14.))
                .right(px(if n > 1 {
                    26. + 60. * (n - 1).min(2) as f32
                } else {
                    14.
                }))
                .bottom(px(if a.tight { 9. } else { 14. }))
                .flex_wrap()
                .gap(px(6.))
                .children(badges(l, d)),
        )
        .when(n > 1, |s| s.child(others(l, a, id, i)))
        .into_any_element()
}

/// What a tap on the card opens.
fn open_action(d: &Draft) -> DraftAction {
    match d.status {
        Status::Receipt { .. } => DraftAction::OpenReceipt,
        _ => DraftAction::Open,
    }
}

/// The other photos of the draft at the bottom right: a tap shows one large; «+N» when there are more.
fn others(l: &Look, a: &CardArgs<'_>, id: &ElementId, shown: usize) -> Div {
    let p = l.p;
    let d = a.d;
    let n = d.photos.len();
    let k = (n - 1).min(2);
    let more = (d.photo_count as usize).max(n) - 1 - k;
    row()
        .absolute()
        .right(px(12.))
        .bottom(px(12.))
        .gap(px(8.))
        .children((1..=k).map(|j| {
            let i = (shown + j) % n;
            let tile = PhotoTile::new(d.photos[i].clone(), 48.).radius(12.);
            let tile = if j == k && more > 0 {
                tile.chip(format!("+{more}"))
            } else {
                tile
            };
            let on = a.on_photo.clone();
            div()
                .id(ElementId::from((
                    id.clone(),
                    SharedString::from(format!("photo-{j}")),
                )))
                .relative()
                .p(px(2.))
                .rounded(px(14.))
                .bg(p.surface)
                .shadow(sh2(&p))
                .child(tile)
                .when(a.top, |s| {
                    s.cursor_pointer()
                        .role(Role::Button)
                        .aria_label(tf!("Фото {} из {}", "Photo {} of {}", i + 1, n))
                        .child(marks::mark(format!("deck-photo-{i}")))
                        .on_click(move |_, w, cx| {
                            cx.stop_propagation();
                            on(i, w, cx)
                        })
                })
        }))
}

/// Three wisps over the plate while the AI looks (still with reduce motion).
fn steam(l: &Look, id: ElementId) -> AnyElement {
    use gpui::{Animation, AnimationExt as _, PathBuilder, canvas, point};
    let color = gpui::white();
    let draw = move |t: f32| {
        canvas(
            |_, _, _| {},
            move |b, _, window, _| {
                let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
                let tall = (h * 0.34).clamp(28., 76.);
                for i in 0..3 {
                    // Each wisp rises and thins out in its own time.
                    let k = (t + i as f32 / 3.).fract();
                    let x0 = w / 2. + (i as f32 - 1.) * 26.;
                    let y0 = h * 0.62 - k * tall * 0.7;
                    let mut path = PathBuilder::stroke(px(5.));
                    for s in 0..=14 {
                        let u = s as f32 / 14.;
                        let x = x0 + ((u * 1.4 + k) * std::f32::consts::TAU).sin() * 6.;
                        let at = b.origin + point(px(x), px(y0 - u * tall));
                        if s == 0 {
                            path.move_to(at)
                        } else {
                            path.line_to(at)
                        }
                    }
                    if let Ok(path) = path.build() {
                        let a = (k * std::f32::consts::PI).sin() * 0.85;
                        window.paint_path(path, color.opacity(a));
                    }
                }
            },
        )
        .absolute()
        .inset_0()
    };
    if l.reduce_motion {
        return draw(0.35).into_any_element();
    }
    div()
        .absolute()
        .inset_0()
        .with_animation(
            id,
            Animation::new(std::time::Duration::from_millis(2600)).repeat(),
            move |d, t| d.child(draw(t)),
        )
        .into_any_element()
}

/// «Записать» and «Не еда» coming up over the photo while the card is swiped.
fn stamps(l: &Look, d: &Draft, offset: f32) -> Option<Div> {
    if offset == 0. {
        return None;
    }
    let p = l.p;
    let acts = acts(d);
    let right = offset > 0.;
    let (word, ink, edge) = if right {
        (acts.swipe.right.then_some(acts.main.0)?, p.good_ink, p.good)
    } else {
        (
            acts.swipe.left.then_some(acts.left.as_ref()?.0)?,
            p.bad_ink,
            p.bad,
        )
    };
    let k = (offset.abs() / 90.).min(1.);
    Some(
        l.role(row(), BUTTON_L.sized(22., 28.))
            .absolute()
            .top(px(22.))
            .when(right, |s| s.left(px(20.)))
            .when(!right, |s| s.right(px(20.)))
            .px(px(14.))
            .py(px(6.))
            .gap(px(8.))
            .rounded(px(14.))
            .bg(p.surface)
            .border(px(3.))
            .border_color(edge)
            .text_color(ink)
            .opacity(k)
            .child(icon_w(
                if right { Ic::Check } else { Ic::Ban },
                22.,
                2.6,
                ink,
            ))
            .child(nowrap_word(word)),
    )
}

fn nowrap_word(s: &'static str) -> Div {
    div().whitespace_nowrap().child(s)
}

/// The name on the left, the number on the right, the line under both.
fn head(
    l: &Look,
    tight: bool,
    title: AnyElement,
    line: Option<String>,
    right: Vec<AnyElement>,
) -> Div {
    let p = l.p;
    col()
        .gap(px(3.))
        .child(
            row()
                .items_start()
                .gap(px(12.))
                .child(div().flex_1().min_w_0().child(title))
                .when(!right.is_empty(), |r| {
                    r.child(col().flex_none().items_end().children(right))
                }),
        )
        .children(line.map(|s| {
            text(l, CAPTION, p.ink3, s)
                .line_clamp(if tight { 2 } else { 3 })
                .text_ellipsis()
        }))
}

/// What there is to know about the proposal at a glance, at the bottom left of the photo: how sure the AI is, that it
/// waits for an answer, that it was recounted, photos that were added.
fn badges(l: &Look, d: &Draft) -> Vec<AnyElement> {
    let mut v: Vec<AnyElement> = vec![];
    match (&d.status, d.proposal.as_ref()) {
        _ if super::deck::on_its_way(d) => return v,
        (Status::NeedsAnswer, _) => v.push(
            tag(
                l,
                TagKind::Warn,
                Some(Ic::CircleQuestionMark),
                t!("нужен ответ", "needs an answer"),
            )
            .into_any_element(),
        ),
        (Status::Failed | Status::Receipt { .. } | Status::NotFood { .. }, _) | (_, None) => {
            return v;
        }
        (_, Some(pr)) => v.push(if d.water_only() {
            tag(l, TagKind::Water, Some(Ic::GlassWater), t!("вода", "water")).into_any_element()
        } else {
            confidence(l, pr.confidence).into_any_element()
        }),
    }
    if d.recounted {
        v.push(
            tag(
                l,
                TagKind::Accent,
                Some(Ic::Sparkles),
                t!("ИИ пересчитал", "AI recounted"),
            )
            .into_any_element(),
        );
    }
    if d.added_photos > 0 {
        v.push(
            tag(
                l,
                TagKind::Accent,
                Some(Ic::Images),
                format!("+{}", fmt::count(d.added_photos as i64, fmt::words::PHOTOS)),
            )
            .into_any_element(),
        );
    }
    v
}

fn title(l: &Look, a: &CardArgs<'_>, s: impl Into<SharedString>) -> Div {
    // A narrow phone or large text: the words of the name stay whole.
    let role = if a.bare() {
        H2_L.sized(16., 20.)
    } else if a.width < 300. || a.tight || l.large_text() {
        H2_L.sized(20., 25.)
    } else {
        H2_L
    };
    text(l, role, l.p.ink, fmt::tie(&s.into()))
        .line_clamp(if a.tight && !a.bare() { 2 } else { 3 })
        .text_ellipsis()
}

/// An icon and a line of text under the head.
fn note(l: &Look, ic: Ic, color: Hsla, s: impl Into<SharedString>) -> Div {
    row()
        .items_start()
        .gap(px(6.))
        .child(
            div()
                .pt(px(1.))
                .flex_none()
                .child(icon_w(ic, 16., 2.2, color)),
        )
        .child(text(l, CAPTION, color, s).flex_1())
}

/// The kcal of a card: the old total struck through over the rolling one, «на 3 дня» and the share of a day under it.
fn number(l: &Look, a: &CardArgs<'_>, before: Option<i64>) -> Vec<AnyElement> {
    let p = l.p;
    let (d, top) = (a.d, a.top);
    let Some(pr) = d.proposal.as_ref() else {
        return vec![];
    };
    let show = |v: i64| {
        if pr.approximate() {
            fmt::approx(v)
        } else {
            fmt::int(v)
        }
    };
    let mut v = vec![];
    if let Some(old) = before {
        v.push(
            nowrap(l, CAPTION, p.ink3, show(old))
                .line_through()
                .into_any_element(),
        );
    }
    let spread = pr
        .kcal_pm
        .filter(|_| pr.approximate())
        .map(|pm| format!(" {}", fmt::pm(pm)))
        .unwrap_or_default();
    v.push(
        div()
            .relative()
            .child(
                Odometer::new(
                    ElementId::Name(format!("deck-kcal-{}", d.id).into()),
                    show(pr.kcal),
                    if a.bare() {
                        NUM_L.sized(22., 26.)
                    } else {
                        NUM_L
                    },
                    p.ink,
                )
                .a11y(tf!("{}{spread} ккал", "{}{spread} kcal", show(pr.kcal))),
            )
            .when(top, |s| s.child(marks::mark("deck-kcal")))
            .into_any_element(),
    );
    if let Some(days) = d.over_days() {
        let share = show(d.share(pr.kcal));
        v.push(
            nowrap(l, CAPTION_M, p.accent_ink, days)
                .relative()
                .when(top, |s| s.child(marks::mark("deck-split")))
                .into_any_element(),
        );
        let each = tf!("по{NBSP}{share}", "{share}{NBSP}each");
        v.push(nowrap(l, CAPTION_M, p.accent_ink, each).into_any_element());
    }
    v
}

/// What a card says, and what it asks (with everything the person can touch on it).
#[derive(Default)]
struct Body {
    said: Vec<AnyElement>,
    asked: Vec<AnyElement>,
}

fn body(l: &Look, a: &CardArgs<'_>) -> Body {
    let p = l.p;
    let d = a.d;
    let id = ElementId::Name(format!("draft-{}", d.id).into());
    let when = when(d, a.today);
    // The head opens the draft as the photo does.
    let opens = |el: Div| -> AnyElement {
        el.id(ElementId::from((id.clone(), "head")))
            .when(a.top, |s| {
                s.cursor_pointer().on_click(go(a.on, open_action(d)))
            })
            .into_any_element()
    };
    let words = |t: String, s: &str| format!("{t}. {s}");
    let mut b = Body::default();
    let out = &mut b.said;
    if super::deck::on_its_way(d) {
        let (what, detail) = way_words(d);
        out.push(opens(head(
            l,
            a.tight,
            title(l, a, what).into_any_element(),
            Some(match detail {
                Some(s) => words(when, &s),
                None => when,
            }),
            vec![],
        )));
        return b;
    }
    match &d.status {
        Status::NeedsAnswer => {
            out.push(opens(head(
                l,
                a.tight,
                title(
                    l,
                    a,
                    d.headline
                        .clone()
                        .or_else(|| d.proposal.as_ref().map(|p| p.title.clone()))
                        .unwrap_or_else(|| t!("Что это?", "What is it?").into()),
                )
                .into_any_element(),
                Some(when),
                vec![],
            )));
            b.asked.extend(question(l, a, &id));
        }
        Status::Failed => {
            out.push(opens(head(
                l,
                a.tight,
                title(l, a, t!("Сервер не ответил", "The server didn't answer")).into_any_element(),
                Some(when),
                vec![],
            )));
            out.push(
                note(
                    l,
                    Ic::CircleX,
                    p.bad_ink,
                    t!(
                        "Три попытки не вышли. Фото целы.",
                        "Three tries didn't work. The photos are safe."
                    ),
                )
                .into_any_element(),
            );
        }
        Status::Receipt {
            store,
            positions,
            total,
            when,
        } => {
            out.push(opens(head(
                l,
                a.tight,
                title(l, a, t!("Чек записан", "Receipt saved")).into_any_element(),
                Some(format!(
                    "{store} · {} · {total} · {when}",
                    fmt::count(*positions as i64, fmt::words::ITEMS)
                )),
                vec![],
            )));
            out.push(
                row()
                    .child(tag(
                        l,
                        TagKind::Plain,
                        None,
                        t!("в калории не идёт", "doesn't count as calories"),
                    ))
                    .into_any_element(),
            );
        }
        Status::NotFood { agent_text } => {
            out.push(opens(head(
                l,
                a.tight,
                title(l, a, t!("Похоже, не еда", "Doesn't look like food")).into_any_element(),
                Some(when),
                vec![],
            )));
            if !agent_text.trim().is_empty() {
                out.push(
                    text(
                        l,
                        BODY,
                        p.ink2,
                        tf!("«{}».", "“{}.”", agent_text.trim_end_matches('.')),
                    )
                    .into_any_element(),
                );
            }
        }
        _ => ready(l, a, &id, when, &opens, &mut b),
    }
    b
}

fn ready(
    l: &Look,
    a: &CardArgs<'_>,
    id: &ElementId,
    when: String,
    opens: &dyn Fn(Div) -> AnyElement,
    b: &mut Body,
) {
    let Body { said: out, asked } = b;
    let p = l.p;
    let d = a.d;
    let Some(pr) = d.proposal.as_ref() else {
        return;
    };
    let edit = match &d.status {
        Status::Edit {
            request,
            before_kcal,
            note,
            meal_label,
        } => Some((request, *before_kcal, note, meal_label)),
        _ => None,
    };
    let water = d.water.as_ref().filter(|w| w.water_only);
    let line = match (&edit, water) {
        (Some((.., label)), _) => tf!("Правка приёма · {label}", "Meal fix · {label}"),
        (_, Some(_)) => tf!(
            "Вода · {}, {}",
            "Water · {}, {}",
            fmt::day_label(d.day, a.today),
            fmt::span(d.from, d.to)
        ),
        _ => {
            let of = made_of(&pr.title, &pr.items);
            if of.is_empty() {
                when
            } else {
                format!("{when}. {of}")
            }
        }
    };
    let right = match water {
        Some(_) => vec![],
        None => number(l, a, edit.as_ref().map(|e| e.1).or(d.stale_before)),
    };
    if d.stale_before.is_some() {
        out.push(
            row()
                .gap(px(8.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(14.))
                .bg(p.warn_tint)
                .child(icon(Ic::RefreshCw, 16., p.warn_ink))
                .child(
                    text(
                        l,
                        LABEL,
                        p.warn_ink,
                        t!(
                            "Черновик обновился — проверь",
                            "The draft changed — take a look"
                        ),
                    )
                    .flex_1(),
                )
                .into_any_element(),
        );
    }
    out.push(opens(head(
        l,
        a.tight,
        title(
            l,
            a,
            match water {
                Some(w) => water_title(w),
                None => pr.title.clone(),
            },
        )
        .into_any_element(),
        Some(line),
        right,
    )));
    if let Some((request, _, note, _)) = edit {
        out.push(text(l, BODY_M, p.ink, tf!("«{}»", "“{}”", request)).into_any_element());
        if !note.trim().is_empty() {
            out.push(text(l, CAPTION, p.ink2, note.trim().to_string()).into_any_element());
        }
    }
    // What the number is made of besides the dishes, as on S16.
    if water.is_none() {
        let macros = match pr.kcal_pm.filter(|_| pr.approximate()) {
            Some(pm) => format!("{} · {}", fmt::pm(pm), pr.macros.line()),
            None => pr.macros.line(),
        };
        out.push(
            text(l, CAPTION, p.ink3, macros)
                .mt(px(if a.tight { -7. } else { -9. }))
                .into_any_element(),
        );
    }
    asked.extend(question(l, a, id));
    if !d.refinements.is_empty() && !matches!(d.status, Status::Edit { .. }) {
        asked.push(
            row()
                .flex_wrap()
                .gap(px(8.))
                .children(d.refinements.iter().take(3).enumerate().map(|(i, r)| {
                    refinement_chip(
                        l,
                        ElementId::from((id.clone(), SharedString::from(format!("refine-{i}")))),
                        r,
                        d.chip_kind(i),
                        go(a.on, DraftAction::Refine(i)),
                    )
                    .relative()
                    .when(a.top, |c| {
                        c.child(marks::mark(format!("draft-{}-refine-{i}", d.id)))
                    })
                }))
                .into_any_element(),
        );
    }
    if let Some(err) = &d.confirm_error {
        asked.push(note(l, Ic::CircleX, p.bad_ink, err.clone()).into_any_element());
    }
    if let Some(at) = d.auto_confirm_at {
        out.push(
            note(
                l,
                Ic::Clock,
                p.ink3,
                tf!(
                    "Запишется само в{NBSP}{} · уверенный черновик",
                    "Logs itself at{NBSP}{} · a confident draft",
                    at.sentence()
                ),
            )
            .into_any_element(),
        );
    }
}

/// The words under the answers: what is counted without one. «Не входит в «Записать все»» only next to that button; on
/// a short screen the preselected chip speaks for itself.
fn asked_caption(d: &Draft, all: bool, tight: bool) -> Option<String> {
    let q = d.question.as_ref()?;
    let needs = d.status == Status::NeedsAnswer;
    let show = match (needs, q.chosen, q.default_option) {
        (true, ..) => all,
        (_, Some(_), _) => false,
        (_, None, Some(_)) => !tight,
        (_, None, None) => true,
    };
    show.then(|| q.caption(needs))
}

/// The question and its answers, on the card itself: an answer with its correction prepared applies at once.
fn question(l: &Look, a: &CardArgs<'_>, id: &ElementId) -> Option<AnyElement> {
    let p = l.p;
    let d = a.d;
    let q = d.question.as_ref()?;
    let needs = d.status == Status::NeedsAnswer;
    let selected = if needs { q.chosen } else { q.selected() };
    let kcal = d.proposal.as_ref().map(|p| p.kcal);
    let chips = q.options.iter().enumerate().map(|(i, o)| {
        let on = a.on.clone();
        let chosen = selected == Some(i);
        let delta = q
            .instant(i)
            .filter(|_| !chosen)
            .zip(kcal)
            .and_then(|(x, k)| x.delta(k));
        answer_chip_delta(
            l,
            ElementId::from((id.clone(), SharedString::from(format!("answer-{i}")))),
            o,
            delta,
            chosen,
            // The chosen one is what is counted already.
            move |_, w, cx| {
                if !chosen {
                    on(DraftAction::Answer(i), w, cx)
                }
            },
        )
        .into_any_element()
    });
    Some(
        col()
            .id(ElementId::from((id.clone(), "question")))
            .gap(px(if a.bare() { 7. } else { 9. }))
            .role(Role::RadioGroup)
            .aria_label(q.text.clone())
            .child(text(
                l,
                if a.bare() { LABEL } else { SECTION },
                p.ink,
                fmt::tie(&q.text),
            ))
            .child(
                row().flex_wrap().gap(px(8.)).children(chips).child(
                    voice_chip(
                        l,
                        ElementId::from((id.clone(), "voice")),
                        go(a.on, DraftAction::AnswerVoice),
                    )
                    .relative()
                    .when(a.top, |c| {
                        c.child(marks::mark(format!("draft-{}-voice", d.id)))
                    }),
                ),
            )
            .children(asked_caption(d, a.all, a.tight).map(|s| text(l, CAPTION, p.ink2, s)))
            .into_any_element(),
    )
}

/// The slim line of what is on its way; a tap unfolds it.
pub fn way_pill(
    l: &Look,
    v: &[Draft],
    open: bool,
    tight: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    let p = l.p;
    let looking = v
        .iter()
        .any(|d| matches!(d.status, Status::Processing { .. }) || !d.status.in_flight());
    let (ic, spins) = if looking {
        (Ic::LoaderCircle, true)
    } else if v.iter().any(|d| d.status == Status::WaitingNetwork) {
        (Ic::WifiOff, false)
    } else {
        (Ic::Hourglass, false)
    };
    let line = way_line(v);
    row()
        .id("S13-way")
        .relative()
        .min_h(px(44.))
        .pl(px(8.))
        .pr(px(14.))
        .gap(px(10.))
        .rounded(px(22.))
        .bg(p.surface)
        .cursor_pointer()
        .role(Role::Button)
        .aria_label(line.clone())
        .aria_expanded(open)
        .child(PhotoTile::new(v[0].photos.first().cloned().unwrap_or_default(), 28.).radius(14.))
        .child(
            text(l, CAPTION_M, p.ink2, line)
                .flex_1()
                .py(px(6.))
                .line_clamp(if tight { 1 } else { 2 })
                .text_ellipsis(),
        )
        .child(if spins {
            crate::components::spinner(l, "S13-way-spin", 16., p.accent_ink)
        } else {
            icon(ic, 16., p.ink3).into_any_element()
        })
        .child(icon(
            if open { Ic::ChevronUp } else { Ic::ChevronDown },
            18.,
            p.ink3,
        ))
        .child(marks::mark("S13-way"))
        .on_click(on_click)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock;

    #[test]
    fn a_swipe_does_what_the_buttons_do() {
        let a = acts(&mock::lunch());
        assert_eq!(a.main, ("Записать", Some(DraftAction::Confirm)));
        assert_eq!(a.left, Some(("Не еда", DraftAction::NotFood)));
        assert!(a.swipe.right && a.swipe.left);
        // Nothing is saved by a swipe that has no number, and nothing on its way moves.
        for d in [
            mock::mug_needs_answer(),
            mock::dinner_failed(),
            mock::not_food(),
        ] {
            let a = acts(&d);
            assert!(!a.swipe.right && a.swipe.left && a.left.is_some(), "{d:?}");
        }
        for d in [
            mock::eclair_processing(),
            mock::dinner_collecting(),
            mock::waiting_network(),
        ] {
            assert!(!acts(&d).swipe.any());
        }
        assert_eq!(acts(&mock::eclair_processing()).main.1, None);
        assert_eq!(
            acts(&mock::dinner_collecting()).main.1,
            Some(DraftAction::SendNow)
        );
        let water = acts(&mock::water_bottle());
        assert_eq!(water.left, Some(("Не пил", DraftAction::NotFood)));
        // A swipe never deletes a receipt.
        let receipt = acts(&mock::receipt());
        assert!(receipt.swipe.right && !receipt.swipe.left);
        assert_eq!(receipt.main.1, Some(DraftAction::Dismiss));
    }

    #[test]
    fn the_words_under_the_answers() {
        let mut d = mock::syrniki();
        assert_eq!(
            asked_caption(&d, true, false).as_deref(),
            Some("Сейчас посчитано «на масле». Не ответишь — так и запишу.")
        );
        assert_eq!(asked_caption(&d, true, true), None);
        d.question.as_mut().unwrap().chosen = Some(1);
        assert_eq!(asked_caption(&d, true, false), None);
        let mug = mock::mug_needs_answer();
        assert_eq!(
            asked_caption(&mug, true, true).as_deref(),
            Some("Не входит в «Записать все».")
        );
        assert_eq!(asked_caption(&mug, false, false), None);
        assert_eq!(asked_caption(&mock::lunch(), true, false), None);
    }

    #[test]
    fn the_words_of_a_card() {
        let d = mock::lunch();
        assert_eq!(when(&d, mock::TODAY), "Обед · сегодня, 13:05–13:20");
        let mut now = mock::eclair_processing();
        assert_eq!(when(&now, mock::TODAY), "Только что, 13:22");
        assert_eq!(
            made_of(
                "Эклер и чай",
                &[
                    Item::new("Эклер", 80., 262),
                    Item::new("Чай", 250., 28).ml()
                ]
            ),
            "Эклер\u{00A0}80\u{00A0}г, чай\u{00A0}250\u{00A0}мл"
        );
        assert_eq!(
            made_of("Эклер", &[Item::new("Эклер", 80., 262)]),
            "80\u{00A0}г"
        );
        assert_eq!(
            way_line(&[now.clone()]),
            "Смотрю фото 2 из\u{00A0}2… ≈\u{00A0}40\u{00A0}с"
        );
        assert_eq!(
            way_line(&[mock::dinner_collecting()]),
            "Собираю ужин · через 14\u{00A0}мин"
        );
        assert_eq!(
            way_line(&[mock::waiting_network()]),
            "3\u{00A0}фото ждут сети"
        );
        now.id = 1;
        assert_eq!(way_line(&[now, mock::waiting_network()]), "Ещё 2 в пути");
    }
}
