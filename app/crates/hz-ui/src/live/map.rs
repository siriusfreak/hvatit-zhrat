//! The API's messages (`hz_core::pb`) as the screens' view-models: thin, pure functions, each told the device
//! zone and the moment it maps for. Server texts lose their emoji on the way (DESIGN.md §1: none of the four fonts
//! has them).

use std::collections::{BTreeMap, HashMap};

use gpui::SharedString;
use hz_core::{
    pb,
    time::{date_from_proto, opt_ms, timestamp},
};
use jiff::{civil::Date, tz::TimeZone};

use crate::{
    fmt::{self, Clock},
    model::{
        Confidence, Macros, MealType,
        charts::{BarState, CaloriesChart, DayBar, WeightChart},
        day::{
            Announcement, DayDraft, Formula, MacroKind, MacroMeter, MealRow, Movement, Plate,
            Today, Water,
        },
        draft::{Draft, DraftWater, Instant, Item, Join, Proposal, Question, Status},
    },
    screens::{
        bank::model::{self as bank_model, ActivityKind, Bank, BankDay, Credit, CreditSource},
        charts::model::{Period, Report, fit_ticks, weight_ticks},
        history::model::{CarryNote, DaySummary, PastDay, short_label},
        meal::model::{ItemSource, Meal, MealItem, MealWater},
        receipts::model::{LineSource, Per100g, Receipt, ReceiptLine, ReceiptSource, money},
        settings::model as account,
        today::carry::CarryOffer,
        water::model::{WaterEntry, WaterSource, manual_title},
    },
};

/// The plot width of the calories chart (326 − the 40 gutter), the ticks are fitted to.
const PLOT_W: f32 = 286.;
const KCAL_PER_KG: f64 = 7700.;

// ---------------------------------------------------------------- small pieces

/// A server text without emoji and their joiners, trimmed («🔍 Распознаю фото (1/1)…» → «Распознаю фото (1/1)…»).
pub fn clean(s: &str) -> String {
    let kept: String = s
        .chars()
        .filter(|c| {
            let u = *c as u32;
            !((0x1F000..=0x1FAFF).contains(&u)
                || (0x2600..=0x27BF).contains(&u)
                || (0x2B00..=0x2BFF).contains(&u)
                || (0xFE00..=0xFE0F).contains(&u)
                || u == 0x200D
                || u == 0x20E3)
        })
        .collect();
    let mut out = String::with_capacity(kept.len());
    let mut space = false;
    for c in kept.trim().chars() {
        if c == ' ' {
            if !space {
                out.push(c);
            }
            space = true;
        } else {
            out.push(c);
            space = false;
        }
    }
    out
}

/// The local day and time of day of an instant.
pub fn local(ms: i64, tz: &TimeZone) -> (Date, Clock) {
    let z = timestamp(ms).to_zoned_datetime(tz.clone());
    (z.date(), Clock::hm(z.hour() as u16, z.minute() as u16))
}

/// The instant of a local day and time (the first one, on a DST change).
pub fn instant(day: Date, at: Clock, tz: &TimeZone) -> Option<i64> {
    day.at(at.hour() as i8, at.minute() as i8, 0, 0)
        .to_zoned_datetime(tz.clone())
        .ok()
        .map(|z| z.timestamp().as_millisecond())
}

fn round(v: f64) -> i64 {
    v.round() as i64
}

pub fn confidence(c: i32) -> Confidence {
    match pb::Confidence::try_from(c).unwrap_or(pb::Confidence::Unspecified) {
        pb::Confidence::High => Confidence::High,
        pb::Confidence::Low => Confidence::Low,
        _ => Confidence::Medium,
    }
}

pub fn meal_type(t: i32) -> Option<MealType> {
    match pb::MealType::try_from(t).ok()? {
        pb::MealType::Breakfast => Some(MealType::Breakfast),
        pb::MealType::Lunch => Some(MealType::Lunch),
        pb::MealType::Dinner => Some(MealType::Dinner),
        pb::MealType::Snack => Some(MealType::Snack),
        pb::MealType::Unspecified => None,
    }
}

fn macros(m: Option<&pb::Macros>) -> Macros {
    m.map(|m| Macros::new(m.protein_g, m.fat_g, m.carbs_g, m.fiber_g))
        .unwrap_or_default()
}

fn kcal_of(m: Option<&pb::Macros>) -> f64 {
    m.map(|m| m.kcal).unwrap_or(0.)
}

/// Drinks are measured in millilitres on the cards («Чай с лимоном · 250 мл»).
fn unit_of(name: &str) -> &'static str {
    let n = name.to_lowercase();
    // The names come from the server in the person's language: both lists.
    const DRINKS: [&str; 30] = [
        "чай",
        "кофе",
        "капучино",
        "латте",
        "американо",
        "эспрессо",
        "какао",
        "сок",
        "компот",
        "морс",
        "кефир",
        "молоко",
        "вода",
        "лимонад",
        "tea",
        "coffee",
        "cappuccino",
        "latte",
        "americano",
        "espresso",
        "cocoa",
        "juice",
        "compote",
        "kefir",
        "milk",
        "water",
        "lemonade",
        "soda",
        "smoothie",
        "kombucha",
    ];
    let first = n
        .split(|c: char| !c.is_alphabetic())
        .find(|w| !w.is_empty())
        .unwrap_or("");
    if DRINKS.contains(&first) {
        fmt::units::ml()
    } else {
        fmt::units::g()
    }
}

/// «±90» of an approximate total: a fifth of it for «примерно», a third for «наугад», in tens.
fn spread(kcal: i64, c: Confidence) -> Option<i64> {
    let k = match c {
        Confidence::High => return None,
        Confidence::Medium => 0.2,
        Confidence::Low => 0.35,
    };
    Some(((kcal as f64 * k / 10.).round() as i64 * 10).max(10))
}

fn meal_word_of(m: &pb::Meal, tz: &TimeZone) -> MealType {
    meal_type(m.meal_type).unwrap_or_else(|| {
        let (_, at) = local(opt_ms(&m.eaten_at).unwrap_or(0), tz);
        MealType::of_hour(at.hour())
    })
}

// ---------------------------------------------------------------- drafts

/// What a draft is mapped with.
pub struct DraftCtx<'a> {
    pub tz: &'a TimeZone,
    pub now_ms: i64,
    /// `Me.auto_confirm_hours`: «Подтвердится само в 19:05» for confident drafts.
    pub auto_confirm_hours: u32,
    /// The device's median AI time («ИИ считает · ≈ 40 с»).
    pub eta_s: u32,
}

pub fn proposal(m: &pb::Meal) -> Proposal {
    let mut m = m.clone();
    hz_core::patch::ensure_keys(&mut m);
    let conf = confidence(m.confidence);
    let kcal = round(kcal_of(m.totals.as_ref()));
    Proposal {
        title: clean(&m.description),
        items: m
            .items
            .iter()
            .map(|i| {
                let mut it = Item::new(&clean(&i.name), i.grams, round(kcal_of(i.macros.as_ref())));
                it.unit = unit_of(&i.name);
                it.key = i.key.clone();
                it.kcal_exact = kcal_of(i.macros.as_ref());
                it.macros = macros(i.macros.as_ref());
                it.source = item_source(i.source);
                it
            })
            .collect(),
        kcal,
        kcal_pm: spread(kcal, conf),
        macros: macros(m.totals.as_ref()),
        confidence: conf,
        raw: Some(m),
    }
}

/// The instant patches of chips or answers (ADR-0004): those with an id; the rest ask the AI. An old server
/// sends none: every chip asks the AI.
pub fn instants(patches: &[pb::DraftPatch], n: usize) -> Vec<Option<Instant>> {
    if patches.len() != n {
        return vec![];
    }
    patches
        .iter()
        .map(|p| {
            (!p.id.is_empty()).then(|| Instant {
                patch: p.clone(),
                kcal_after: round(kcal_of(p.totals.as_ref())),
            })
        })
        .collect()
}

fn question(q: &pb::DraftQuestion) -> Question {
    Question {
        text: clean(&q.text),
        options: q.options.iter().map(|o| clean(o)).collect(),
        default_option: usize::try_from(q.default_option)
            .ok()
            .filter(|i| *i < q.options.len()),
        chosen: None,
        option_patches: instants(&q.option_patches, q.options.len()),
    }
}

