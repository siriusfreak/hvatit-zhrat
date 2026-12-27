//! The design's mock for the capture, draft, meal and receipt screens (S16, S19–S22, S29, S30):
//!
//! - [`fill`] puts the mock data into the stores at a moment of the day (called by `MockStores::apply`);
//! - [`stage`] adds what one screen of the gallery shows beyond its moment (S16's corrected lunch, S20's
//!   recording at 0:06);
//! - [`answer`] is the part of the mock backend for these screens: it answers their intents the way the server
//!   would, closely enough to click through them on the desktop.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use gpui::App;

use super::store::{CaptureStore, Repeat};
use crate::{
    fmt::{self, Clock},
    mock::{Moment, TODAY},
    model::{
        Confidence, Macros, MealType,
        draft::{Draft, Item, Proposal, Status},
    },
    photo::mock_key,
    screens::{
        inbox::mock as inbox_mock,
        meal::mock as meal_mock,
        receipts::{
            mock as receipts_mock,
            model::{LineSource, Per100g, Receipt, ReceiptLine, ReceiptSource},
        },
    },
    shell::routes::ScreenId,
    stores::{Intent, Stores, VoiceFor, WeakStores},
};

/// The board's recording (S20): 0:06, «На ужин гречка с курицей, грамм двести, и огурец».
pub const S20_TRANSCRIPT: &str = "На ужин гречка с курицей, грамм двести, и огурец";
const S20_BARS: [f32; 31] = [
    6., 10., 16., 9., 22., 30., 18., 12., 26., 34., 20., 14., 8., 18., 28., 36., 24., 12., 8., 16.,
    26., 18., 10., 6., 14., 22., 30., 20., 12., 8., 6.,
];

/// The levels of the board's meter (bar heights 4–36 ↔ levels 0–1).
pub fn s20_levels() -> Vec<f32> {
    S20_BARS.iter().map(|h| (h - 4.) / 32.).collect()
}

/// A stand-in for the microphone on the desktop: a voice-like level from the wall clock.
fn synthetic_level(_: &App) -> f32 {
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.);
    let v = (t * 9.3).sin().abs() * (0.55 + 0.45 * (t * 2.1).cos()) + 0.08 * (t * 31.).sin();
    v.clamp(0., 1.) as f32
}

/// The mock data at `moment`.
pub fn fill(_moment: Moment, stores: &Stores, cx: &mut App) {
    stores
        .meals
        .update(cx, |m, cx| m.set_meals(meal_mock::meals(), cx));
    stores
        .receipts
        .update(cx, |r, cx| r.set_receipts(receipts_mock::receipts(), cx));
    stores.capture.update(cx, |c, cx| {
        c.repeat = Some(Repeat {
            meal_id: 90,
            when: "как вчера утром".into(),
            title: "Овсянка с черникой и кофе".into(),
            kcal: 376,
        });
        c.set_level_source(Rc::new(synthetic_level));
        c.stage_voice(None, cx);
        c.set_text(String::new(), cx);
        c.set_text_when(None, cx);
        c.set_detail(inbox_mock::LUNCH, inbox_mock::first_detail(), cx);
    });
}

/// What `screen` shows beyond its moment of the day (called by `mock::stage` after the moment is applied).
pub fn stage(screen: ScreenId, stores: &Stores, cx: &mut App) {
    match screen {
        ScreenId::S16 => {
            stores.inbox.update(cx, |s, cx| {
                s.drafts.retain(|d| d.id != inbox_mock::LUNCH);
                s.drafts.push(inbox_mock::lunch_corrected());
                s.open_count += 1;
                cx.notify();
            });
            stores.capture.update(cx, |c, cx| {
                c.set_detail(inbox_mock::LUNCH, inbox_mock::corrected_detail(), cx)
            });
        }
        // The board's sheet after two taps of «+»… at 100 g of turkey: «станет 100 г · 144 ккал».
        ScreenId::S22 => stores.meals.update(cx, |m, cx| {
            m.choosing = Some((
                crate::screens::meal::grams::GramsOf::Meal { meal: 3, item: 3 },
                100.,
            ));
            cx.notify();
        }),
        ScreenId::S20 => stores.capture.update(cx, |c, cx| {
            c.mic_primer_seen = true;
            c.stage_voice(
                Some(CaptureStore::staged(
                    VoiceFor::NewDraft,
                    6,
                    s20_levels(),
                    S20_TRANSCRIPT,
                )),
                cx,
            );
        }),
        _ => {}
    }
}

