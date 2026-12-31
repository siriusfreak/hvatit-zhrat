//! The small card of a draft (DESIGN.md §9.12): what is on its way in «Нашлось» (unfolded), the state of a draft without
//! a proposal on S16, a correction on its meal's screen; and the draft row of «Сегодня» (§9.13). The big card a person
//! decides about is the deck's: `screens::inbox::card`.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyElement, App, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use super::{
    Btn, BtnKind, BtnSize,
    chips::{TagKind, answer_chip, tag, voice_chip},
    col, dateline_full, dateline_wrap, nowrap, row,
    surface::skeleton_line,
    text,
};
use crate::{
    design::{BODY, BODY_M, CAPTION, DISH, LABEL, Look, NUM_M, R_CARD, R_LG, RIM_GAP, RIM_PIC},
    fmt::{self, NBSP},
    icons::{Ic, icon, icon_w},
    marks,
    model::draft::{Draft, DraftWater, Status},
    photo::PhotoTile,
};

/// What a card asks its screen to do.
#[derive(Clone, Debug, PartialEq)]
pub enum DraftAction {
    Confirm,
    /// «Поправить»: S16 with the composer focused.
    Correct,
    NotFood,
    Answer(usize),
    AnswerVoice,
    Refine(usize),
    /// FAILED: `RetryDraft`.
    Retry,
    /// Collecting: submit the group now.
    SendNow,
    /// Waiting for the network: try the uploads again.
    RetryUpload,
    /// RECEIPT: «Открыть» (S30).
    OpenReceipt,
    /// RECEIPT: «Понятно» (hide the card).
    Dismiss,
    /// RECEIPT: «Удалить».
    DeleteReceipt,
    /// NOT_FOOD: «Скрыть».
    Hide,
    /// NOT_FOOD: «Это еда» (the composer).
    IsFood,
    /// EDIT: «Сохранить правку».
    SaveEdit,
    /// EDIT: «Ещё» (the composer again).
    EditMore,
    /// Open the draft (S16): «ещё N · …» and the card's title.
    Open,
}

pub type OnDraft = Rc<dyn Fn(DraftAction, &mut Window, &mut App)>;

/// Inner width of a card in a 390 frame: 390 − 2·16 − 2·12.
pub const CARD_INNER: f32 = 334.;

fn handler(
    on: &OnDraft,
    a: DraftAction,
) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
    let on = on.clone();
    move |_, w, cx| on(a.clone(), w, cx)
}

fn shell(l: &Look, id: &ElementId) -> gpui::Stateful<Div> {
    let p = l.p;
    col()
        .id(id.clone())
        .relative()
        .bg(p.surface)
        .rounded(px(R_CARD))
        .p(px(12.))
        .gap(px(10.))
}

/// The question panel: `warn_tint`, radius 14, padding 12, gap 10, a 3 px `warn` rule on the left; `chef-hat`
/// 18 + the question; answer chips with the default preselected; the caption.
pub fn question_panel(
    l: &Look,
    d: &Draft,
    on: &OnDraft,
    id: &ElementId,
) -> Option<gpui::Stateful<Div>> {
    let p = l.p;
    let q = d.question.as_ref()?;
    let needs = d.status == Status::NeedsAnswer;
    let selected = if needs { q.chosen } else { q.selected() };
    let chips = row()
        .flex_wrap()
        .gap(px(6.))
        .children(q.options.iter().enumerate().map(|(i, o)| {
            let on = on.clone();
            let default = !needs && q.default_option == Some(i);
            answer_chip(
                l,
                ElementId::from((id.clone(), SharedString::from(format!("answer-{i}")))),
                o,
                selected == Some(i),
                move |_, w, cx| {
                    // Tapping the default is a no-op: the proposal already assumes it.
                    if !default {
                        on(DraftAction::Answer(i), w, cx)
                    }
                },
            )
            .into_any_element()
        }));
    let chips = chips.child(
        voice_chip(
            l,
            ElementId::from((id.clone(), "voice")),
            handler(on, DraftAction::AnswerVoice),
        )
        .relative()
        .child(marks::mark(format!("{}-voice", id_name(id)))),
    );
    // The board's 3 px rule is an inset shadow that follows the rounded corner: a `warn` panel with the
    // `warn_tint` one over it, shifted 3 px right with the same radii, draws exactly that crescent.
    Some(
        div()
            .id(ElementId::from((id.clone(), "question")))
            .rounded(px(R_LG))
            .bg(p.warn)
            .role(Role::RadioGroup)
            .aria_label(q.text.clone())
            .child(
                col()
                    .ml(px(3.))
                    .gap(px(10.))
                    .p(px(12.))
                    .pl(px(12. - 3.))
                    .rounded(px(R_LG))
                    .bg(p.warn_tint)
                    .child(
                        row()
                            .items_start()
                            .gap(px(8.))
                            .child(div().pt(px(2.)).child(icon(Ic::ChefHat, 18., p.warn_ink)))
                            .child(text(l, BODY, p.ink, q.text.clone()).flex_1()),
                    )
                    .child(chips)
                    .child(text(l, CAPTION, p.ink2, q.caption(needs))),
            ),
    )
}