/// The first sentence of a text, as a card's title («Что в кружке?»).
fn first_sentence(s: &str) -> String {
    let s = clean(s);
    let end = s
        .char_indices()
        .find(|(_, c)| matches!(c, '.' | '?' | '!'))
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(s.len());
    s[..end].trim().to_string()
}

/// A draft as the inbox shows it; None for the closed ones (CONFIRMED, REJECTED), which leave the inbox.
pub fn draft(d: &pb::Draft, c: &DraftCtx) -> Option<Draft> {
    use pb::DraftStatus as S;
    let st = S::try_from(d.status).unwrap_or(S::Unspecified);
    if matches!(st, S::Confirmed | S::Rejected | S::Unspecified) {
        return None;
    }
    let created = opt_ms(&d.created_at).unwrap_or(c.now_ms);
    let eaten = d.proposal.as_ref().and_then(|m| opt_ms(&m.eaten_at));
    let first = opt_ms(&d.captured_from).or(eaten).unwrap_or(created);
    let last = opt_ms(&d.captured_to).unwrap_or(first).max(first);
    let (day, from) = local(first, c.tz);
    let (last_day, mut to) = local(last, c.tz);
    if last_day != day {
        to = from;
    }
    let edit = d.edit_meal_id != 0 || d.origin == pb::DraftOrigin::Edit as i32;
    let meal = d
        .proposal
        .as_ref()
        .and_then(|m| meal_type(m.meal_type))
        .or_else(|| d.edit_before.as_ref().map(|m| meal_word_of(m, c.tz)))
        .unwrap_or_else(|| MealType::of_hour(from.hour()));
    let mut photos: Vec<SharedString> = d.photos.iter().map(|p| p.key.clone().into()).collect();
    if photos.is_empty()
        && let Some(m) = &d.edit_before
    {
        photos = m.photos.iter().map(|p| p.key.clone().into()).collect();
    }
    let has_proposal = d.proposal.is_some();
    let status = match st {
        S::Queued => Status::Queued,
        S::Processing => Status::Processing {
            status_line: {
                let l = clean(&d.status_line);
                if l.is_empty() {
                    t!("Смотрю фото…", "Looking at the photos…").into()
                } else {
                    l
                }
            },
            eta_s: c.eta_s,
        },
        S::Ready if edit => {
            let before = d.edit_before.as_ref();
            Status::Edit {
                meal_label: before
                    .map(|m| {
                        let (_, at) = local(opt_ms(&m.eaten_at).unwrap_or(first), c.tz);
                        format!("{} {}", meal_word_of(m, c.tz).word(), at.list())
                    })
                    .unwrap_or_else(|| meal.word().to_string()),
                request: fmt::capitalize(&clean(&d.caption)),
                before_kcal: before
                    .map(|m| round(kcal_of(m.totals.as_ref())))
                    .unwrap_or(0),
                note: clean(&d.agent_text),
            }
        }
        S::Ready => Status::Ready,
        S::NeedsAnswer => Status::NeedsAnswer,
        S::Receipt => {
            let r = d.receipt.as_ref();
            let when = r
                .and_then(|r| opt_ms(&r.purchased_at))
                .map(|ms| {
                    let (rd, at) = local(ms, c.tz);
                    let today = local(c.now_ms, c.tz).0;
                    format!("{}, {}", fmt::day_label(rd, today), at.list())
                })
                .unwrap_or_default();
            Status::Receipt {
                store: r
                    .map(|r| clean(&r.store))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| t!("Чек", "Receipt").into()),
                positions: r.map(|r| r.items.len() as u32).unwrap_or(0),
                total: r
                    .filter(|r| r.total > 0.)
                    .map(|r| money(r.total, &r.currency))
                    .unwrap_or_default(),
                when,
            }
        }
        S::NotFood => Status::NotFood {
            agent_text: clean(&d.agent_text),
        },
        S::Failed => Status::Failed,
        S::Confirmed | S::Rejected | S::Unspecified => return None,
    };
    let headline = (st == S::NeedsAnswer).then(|| {
        // Which meal it is: the person's own words, when there are any; the question stands under them anyway.
        let words = fmt::capitalize(&clean(&d.caption));
        if !words.is_empty() {
            return words;
        }
        let from_ai = first_sentence(&d.agent_text);
        let q = d.question.as_ref().map(|q| first_sentence(&q.text));
        match (from_ai, q) {
            (a, _) if !a.is_empty() && a.chars().count() <= 60 => a,
            (_, Some(q)) if !q.is_empty() && q.chars().count() <= 60 => q,
            _ => t!("Нужен ответ", "Needs an answer").into(),
        }
    });
    let auto_confirm_at = (c.auto_confirm_hours > 0 && d.confident && st == S::Ready).then(|| {
        let base = opt_ms(&d.updated_at).unwrap_or(created);
        local(base + c.auto_confirm_hours as i64 * 3_600_000, c.tz).1
    });
    let assistant_turns = d.thread.iter().filter(|t| t.role == "assistant").count();
    Some(Draft {
        id: d.id,
        version: d.version,
        status,
        day,
        meal,
        from,
        to,
        // «только что»: the photos (or the words) are less than 2 minutes old.
        just_now: c.now_ms - last < 2 * 60_000,
        split_days: d.split_days.clamp(0, 14) as u32,
        photo_count: photos.len() as u32,
        photos,
        // NEEDS_ANSWER has no kcal and no «Записать»; a re-run keeps the proposal for S16's faded items.
        proposal: (has_proposal && st != S::NeedsAnswer)
            .then(|| d.proposal.as_ref().map(proposal))
            .flatten(),
        headline,
        refinements: d.refinements.iter().take(3).map(|r| clean(r)).collect(),
        refinement_patches: {
            let mut v = instants(&d.refinement_patches, d.refinements.len());
            v.truncate(3);
            v
        },
        question: d.question.as_ref().map(question),
        auto_confirm_at,
        stale_before: None,
        added_photos: 0,
        recounted: assistant_turns >= 2,
        confirm_error: None,
        joins: d
            .joins
            .iter()
            .map(|j| Join {
                id: j.client_group_id.clone(),
                photos: j.photo_keys.iter().map(|k| k.clone().into()).collect(),
                at: opt_ms(&j.at).map(|ms| local(ms, c.tz).1),
            })
            .collect(),
        can_undo: d.can_undo,
        water: d.water.as_ref().map(|w| DraftWater {
            container_id: w.container_id,
            name: clean(&w.container_name),
            ml: w.ml,
            water_only: w.water_only,
        }),
    })
}

/// A draft whose time the person changed («Изменить время»: `ConfirmDraft.eaten_at` will carry it): its card
/// dates it there, in the day of that time (its meal type too, when the AI named none).
pub fn with_eaten_at(mut d: Draft, src: &pb::Draft, at_ms: i64, tz: &TimeZone) -> Draft {
    let (day, at) = local(at_ms, tz);
    d.day = day;
    d.from = at;
    d.to = at;
    d.just_now = false;
    let typed = src
        .proposal
        .as_ref()
        .and_then(|m| meal_type(m.meal_type))
        .is_some();
    if !typed && !(src.edit_meal_id != 0 || src.origin == pb::DraftOrigin::Edit as i32) {
        d.meal = MealType::of_hour(at.hour());
    }
    d
}

/// `GetRecipeContext` (and the remainder of `SuggestRecipe`): today's remainder rounded, the purchases cleaned.
pub fn recipe_context(
    remaining: Option<&pb::Macros>,
    purchases: &[String],
    targets_set: bool,
) -> crate::screens::recipe::model::RecipeContext {
    let m = remaining.cloned().unwrap_or_default();
    crate::screens::recipe::model::RecipeContext {
        targets_set,
        kcal: round(m.kcal),
        protein: round(m.protein_g),
        fat: round(m.fat_g),
        carbs: round(m.carbs_g),
        fiber: round(m.fiber_g),
        purchases: purchases
            .iter()
            .map(|p| clean(p))
            .filter(|p| !p.is_empty())
            .collect(),
    }
}