thread_local! {
    static NEXT_ID: Cell<i64> = const { Cell::new(500) };
    /// The EDIT drafts the mock AI made: draft id → (the meal, the meal as the edit leaves it).
    static EDITS: RefCell<HashMap<i64, (i64, crate::screens::meal::model::Meal)>> =
        RefCell::new(HashMap::new());
}

fn next_id() -> i64 {
    NEXT_ID.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    })
}

fn now_clock() -> Clock {
    let z = jiff::Zoned::now();
    Clock::hm(z.hour() as u16, z.minute() as u16)
}

fn after(ms: u64, cx: &mut App, f: impl FnOnce(&mut App) + 'static) {
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(Duration::from_millis(ms))
            .await;
        cx.update(f);
    })
    .detach();
}

/// A draft the AI is still looking at.
fn processing(id: i64, at: Clock, photo: Option<&str>, line: &str) -> Draft {
    Draft {
        id,
        version: 1,
        status: Status::Processing {
            status_line: line.into(),
            eta_s: 20,
        },
        day: TODAY,
        meal: MealType::of_hour(at.hour()),
        from: at,
        to: at,
        just_now: true,
        photos: photo.map(mock_key).into_iter().collect(),
        photo_count: u32::from(photo.is_some()),
        proposal: None,
        headline: None,
        refinements: vec![],
        question: None,
        auto_confirm_at: None,
        stale_before: None,
        added_photos: 0,
        recounted: false,
        confirm_error: None,
    }
}

/// Puts a new draft in the inbox and makes it ready after a moment, as the AI would.
fn new_draft(stores: &WeakStores, mut d: Draft, ready: Proposal, cx: &mut App) {
    let id = d.id;
    let _ = stores.inbox.update(cx, |s, cx| {
        d.day = s.today;
        s.drafts.push(d);
        cx.notify();
    });
    let stores = stores.clone();
    after(2500, cx, move |cx| {
        let _ = stores.inbox.update(cx, |s, cx| {
            if let Some(d) = s.drafts.iter_mut().find(|d| d.id == id) {
                d.status = Status::Ready;
                d.just_now = false;
                d.version += 1;
                d.proposal = Some(ready);
                s.open_count += 1;
            }
            cx.notify();
        });
    });
}

fn proposal(title: &str, items: Vec<Item>, confidence: Confidence, macros: Macros) -> Proposal {
    let kcal = items.iter().map(|i| i.kcal).sum();
    Proposal {
        title: title.into(),
        items,
        kcal,
        kcal_pm: (confidence != Confidence::High).then_some((kcal as f64 * 0.2).round() as i64),
        macros,
        confidence,
    }
}

/// The mock answer to a typed meal: one line the person can correct.
fn text_proposal(text: &str) -> Proposal {
    let mut title: String = fmt::capitalize(text.trim());
    if title.chars().count() > 60 {
        title = title.chars().take(59).collect::<String>() + "…";
    }
    proposal(
        &title,
        vec![Item::new("По описанию", 300., 420)],
        Confidence::Medium,
        Macros::new(20., 16., 48., 4.),
    )
}

/// How the mock AI takes a correction of a draft.
fn amend(stores: &WeakStores, id: i64, text: String, cx: &mut App) {
    let stores = stores.clone();
    after(1500, cx, move |cx| {
        let turkey = text.to_lowercase().contains("индейк");
        let mut reply = "Понял. Пересчитал по твоим словам — проверь строки.".to_string();
        let _ = stores.inbox.update(cx, |s, cx| {
            if let Some(d) = s.drafts.iter_mut().find(|d| d.id == id) {
                if turkey && id == inbox_mock::LUNCH {
                    *d = inbox_mock::lunch_corrected();
                    reply = inbox_mock::AI_TURKEY.into();
                } else {
                    d.version += 1;
                    d.recounted = true;
                }
                d.status = Status::Ready;
            }
            cx.notify();
        });
        let _ = stores
            .capture
            .update(cx, |c, cx| c.ai_replied(id, reply, cx));
    });
}