/// The words of the three buttons: «Записать», «Поправить» (none: no second button), «Не еда» («Не пил» for
/// water, ADR-0005).
struct ActionLabels<'a> {
    confirm: &'a str,
    second: Option<&'a str>,
    not_food: &'a str,
}

/// Записать · Поправить · Не еда, 44 tall; Записать grows. From text scale 1,2, or when the three do not
/// fit the width, it gets its own row.
fn actions(
    l: &Look,
    labels: ActionLabels<'_>,
    on: &OnDraft,
    id: &ElementId,
    primary: DraftAction,
    secondary: DraftAction,
) -> Div {
    let ActionLabels {
        confirm,
        second,
        not_food: not_food_label,
    } = labels;
    let confirm_btn = Btn::new(
        ElementId::from((id.clone(), "confirm")),
        BtnKind::Primary,
        BtnSize::S,
    )
    .label(confirm.to_string())
    .icon(Ic::Check)
    .height(44.)
    .pad_x(10.)
    .grow()
    .nowrap()
    .mark(format!("{}-confirm", id_name(id)))
    .on_click(handler(on, primary));
    let second_btn = second.map(|s| {
        Btn::new(
            ElementId::from((id.clone(), "second")),
            BtnKind::Secondary,
            BtnSize::S,
        )
        .label(s.to_string())
        .height(44.)
        .pad_x(13.)
        .nowrap()
        .mark(format!("{}-correct", id_name(id)))
        .on_click(handler(on, secondary))
    });
    let not_food = Btn::new(
        ElementId::from((id.clone(), "notfood")),
        BtnKind::Tertiary,
        BtnSize::S,
    )
    .label(not_food_label.to_string())
    .height(44.)
    .pad_x(9.)
    .nowrap()
    .mark(format!("{}-notfood", id_name(id)))
    .on_click(handler(on, DraftAction::NotFood));
    if l.large_text() {
        col()
            .gap(px(6.))
            .child(row().child(confirm_btn))
            .child(row().gap(px(6.)).children(second_btn).child(not_food))
    } else {
        // On a narrow phone the three do not fit: the primary takes a line of its own, the other two go under it.
        // The two others wrap as a pair, so the primary is never left with one of them.
        row().flex_wrap().gap(px(6.)).child(confirm_btn).child(
            row()
                .flex_none()
                .gap(px(6.))
                .children(second_btn)
                .child(not_food),
        )
    }
}

fn id_name(id: &ElementId) -> String {
    match id {
        ElementId::Name(n) => n.to_string(),
        other => format!("{other}"),
    }
}

/// The round photo of a small card, with the room its rim needs.
fn pic(d: &Draft, size: f32, opacity: f32) -> Div {
    let photo = d.photos.first().cloned().unwrap_or_default();
    div()
        .flex_none()
        .p(px(RIM_GAP + RIM_PIC))
        .child(PhotoTile::round(photo, size).opacity(opacity))
}