/// A failed read as the screens show it (§9.19): offline or the server's words.
pub fn load_error(e: &hz_core::api::ApiError) -> crate::stores::LoadError {
    crate::stores::LoadError {
        message: if e.is_offline() {
            t!(
                "Нет связи — не загрузилось. Проверь интернет или VPN.",
                "No connection — it didn't load. Check your internet or VPN."
            )
            .into()
        } else {
            e.message.clone()
        },
        offline: e.is_offline(),
    }
}

/// The rows of «Сегодня» (§9.13): today's open drafts (READY with a proposal, NEEDS_ANSWER) in time order; the
/// screen shows two and counts the rest. A draft spread over days is here with today's share.
pub fn day_drafts(drafts: &[Draft], today: Date) -> Vec<DayDraft> {
    let mut v: Vec<DayDraft> = drafts
        .iter()
        .filter(|d| d.day == today && d.id > 0)
        .filter_map(|d| {
            let needs = d.status == Status::NeedsAnswer;
            let ready = d.status == Status::Ready && d.proposal.is_some();
            let days = d.split_days.max(1);
            (needs || ready).then(|| DayDraft {
                id: d.id,
                version: d.version,
                meal: d.meal,
                at: d.from,
                title: d
                    .proposal
                    .as_ref()
                    .map(|p| p.title.clone())
                    .or_else(|| d.headline.clone())
                    .unwrap_or_default(),
                kcal: d.proposal.as_ref().map(|p| d.share(p.kcal)).unwrap_or(0),
                approximate: d.proposal.as_ref().is_some_and(|p| p.approximate()),
                needs_answer: needs,
                photo: d.photos.first().cloned(),
                days,
                macros: d.proposal.as_ref().map_or_else(Default::default, |p| {
                    let part = |v: f64| v / days as f64;
                    crate::model::Macros {
                        protein: part(p.macros.protein),
                        fat: part(p.macros.fat),
                        carbs: part(p.macros.carbs),
                        fiber: part(p.macros.fiber),
                    }
                }),
            })
        })
        .collect();
    v.sort_by_key(|d| (d.at, d.id));
    v
}

/// S16's thread (`Draft.thread`): the person's turns and the AI's, in order; `voice` names the texts that were
/// said aloud (seconds), for «голосом · 0:03».
pub fn thread(
    d: &pb::Draft,
    voice: &HashMap<String, u32>,
) -> Vec<crate::screens::capture::store::Turn> {
    use crate::screens::capture::store::Turn;
    d.thread
        .iter()
        .filter(|t| !t.text.trim().is_empty())
        .map(|t| {
            let text = clean(&t.text);
            if t.role == "assistant" {
                Turn::Ai { text }
            } else {
                Turn::Me {
                    voice_secs: voice.get(&text).copied(),
                    text,
                }
            }
        })
        .collect()
}

// ---------------------------------------------------------------- the day

/// What a day is mapped with.
pub struct DayCtx<'a> {
    pub tz: &'a TimeZone,
    pub today: Date,
    /// The avatar's letter.
    pub letter: String,
    /// The bank's split of today's correction: (the cut of carries and spreads, the credits of workouts), when
    /// the bank was read; otherwise the net correction stands as the bank's.
    pub split: Option<(i64, Vec<(String, i64)>)>,
}

/// «сб, 26 декабря».
pub fn date_label(d: Date, today: Date) -> String {
    format!(
        "{}, {}",
        fmt::weekday_short(d.weekday()),
        fmt::date_long(d, today.year())
    )
}

pub fn plate(day: &pb::Day) -> Plate {
    let t = day.targets.unwrap_or_default();
    let eaten = round(kcal_of(day.totals.as_ref()));
    if !day.targets_set || t.base_kcal <= 0 {
        return Plate {
            base: 0,
            effective: 0,
            eaten,
        };
    }
    Plate {
        base: t.base_kcal as i64,
        effective: t.effective_kcal as i64,
        eaten,
    }
}

pub fn meal_row(m: &pb::Meal, tz: &TimeZone) -> MealRow {
    let (_, at) = local(opt_ms(&m.eaten_at).unwrap_or(0), tz);
    MealRow {
        id: m.id,
        title: clean(&m.description),
        at,
        meal: meal_word_of(m, tz),
        kcal: round(kcal_of(m.totals.as_ref())),
        photo: m.photos.first().map(|p| p.key.clone().into()),
    }
}

/// «Прогулка 25 мин» of a workout.
pub fn workout_title(kind: &str, minutes: i32) -> String {
    let word = bank_model::credit_word(kind).0;
    format!(
        "{} {}",
        fmt::capitalize(word),
        bank_model::duration(minutes.max(0) as u32)
    )
}

fn is_health(source: i32) -> bool {
    matches!(
        pb::DataSource::try_from(source),
        Ok(pb::DataSource::AppleHealth | pb::DataSource::HealthConnect)
    )
}

/// «Сегодня» from `GetDay`. The open drafts, the announcement and the carry offer come from elsewhere.
pub fn today(day: &pb::Day, c: &DayCtx) -> Today {
    let date = day
        .date
        .as_ref()
        .and_then(date_from_proto)
        .unwrap_or(c.today);
    let t = day.targets.unwrap_or_default();
    let plate = plate(day);
    let formula = (plate.base > 0).then(|| {
        let (bank_cut, credits) = c
            .split
            .clone()
            .unwrap_or((plate.base - plate.effective, vec![]));
        Formula {
            base: plate.base,
            bank_cut,
            credits,
            result: plate.effective,
        }
    });
    let totals = macros(day.totals.as_ref());
    let pace = day.day_progress.clamp(0., 1.);
    let macro_meters = if plate.base > 0 {
        vec![
            MacroMeter::new(MacroKind::Protein, totals.protein, t.protein_g as f64, pace),
            MacroMeter::new(MacroKind::Fat, totals.fat, t.fat_g as f64, pace),
            MacroMeter::new(MacroKind::Carbs, totals.carbs, t.carbs_g as f64, pace),
            MacroMeter::new(MacroKind::Fiber, totals.fiber, t.fiber_g as f64, pace),
        ]
    } else {
        vec![]
    };
    let credit = day
        .activities
        .iter()
        .filter(|a| a.credited_kcal > 0)
        .max_by_key(|a| opt_ms(&a.done_at).unwrap_or(0));
    let movement = (day.steps > 0 || credit.is_some()).then(|| {
        let source = match credit {
            Some(a) if is_health(a.source) => {
                let (_, at) = local(opt_ms(&a.done_at).unwrap_or(0), c.tz);
                tf!("из Здоровья, {}", "from Health, {}", at.list())
            }
            Some(a) => {
                let (_, at) = local(opt_ms(&a.done_at).unwrap_or(0), c.tz);
                tf!("вручную, {}", "manual, {}", at.list())
            }
            None => t!("из Здоровья", "from Health").into(),
        };
        Movement {
            steps: day.steps as i64,
            credit: credit.map(|a| (workout_title(&a.kind, a.minutes), a.credited_kcal as i64)),
            source,
        }
    });
    let mut meals: Vec<MealRow> = day.meals.iter().map(|m| meal_row(m, c.tz)).collect();
    meals.sort_by_key(|m| (m.at, m.id));
    Today {
        date_label: date_label(date, c.today),
        letter: c.letter.clone(),
        announcement: None,
        plate,
        formula,
        drafts: vec![],
        more_drafts: 0,
        macros: macro_meters,
        water: Water {
            ml: day.water_ml as i64,
            // The bot's goal without a known weight (`WaterGoalML`): 2 l.
            goal_ml: if t.water_ml > 0 {
                t.water_ml as i64
            } else {
                account::water_goal(0.)
            },
        },
        movement,
        meals,
        day_progress: pace,
    }
}

/// The empty «Сегодня» of `date` (before anything arrived).
pub fn empty_today(date: Date, letter: &str) -> Today {
    Today {
        date_label: date_label(date, date),
        letter: letter.to_string(),
        announcement: None,
        plate: Plate {
            base: 0,
            effective: 0,
            eaten: 0,
        },
        formula: None,
        drafts: vec![],
        more_drafts: 0,
        macros: vec![],
        water: Water { ml: 0, goal_ml: 0 },
        movement: None,
        meals: vec![],
        day_progress: 0.,
    }
}

