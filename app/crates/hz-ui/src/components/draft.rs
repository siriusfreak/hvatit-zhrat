//! The draft card (DESIGN.md §9.12, board 03) in every status, and the draft row of «Сегодня» (§9.13).
//!
//! Container: `surface`, 1 px `line`, radius 20, SH1, padding 12, gap 10. Parts top to bottom: photos (a strip
//! of 2–3, or a single head), the dateline with the confidence tag, the title, up to three dish lines, totals,
//! refinement chips, the question panel, the actions, the auto-confirm line.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Corners, Div, ElementId, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};

use super::{
    Btn, BtnKind, BtnSize,
    chips::{TagKind, answer_chip, confidence, refinement_chip, tag, voice_chip},
    col, line, overline, row,
    surface::skeleton_line,
    text,
};
use crate::{
    design::{
        ASIDE_S, BODY, BODY_M, CAPTION, CAPTION_M, H3, LABEL, Look, NUM_M, R_CARD, R_LG, sh1,
    },
    fmt::{self, NBSP},
    icons::{Ic, icon, icon_w},
    marks,
    model::draft::{Draft, Item, Status},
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

/// Inner width of a card in a 390 frame: 390 − 2·16 − 2·12 − 2.
pub const CARD_INNER: f32 = 332.;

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
        .border_1()
        .border_color(p.line)
        .rounded(px(R_CARD))
        .shadow(sh1(&p))
        .p(px(12.))
        .gap(px(10.))
}

/// 2–3 photos: equal tiles, gap 4, outer radius 14, «+N» on the last when there are more than 3.
fn strip(d: &Draft, height: f32) -> Div {
    let shown: Vec<SharedString> = d.photos.iter().take(3).cloned().collect();
    let n = shown.len();
    let more = d.photo_count.saturating_sub(3);
    let r = px(R_LG);
    let z = px(0.);
    row()
        .gap(px(4.))
        .h(px(height))
        .children(shown.into_iter().enumerate().map(move |(i, key)| {
            let corners = Corners {
                top_left: if i == 0 { r } else { z },
                bottom_left: if i == 0 { r } else { z },
                top_right: if i + 1 == n { r } else { z },
                bottom_right: if i + 1 == n { r } else { z },
            };
            let t = PhotoTile::new(key, height).grow(height).corners(corners);
            if i + 1 == n && more > 0 {
                t.chip(format!("+{more}"))
            } else {
                t
            }
        }))
}

/// The dish lines: name `BODY` 14/20 `ink2` with an ellipsis, grams 13 `ink3`, kcal 14 Medium in 40; with more
/// than three items the third line is «ещё N · <names>» in `accent_ink`.
fn dish_lines(l: &Look, items: &[Item], on: &OnDraft, id: &ElementId) -> Div {
    let p = l.p;
    // 1,5 between 20 pt lines: the board's lines mix 14 and 13 pt text on one baseline, which makes them 0,3 pt
    // taller than their line height.
    let mut lines = col().gap(px(1.5));
    let shown = if items.len() <= 3 { items.len() } else { 2 };
    for it in &items[..shown] {
        lines = lines.child(
            row()
                .items_end()
                .gap(px(8.))
                .child(line(l, BODY.sized(14., 20.), p.ink2, it.name.clone()).flex_1())
                .child(
                    text(l, CAPTION.sized(13., 20.), p.ink3, it.amount_text()).whitespace_nowrap(),
                )
                .child(
                    text(l, LABEL.sized(14., 20.), p.ink, fmt::int(it.kcal))
                        .w(px(40.))
                        .text_right(),
                ),
        );
    }
    if items.len() > 3 {
        let rest = &items[2..];
        let names: Vec<String> = rest.iter().map(|i| i.name.to_lowercase()).collect();
        let kcal: i64 = rest.iter().map(|i| i.kcal).sum();
        lines = lines.child(
            row()
                .id(ElementId::from((id.clone(), "more")))
                .items_end()
                .gap(px(8.))
                .cursor_pointer()
                .child(
                    line(
                        l,
                        LABEL.sized(14., 20.),
                        p.accent_ink,
                        format!("ещё {} · {}", rest.len(), names.join(", ")),
                    )
                    .flex_1(),
                )
                .child(
                    text(l, LABEL.sized(14., 20.), p.ink, fmt::int(kcal))
                        .w(px(40.))
                        .text_right(),
                )
                .on_click(handler(on, DraftAction::Open)),
        );
    }
    lines
}

