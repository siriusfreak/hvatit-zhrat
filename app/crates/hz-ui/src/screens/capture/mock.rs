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
pub fn s20_transcript() -> &'static str {
    t!(
        "На ужин гречка с курицей, грамм двести, и огурец",
        "Buckwheat with chicken for dinner, about two hundred grams, and a cucumber"
    )
}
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
            when: t!("как вчера утром", "like yesterday morning").into(),
            title: t!(
                "Овсянка с черникой и кофе",
                "Oatmeal with blueberries and coffee"
            )
            .into(),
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
        ScreenId::S16b | ScreenId::S22b | ScreenId::S42 | ScreenId::S42b => {
            stores.inbox.update(cx, |s, cx| {
                s.drafts.retain(|d| d.id != inbox_mock::LUNCH);
                s.drafts.push(inbox_mock::lunch_instant());
                s.open_count += 1;
                cx.notify();
            });
            stores.meals.update(cx, |m, cx| {
                match screen {
                    // The sour cream by hand: its figures typed.
                    ScreenId::S22b => {
                        let of = crate::screens::meal::grams::GramsOf::Draft {
                            draft: inbox_mock::LUNCH,
                            item: 1,
                        };
                        m.choosing = Some((of, 50.));
                        m.open_by_hand = Some(of);
                    }
                    ScreenId::S42 => {
                        m.foods.query = String::new();
                        m.foods.foods = meal_mock::foods("");
                    }
                    // «Творог 5 %» picked: 150 g, as the last time.
                    ScreenId::S42b => {
                        m.new_item = meal_mock::foods("").into_iter().nth(2).map(|f| f.item());
                    }
                    _ => {}
                }
                cx.notify();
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
                    s20_transcript(),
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
    let z = jiff::ZonedDateTime::now();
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
        split_days: 0,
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
        refinement_patches: vec![],
        joins: vec![],
        can_undo: false,
        water: None,
    }
}

/// «Отдельно»: the joined photos leave the draft and become a draft of their own, which the AI looks at.
fn detach(stores: &WeakStores, id: i64, join_id: String, cx: &mut App) {
    let mut photos = vec![];
    let _ = stores.inbox.update(cx, |s, cx| {
        if let Some(d) = s.drafts.iter_mut().find(|d| d.id == id)
            && let Some(i) = d.joins.iter().position(|j| j.id == join_id)
        {
            let j = d.joins.remove(i);
            d.photos.retain(|p| !j.photos.contains(p));
            d.photo_count = d.photos.len() as u32;
            d.version += 1;
            photos = j.photos;
        }
        cx.notify();
    });
    if photos.is_empty() {
        return;
    }
    let mut d = processing(
        next_id(),
        now_clock(),
        None,
        t!("Смотрю фото…", "Looking at the photos…"),
    );
    d.photo_count = photos.len() as u32;
    d.photos = photos;
    let ready = proposal(
        t!("Чай с лимоном", "Tea with lemon"),
        vec![Item::new(t!("Чай с лимоном", "Tea with lemon"), 250., 30).ml()],
        Confidence::High,
        Macros::new(0., 0., 7., 0.),
    );
    new_draft(stores, d, ready, cx);
    let _ = stores.capture.update(cx, |c, cx| {
        c.tell(
            crate::icons::Ic::Images,
            t!(
                "Отделил фото — у них свой черновик",
                "Split off — the photos have a draft of their own"
            ),
            false,
            cx,
        )
    });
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
        raw: None,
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
        vec![Item::new(t!("По описанию", "As described"), 300., 420)],
        Confidence::Medium,
        Macros::new(20., 16., 48., 4.),
    )
}