pub fn announcement(a: &pb::Announcement) -> Announcement {
    Announcement {
        id: a.id,
        text: clean(&a.text),
    }
}

/// `GetDay.carry_offer` (only a plan that can be carried).
pub fn carry_offer(p: &pb::CarryPlan) -> Option<CarryOffer> {
    if p.skip != pb::CarrySkip::Unspecified as i32 || p.amount_kcal == 0 {
        return None;
    }
    Some(CarryOffer {
        date: p.source_date.as_ref().and_then(date_from_proto)?,
        eaten: p.eaten_kcal as i64,
        target: p.target_kcal as i64,
        amount: (p.amount_kcal as i64).abs(),
        deficit: p.deficit,
        capped_from: (p.capped_from_kcal > 0).then_some(p.capped_from_kcal as i64),
        headline: None,
    })
}

// ---------------------------------------------------------------- meals and water

pub fn item_source(s: i32) -> ItemSource {
    match pb::ItemSource::try_from(s).unwrap_or(pb::ItemSource::Unspecified) {
        pb::ItemSource::Openfoodfacts => ItemSource::OpenFoodFacts,
        pb::ItemSource::User => ItemSource::User,
        _ => ItemSource::Model,
    }
}

/// A product of `SearchFoods` for S42 (None without a name).
pub fn food(f: &pb::FoodSuggestion) -> Option<crate::screens::meal::model::Food> {
    use crate::screens::meal::model::{Food, FoodSource};
    let name = clean(&f.name);
    if name.is_empty() {
        return None;
    }
    Some(Food {
        name,
        brand: clean(&f.brand),
        kcal_100: kcal_of(f.per_100g.as_ref()),
        macros_100: macros(f.per_100g.as_ref()),
        grams: if f.grams > 0. { f.grams } else { 100. },
        source: match pb::FoodSource::try_from(f.source).unwrap_or(pb::FoodSource::Unspecified) {
            pb::FoodSource::Purchase => FoodSource::Purchase,
            pb::FoodSource::Openfoodfacts => FoodSource::OpenFoodFacts,
            _ => FoodSource::History,
        },
        detail: clean(&f.detail),
    })
}

/// A saved meal for S21/S22; `in_health`: written to Apple Health / Health Connect.
pub fn meal(m: &pb::Meal, tz: &TimeZone, in_health: bool) -> Meal {
    let (day, at) = local(opt_ms(&m.eaten_at).unwrap_or(0), tz);
    let kind = meal_word_of(m, tz);
    Meal {
        id: m.id,
        meal: kind,
        day,
        at,
        title: clean(&m.description),
        items: m
            .items
            .iter()
            .map(|i| {
                let mut it = MealItem::new(
                    &clean(&i.name),
                    i.grams,
                    kcal_of(i.macros.as_ref()),
                    macros(i.macros.as_ref()),
                );
                it.unit = unit_of(&i.name);
                it.source = item_source(i.source);
                it
            })
            .collect(),
        confidence: confidence(m.confidence),
        photos: m.photos.iter().map(|p| p.key.clone().into()).collect(),
        footnote: None,
        water: (m.water_ml > 0).then(|| MealWater {
            with: meal_instrumental(kind).to_string(),
            ml: m.water_ml as i64,
        }),
        in_health,
    }
}

/// «с обедом» / «with lunch».
fn meal_instrumental(m: MealType) -> &'static str {
    match m {
        MealType::Breakfast => t!("с завтраком", "with breakfast"),
        MealType::Lunch => t!("с обедом", "with lunch"),
        MealType::Dinner => t!("с ужином", "with dinner"),
        MealType::Snack => t!("с перекусом", "with a snack"),
    }
}

/// The items of a meal as `UpdateMeal` takes them (the server recomputes the totals from them).
pub fn meal_items_pb(m: &Meal) -> Vec<pb::MealItem> {
    m.items
        .iter()
        .map(|i| pb::MealItem {
            name: i.name.clone(),
            grams: i.grams,
            macros: Some(pb::Macros {
                kcal: i.kcal,
                protein_g: i.macros.protein,
                fat_g: i.macros.fat,
                carbs_g: i.macros.carbs,
                fiber_g: i.macros.fiber,
            }),
            source: match i.source {
                ItemSource::Model => pb::ItemSource::Model,
                ItemSource::OpenFoodFacts => pb::ItemSource::Openfoodfacts,
                ItemSource::User => pb::ItemSource::User,
            } as i32,
            key: String::new(),
        })
        .collect()
}

/// The text of «Повторить»: the meal's name and its items, for `SubmitText`.
pub fn repeat_text(m: &pb::Meal) -> String {
    let items: Vec<String> = m
        .items
        .iter()
        .map(|i| format!("{} {}", clean(&i.name).to_lowercase(), fmt::grams(i.grams)))
        .collect();
    let title = clean(&m.description);
    if items.is_empty() {
        title
    } else {
        format!("{title}: {}", items.join(", "))
    }
}

/// The container of a water entry (ADR-0005): None without one (or a container without a name).
fn poured_of(e: &pb::WaterEntry) -> Option<crate::screens::water::model::Poured> {
    let name = clean(&e.container_name);
    (e.container_id != 0 && !name.is_empty()).then(|| crate::screens::water::model::Poured {
        container_id: e.container_id,
        name,
        fraction: if e.fraction.is_finite() {
            e.fraction.max(0.)
        } else {
            0.
        },
    })
}

/// «Сегодня выпито» (`GetWater`): `meals` names the meals of the day the water came with.
pub fn water_entries(
    w: &pb::WaterDay,
    meals: &HashMap<i64, (String, MealType)>,
    tz: &TimeZone,
) -> Vec<WaterEntry> {
    w.entries
        .iter()
        .map(|e| {
            let (_, at) = local(opt_ms(&e.drunk_at).unwrap_or(0), tz);
            let ml = e.ml as i64;
            if e.meal_id != 0 {
                let (title, meal) = meals
                    .get(&e.meal_id)
                    .map(|(t, m)| (t.clone(), Some(*m)))
                    .unwrap_or_else(|| (t!("Вода с едой", "Water with a meal").into(), None));
                WaterEntry {
                    id: e.id,
                    at,
                    ml,
                    title,
                    source: WaterSource::Meal,
                    meal,
                    poured: poured_of(e),
                }
            } else {
                let health = is_health(e.source);
                let poured = poured_of(e);
                WaterEntry {
                    id: e.id,
                    at,
                    ml,
                    // From a container: its name (ADR-0005), else a name by the size.
                    title: poured
                        .as_ref()
                        .map(|p| p.name.clone())
                        .unwrap_or_else(|| manual_title(ml)),
                    source: if health {
                        WaterSource::Health
                    } else {
                        WaterSource::Manual
                    },
                    meal: None,
                    poured,
                }
            }
        })
        .collect()
}

// ---------------------------------------------------------------- receipts

/// A receipt line's unit (the server's: «кг», «г», «л», «мл», «уп», «шт») in the current language.
fn unit_static(u: &str) -> &'static str {
    match u.trim() {
        "кг" | "kg" => fmt::units::kg(),
        "г" | "g" => fmt::units::g(),
        "л" | "l" | "L" => fmt::units::l(),
        "мл" | "ml" => fmt::units::ml(),
        "уп" | "pk" => t!("уп", "pk"),
        _ => t!("шт", "pc"),
    }
}

pub fn line_source(s: &str) -> LineSource {
    match s {
        "user" => LineSource::User,
        "openfoodfacts" => LineSource::OpenFoodFacts,
        "similar" => LineSource::Similar,
        "web" => LineSource::Web,
        "model" => LineSource::Model,
        _ => LineSource::Pending,
    }
}