/// «≈ 430 ккал ±90 … Б 27 · Ж 22 · У 31 · Кл 3».
fn totals(l: &Look, d: &Draft) -> Option<Div> {
    let p = l.p;
    let pr = d.proposal.as_ref()?;
    let num = if pr.approximate() {
        fmt::approx(pr.kcal)
    } else {
        fmt::int(pr.kcal)
    };
    // Boxes aligned at the bottom put the baselines of NUM_M, LABEL and CAPTION within half a point of each
    // other; the 14 pt «ккал» inside the 20 pt line makes the line 25 tall, as on the board.
    Some(
        row()
            .items_end()
            .min_h(px(25.))
            .gap(px(10.))
            .child(
                row()
                    .items_end()
                    .child(text(l, NUM_M, p.ink, num))
                    .child(text(l, LABEL, p.ink2, "ккал").ml(px(4.))),
            )
            .when_some(pr.kcal_pm.filter(|_| pr.approximate()), |d, pm| {
                d.child(text(l, CAPTION, p.ink3, fmt::pm(pm)).ml(px(4.)))
            })
            .child(
                line(l, CAPTION, p.ink3, pr.macros.line())
                    .flex_1()
                    .text_right(),
            ),
    )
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

/// Подтвердить · Поправить · Не еда, 44 tall; Подтвердить grows. From text scale 1,2 it gets its own row.
fn actions(
    l: &Look,
    confirm: &str,
    second: Option<&str>,
    on: &OnDraft,
    id: &ElementId,
    primary: DraftAction,
    secondary: DraftAction,
) -> Div {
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
        .mark(format!("{}-correct", id_name(id)))
        .on_click(handler(on, secondary))
    });
    let not_food = Btn::new(
        ElementId::from((id.clone(), "notfood")),
        BtnKind::Tertiary,
        BtnSize::S,
    )
    .label("Не еда")
    .height(44.)
    .pad_x(9.)
    .mark(format!("{}-notfood", id_name(id)))
    .on_click(handler(on, DraftAction::NotFood));
    if l.large_text() {
        col()
            .gap(px(6.))
            .child(row().child(confirm_btn))
            .child(row().gap(px(6.)).children(second_btn).child(not_food))
    } else {
        row()
            .gap(px(6.))
            .child(confirm_btn)
            .children(second_btn)
            .child(not_food)
    }
}

fn id_name(id: &ElementId) -> String {
    match id {
        ElementId::Name(n) => n.to_string(),
        other => format!("{other}"),
    }
}

/// A head with one photo: the tile on the left, dateline / title / a tag row to its right.
fn single_head(
    d: &Draft,
    l: &Look,
    size: f32,
    right: Vec<AnyElement>,
    title: Option<AnyElement>,
    opacity: f32,
) -> Div {
    let p = l.p;
    let radius = if size > 60. { R_LG } else { 12. };
    let photo = d.photos.first().cloned().unwrap_or_default();
    row()
        .items_start()
        .gap(px(12.))
        .child(PhotoTile::new(photo, size).radius(radius).opacity(opacity))
        .child(
            col()
                .flex_1()
                .min_w_0()
                .gap(px(4.))
                .pt(px(2.))
                .child(overline(l, &d.dateline()))
                .children(title)
                .when(!right.is_empty(), |c| {
                    c.child(row().gap(px(6.)).mt(px(2.)).children(right))
                })
                .text_color(p.ink),
        )
}