/// How the mock AI takes a correction of a draft.
fn amend(stores: &WeakStores, id: i64, text: String, cx: &mut App) {
    let stores = stores.clone();
    after(1500, cx, move |cx| {
        let said = text.to_lowercase();
        let turkey = said.contains("индейк") || said.contains("turkey");
        let mut reply = t!(
            "Понял. Пересчитал по твоим словам — проверь строки.",
            "Got it. Recounted from your words — check the lines."
        )
        .to_string();
        let _ = stores.inbox.update(cx, |s, cx| {
            if let Some(d) = s.drafts.iter_mut().find(|d| d.id == id) {
                if turkey && id == inbox_mock::LUNCH {
                    let days = d.split_days;
                    *d = inbox_mock::lunch_corrected();
                    d.split_days = days;
                    reply = inbox_mock::ai_turkey().into();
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
        let less = ["меньше", "полов", "пол", "less", "half"]
            .iter()
            .any(|w| t.contains(w));
        let mut next = meal.clone();
        let mut note = t!("пересчитал по твоим словам", "recounted from your words").to_string();
        if less && let Some(first) = next.items.first() {
            let half = first.grams / 2.;
            let (what, now, was) = (
                first
                    .name
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_lowercase(),
                fmt::grams(half),
                fmt::number(first.grams),
            );
            note = tf!(
                "{what}: {now} вместо {was}",
                "{what}: {now} instead of {was}"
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
        VoiceFor::NewDraft => s20_transcript(),
        VoiceFor::Amend { .. } => inbox_mock::me_turkey(),
        VoiceFor::EditMeal { .. } => t!(
            "Борща было меньше, полтарелки",
            "There was less borscht, half a bowl"
        ),
        VoiceFor::FixReceipts { .. } => {
            t!("огурцы — это корнишоны", "the cucumbers are gherkins")
        }
        VoiceFor::Recipe => crate::screens::recipe::mock::pantry(),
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
                    let mut d = processing(
                        id,
                        at,
                        Some("receipt"),
                        t!("Читаю чек…", "Reading the receipt…"),
                    );
                    d.photo_count = 1;
                    let _ = stores.inbox.update(cx, |s, cx| {
                        d.day = s.today;
                        s.drafts.push(d);
                        cx.notify();
                    });
                } else {
                    new_draft(
                        &stores,
                        processing(
                            id,
                            at,
                            Some("eclair"),
                            t!("Смотрю фото…", "Looking at the photo…"),
                        ),
                        proposal(
                            t!("Эклер и чай с лимоном", "Eclair and tea with lemon"),
                            vec![
                                Item::new(t!("Эклер", "Eclair"), 80., 262),
                                Item::new(t!("Чай с лимоном", "Tea with lemon"), 250., 28).ml(),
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
            let mut d = processing(
                id,
                at,
                None,
                t!("Читаю, что ты написал…", "Reading what you wrote…"),
            );
            if let Some((day, _)) = eaten_at {
                d.day = day;
            }
            new_draft(stores, d, text_proposal(&text), cx);
        }
        Intent::RepeatMeal { .. } => {
            let id = next_id();
            new_draft(
                stores,
                processing(
                    id,
                    now_clock(),
                    Some("oatmeal"),
                    t!("Повторяю вчерашнее…", "Repeating yesterday's meal…"),
                ),
                proposal(
                    t!(
                        "Овсянка с черникой и кофе",
                        "Oatmeal with blueberries and coffee"
                    ),
                    vec![
                        Item::new(t!("Овсянка на молоке", "Oatmeal with milk"), 250., 230),
                        Item::new(t!("Черника", "Blueberries"), 50., 29),
                        Item::new(t!("Кофе с молоком", "Coffee with milk"), 200., 117).ml(),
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
                let words: Vec<String> = s20_transcript().split(' ').map(String::from).collect();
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
                            processing(
                                id,
                                now_clock(),
                                None,
                                t!("Слушаю, что ты наговорил…", "Listening to what you said…"),
                            ),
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
                    VoiceFor::Recipe => {
                        let _ = stores.recipe.update(cx, |r, cx| r.say(&said, secs, cx));
                    }
                }
                let _ = stores.capture.update(cx, |c, cx| c.voice_done(cx));
            });
        }
        Intent::AmendDraft { id, text, .. } => amend(stores, id, text, cx),
        // ADR-0004: the server applies the edit at once (version + 1).
        Intent::EditDraft { op, .. } => {
            let stores = stores.clone();
            after(350, cx, move |cx| {
                let _ = stores.inbox.update(cx, |s, cx| s.edit_commit(op, cx));
            });
        }
        Intent::DetachPhotos { id, join_id } => detach(stores, id, join_id, cx),
        Intent::SearchFoods { query, seq } => {
            let stores = stores.clone();
            after(250, cx, move |cx| {
                let found = meal_mock::foods(&query);
                let _ = stores
                    .meals
                    .update(cx, |m, cx| m.set_foods(seq, Ok(found), cx));
            });
        }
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
                let said = text.to_lowercase();
                let pickles = said.contains("корнишон") || said.contains("gherkin");
                let _ = stores.receipts.update(cx, |r, cx| {
                    if pickles {
                        r.edit_line(
                            1,
                            4,
                            crate::screens::receipts::store::LineEdit {
                                name: Some(t!("Корнишоны", "Gherkins").into()),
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
                            t!(
                                "Поправил 1 строку: «Огурцы мини» — корнишоны, 15 ккал на 100 г.",
                                "Fixed 1 line: “Mini cucumbers” are gherkins, 15 kcal per 100 g."
                            ),
                            cx,
                        );
                    } else {
                        r.fixed(
                            t!(
                                "Не нашёл, что поправить: напиши, какая строка и что в ней не так.",
                                "Found nothing to fix: say which line and what's wrong with it."
                            ),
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
                    unit: t!("шт", "pc"),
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
                    line(
                        1,
                        "Vollkornbrot",
                        t!("Хлеб цельнозерновой", "Whole-grain bread"),
                        1.49,
                        220.,
                    ),
                    line(
                        2,
                        "Joghurt Natur",
                        t!("Йогурт натуральный", "Plain yogurt"),
                        0.59,
                        61.,
                    ),
                    line(3, "Äpfel", t!("Яблоки", "Apples"), 2.29, 52.),
                    line(
                        4,
                        "Linsen rot",
                        t!("Чечевица красная", "Red lentils"),
                        1.79,
                        0.,
                    ),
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
                    s.fixed(
                        t!(
                            "Чек добавлен: Aldi, 4 позиции — КБЖУ ищу в базе.",
                            "Receipt added: Aldi, 4 items — looking up nutrition."
                        ),
                        cx,
                    );
                });
            });
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, with_locale};

    fn cyrillic(s: &str) -> bool {
        s.chars().any(|c| matches!(c, 'А'..='я' | 'Ё' | 'ё'))
    }

    #[test]
    fn the_mock_speaks_both_languages() {
        let purposes = [
            VoiceFor::NewDraft,
            VoiceFor::Amend {
                id: inbox_mock::LUNCH,
            },
            VoiceFor::EditMeal { id: 3 },
            VoiceFor::FixReceipts { id: None },
            VoiceFor::Recipe,
        ];
        with_locale(Locale::En, || {
            for p in purposes {
                assert!(!cyrillic(transcript_for(p)), "{p:?}");
            }
            let pr = text_proposal("two eggs and toast");
            assert_eq!(pr.title, "Two eggs and toast");
            assert_eq!(pr.items[0].name, "As described");
        });
        with_locale(Locale::Ru, || {
            for p in purposes {
                assert!(cyrillic(transcript_for(p)), "{p:?}");
            }
            assert_eq!(text_proposal("x").items[0].name, "По описанию");
        });
    }
}