pub fn receipt(r: &pb::Receipt, tz: &TimeZone) -> Receipt {
    let (day, at) = local(opt_ms(&r.purchased_at).unwrap_or(0), tz);
    let source = match pb::ReceiptSource::try_from(r.source).unwrap_or(pb::ReceiptSource::Photo) {
        pb::ReceiptSource::Pdf => ReceiptSource::Pdf,
        pb::ReceiptSource::Text => ReceiptSource::Text,
        _ => ReceiptSource::Photo,
    };
    let lines: Vec<ReceiptLine> = r
        .items
        .iter()
        .map(|i| {
            let p = i.per_100g.as_ref();
            let enriched = p.is_some_and(|m| m.kcal > 0.);
            ReceiptLine {
                no: i.line_no,
                raw: i.raw_name.clone(),
                name: if i.name.trim().is_empty() {
                    i.raw_name.clone()
                } else {
                    clean(&i.name)
                },
                quantity: i.quantity,
                unit: unit_static(&i.unit),
                price: i.price,
                not_food: i.not_food,
                per_100g: (enriched && !i.not_food).then(|| {
                    let m = p.copied().unwrap_or_default();
                    Per100g {
                        kcal: m.kcal,
                        protein: m.protein_g,
                        fat: m.fat_g,
                        carbs: m.carbs_g,
                    }
                }),
                source: if enriched {
                    line_source(&i.enrich_source)
                } else {
                    LineSource::Pending
                },
                was: None,
            }
        })
        .collect();
    Receipt {
        id: r.id,
        store: clean(&r.store),
        day,
        at,
        total: r.total,
        currency: r.currency.clone(),
        source,
        photo: r.photos.first().map(|p| p.key.clone().into()),
        note: None,
        positions: lines.len() as u32,
        lines,
    }
}

// ---------------------------------------------------------------- history

pub fn day_summary(d: &pb::DaySummary, workouts: u32) -> Option<DaySummary> {
    Some(DaySummary {
        date: d.date.as_ref().and_then(date_from_proto)?,
        eaten: round(kcal_of(d.totals.as_ref())),
        target: d.effective_kcal as i64,
        entries: d.entries.max(0) as u32,
        water_ml: d.water_ml as i64,
        workouts,
    })
}

/// A finished day (S24) from `GetDay(date)`; `carry` from the bank, when it knows what this day's balance did.
pub fn past_day(day: &pb::Day, tz: &TimeZone, carry: Option<CarryNote>) -> Option<PastDay> {
    let mut meals: Vec<MealRow> = day.meals.iter().map(|m| meal_row(m, tz)).collect();
    meals.sort_by_key(|m| (m.at, m.id));
    Some(PastDay {
        date: day.date.as_ref().and_then(date_from_proto)?,
        plate: plate(day),
        macros: macros(day.totals.as_ref()),
        meals,
        water_ml: day.water_ml as i64,
        steps: day.steps as i64,
        carry,
    })
}

// ---------------------------------------------------------------- charts

pub fn period_pb(p: Period) -> pb::Period {
    match p {
        Period::Week => pb::Period::Week,
        Period::Month => pb::Period::Month,
        Period::Quarter => pb::Period::Quarter,
        Period::HalfYear => pb::Period::HalfYear,
        Period::Year => pb::Period::Year,
    }
}

/// The label of a weekly bar: «20–26 дек», «28 ноя — 4 дек».
fn week_label(from: Date, to: Date) -> String {
    if from.month() == to.month() {
        format!("{}–{}", from.day(), fmt::date_short(to))
    } else {
        format!("{} — {}", fmt::date_short(from), fmt::date_short(to))
    }
}

/// A report of «Графики» (`GetReport` + its weigh-ins); `targets` are the effective targets of its days
/// (`ListDays`): the dashed step line of the chart.
///
/// The server's report ends with the last finished day (yesterday). A daily one that does gets today's bar after
/// it from `today_day`, what «Сегодня» shows (eaten, the target with the bank): drawn as not finished (§9.20, x label
/// «сегодня»), it counts in nothing the server summed, and the weight estimate stays at yesterday's.
pub fn report(
    r: &pb::Report,
    weights: &[pb::WeightPoint],
    targets: &BTreeMap<Date, i64>,
    period: Period,
    today: Date,
    today_day: Option<(i64, i64)>,
    tz: &TimeZone,
) -> Report {
    let from = r.from.as_ref().and_then(date_from_proto).unwrap_or(today);
    let mut to = r.to.as_ref().and_then(date_from_proto).unwrap_or(today);
    let norm = round(r.norm_kcal);
    let mut days = Vec::with_capacity(r.bars.len() + 1);
    let mut spans = Vec::with_capacity(r.bars.len() + 1);
    for b in &r.bars {
        let bf = b.from.as_ref().and_then(date_from_proto).unwrap_or(from);
        let bt = b.to.as_ref().and_then(date_from_proto).unwrap_or(bf);
        spans.push((bf, bt));
        let in_range: Vec<i64> = targets
            .range(bf..=bt)
            .map(|(_, t)| *t)
            .filter(|t| *t > 0)
            .collect();
        let target = if in_range.is_empty() {
            norm
        } else {
            in_range.iter().sum::<i64>() / in_range.len() as i64
        };
        let state = if bt >= today {
            BarState::Today
        } else {
            match pb::BarState::try_from(b.state).unwrap_or(pb::BarState::Empty) {
                pb::BarState::Counted => BarState::Counted,
                pb::BarState::Partial => BarState::Partial,
                _ => BarState::Empty,
            }
        };
        days.push(DayBar {
            label: if r.weekly {
                week_label(bf, bt)
            } else {
                short_label(bf)
            },
            eaten: round(b.kcal),
            target,
            state,
        });
    }
    let ends_yesterday = spans
        .last()
        .is_some_and(|(_, bt)| bt.tomorrow().ok() == Some(today));
    if let Some((eaten, target)) = today_day
        && !r.weekly
        && ends_yesterday
    {
        spans.push((today, today));
        days.push(DayBar {
            label: short_label(today),
            eaten: eaten.max(0),
            target: if target > 0 { target } else { norm },
            state: BarState::Today,
        });
        to = today;
    }
    let n = days.len();
    let last_label = |i: usize| {
        let (bf, bt) = spans[i];
        if bt >= today {
            t!("сегодня", "today").to_string()
        } else {
            fmt::date_short(if r.weekly { bf } else { bt })
        }
    };
    let wanted: Vec<(usize, String)> = if n == 0 {
        vec![]
    } else if r.weekly {
        // The weeks a month begins in, at most four, the last bar at the end.
        let starts: Vec<(usize, String)> = spans
            .iter()
            .enumerate()
            .filter(|(i, (bf, bt))| *i > 0 && (bf.month() != bt.month() || bf.day() == 1))
            .map(|(i, (_, bt))| (i, hz_core::format::month_short(bt.month()).to_string()))
            .collect();
        let every = starts.len().div_ceil(4).max(1);
        let mut w: Vec<(usize, String)> = vec![(0, fmt::date_short(spans[0].0))];
        w.extend(starts.into_iter().step_by(every));
        w.push((n - 1, last_label(n - 1)));
        w.dedup_by_key(|t| t.0);
        w
    } else {
        let step = (n / 4).max(1);
        let mut w: Vec<(usize, String)> = (0..n.saturating_sub(1))
            .step_by(step)
            .map(|i| (i, fmt::date_short(spans[i].0)))
            .collect();
        w.push((n - 1, last_label(n - 1)));
        w.dedup_by_key(|t| t.0);
        w
    };
    let ticks = fit_ticks(wanted, n, PLOT_W);
    let maintenance = round(r.maintenance_kcal);
    let weigh_ins: Vec<(Date, f64)> = {
        let mut v: Vec<(Date, f64)> = weights
            .iter()
            .filter_map(|w| Some((local(opt_ms(&w.measured_at)?, tz).0, w.kg)))
            .collect();
        v.sort_by_key(|w| w.0);
        v
    };
    let weight = weight_chart(r, &spans, &weigh_ins, maintenance, &ticks, n);
    let estimate_now = weight.as_ref().and_then(|w| w.estimate.last().copied());
    Report {
        period,
        from,
        to,
        maintenance,
        norm,
        avg: round(r.avg_kcal),
        counted: r.counted.max(0) as u32,
        missing: r.missing.max(0) as u32,
        partial: r.partial.max(0) as u32,
        burn: round(r.burn_kcal),
        balance: round(r.balance_kcal),
        kg: r.kg_change,
        kg_spread: r.kg_spread,
        calories: CaloriesChart {
            days,
            maintenance,
            norm,
            ticks,
        },
        weight,
        weigh_ins,
        estimate_now,
    }
}