/// The card in the draft's status.
pub fn draft_card(l: &Look, d: &Draft, on: OnDraft) -> AnyElement {
    let p = l.p;
    let id = ElementId::Name(format!("draft-{}", d.id).into());
    let on = &on;
    match &d.status {
        Status::Ready | Status::Edit { .. } if d.proposal.is_some() => edit_card(l, d, on, &id),
        Status::Ready | Status::Edit { .. } => processing_card(l, d, t!("Смотрю фото…", "Looking at the photos…"), 40, &id),
        Status::NeedsAnswer => {
            let head = row()
                .items_center()
                .gap(px(12.))
                .child(
                    pic(d, 48., 1.),
                )
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            row()
                                .flex_wrap()
                                .justify_between()
                                .gap(px(6.))
                                .child(dateline_full(l, &d.dateline()))
                                .child(tag(
                                    l,
                                    TagKind::Warn,
                                    Some(Ic::CircleQuestionMark),
                                    t!("нужен ответ", "needs an answer"),
                                )),
                        )
                        .child(
                            row()
                                .justify_between()
                                .gap(px(6.))
                                .child(text(l, DISH, p.ink, title_of(d)).flex_1())
                                .child(
                                    Btn::new(
                                        ElementId::from((id.clone(), "notfood")),
                                        BtnKind::Tertiary,
                                        BtnSize::S,
                                    )
                                    .label(t!("Не еда", "Not food"))
                                    .height(36.)
                                    .pad_x(4.)
                                    .nowrap()
                                    .on_click(handler(on, DraftAction::NotFood)),
                                ),
                        ),
                );
            shell(l, &id)
                .role(Role::Group)
                .aria_label(tf!(
                    "{}. {}. Нужен ответ",
                    "{}. {}. Needs an answer",
                    d.dateline(),
                    title_of(d)
                ))
                .child(head)
                .children(question_panel(l, d, on, &id))
                .into_any_element()
        }
        Status::Queued => shell(l, &id)
            .child(
                row()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        pic(d, 48., 0.55),
                    )
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(3.))
                            .child(dateline_wrap(l, &d.dateline()))
                            .child(
                                row()
                                    .items_start()
                                    .gap(px(6.))
                                    .child(div().pt(px(2.)).child(icon(Ic::Hourglass, 16., p.ink3)))
                                    // A local group that cannot go yet says why (no AI consent).
                                    .child(text(
                                        l,
                                        BODY,
                                        p.ink2,
                                        d.headline.clone().unwrap_or_else(|| {
                                            t!("В очереди, начну через минуту…", "Queued — starting in a minute…").into()
                                        }),
                                    )),
                            ),
                    ),
            )
            .into_any_element(),
        Status::Processing { status_line, eta_s } => {
            processing_card(l, d, status_line, *eta_s, &id)
        }
        Status::Collecting { send_in_min } => {
            let photo = pic(d, 44., 1.);
            col()
                .id(id.clone())
                .bg(p.bg)
                .border_1()
                .border_dashed()
                .border_color(p.line_strong)
                .rounded(px(R_CARD))
                .px(px(12.))
                .py(px(10.))
                .child(
                    row()
                        .gap(px(10.))
                        .child(photo)
                        .child(
                            col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(1.))
                                // The four meal words are inanimate masculine: «Собираю ужин».
                                .child(text(
                                    l,
                                    BODY_M,
                                    p.ink,
                                    tf!("Собираю {}", "Gathering {}", d.meal.word()),
                                ))
                                .child(text(
                                    l,
                                    CAPTION,
                                    p.ink3,
                                    tf!(
                                        "{} · через {}{NBSP}мин",
                                        "{} · in {}{NBSP}min",
                                        fmt::count(d.photo_count as i64, fmt::words::PHOTOS),
                                        send_in_min
                                    ),
                                )),
                        )
                        .child(
                            Btn::new(
                                ElementId::from((id.clone(), "send")),
                                BtnKind::Secondary,
                                BtnSize::S,
                            )
                            .label(t!("Отправить", "Send"))
                            .pad_x(12.)
                            .on_click(handler(on, DraftAction::SendNow)),
                        ),
                )
                .into_any_element()
        }
        Status::WaitingNetwork => col()
            .id(id.clone())
            .bg(p.bg)
            .border_1()
            .border_color(p.line)
            .rounded(px(R_CARD))
            .px(px(12.))
            .py(px(10.))
            .child(
                row()
                    .gap(px(10.))
                    .child(
                        pic(d, 44., 0.6),
                    )
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(1.))
                            .child(
                                row()
                                    .items_start()
                                    .gap(px(6.))
                                    .child(div().pt(px(2.)).child(icon(Ic::WifiOff, 16., p.ink2)))
                                    .child(text(
                                        l,
                                        BODY_M,
                                        p.ink,
                                        tf!(
                                            "{} ждут сети",
                                            "{} waiting for a connection",
                                            fmt::count(d.photo_count as i64, fmt::words::PHOTOS)
                                        ),
                                    )),
                            )
                            .child(text(
                                l,
                                CAPTION,
                                p.ink3,
                                t!("Уйдут сами, как появится связь. На телефоне целы.", "They'll upload once you're back online. They're safe on your phone."),
                            )),
                    )
                    .child(
                        Btn::new(
                            ElementId::from((id.clone(), "retry")),
                            BtnKind::Tertiary,
                            BtnSize::S,
                        )
                        .label(t!("Повторить", "Retry"))
                        .color(p.accent_ink)
                        .pad_x(6.)
                        .height(44.)
                        .on_click(handler(on, DraftAction::RetryUpload)),
                    ),
            )
            .into_any_element(),
        Status::Failed => shell(l, &id)
            .child(
                row()
                    .items_start()
                    .gap(px(12.))
                    .child(
                        pic(d, 48., 1.),
                    )
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(dateline_wrap(l, &d.dateline()))
                            .child(
                                row()
                                    .items_start()
                                    .gap(px(6.))
                                    .child(div().pt(px(2.)).child(icon_w(Ic::CircleX, 16., 2.2, p.bad_ink)))
                                    .child(text(l, BODY_M, p.bad_ink, t!("Сервер не ответил", "The server didn't answer"))),
                            )
                            .child(text(l, CAPTION, p.ink2, t!("Три попытки не вышли. Фото целы.", "Three tries didn't work. The photos are safe."))),
                    ),
            )
            .child(
                row()
                    .gap(px(6.))
                    .child(
                        Btn::new(
                            ElementId::from((id.clone(), "retry")),
                            BtnKind::Secondary,
                            BtnSize::S,
                        )
                        .label(t!("Повторить", "Retry"))
                        .icon(Ic::RefreshCw)
                        .height(44.)
                        .grow()
                        .on_click(handler(on, DraftAction::Retry)),
                    )
                    .child(
                        Btn::new(
                            ElementId::from((id.clone(), "notfood")),
                            BtnKind::Tertiary,
                            BtnSize::S,
                        )
                        .label(t!("Не еда", "Not food"))
                        .height(44.)
                        .on_click(handler(on, DraftAction::NotFood)),
                    ),
            )
            .into_any_element(),
        Status::Receipt {
            store,
            positions,
            total,
            when,
        } => shell(l, &id)
            .child(
                row()
                    .gap(px(12.))
                    .child(
                        PhotoTile::new(d.photos.first().cloned().unwrap_or_default(), 52.)
                            .radius(10.),
                    )
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                row()
                                    .flex_wrap()
                                    .gap(px(6.))
                                    .child(nowrap(l, BODY_M, p.ink, t!("Чек записан", "Receipt saved")))
                                    .child(tag(l, TagKind::Plain, None, t!("в калории не идёт", "doesn't count as calories"))),
                            )
                            .child(text(
                                l,
                                CAPTION,
                                p.ink3,
                                format!(
                                    "{store} · {} · {total} · {when}",
                                    fmt::count(*positions as i64, fmt::words::ITEMS)
                                ),
                            )),
                    ),
            )
            .child(
                row()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(
                        Btn::new(
                            ElementId::from((id.clone(), "open")),
                            BtnKind::Secondary,
                            BtnSize::S,
                        )
                        .label(t!("Открыть", "Open"))
                        .height(44.)
                        .nowrap()
                        .on_click(handler(on, DraftAction::OpenReceipt)),
                    )
                    .child(
                        Btn::new(
                            ElementId::from((id.clone(), "ok")),
                            BtnKind::Tertiary,
                            BtnSize::S,
                        )
                        .label(t!("Понятно", "Got it"))
                        .height(44.)
                        .nowrap()
                        .on_click(handler(on, DraftAction::Dismiss)),
                    )
                    .child(div().flex_1())
                    .child(
                        Btn::new(
                            ElementId::from((id.clone(), "delete")),
                            BtnKind::DangerText,
                            BtnSize::S,
                        )
                        .label(t!("Удалить", "Delete"))
                        .height(44.)
                        .pad_x(6.)
                        .nowrap()
                        .on_click(handler(on, DraftAction::DeleteReceipt)),
                    ),
            )
            .into_any_element(),
        Status::NotFood { agent_text } => shell(l, &id)
            .child(
                row()
                    .gap(px(12.))
                    .child(
                        PhotoTile::new(d.photos.first().cloned().unwrap_or_default(), 52.)
                            .radius(10.),
                    )
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(text(l, BODY_M, p.ink, t!("Похоже, не еда", "Doesn't look like food")))
                            .child(text(l, CAPTION, p.ink2, tf!("«{}».", "“{}.”", agent_text.trim_end_matches('.')))),
                    ),
            )
            .child(
                row()
                    .gap(px(6.))
                    .child(
                        Btn::new(
                            ElementId::from((id.clone(), "hide")),
                            BtnKind::Secondary,
                            BtnSize::S,
                        )
                        .label(t!("Скрыть", "Hide"))
                        .height(44.)
                        .grow()
                        .on_click(handler(on, DraftAction::Hide)),
                    )
                    .child(
                        Btn::new(
                            ElementId::from((id.clone(), "food")),
                            BtnKind::Tertiary,
                            BtnSize::S,
                        )
                        .label(t!("Это еда", "It's food"))
                        .color(p.accent_ink)
                        .height(44.)
                        .on_click(handler(on, DraftAction::IsFood)),
                    ),
            )
            .into_any_element(),
    }
}