/// The draft card in its status.
pub fn draft_card(l: &Look, d: &Draft, on: OnDraft) -> AnyElement {
    let p = l.p;
    let id = ElementId::Name(format!("draft-{}", d.id).into());
    let on = &on;
    match &d.status {
        Status::Ready | Status::Edit { .. } if d.proposal.is_some() => ready_card(l, d, on, &id),
        Status::Ready | Status::Edit { .. } => processing_card(l, d, "Смотрю фото…", 40, &id),
        Status::NeedsAnswer => {
            let head = row()
                .items_center()
                .gap(px(12.))
                .child(
                    PhotoTile::new(d.photos.first().cloned().unwrap_or_default(), 56.).radius(12.),
                )
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            row()
                                .justify_between()
                                .gap(px(6.))
                                .child(overline(l, &d.dateline()))
                                .child(tag(
                                    l,
                                    TagKind::Warn,
                                    Some(Ic::CircleQuestionMark),
                                    "нужен ответ",
                                )),
                        )
                        .child(
                            row()
                                .justify_between()
                                .gap(px(6.))
                                .child(text(l, H3, p.ink, title_of(d)))
                                .child(
                                    Btn::new(
                                        ElementId::from((id.clone(), "notfood")),
                                        BtnKind::Tertiary,
                                        BtnSize::S,
                                    )
                                    .label("Не еда")
                                    .height(36.)
                                    .pad_x(4.)
                                    .on_click(handler(on, DraftAction::NotFood)),
                                ),
                        ),
                );
            shell(l, &id)
                .role(Role::Group)
                .aria_label(format!("{}. {}. Нужен ответ", d.dateline(), title_of(d)))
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
                        PhotoTile::new(d.photos.first().cloned().unwrap_or_default(), 56.)
                            .radius(12.)
                            .opacity(0.55),
                    )
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(3.))
                            .child(overline(l, &d.dateline()))
                            .child(
                                row()
                                    .gap(px(6.))
                                    .child(icon(Ic::Hourglass, 16., p.ink3))
                                    // A local group that cannot go yet says why (no AI consent).
                                    .child(text(
                                        l,
                                        ASIDE_S,
                                        p.ink2,
                                        d.headline.clone().unwrap_or_else(|| {
                                            "В очереди, начну через минуту…".into()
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
            let photo =
                PhotoTile::new(d.photos.first().cloned().unwrap_or_default(), 48.).radius(10.);
            let photo = if d.photo_count > 1 {
                photo.chip(d.photo_count.to_string())
            } else {
                photo
            };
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
                                .child(text(l, BODY_M, p.ink, format!("Собираю {}", d.meal.word())))
                                .child(text(
                                    l,
                                    CAPTION,
                                    p.ink3,
                                    format!(
                                        "{}{NBSP}фото · через {}{NBSP}мин",
                                        d.photo_count, send_in_min
                                    ),
                                )),
                        )
                        .child(
                            Btn::new(
                                ElementId::from((id.clone(), "send")),
                                BtnKind::Secondary,
                                BtnSize::S,
                            )
                            .label("Отправить")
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
                        PhotoTile::new(d.photos.first().cloned().unwrap_or_default(), 44.)
                            .radius(10.)
                            .opacity(0.6),
                    )
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(1.))
                            .child(
                                row()
                                    .gap(px(6.))
                                    .child(icon(Ic::WifiOff, 16., p.ink2))
                                    .child(text(
                                        l,
                                        BODY_M,
                                        p.ink,
                                        format!("{}{NBSP}фото ждут сети", d.photo_count),
                                    )),
                            )
                            .child(text(
                                l,
                                CAPTION,
                                p.ink3,
                                "Уйдут сами, как появится связь. На телефоне целы.",
                            )),
                    )
                    .child(
                        Btn::new(
                            ElementId::from((id.clone(), "retry")),
                            BtnKind::Tertiary,
                            BtnSize::S,
                        )
                        .label("Повторить")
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
                        PhotoTile::new(d.photos.first().cloned().unwrap_or_default(), 56.)
                            .radius(12.),
                    )
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(overline(l, &d.dateline()))
                            .child(
                                row()
                                    .gap(px(6.))
                                    .child(icon_w(Ic::CircleX, 16., 2.2, p.bad_ink))
                                    .child(text(l, BODY_M, p.bad_ink, "Сервер не ответил")),
                            )
                            .child(text(l, CAPTION, p.ink2, "Три попытки не вышли. Фото целы.")),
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
                        .label("Повторить")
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
                        .label("Не еда")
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
                                    .gap(px(6.))
                                    .child(text(l, BODY_M, p.ink, "Чек записан"))
                                    .child(tag(l, TagKind::Plain, None, "в калории не идёт")),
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
                    .gap(px(6.))
                    .child(
                        Btn::new(
                            ElementId::from((id.clone(), "open")),
                            BtnKind::Secondary,
                            BtnSize::S,
                        )
                        .label("Открыть")
                        .height(44.)
                        .on_click(handler(on, DraftAction::OpenReceipt)),
                    )
                    .child(
                        Btn::new(
                            ElementId::from((id.clone(), "ok")),
                            BtnKind::Tertiary,
                            BtnSize::S,
                        )
                        .label("Понятно")
                        .height(44.)
                        .on_click(handler(on, DraftAction::Dismiss)),
                    )
                    .child(div().flex_1())
                    .child(
                        Btn::new(
                            ElementId::from((id.clone(), "delete")),
                            BtnKind::DangerText,
                            BtnSize::S,
                        )
                        .label("Удалить")
                        .height(44.)
                        .pad_x(6.)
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
                            .child(text(l, BODY_M, p.ink, "Похоже, не еда"))
                            .child(text(l, CAPTION, p.ink2, format!("«{agent_text}»."))),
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
                        .label("Скрыть")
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
                        .label("Это еда")
                        .color(p.accent_ink)
                        .height(44.)
                        .on_click(handler(on, DraftAction::IsFood)),
                    ),
            )
            .into_any_element(),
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
    let tile = PhotoTile::new(d.photos.first().cloned().unwrap_or_default(), 72.)
        .radius(12.)
        .opacity(0.55);
    let tile = if d.photo_count > 1 {
        tile.chip(d.photo_count.to_string())
    } else {
        tile
    };
    shell(l, id)
        .role(Role::Group)
        .aria_label(format!("{}. ИИ считает", d.dateline()))
        .child(
            row().items_start().gap(px(12.)).child(tile).child(
                col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(overline(l, &d.dateline()))
                    .child(
                        row()
                            .gap(px(6.))
                            .child(super::spinner(
                                l,
                                ElementId::from((id.clone(), "spin")),
                                16.,
                                p.accent_ink,
                            ))
                            .child(text(l, ASIDE_S, p.ink2, status_line.to_string())),
                    )
                    .child(text(
                        l,
                        CAPTION,
                        p.ink3,
                        format!("ИИ считает · ≈{NBSP}{eta_s}{NBSP}с"),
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

fn ready_card(l: &Look, d: &Draft, on: &OnDraft, id: &ElementId) -> AnyElement {
    let p = l.p;
    let pr = d.proposal.as_ref().expect("ready_card needs a proposal");
    let multi = d.photos.len() >= 2;
    let mut tags: Vec<AnyElement> = Vec::new();
    if d.added_photos > 0 {
        tags.push(
            tag(
                l,
                TagKind::Accent,
                Some(Ic::Images),
                format!("+{}{NBSP}фото", d.added_photos),
            )
            .into_any_element(),
        );
    }
    if d.recounted {
        tags.push(tag(l, TagKind::Plain, Some(Ic::Sparkles), "ИИ пересчитал").into_any_element());
    }
    // Change tags («+1 фото», «ИИ пересчитал») take the confidence's place, as on the board; the «≈» of the
    // total still says how sure the number is.
    let conf = tags
        .is_empty()
        .then(|| confidence(l, pr.confidence).into_any_element());
    let title = text(l, H3, p.ink, pr.title.clone()).line_clamp(2);
    let edit = matches!(d.status, Status::Edit { .. });
    let stale = d.stale_before.is_some();
    let mut card = shell(l, id)
        .role(Role::Group)
        .aria_label(format!(
            "{}. {}. {} ккал. {}",
            d.dateline(),
            pr.title,
            fmt::int(pr.kcal),
            pr.confidence.word()
        ))
        .when(stale, |c| c.border_2().border_color(p.warn).p(px(11.)));
    if stale {
        card = card.child(
            row()
                .gap(px(8.))
                .px(px(10.))
                .py(px(8.))
                .rounded(px(12.))
                .bg(p.warn_tint)
                .child(icon(Ic::RefreshCw, 16., p.warn_ink))
                .child(text(l, LABEL, p.warn_ink, "Черновик обновился — проверь").flex_1()),
        );
    }
    if let Status::Edit {
        request,
        before_kcal,
        note,
        ..
    } = &d.status
    {
        card = card
            .child(single_head(
                d,
                l,
                56.,
                vec![],
                Some(text(l, BODY_M, p.ink, format!("«{request}»")).into_any_element()),
                1.0,
            ))
            .child(
                row()
                    .items_end()
                    .gap(px(10.))
                    .child(text(l, CAPTION, p.ink3, fmt::int(*before_kcal)).line_through())
                    .child(
                        row()
                            .items_end()
                            .child(text(l, NUM_M, p.ink, fmt::int(pr.kcal)))
                            .child(text(l, LABEL, p.ink2, "ккал").ml(px(4.))),
                    )
                    .child(text(l, CAPTION, p.ink3, note.clone())),
            );
    } else if multi {
        card = card
            .child(strip(d, 92.))
            .child(
                row()
                    .justify_between()
                    .gap(px(8.))
                    .child(overline(l, &d.dateline()))
                    .child(row().gap(px(6.)).children(tags).children(conf)),
            )
            .child(div().mt(px(-4.)).child(title));
    } else {
        let mut right = tags;
        right.extend(conf);
        card = card.child(single_head(
            d,
            l,
            if stale { 56. } else { 84. },
            right,
            Some(title.into_any_element()),
            1.0,
        ));
    }
    if !edit {
        if stale {
            let old = d.stale_before.unwrap_or_default();
            let approx = pr.approximate();
            let old_s = if approx {
                fmt::approx(old)
            } else {
                fmt::int(old)
            };
            let new_s = if approx {
                fmt::approx(pr.kcal)
            } else {
                fmt::int(pr.kcal)
            };
            card = card.child(
                row()
                    .items_end()
                    .gap(px(10.))
                    .child(text(l, CAPTION, p.ink3, old_s).line_through())
                    .child(
                        row()
                            .items_end()
                            .px(px(4.))
                            .rounded(px(6.))
                            .bg(p.warn_tint)
                            .child(text(l, NUM_M, p.ink, new_s))
                            .child(text(l, LABEL, p.ink2, "ккал").ml(px(4.))),
                    ),
            );
        } else {
            card = card
                .child(dish_lines(l, &pr.items, on, id))
                .children(totals(l, d));
        }
    }
    if !d.refinements.is_empty() && !edit {
        card = card.child(row().flex_wrap().gap(px(6.)).children(
            d.refinements.iter().take(3).enumerate().map(|(i, r)| {
                refinement_chip(
                    l,
                    ElementId::from((id.clone(), SharedString::from(format!("refine-{i}")))),
                    r,
                    handler(on, DraftAction::Refine(i)),
                )
                .relative()
                .child(marks::mark(format!("{}-refine-{i}", id_name(id))))
            }),
        ));
    }
    card = card.children(question_panel(l, d, on, id));
    if let Some(err) = &d.confirm_error {
        card = card.child(
            row()
                .items_start()
                .gap(px(6.))
                .child(
                    div()
                        .pt(px(1.))
                        .child(icon_w(Ic::CircleX, 16., 2.2, p.bad_ink)),
                )
                .child(text(l, CAPTION, p.bad_ink, err.clone()).flex_1()),
        );
    }
    let (confirm, second, secondary) = if edit {
        ("Сохранить правку", Some("Ещё"), DraftAction::EditMore)
    } else if d.confirm_error.is_some() {
        ("Повторить", Some("Поправить"), DraftAction::Correct)
    } else {
        ("Подтвердить", Some("Поправить"), DraftAction::Correct)
    };
    let primary = if edit {
        DraftAction::SaveEdit
    } else {
        DraftAction::Confirm
    };
    card = card.child(actions(l, confirm, second, on, id, primary, secondary));
    if let Some(at) = d.auto_confirm_at {
        card = card.child(
            row()
                .items_start()
                .gap(px(6.))
                .child(div().pt(px(1.)).child(icon(Ic::Clock, 15., p.ink3)))
                .child(
                    text(
                        l,
                        CAPTION,
                        p.ink3,
                        format!(
                            "Подтвердится само в{NBSP}{} · уверенный черновик",
                            at.sentence()
                        ),
                    )
                    .flex_1(),
                ),
        );
    }
    card.child(marks::mark(id_name(id))).into_any_element()
}

/// The draft row of «Сегодня»: `surface`, 1,5 px dashed `warn` frame, radius 16, padding 8 10; tile 44; the
/// caption «13:25 · черновик ждёт» in 13 Medium `warn_ink`; the title; «✓ ≈ 290» (tint S) or «Ответить».
pub fn day_draft_row(
    l: &Look,
    d: &crate::model::day::DayDraft,
    on_confirm: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    on_open: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    let p = l.p;
    let id = ElementId::Name(format!("day-draft-{}", d.id).into());
    let button = if d.needs_answer {
        Btn::new(
            ElementId::from((id.clone(), "answer")),
            BtnKind::Secondary,
            BtnSize::S,
        )
        .label("Ответить")
        .pad_x(12.)
        .mark(format!("today-draft-{}-answer", d.id))
        .on_click(on_open)
    } else {
        Btn::new(
            ElementId::from((id.clone(), "confirm")),
            BtnKind::Tint,
            BtnSize::S,
        )
        .label(d.kcal_text())
        .icon(Ic::Check)
        .pad_x(12.)
        .a11y(format!("Подтвердить: {}", d.title))
        .mark(format!("today-draft-{}-confirm", d.id))
        .on_click(on_confirm)
    };
    // A real 1,5 px border on the board (not an inset shadow): it adds to the padding.
    row()
        .id(id)
        .gap(px(12.))
        .px(px(10.))
        .py(px(8.))
        .bg(p.surface)
        .border(px(1.5))
        .border_dashed()
        .border_color(p.warn)
        .rounded(px(16.))
        .child(
            PhotoTile::new(d.photo.clone().unwrap_or_default(), 44.)
                .radius(10.)
                .opacity(0.92),
        )
        .child(
            col()
                .flex_1()
                .min_w_0()
                .child(text(l, CAPTION_M, p.warn_ink, d.caption()))
                .child(line(l, BODY_M, p.ink, d.title.clone())),
        )
        .child(button)
}