/// The EDIT draft of a saved meal: «Борща было меньше, полтарелки» halves the borscht.
fn edit_meal(stores: &WeakStores, meal_id: i64, text: String, cx: &mut App) {
    let Some(meal) = stores
        .meals
        .upgrade()
        .and_then(|m| m.read(cx).meal(meal_id).cloned())
    else {
        return;
    };
    let stores = stores.clone();
    after(1500, cx, move |cx| {
        let t = text.to_lowercase();
        let less = t.contains("меньше") || t.contains("полов") || t.contains("пол");
        let mut next = meal.clone();
        let mut note = "пересчитал по твоим словам".to_string();
        if less && let Some(first) = next.items.first() {
            let half = first.grams / 2.;
            note = format!(
                "{}: {} вместо {}",
                first
                    .name
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_lowercase(),
                fmt::grams(half),
                fmt::number(first.grams)
            );
            next = next.with_grams(0, half);
        }
        let id = next_id();
        let items = next
            .items
            .iter()
            .map(|i| Item::new(&i.name, i.grams, i.kcal_i()))
            .collect();
        let mut d = processing(id, meal.at, None, "");
        d.photos = meal.photos.clone();
        d.photo_count = meal.photos.len() as u32;
        d.just_now = false;
        d.meal = meal.meal;
        d.status = Status::Edit {
            meal_label: meal.label(),
            request: fmt::capitalize(text.trim()),
            before_kcal: meal.kcal(),
            note,
        };
        d.proposal = Some(proposal(&meal.title, items, meal.confidence, next.macros()));
        EDITS.with(|e| e.borrow_mut().insert(id, (meal_id, next)));
        let _ = stores.inbox.update(cx, |s, cx| {
            s.drafts.push(d);
            cx.notify();
        });
        let _ = stores
            .meals
            .update(cx, |m, cx| m.set_edit_draft(meal_id, Some(id), cx));
    });
}

/// `ConfirmDraft` of an EDIT draft: the server applies the edit to its meal and answers with the meal; the day
/// follows the new total and S21 drops the edit.
fn save_edit(stores: &WeakStores, draft: i64, cx: &mut App) {
    let Some((meal_id, meal)) = EDITS.with(|e| e.borrow_mut().remove(&draft)) else {
        return;
    };
    let kcal = meal.kcal();
    let _ = stores.meals.update(cx, |m, cx| {
        m.set_meal(meal, cx);
        m.set_edit_draft(meal_id, None, cx);
    });
    let _ = stores.today.update(cx, |t, cx| {
        if let Some(row) = t.day.meals.iter_mut().find(|r| r.id == meal_id) {
            t.day.plate.eaten += kcal - row.kcal;
            row.kcal = kcal;
        }
        cx.notify();
    });
}

/// A transcript as the mock server would make it, by what the recording was for.
fn transcript_for(purpose: VoiceFor) -> &'static str {
    match purpose {
        VoiceFor::NewDraft => S20_TRANSCRIPT,
        VoiceFor::Amend { .. } => inbox_mock::ME_TURKEY,
        VoiceFor::EditMeal { .. } => "Борща было меньше, полтарелки",
        VoiceFor::FixReceipts { .. } => "огурцы — это корнишоны",
    }
}

/// The mock answer to an intent of these screens; others are left alone. It runs after the update that sent the
/// intent (a store sends from inside its own update, and the answer reads that store).
pub fn answer(intent: Intent, stores: &WeakStores, cx: &mut App) {
    let stores = stores.clone();
    cx.defer(move |cx| answer_now(intent, &stores, cx));
}