/// «Зелёная бутылка, 750 мл», without a container «Вода, 750 мл»: the head of a water-only draft.
pub fn water_title(w: &DraftWater) -> String {
    let ml = fmt::ml(i64::from(w.ml));
    if w.name.trim().is_empty() {
        tf!("Вода, {ml}", "Water, {ml}")
    } else {
        format!("{}, {ml}", w.name.trim())
    }
}

fn title_of(d: &Draft) -> String {
    d.proposal
        .as_ref()
        .map(|p| p.title.clone())
        .or_else(|| d.headline.clone())
        .unwrap_or_default()
}

fn processing_card(
    l: &Look,
    d: &Draft,
    status_line: &str,
    eta_s: u32,
    id: &ElementId,
) -> AnyElement {
    let p = l.p;
    let tile = pic(d, 64., 0.55);
    shell(l, id)
        .role(Role::Group)
        .aria_label(tf!("{}. ИИ считает", "{}. AI is counting", d.dateline()))
        .child(
            row().items_start().gap(px(12.)).child(tile).child(
                col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(dateline_wrap(l, &d.dateline()))
                    .child(
                        row()
                            .gap(px(6.))
                            .child(super::spinner(
                                l,
                                ElementId::from((id.clone(), "spin")),
                                16.,
                                p.accent_ink,
                            ))
                            .child(text(l, BODY, p.ink2, status_line.to_string())),
                    )
                    .child(text(
                        l,
                        CAPTION,
                        p.ink3,
                        tf!(
                            "ИИ считает · ≈{NBSP}{eta_s}{NBSP}с",
                            "AI is counting · ≈{NBSP}{eta_s}{NBSP}s"
                        ),
                    ))
                    .child(
                        col()
                            .gap(px(7.))
                            .mt(px(4.))
                            .child(skeleton_line(
                                l,
                                ElementId::from((id.clone(), "sk1")),
                                0.82,
                                12.,
                            ))
                            .child(skeleton_line(
                                l,
                                ElementId::from((id.clone(), "sk2")),
                                0.56,
                                12.,
                            )),
                    ),
            ),
        )
        .into_any_element()
}