/// The estimate from the first weigh-in of the range: the server's cumulative change (`Bar.cum_kg`) shifted so
/// the line passes through that weigh-in; the ±10 % band of maintenance over the counted days so far.
fn weight_chart(
    r: &pb::Report,
    spans: &[(Date, Date)],
    weigh_ins: &[(Date, f64)],
    maintenance: i64,
    ticks: &[(usize, String)],
    n: usize,
) -> Option<WeightChart> {
    if n == 0 || maintenance <= 0 || weigh_ins.is_empty() {
        return None;
    }
    let bar_of = |d: Date| {
        spans
            .iter()
            .position(|(f, t)| d >= *f && d <= *t)
            .or_else(|| (d > spans[n - 1].1).then_some(n - 1))
            .unwrap_or(0)
    };
    // The line goes through the first weigh-in: its bar's estimate is what the scales said. Today's own bar
    // (after the server's) has no estimate of its own: the line stays at the last finished day's.
    let cum = |i: usize| r.bars.get(i).or(r.bars.last()).map_or(0., |b| b.cum_kg);
    let (d0, w0) = weigh_ins[0];
    let base = w0 - cum(bar_of(d0));
    let mut estimate: Vec<f64> = r.bars.iter().map(|b| base + b.cum_kg).collect();
    let mut acc = 0i64;
    let mut spread: Vec<f64> = r
        .bars
        .iter()
        .map(|b| {
            if b.state == pb::BarState::Counted as i32 {
                acc += b.counted_days.max(0) as i64;
            }
            0.1 * maintenance as f64 * acc as f64 / KCAL_PER_KG
        })
        .collect();
    while estimate.len() < n {
        estimate.push(*estimate.last()?);
        spread.push(*spread.last()?);
    }
    let mut points: BTreeMap<usize, f64> = BTreeMap::new();
    for (d, kg) in weigh_ins {
        points.insert(bar_of(*d), *kg);
    }
    let weigh_points: Vec<(usize, f64)> = points.into_iter().collect();
    let (lo, hi) = estimate
        .iter()
        .zip(&spread)
        .flat_map(|(e, s)| [e - s, e + s])
        .chain(weigh_points.iter().map(|w| w.1))
        .fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
    let mut wt: Vec<(usize, String)> = ticks.first().cloned().into_iter().collect();
    if let Some(last) = ticks.last().filter(|t| t.0 + 1 == n && t.0 != 0) {
        wt.push(last.clone());
    }
    Some(WeightChart {
        estimate,
        spread,
        weigh_ins: weigh_points,
        y_ticks: weight_ticks(lo, hi),
        ticks: wt,
    })
}

// ---------------------------------------------------------------- the bank

/// `burn:<kind>:<minutes>` of a bank day's reasons.
fn burn_tags(reasons: &[String]) -> Vec<(String, i32)> {
    reasons
        .iter()
        .filter_map(|r| {
            let rest = r.strip_prefix("burn:")?;
            let (kind, minutes) = rest.rsplit_once(':')?;
            Some((kind.to_string(), minutes.parse().ok()?))
        })
        .collect()
}

/// What workouts repaid on each day of the bank, as far as the bank says it. The server sums a day's rows and
/// lists their reasons once each (`carry:<date>`, `burn:<kind>:<minutes>`, `spread:…`), and a workout repays the
/// nearest owing days first, each fully but the last. So:
///
/// - a carry puts the same cut on each of its days (±1 kcal): a day with only that carry gives its size, and a
///   day with burns and only carries of known size repaid exactly `Σ cuts − its debt`; that total goes to its
///   workouts, newest first (older workouts repaid earlier days: yesterday's walk may have been used up then);
/// - today without a known total: a workout done today that is tagged there repaid all it still has there
///   (today still owes, and a repayment moves on only once a day is paid off);
/// - anything else is not attributed: the day shows its net correction without a workout split, never one
///   workout twice (two walks of the same length share a tag).
pub fn bank_credits(
    days: &[pb::BankDay],
    acts: &[pb::ActivityEntry],
    today: Date,
    tz: &TimeZone,
) -> Vec<Vec<(String, i64)>> {
    let mut out: Vec<Vec<(String, i64, i64)>> = vec![vec![]; days.len()];
    let tags: Vec<Vec<(String, i32)>> = days.iter().map(|d| burn_tags(&d.reasons)).collect();
    // The size of each carry's daily cut, from its days that nothing else touched.
    let mut cut_of: HashMap<&str, i64> = HashMap::new();
    for d in days {
        if let [only] = d.reasons.as_slice()
            && only.starts_with("carry:")
            && d.delta_kcal < 0
        {
            let cut = -(d.delta_kcal as i64);
            let e = cut_of.entry(only.as_str()).or_insert(cut);
            *e = (*e).max(cut);
        }
    }
    // What workouts repaid in all on each day, where the cuts under it are known.
    let known: Vec<Option<i64>> = days
        .iter()
        .zip(&tags)
        .map(|(d, burns)| {
            if burns.is_empty() {
                return None;
            }
            let mut cut = 0;
            for r in d.reasons.iter().filter(|r| !r.starts_with("burn:")) {
                cut += *cut_of.get(r.as_str())?;
            }
            (cut > 0).then(|| (cut + d.delta_kcal as i64).max(0))
        })
        .collect();
    // Newest first: the order they reach the latest days in.
    let mut credited: Vec<&pb::ActivityEntry> =
        acts.iter().filter(|a| a.credited_kcal > 0).collect();
    credited.sort_by_key(|a| std::cmp::Reverse(a.id));
    let mut left: Vec<i64> = credited.iter().map(|a| a.credited_kcal as i64).collect();
    let tagged = |i: usize, a: &pb::ActivityEntry| {
        tags[i].iter().any(|(k, m)| *k == a.kind && *m == a.minutes)
    };
    for i in 0..days.len() {
        let date = days[i].date.as_ref().and_then(date_from_proto);
        match known[i] {
            Some(total) => {
                let mut rest = total;
                for (n, a) in credited.iter().enumerate() {
                    if rest <= 0 {
                        break;
                    }
                    if left[n] > 0 && tagged(i, a) {
                        let take = left[n].min(rest);
                        out[i].push((bank_model::credit_word(&a.kind).0.to_string(), take, a.id));
                        left[n] -= take;
                        rest -= take;
                    }
                }
            }
            None if date == Some(today) => {
                for (n, a) in credited.iter().enumerate() {
                    let done_today = opt_ms(&a.done_at).is_some_and(|ms| local(ms, tz).0 == today);
                    if left[n] > 0 && done_today && tagged(i, a) {
                        out[i].push((
                            bank_model::credit_word(&a.kind).0.to_string(),
                            left[n],
                            a.id,
                        ));
                        left[n] = 0;
                    }
                }
            }
            None => {}
        }
    }
    // Each day's workouts in the order they were done.
    out.into_iter()
        .map(|mut v| {
            v.sort_by_key(|c| c.2);
            v.into_iter().map(|(w, k, _)| (w, k)).collect()
        })
        .collect()
}