fn answer_now(intent: Intent, stores: &WeakStores, cx: &mut App) {
    match intent {
        Intent::CapturePhoto | Intent::PickPhotos | Intent::CaptureReceipt => {
            let receipt = intent == Intent::CaptureReceipt;
            let stores = stores.clone();
            // The camera or the picker takes a moment; then the photo is on its way to the AI.
            after(800, cx, move |cx| {
                let id = next_id();
                let at = now_clock();
                if receipt {
                    let mut d = processing(id, at, Some("receipt"), "Читаю чек…");
                    d.photo_count = 1;
                    let _ = stores.inbox.update(cx, |s, cx| {
                        d.day = s.today;
                        s.drafts.push(d);
                        cx.notify();
                    });
                } else {
                    new_draft(
                        &stores,
                        processing(id, at, Some("eclair"), "Смотрю фото…"),
                        proposal(
                            "Эклер и чай с лимоном",
                            vec![
                                Item::new("Эклер", 80., 262),
                                Item::new("Чай с лимоном", 250., 28).ml(),
                            ],
                            Confidence::Medium,
                            Macros::new(4., 14., 33., 1.),
                        ),
                        cx,
                    );
                }
                let _ = stores.capture.update(cx, |c, cx| c.sent(cx));
            });
        }
        Intent::SubmitText { text, eaten_at } => {
            let at = eaten_at.map(|w| w.1).unwrap_or_else(now_clock);
            let id = next_id();
            let mut d = processing(id, at, None, "Читаю, что ты написал…");
            if let Some((day, _)) = eaten_at {
                d.day = day;
            }
            new_draft(stores, d, text_proposal(&text), cx);
        }
        Intent::RepeatMeal { .. } => {
            let id = next_id();
            new_draft(
                stores,
                processing(id, now_clock(), Some("oatmeal"), "Повторяю вчерашнее…"),
                proposal(
                    "Овсянка с черникой и кофе",
                    vec![
                        Item::new("Овсянка на молоке", 250., 230),
                        Item::new("Черника", 50., 29),
                        Item::new("Кофе с молоком", 200., 117).ml(),
                    ],
                    Confidence::High,
                    Macros::new(12., 9., 50., 5.),
                ),
                cx,
            );
        }
        Intent::StartVoice { purpose } => {
            // The live transcript of S20: a word at a time while the recording runs.
            if purpose == VoiceFor::NewDraft {
                let words: Vec<String> = S20_TRANSCRIPT.split(' ').map(String::from).collect();
                let stores = stores.clone();
                cx.spawn(async move |cx| {
                    for n in 1..=words.len() {
                        cx.background_executor()
                            .timer(Duration::from_millis(450))
                            .await;
                        let go_on = stores
                            .capture
                            .update(cx, |c, cx| {
                                let live = c.voice().is_some_and(|v| {
                                    v.phase == super::store::VoicePhase::Recording
                                });
                                if live {
                                    c.set_transcript(words[..n].join(" "), cx);
                                }
                                live
                            })
                            .unwrap_or(false);
                        if !go_on {
                            break;
                        }
                    }
                })
                .detach();
            }
        }
        Intent::StopVoice {
            purpose,
            send: true,
            text,
        } => {
            let stores = stores.clone();
            after(600, cx, move |cx| {
                let said = text.unwrap_or_else(|| transcript_for(purpose).to_string());
                let secs = stores
                    .capture
                    .upgrade()
                    .and_then(|c| c.read(cx).voice().map(|v| v.seconds.max(1)));
                match purpose {
                    VoiceFor::NewDraft => {
                        let id = next_id();
                        new_draft(
                            &stores,
                            processing(id, now_clock(), None, "Слушаю, что ты наговорил…"),
                            text_proposal(&said),
                            cx,
                        );
                    }
                    VoiceFor::Amend { id } => {
                        let version = stores
                            .inbox
                            .upgrade()
                            .and_then(|i| {
                                i.read(cx)
                                    .drafts
                                    .iter()
                                    .find(|d| d.id == id)
                                    .map(|d| d.version)
                            })
                            .unwrap_or_default();
                        let _ = stores
                            .capture
                            .update(cx, |c, cx| c.amend(id, version, said, secs, cx));
                    }
                    VoiceFor::EditMeal { id } => {
                        let _ = stores
                            .meals
                            .update(cx, |m, cx| m.edit_with_text(id, said, cx));
                    }
                    VoiceFor::FixReceipts { id } => {
                        let ids = match id {
                            Some(id) => vec![id],
                            None => stores
                                .receipts
                                .upgrade()
                                .map(|r| r.read(cx).receipts().iter().map(|r| r.id).collect())
                                .unwrap_or_default(),
                        };
                        let _ = stores
                            .receipts
                            .update(cx, |r, cx| r.fix_by_text(ids, said, cx));
                    }
                }
                let _ = stores.capture.update(cx, |c, cx| c.voice_done(cx));
            });
        }
        Intent::AmendDraft { id, text, .. } => amend(stores, id, text, cx),
        Intent::ConfirmDraft { id, .. } => save_edit(stores, id, cx),
        // S13 pulled down: `ListDrafts` answers with the list as it is (the mock has nothing new).
        Intent::Refresh => {
            let stores = stores.clone();
            after(700, cx, move |cx| {
                let _ = stores.inbox.update(cx, |s, cx| {
                    let (drafts, open) = (s.drafts.clone(), s.open_count);
                    s.set_drafts(drafts, open, cx);
                });
            });
        }
        Intent::EditMealWithText { id, text } => edit_meal(stores, id, text, cx),
        Intent::UpdateMealItems { id, .. } => {
            // The day follows the meal's new total.
            let Some(kcal) = stores
                .meals
                .upgrade()
                .and_then(|m| m.read(cx).meal(id).map(|m| m.kcal()))
            else {
                return;
            };
            let _ = stores.today.update(cx, |t, cx| {
                if let Some(row) = t.day.meals.iter_mut().find(|r| r.id == id) {
                    t.day.plate.eaten += kcal - row.kcal;
                    row.kcal = kcal;
                }
                cx.notify();
            });
        }
        Intent::UpdateMealTime { id, at, .. } => {
            let _ = stores.today.update(cx, |t, cx| {
                if let Some(row) = t.day.meals.iter_mut().find(|r| r.id == id) {
                    row.at = at;
                }
                cx.notify();
            });
        }
        Intent::LoadMeal { id } => {
            if let Some(m) = meal_mock::meals().into_iter().find(|m| m.id == id) {
                let _ = stores.meals.update(cx, |s, cx| s.set_meal(m, cx));
            }
        }
        Intent::LoadReceipts => {
            let _ = stores
                .receipts
                .update(cx, |r, cx| r.set_receipts(receipts_mock::receipts(), cx));
        }
        Intent::LoadReceipt { id } => {
            if let Some(r) = receipts_mock::receipts().into_iter().find(|r| r.id == id) {
                let _ = stores.receipts.update(cx, |s, cx| s.set_receipt(r, cx));
            }
        }
        Intent::FixReceiptsByText { text, .. } => {
            let stores = stores.clone();
            after(1000, cx, move |cx| {
                let pickles = text.to_lowercase().contains("корнишон");
                let _ = stores.receipts.update(cx, |r, cx| {
                    if pickles {
                        r.edit_line(
                            1,
                            4,
                            crate::screens::receipts::store::LineEdit {
                                name: Some("Корнишоны".into()),
                                not_food: false,
                                per_100g: Some(Per100g {
                                    kcal: 15.,
                                    protein: 0.8,
                                    fat: 0.1,
                                    carbs: 2.,
                                }),
                            },
                            cx,
                        );
                        r.fixed(
                            "Поправил 1 строку: «Огурцы мини» — корнишоны, 15 ккал на 100 г.",
                            cx,
                        );
                    } else {
                        r.fixed(
                            "Не нашёл, что поправить: напиши, какая строка и что в ней не так.",
                            cx,
                        );
                    }
                });
            });
        }
        Intent::AddReceipt => {
            // The document picker of the phone, here: a PDF arrives and is read into lines.
            let stores = stores.clone();
            after(800, cx, move |cx| {
                let line = |no: i32, raw: &str, name: &str, price: f64, kcal: f64| ReceiptLine {
                    no,
                    raw: raw.into(),
                    name: name.into(),
                    quantity: 1.,
                    unit: "шт",
                    price,
                    not_food: false,
                    per_100g: (kcal > 0.).then_some(Per100g {
                        kcal,
                        ..Per100g::default()
                    }),
                    source: if kcal > 0. {
                        LineSource::OpenFoodFacts
                    } else {
                        LineSource::Pending
                    },
                    was: None,
                };
                let lines = vec![
                    line(1, "Vollkornbrot", "Хлеб цельнозерновой", 1.49, 220.),
                    line(2, "Joghurt Natur", "Йогурт натуральный", 0.59, 61.),
                    line(3, "Äpfel", "Яблоки", 2.29, 52.),
                    line(4, "Linsen rot", "Чечевица красная", 1.79, 0.),
                ];
                let r = Receipt {
                    id: 900 + next_id(),
                    store: "Aldi".into(),
                    day: TODAY,
                    at: now_clock(),
                    total: 6.16,
                    currency: "EUR".into(),
                    source: ReceiptSource::Pdf,
                    photo: Some(mock_key("doc")),
                    note: None,
                    positions: lines.len() as u32,
                    lines,
                };
                let _ = stores.receipts.update(cx, |s, cx| {
                    s.set_receipt(r, cx);
                    s.fixed("Чек добавлен: Aldi, 4 позиции — КБЖУ ищу в базе.", cx);
                });
            });
        }
        _ => {}
    }
}