/// A correction of a saved meal (EDIT) with its proposal: what was asked, the total before and after, the agent's note
/// (often two paragraphs) under them.
fn edit_card(l: &Look, d: &Draft, on: &OnDraft, id: &ElementId) -> AnyElement {
    let p = l.p;
    let pr = d.proposal.as_ref().expect("edit_card needs a proposal");
    let (request, before, note) = match &d.status {
        Status::Edit {
            request,
            before_kcal,
            note,
            ..
        } => (
            tf!("«{}»", "“{}”", request),
            Some(*before_kcal),
            note.trim(),
        ),
        _ => (pr.title.clone(), None, ""),
    };
    let labels = ActionLabels {
        confirm: t!("Сохранить правку", "Save the fix"),
        second: Some(t!("Ещё", "More")),
        not_food: t!("Не надо", "Never mind"),
    };
    shell(l, id)
        .role(Role::Group)
        .aria_label(tf!(
            "{}. {}. {} ккал. {}",
            "{}. {}. {} kcal. {}",
            d.dateline(),
            pr.title,
            fmt::int(pr.kcal),
            pr.confidence.word()
        ))
        .child(
            row().gap(px(12.)).child(pic(d, 48., 1.)).child(
                col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(dateline_wrap(l, &d.dateline()))
                    .child(text(l, BODY_M, p.ink, request)),
            ),
        )
        .child(
            row()
                .items_end()
                .gap(px(10.))
                .children(before.map(|b| nowrap(l, CAPTION, p.ink3, fmt::int(b)).line_through()))
                .child(
                    row()
                        .flex_none()
                        .items_end()
                        .child(nowrap(l, NUM_M, p.ink, fmt::int(pr.kcal)))
                        .child(nowrap(l, LABEL, p.ink2, t!("ккал", "kcal")).ml(px(4.))),
                ),
        )
        .when(!note.is_empty(), |c| {
            c.child(text(l, CAPTION, p.ink3, note.to_string()).mt(px(-4.)))
        })
        .children(question_panel(l, d, on, id))
        .when_some(d.confirm_error.clone(), |c, err| {
            c.child(
                row()
                    .items_start()
                    .gap(px(6.))
                    .child(
                        div()
                            .pt(px(1.))
                            .child(icon_w(Ic::CircleX, 16., 2.2, p.bad_ink)),
                    )
                    .child(text(l, CAPTION, p.bad_ink, err).flex_1()),
            )
        })
        .child(actions(
            l,
            labels,
            on,
            id,
            DraftAction::SaveEdit,
            DraftAction::EditMore,
        ))
        .child(marks::mark(id_name(id)))
        .into_any_element()
}