/// The bank of S27 (`GetBank`, the recent workouts with what they repaid, `PreviewCarry`'s skip for the note).
pub fn bank(
    b: &pb::Bank,
    acts: &[pb::ActivityEntry],
    skip: Option<pb::CarrySkip>,
    today: Date,
    tz: &TimeZone,
) -> Bank {
    let credits_by_day = bank_credits(&b.days, acts, today, tz);
    let norm = b.days.first().map(|d| d.base_kcal as i64).unwrap_or(0);
    // The server's days, each with its reasons: what carries and spreads put on it, what workouts repaid.
    let parsed: Vec<(BankDay, &pb::BankDay)> = b
        .days
        .iter()
        .zip(credits_by_day)
        .filter_map(|(d, credits)| {
            let date = d.date.as_ref().and_then(date_from_proto)?;
            let repaid: i64 = credits.iter().map(|c| c.1).sum();
            Some((
                BankDay {
                    date,
                    base: d.base_kcal as i64,
                    carried: d.delta_kcal as i64 - repaid,
                    credits,
                },
                d,
            ))
        })
        .collect();
    let mut credits: Vec<Credit> = acts
        .iter()
        .filter(|a| a.credited_kcal > 0)
        .map(|a| credit(a, tz))
        .collect();
    credits.sort_by_key(|c| std::cmp::Reverse((c.at, c.id)));
    // The story: a carry (what it put on the days), or an even re-spread.
    let carried: Vec<&BankDay> = parsed
        .iter()
        .filter(|(_, p)| p.reasons.iter().any(|r| r.starts_with("carry:")))
        .map(|(d, _)| d)
        .collect();
    let spread_days = parsed
        .iter()
        .filter(|(_, p)| p.reasons.iter().any(|r| r.starts_with("spread:")))
        .count();
    let story = if !carried.is_empty() {
        let amount: i64 = carried.iter().map(|d| d.carried.abs()).sum();
        let deficit = carried.iter().all(|d| d.carried > 0);
        let per = carried.iter().map(|d| d.carried.abs()).max().unwrap_or(0);
        Some(bank_model::carry_story(
            amount,
            deficit,
            carried.len() as u32,
            per,
            &credits,
        ))
    } else if spread_days > 0 {
        let total = b.total_kcal as i64;
        Some(tf!(
            "Разложили поровну на {}: по {} в день.",
            "Spread evenly over {}: {} a day.",
            fmt::count(spread_days as i64, fmt::words::DAYS),
            fmt::signed((total as f64 / spread_days as f64).round() as i64)
        ))
    } else {
        None
    };
    let mut days: Vec<BankDay> = parsed.into_iter().map(|(d, _)| d).collect();
    if !days.iter().any(|d| d.date == today) {
        days.push(BankDay {
            date: today,
            base: norm,
            carried: 0,
            credits: vec![],
        });
    }
    days.sort_by_key(|d| d.date);
    let note = (skip == Some(pb::CarrySkip::IncompleteDay)).then(|| {
        t!(
            "Вчера одна запись — похоже, день записан не полностью: недобор не переношу.",
            "Just one entry yesterday — looks like the day wasn't fully logged, so I'm not carrying the shortfall."
        )
        .to_string()
    });
    Bank {
        norm,
        days,
        credits,
        story,
        note,
    }
}

/// A workout that repaid debt, as the bank's list shows it.
pub fn credit(a: &pb::ActivityEntry, tz: &TimeZone) -> Credit {
    let (_, at) = local(opt_ms(&a.done_at).unwrap_or(0), tz);
    Credit {
        id: a.id,
        kind: a.kind.clone(),
        title: workout_title(&a.kind, a.minutes),
        km: a.km,
        repaid: a.credited_kcal as i64,
        source: if is_health(a.source) {
            CreditSource::Health
        } else {
            CreditSource::Manual
        },
        external_id: (!a.external_id.is_empty()).then(|| a.external_id.clone()),
        at,
    }
}

/// The workout came from Apple Health / Health Connect.
pub fn credit_from_health(a: &pb::ActivityEntry) -> bool {
    is_health(a.source)
}

/// Today's split for the formula line: the cut of carries and spreads, and the workouts that repaid it.
pub fn today_split(bank: &Bank, today: Date) -> Option<(i64, Vec<(String, i64)>)> {
    let d = bank.days.iter().find(|d| d.date == today)?;
    Some((-d.carried, d.credits.clone()))
}

/// What the bank did with `date`'s balance (S24): the days carrying `carry:<date>`.
pub fn carry_note(b: &Bank, raw: &pb::Bank, date: Date) -> Option<CarryNote> {
    let tag = format!(
        "carry:{:04}-{:02}-{:02}",
        date.year(),
        date.month(),
        date.day()
    );
    let days: Vec<(Date, i64)> = raw
        .days
        .iter()
        .filter(|d| d.reasons.contains(&tag))
        .filter_map(|d| {
            let dd = d.date.as_ref().and_then(date_from_proto)?;
            let carried = b.days.iter().find(|x| x.date == dd)?.carried;
            (carried != 0).then_some((dd, carried))
        })
        .collect();
    if days.is_empty() {
        return None;
    }
    Some(CarryNote {
        surplus: days.iter().all(|d| d.1 < 0),
        days,
    })
}

pub fn activity_kind(k: &pb::ActivityKind) -> ActivityKind {
    ActivityKind::new(
        &k.kind,
        &clean(&k.name),
        k.met,
        k.speed_kmh,
        k.unit == pb::ActivityUnit::Floors as i32,
    )
}

// ---------------------------------------------------------------- the account

/// `Me` as the account screens see it. `phone_zone`: the device's zone; `chosen`: the zone the person picked
/// (None: «как на телефоне»); `moved`: the meals a Telegram link brought over (remembered on the device).
pub fn me(m: &pb::Me, phone_zone: &str, chosen: Option<&str>, moved: u32) -> account::Me {
    account::Me {
        is_admin: m.is_admin,
        telegram: m.telegram_linked.then(|| account::TelegramLink {
            username: m.telegram_username.trim_start_matches('@').to_string(),
            meals_moved: moved,
        }),
        ai_consent: m.ai_consent,
        auto_confirm_hours: m.auto_confirm_hours.max(0) as u32,
        zone: account::Zone {
            iana: if m.timezone.is_empty() {
                phone_zone.to_string()
            } else {
                m.timezone.clone()
            },
            follows_phone: chosen.is_none(),
        },
        targets_set: m.targets_set,
    }
}

fn sex(s: i32) -> Option<account::Sex> {
    match pb::Sex::try_from(s).ok()? {
        pb::Sex::Male => Some(account::Sex::Male),
        pb::Sex::Female => Some(account::Sex::Female),
        pb::Sex::Unspecified => None,
    }
}

fn goal(g: i32) -> Option<account::Goal> {
    match pb::Goal::try_from(g).ok()? {
        pb::Goal::LoseMild => Some(account::Goal::LoseMild),
        pb::Goal::Lose => Some(account::Goal::Lose),
        pb::Goal::LoseHard => Some(account::Goal::LoseHard),
        pb::Goal::Maintain => Some(account::Goal::Maintain),
        pb::Goal::Gain => Some(account::Goal::Gain),
        pb::Goal::Unspecified => None,
    }
}

pub fn profile(p: &pb::Profile) -> account::Profile {
    let pos = |v: i32| (v > 0).then_some(v);
    account::Profile {
        sex: sex(p.sex),
        age: pos(p.age),
        height_cm: pos(p.height_cm),
        weight_kg: (p.weight_kg > 0.).then_some(p.weight_kg),
        pal: if p.activity_pal > 0. {
            p.activity_pal
        } else {
            account::DEFAULT_PAL
        },
        goal: goal(p.goal),
        weight_from_health: p.weight_from_health,
    }
}

pub fn profile_pb(p: &account::Profile) -> pb::Profile {
    pb::Profile {
        height_cm: p.height_cm.unwrap_or(0),
        weight_kg: p.weight_kg.unwrap_or(0.),
        age: p.age.unwrap_or(0),
        sex: match p.sex {
            Some(account::Sex::Male) => pb::Sex::Male,
            Some(account::Sex::Female) => pb::Sex::Female,
            None => pb::Sex::Unspecified,
        } as i32,
        goal: match p.goal {
            Some(account::Goal::LoseMild) => pb::Goal::LoseMild,
            Some(account::Goal::Lose) => pb::Goal::Lose,
            Some(account::Goal::LoseHard) => pb::Goal::LoseHard,
            Some(account::Goal::Maintain) => pb::Goal::Maintain,
            Some(account::Goal::Gain) => pb::Goal::Gain,
            None => pb::Goal::Unspecified,
        } as i32,
        activity_pal: p.pal,
        weight_from_health: p.weight_from_health,
    }
}