/// The draft row of «Сегодня» (§9.13): a mustard strip with the round photo, «13:25, черновик ждёт» and the title;
/// «✓ ≈ 290» confirms it, «Ответить» opens it. Confirmed, the same row turns herb and says «Записано, 290 ккал» with
/// «Отменить» for the undo window.
#[derive(IntoElement)]
pub struct DayDraftRow {
    draft: crate::model::day::DayDraft,
    logged: bool,
    on_confirm: Tap,
    on_open: Tap,
    on_undo: Tap,
}

type Tap = Rc<dyn Fn(&mut Window, &mut App)>;

impl DayDraftRow {
    pub fn new(draft: crate::model::day::DayDraft, logged: bool) -> Self {
        let nothing: Tap = Rc::new(|_, _| {});
        Self {
            draft,
            logged,
            on_confirm: nothing.clone(),
            on_open: nothing.clone(),
            on_undo: nothing,
        }
    }

    pub fn on_confirm(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_confirm = Rc::new(f);
        self
    }

    /// The row itself and «Ответить».
    pub fn on_open(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_open = Rc::new(f);
        self
    }

    pub fn on_undo(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_undo = Rc::new(f);
        self
    }
}

/// `a` turning into `b`.
fn blend(a: gpui::Hsla, b: gpui::Hsla, k: f32) -> gpui::Hsla {
    let (a, b) = (gpui::Rgba::from(a), gpui::Rgba::from(b));
    let mix = |a: f32, b: f32| a + (b - a) * k.clamp(0., 1.);
    gpui::Rgba {
        r: mix(a.r, b.r),
        g: mix(a.g, b.g),
        b: mix(a.b, b.b),
        a: mix(a.a, b.a),
    }
    .into()
}

/// A row of «Сегодня» as it was drawn before it was confirmed.
#[derive(Clone, Copy, Default)]
struct Waited {
    row: Pixels,
    /// The title took one line.
    one_line: bool,
}

/// Tells the height of its parent (`.relative()`) once it is laid out.
fn measured(f: impl FnOnce(Pixels) + 'static) -> impl IntoElement {
    gpui::canvas(move |b, _, _| f(b.size.height), |_, _, _, _| {})
        .absolute()
        .inset_0()
}

impl gpui::RenderOnce for DayDraftRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let l = crate::design::look(cx);
        let p = l.p;
        let d = self.draft;
        let id = ElementId::Name(format!("day-draft-{}", d.id).into());
        let mark = format!("today-draft-{}", d.id);
        let done = crate::motion::spring_to(
            ElementId::from((id.clone(), "done")),
            self.logged as u8 as f32,
            None,
            crate::design::SCORE,
            window,
            cx,
        );
        let tap = |f: Tap| {
            move |_: &gpui::ClickEvent, w: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                f(w, cx)
            }
        };
        let button = if self.logged {
            Btn::new(
                ElementId::from((id.clone(), "undo")),
                BtnKind::Secondary,
                BtnSize::S,
            )
            .label(t!("Отменить", "Undo"))
            .a11y(tf!("Отменить: {}", "Undo: {}", d.title))
            .mark(format!("{mark}-undo"))
            .on_click(tap(self.on_undo))
        } else if d.needs_answer {
            Btn::new(
                ElementId::from((id.clone(), "answer")),
                BtnKind::Secondary,
                BtnSize::S,
            )
            .label(t!("Ответить", "Answer"))
            .mark(format!("{mark}-answer"))
            .on_click(tap(self.on_open.clone()))
        } else {
            Btn::new(
                ElementId::from((id.clone(), "confirm")),
                BtnKind::Primary,
                BtnSize::S,
            )
            .label(d.kcal_text())
            .icon(Ic::Check)
            .a11y({
                let kcal = fmt::kcal(d.kcal as f64);
                tf!("Записать: {}, {kcal}", "Log: {}, {kcal}", d.title)
            })
            .mark(format!("{mark}-confirm"))
            .on_click(tap(self.on_confirm))
        }
        .height(44.)
        // About as wide as «✓ ≈ 290» before it: the title keeps its line.
        .pad_x(if self.logged { 10. } else { 16. });
        // The row as it waited: in the undo window it stays as tall, whatever its new words and button need.
        let was = window
            .use_keyed_state((id.clone(), "was"), cx, |_, _| Rc::new(Cell::new(None)))
            .read(cx)
            .clone();
        let kept: Option<Waited> = was.get().filter(|_| self.logged);
        let caption = if self.logged {
            let kcal = fmt::kcal(d.kcal as f64);
            tf!("Записано, {kcal}", "Logged, {kcal}")
        } else {
            d.caption()
        };
        let ink = if self.logged { p.good_ink } else { p.warn_ink };
        let photo = match d.photo.clone() {
            Some(key) => PhotoTile::round(key, 44.).into_any_element(),
            None => super::meal_plate(&l, 44.),
        };
        let open = self.on_open;
        let logged = self.logged;
        let label = tf!("Открыть: {}", "Open: {}", d.title);
        let title_line = l.resolve(DISH).line;
        row()
            .id(id)
            .relative()
            .flex_wrap()
            .justify_end()
            .gap_x(px(14.))
            .gap_y(px(6.))
            .pl(px(15.))
            .pr(px(10.))
            .py(px(10.))
            .min_h(px(72.))
            .when_some(kept, |r, k| r.min_h(k.row))
            .rounded(px(R_CARD))
            .bg(blend(p.warn_tint, p.good_tint, done))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .size(px(44.))
                    .child(photo)
                    .child(marks::mark(format!("{mark}-photo"))),
            )
            .child(
                col()
                    .flex_1()
                    // Next to the photo: a narrower one (a large text size on a small phone) sends the button down.
                    .min_w(px(110.))
                    .child(
                        text(&l, CAPTION, ink, caption)
                            .id("caption")
                            .role(gpui::Role::Status),
                    )
                    .child({
                        let was = was.clone();
                        text(&l, DISH, p.ink, fmt::tie(&d.title))
                            .relative()
                            .line_clamp(if kept.is_some_and(|k| k.one_line) {
                                1
                            } else {
                                2
                            })
                            .text_ellipsis()
                            .when(!logged, |t| {
                                t.child(measured(move |h| {
                                    let k = was.get().unwrap_or_default();
                                    let one_line = h < title_line * 1.5;
                                    was.set(Some(Waited { one_line, ..k }));
                                }))
                            })
                    }),
            )
            .child(button)
            .when(!logged, |r| {
                r.child(measured(move |row| {
                    let k = was.get().unwrap_or_default();
                    was.set(Some(Waited { row, ..k }));
                }))
            })
            .child(marks::mark(mark))
            .when(!logged, |d| {
                d.cursor_pointer()
                    .role(Role::Button)
                    .aria_label(label)
                    .on_click(move |_, w, cx| open(w, cx))
            })
    }
}