/// `PreviewTargets.derived` for the profile it was asked for (its activity and goal).
pub fn derived(d: &pb::DerivedTargets, p: &account::Profile) -> Option<account::Derived> {
    let t = d.targets?;
    Some(account::Derived {
        bmr: d.bmr_kcal as i64,
        tdee: d.tdee_kcal as i64,
        kcal: t.kcal as i64,
        protein_g: t.protein_g as i64,
        fat_g: t.fat_g as i64,
        carbs_g: t.carbs_g as i64,
        fiber_g: d.fiber_goal_g as i64,
        water_ml: d.water_goal_ml as i64,
        pal: p.pal,
        goal: p.goal?,
    })
}

/// The saved targets of a profile view; `manual` when they are not what the profile gives.
pub fn targets(v: &pb::ProfileView) -> Option<account::Targets> {
    if !v.targets_set {
        return None;
    }
    let t = v.targets.unwrap_or_default();
    let d = v.derived.clone().unwrap_or_default();
    let computed = d.targets.unwrap_or_default();
    Some(account::Targets {
        kcal: t.kcal as i64,
        protein_g: t.protein_g as i64,
        fat_g: t.fat_g as i64,
        carbs_g: t.carbs_g as i64,
        fiber_g: if d.fiber_goal_g > 0 {
            d.fiber_goal_g as i64
        } else {
            account::fiber_goal(t.kcal as i64)
        },
        water_ml: if d.water_goal_ml > 0 {
            d.water_goal_ml as i64
        } else {
            2000
        },
        manual: !v.profile_set || computed.kcal != t.kcal,
    })
}

pub fn link_preview(p: &pb::LinkPreview, tz: &TimeZone) -> account::LinkPreview {
    account::LinkPreview {
        telegram_name: clean(&p.telegram_name),
        telegram_meals: p.telegram_meals.max(0) as u32,
        telegram_since: opt_ms(&p.telegram_since).map(|ms| local(ms, tz).0),
        app_meals: p.app_meals.max(0) as u32,
        app_water: p.app_water.max(0) as u32,
        app_activities: p.app_activities.max(0) as u32,
        app_receipts: p.app_receipts.max(0) as u32,
    }
}

pub fn access(a: i32) -> account::Access {
    match pb::Access::try_from(a).unwrap_or(pb::Access::Pending) {
        pb::Access::Approved => account::Access::Approved,
        pb::Access::Blocked => account::Access::Blocked,
        _ => account::Access::Pending,
    }
}

pub fn access_pb(a: account::Access) -> pb::Access {
    match a {
        account::Access::Approved => pb::Access::Approved,
        account::Access::Blocked => pb::Access::Blocked,
        account::Access::Pending => pb::Access::Pending,
    }
}

/// One person of `ListUsers`; `me`: the caller's user id and whether they are an administrator.
pub fn user(u: &pb::UserUsage, me: (i64, bool), tz: &TimeZone) -> account::User {
    let is_me = u.user_id == me.0;
    let (cday, cat) = local(opt_ms(&u.created_at).unwrap_or(0), tz);
    let name = {
        let n = clean(&u.display_name);
        let n = if n.is_empty() { u.username.clone() } else { n };
        if is_me {
            tf!("{n} (ты)", "{n} (you)")
        } else {
            n
        }
    };
    let handle = if u.username.is_empty() {
        String::new()
    } else if u.telegram && !u.app_account {
        format!("@{}", u.username.trim_start_matches('@'))
    } else {
        u.username.clone()
    };
    account::User {
        id: u.user_id,
        name,
        handle,
        access: access(u.access),
        is_admin: is_me && me.1,
        is_me,
        app: u.app_account,
        telegram: u.telegram,
        meals_week: u.meals_week.max(0) as u32,
        open_drafts: u.open_drafts.max(0) as u32,
        created: account::When { day: cday, at: cat },
        last_meal: opt_ms(&u.last_meal_at).map(|ms| local(ms, tz).0),
    }
}

pub fn system(s: &pb::GetSystemStatusResponse) -> account::SystemStatus {
    account::SystemStatus {
        storage_up: s.storage_up,
        storage_error: (!s.storage_error.is_empty()).then(|| s.storage_error.clone()),
        llm: match s.llm_provider.as_str() {
            "claude" => "Claude".into(),
            "tokenfactory" => "Token Factory".into(),
            "" => t!("нет", "none").into(),
            other => other.to_string(),
        },
        queued: s.drafts_queued.max(0) as u32,
        processing: s.drafts_processing.max(0) as u32,
    }
}

// ---------------------------------------------------------------- the server (ADR-0002)

/// The server the app talks to, as the screens name it: its URL, what it said about itself (live, or as last seen),
/// its login mode and the OIDC issuer's host. `official`: the build's own server.
pub fn server_view(
    url: &str,
    info: Option<&pb::GetServerInfoResponse>,
    mode: hz_core::server::AuthMode,
    issuer: &str,
    official: bool,
) -> crate::screens::entry::server::ServerView {
    let addr = hz_core::server::ServerAddr::parse(url).ok();
    // A server never seen has a bot as far as the app knows (servers before ADR-0002 all do).
    let without_bot = info
        .map(hz_core::server::ServerInfo::from)
        .is_some_and(|i| !i.telegram_import());
    let info = info
        .map(hz_core::server::ServerInfo::from)
        .unwrap_or_default();
    let login_insecure = mode == hz_core::server::AuthMode::Oidc
        && hz_core::server::url_safety(issuer) == Ok(hz_core::server::UrlSafety::Home);
    crate::screens::entry::server::ServerView {
        url: addr
            .as_ref()
            .map(|a| a.url())
            .unwrap_or_else(|| url.to_string()),
        host: addr
            .as_ref()
            .map(|a| a.host())
            .unwrap_or_else(|| url.to_string()),
        instance: clean(&info.instance_name),
        mode,
        issuer_host: issuer_host(issuer),
        login_insecure,
        ai_provider: clean(&info.ai_provider),
        operator: clean(&info.operator_name),
        contact: clean(&info.contact),
        version: clean(&info.version),
        insecure: addr.as_ref().is_some_and(|a| a.insecure()),
        official,
        without_bot,
    }
}

/// `keycloak.example.org` of an issuer URL, read as the server's own address is ("" when there is none).
fn issuer_host(issuer: &str) -> String {
    let rest = issuer
        .trim()
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or("");
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .rsplit('@')
        .next()
        .unwrap_or("");
    hz_core::server::display_domain(&host.to_ascii_lowercase())
}

/// What «Проверить» found.
pub fn probe_view(
    p: &hz_core::server::ServerProbe,
    official: bool,
) -> crate::screens::entry::server::ServerView {
    let i = &p.info;
    crate::screens::entry::server::ServerView {
        url: p.addr.url(),
        host: p.addr.host(),
        instance: clean(&i.instance_name),
        mode: p.mode,
        issuer_host: p.issuer_host.clone(),
        login_insecure: p.login_insecure,
        ai_provider: clean(&i.ai_provider),
        operator: clean(&i.operator_name),
        contact: clean(&i.contact),
        version: clean(&i.version),
        insecure: p.addr.insecure(),
        official,
        without_bot: !i.telegram_import(),
    }
}

/// An invite still open (None: used, revoked or expired).
pub fn invite(i: &pb::Invite, now_ms: i64, tz: &TimeZone) -> Option<account::Invite> {
    let expires_ms = opt_ms(&i.expires_at)?;
    if i.revoked || opt_ms(&i.used_at).is_some() || expires_ms <= now_ms {
        return None;
    }
    Some(account::Invite {
        id: i.id,
        name: clean(&i.display_name),
        admin: i.admin,
        expires: local(expires_ms, tz).0,
        second_device: i.for_user_id != 0,
    })
}

/// `CreateInvite`'s answer: the invite, its code (shown once) and the join link.
pub fn created_invite(
    r: &pb::CreateInviteResponse,
    now_ms: i64,
    tz: &TimeZone,
) -> Option<account::CreatedInvite> {
    let code = hz_core::server::normalize_invite(&r.code);
    if !hz_core::server::invite_complete(&code) {
        return None;
    }
    let invite = invite(r.invite.as_ref()?, now_ms, tz)?;
    Some(account::CreatedInvite {
        invite,
        code,
        join_url: r.join_url.trim().to_string(),
    })
}

#[cfg(test)]
mod tests;
