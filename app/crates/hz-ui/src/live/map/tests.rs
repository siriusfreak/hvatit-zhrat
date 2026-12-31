use std::collections::{BTreeMap, HashMap};

use hz_core::{pb, time::to_proto};
use jiff::civil::date;

use super::*;

fn tz() -> TimeZone {
    TimeZone::get("Europe/Berlin").unwrap()
}

/// 2026-12-26 at `h:m` in Berlin (UTC+1).
fn at(h: i64, m: i64) -> i64 {
    // 2026-12-26T00:00+01:00
    1_798_239_600_000 + (h * 60 + m) * 60_000
}

fn macros(kcal: f64, p: f64, f: f64, c: f64, fiber: f64) -> Option<pb::Macros> {
    Some(pb::Macros {
        kcal,
        protein_g: p,
        fat_g: f,
        carbs_g: c,
        fiber_g: fiber,
    })
}

fn photo(key: &str) -> pb::Photo {
    pb::Photo {
        key: key.into(),
        ..Default::default()
    }
}

fn lunch_meal() -> pb::Meal {
    pb::Meal {
        id: 0,
        eaten_at: Some(to_proto(at(13, 5))),
        description: "Борщ, бутерброд с сельдью, салат".into(),
        totals: macros(553.4, 30., 24., 52., 10.),
        items: vec![
            pb::MealItem {
                name: "Борщ с говядиной".into(),
                grams: 350.,
                macros: macros(245., 14., 11., 22., 4.),
                source: pb::ItemSource::Model as i32,
                key: String::new(),
            },
            pb::MealItem {
                name: "Чай с лимоном".into(),
                grams: 250.,
                macros: macros(28., 0., 0., 7., 0.),
                source: pb::ItemSource::Model as i32,
                key: String::new(),
            },
        ],
        confidence: pb::Confidence::High as i32,
        meal_type: pb::MealType::Lunch as i32,
        ..Default::default()
    }
}

fn ctx(tz: &TimeZone) -> DraftCtx<'_> {
    DraftCtx {
        tz,
        now_ms: at(13, 30),
        auto_confirm_hours: 0,
        eta_s: 40,
    }
}

#[test]
fn server_texts_lose_their_emoji() {
    assert_eq!(clean("🔍 Распознаю фото (1/2)…"), "Распознаю фото (1/2)…");
    assert_eq!(clean("✅ Долг закрыт."), "Долг закрыт.");
    assert_eq!(clean("  Борщ  и ❤️ хлеб "), "Борщ и хлеб");
    assert_eq!(clean("1️⃣ раз"), "1 раз");
}

#[test]
fn a_ready_draft_maps_with_its_photos_question_and_time() {
    let tz = tz();
    let mut d = pb::Draft {
        id: 7,
        version: 3,
        status: pb::DraftStatus::Ready as i32,
        created_at: Some(to_proto(at(13, 21))),
        captured_from: Some(to_proto(at(13, 5))),
        captured_to: Some(to_proto(at(13, 20))),
        photos: vec![photo("k/1"), photo("k/2"), photo("k/3")],
        proposal: Some(lunch_meal()),
        refinements: vec!["Порция больше".into(), "Без соуса".into()],
        question: Some(pb::DraftQuestion {
            text: "Сырники жарили на масле или пекли?".into(),
            options: vec!["На масле".into(), "В духовке".into()],
            default_option: 0,
            option_patches: vec![],
        }),
        ..Default::default()
    };
    let v = draft(&d, &ctx(&tz)).unwrap();
    assert_eq!((v.id, v.version), (7, 3));
    assert_eq!(v.status, Status::Ready);
    assert_eq!(v.day, date(2026, 12, 26));
    assert_eq!(v.dateline(), "обед · 13:05–13:20 · 3\u{00A0}фото");
    let p = v.proposal.as_ref().unwrap();
    assert_eq!(p.kcal, 553);
    assert_eq!(p.kcal_pm, None, "confident: no ±");
    assert_eq!(p.items[1].unit, "мл", "drinks in millilitres");
    assert_eq!(p.items[0].amount_text(), "350\u{00A0}г");
    assert_eq!(v.question.as_ref().unwrap().selected(), Some(0));
    assert_eq!(v.refinements.len(), 2);
    assert!(v.in_confirm_all());
    // «примерно»: ±20 %.
    d.proposal.as_mut().unwrap().confidence = pb::Confidence::Medium as i32;
    assert_eq!(
        draft(&d, &ctx(&tz)).unwrap().proposal.unwrap().kcal_pm,
        Some(110)
    );
    // A question without a default preselects nothing.
    d.question.as_mut().unwrap().default_option = -1;
    assert_eq!(
        draft(&d, &ctx(&tz)).unwrap().question.unwrap().selected(),
        None
    );
    // Auto-confirm names its time.
    d.confident = true;
    d.updated_at = Some(to_proto(at(13, 5)));
    let c = DraftCtx {
        auto_confirm_hours: 6,
        ..ctx(&tz)
    };
    assert_eq!(
        draft(&d, &c).unwrap().auto_confirm_at,
        Some(Clock::hm(19, 5))
    );
}

/// The server's confidence is the card's: «уверенно» without a spread, «примерно» ±20 %, «наугад» ±35 %, on a draft
/// and on the saved meal alike; only an unset value (an old server) reads as «примерно».
#[test]
fn each_confidence_reaches_the_card_and_the_meal() {
    let tz = tz();
    for (c, want, pm) in [
        (pb::Confidence::High, Confidence::High, None),
        (pb::Confidence::Medium, Confidence::Medium, Some(110)),
        (pb::Confidence::Low, Confidence::Low, Some(190)),
        (pb::Confidence::Unspecified, Confidence::Medium, Some(110)),
    ] {
        let mut m = lunch_meal();
        m.confidence = c as i32;
        let d = pb::Draft {
            id: 1,
            status: pb::DraftStatus::Ready as i32,
            proposal: Some(m.clone()),
            confident: c == pb::Confidence::High,
            ..Default::default()
        };
        let p = draft(&d, &ctx(&tz)).unwrap().proposal.unwrap();
        assert_eq!((p.confidence, p.kcal_pm), (want, pm), "{c:?}");
        m.id = 5;
        assert_eq!(meal(&m, &tz, false).confidence, want, "{c:?}");
    }
}

#[test]
fn every_status_has_its_card_and_closed_drafts_leave() {
    let tz = tz();
    let base = pb::Draft {
        id: 1,
        version: 1,
        created_at: Some(to_proto(at(13, 29))),
        captured_from: Some(to_proto(at(13, 22))),
        photos: vec![photo("k/9")],
        ..Default::default()
    };
    let with = |s: pb::DraftStatus, f: &dyn Fn(&mut pb::Draft)| {
        let mut d = base.clone();
        d.status = s as i32;
        f(&mut d);
        draft(&d, &ctx(&tz))
    };
    let p = with(pb::DraftStatus::Processing, &|d| {
        d.status_line = "🔍 Распознаю фото (1/1)…".into()
    })
    .unwrap();
    assert_eq!(
        p.status,
        Status::Processing {
            status_line: "Распознаю фото (1/1)…".into(),
            eta_s: 40
        }
    );
    assert!(!p.just_now, "photos of 13:22 are not «только что» at 13:30");
    let fresh = with(pb::DraftStatus::Processing, &|d| {
        d.captured_from = Some(to_proto(at(13, 29)))
    })
    .unwrap();
    assert!(fresh.just_now);
    assert_eq!(fresh.dateline(), "только что · 13:29");
    assert_eq!(
        with(pb::DraftStatus::Queued, &|_| {}).unwrap().status,
        Status::Queued
    );
    let n = with(pb::DraftStatus::NeedsAnswer, &|d| {
        d.question = Some(pb::DraftQuestion {
            text: "Что в кружке? Без ответа не посчитаю.".into(),
            options: vec!["Кофе".into(), "Какао".into()],
            default_option: -1,
            option_patches: vec![],
        });
        d.proposal = Some(lunch_meal());
    })
    .unwrap();
    assert_eq!(n.status, Status::NeedsAnswer);
    assert_eq!(n.headline.as_deref(), Some("Что в кружке?"));
    assert!(n.proposal.is_none(), "no kcal while it waits for an answer");
    let r = with(pb::DraftStatus::Receipt, &|d| {
        d.receipt = Some(pb::Receipt {
            store: "REWE".into(),
            total: 41.8,
            currency: "EUR".into(),
            purchased_at: Some(to_proto(at(-5, -48))),
            items: vec![pb::ReceiptItem::default(); 23],
            ..Default::default()
        })
    })
    .unwrap();
    assert_eq!(
        r.status,
        Status::Receipt {
            store: "REWE".into(),
            positions: 23,
            total: "41,80\u{00A0}€".into(),
            when: "вчера, 18:12".into()
        }
    );
    assert_eq!(
        with(pb::DraftStatus::NotFood, &|d| d.agent_text =
            "Меню, а не блюдо".into())
        .unwrap()
        .status,
        Status::NotFood {
            agent_text: "Меню, а не блюдо".into()
        }
    );
    assert_eq!(
        with(pb::DraftStatus::Failed, &|_| {}).unwrap().status,
        Status::Failed
    );
    assert!(with(pb::DraftStatus::Confirmed, &|_| {}).is_none());
    assert!(with(pb::DraftStatus::Rejected, &|_| {}).is_none());
    // An edit of a saved meal: its old total and the person's words.
    let e = with(pb::DraftStatus::Ready, &|d| {
        d.origin = pb::DraftOrigin::Edit as i32;
        d.edit_meal_id = 42;
        d.caption = "борща было меньше".into();
        d.photos.clear();
        d.edit_before = Some(pb::Meal {
            photos: vec![photo("meal/1")],
            ..lunch_meal()
        });
        d.proposal = Some(lunch_meal());
    })
    .unwrap();
    assert_eq!(
        e.status,
        Status::Edit {
            meal_label: "обед 13:05".into(),
            request: "Борща было меньше".into(),
            before_kcal: 553,
            note: String::new()
        }
    );
    assert_eq!(e.photos, vec![SharedString::from("meal/1")]);
}

#[test]
fn todays_rows_are_the_open_drafts_of_today() {
    let tz = tz();
    let mk = |id: i64, s: pb::DraftStatus, h: i64| {
        let d = pb::Draft {
            id,
            version: 1,
            status: s as i32,
            created_at: Some(to_proto(at(h, 0))),
            captured_from: Some(to_proto(at(h, 0))),
            proposal: Some(lunch_meal()),
            ..Default::default()
        };
        draft(&d, &ctx(&tz)).unwrap()
    };
    let drafts = vec![
        mk(1, pb::DraftStatus::Ready, 12),
        mk(2, pb::DraftStatus::NeedsAnswer, 9),
        mk(3, pb::DraftStatus::Processing, 13),
        mk(4, pb::DraftStatus::Ready, -5),
    ];
    let rows = day_drafts(&drafts, date(2026, 12, 26));
    assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![2, 1]);
    assert!(rows[0].needs_answer && rows[0].kcal == 0);
    assert_eq!(rows[1].caption(), "12:00, черновик ждёт");
}

fn day_pb() -> pb::Day {
    pb::Day {
        date: Some(hz_core::time::date_to_proto(date(2026, 12, 26))),
        targets_set: true,
        totals: macros(1067., 66., 46., 93., 12.),
        targets: Some(pb::DayTargets {
            base_kcal: 2100,
            adjustment_kcal: -128,
            effective_kcal: 1972,
            protein_g: 151,
            fat_g: 63,
            carbs_g: 232,
            fiber_g: 29,
            water_ml: 2700,
        }),
        water_ml: 1250,
        meals: vec![
            pb::Meal {
                id: 3,
                ..lunch_meal()
            },
            pb::Meal {
                id: 1,
                eaten_at: Some(to_proto(at(8, 40))),
                description: "Сырники со сметаной".into(),
                totals: macros(430., 26., 22., 31., 2.),
                meal_type: pb::MealType::Breakfast as i32,
                photos: vec![photo("meals/1/a")],
                ..Default::default()
            },
        ],
        activities: vec![pb::ActivityEntry {
            id: 9,
            done_at: Some(to_proto(at(10, 5))),
            kind: "walk".into(),
            minutes: 25,
            kcal: 72,
            credited_kcal: 72,
            source: pb::DataSource::AppleHealth as i32,
            ..Default::default()
        }],
        day_progress: 0.44,
        steps: 6480,
        is_today: true,
        ..Default::default()
    }
}

#[test]
fn today_has_the_plate_the_formula_and_the_meals_in_time_order() {
    let tz = tz();
    let c = DayCtx {
        tz: &tz,
        today: date(2026, 12, 26),
        letter: "С".into(),
        split: Some((200, vec![("прогулка".into(), 72)])),
    };
    let t = today(&day_pb(), &c);
    assert_eq!(t.date_label, "сб, 26\u{00A0}декабря");
    assert_eq!(
        (t.plate.base, t.plate.effective, t.plate.eaten),
        (2100, 1972, 1067)
    );
    let f = t.formula.unwrap();
    assert_eq!((f.base, f.bank_cut, f.result), (2100, 200, 1972));
    assert_eq!(f.credits, vec![("прогулка".to_string(), 72)]);
    assert_eq!(t.meals.iter().map(|m| m.id).collect::<Vec<_>>(), vec![1, 3]);
    assert_eq!(t.meals[0].sub(), "08:40, завтрак");
    assert_eq!(t.macros.len(), 4);
    assert_eq!(t.water.goal_ml, 2700);
    let m = t.movement.unwrap();
    assert_eq!(m.steps, 6480);
    assert_eq!(m.credit, Some(("Прогулка 25\u{00A0}мин".into(), 72)));
    assert_eq!(m.source, "из Здоровья, 10:05");
    // Without the bank's split the net correction is the bank's.
    let plain = DayCtx { split: None, ..c };
    assert_eq!(today(&day_pb(), &plain).formula.unwrap().bank_cut, 128);
    // No targets: no rim, no formula, no meters.
    let mut none = day_pb();
    none.targets_set = false;
    let t = today(&none, &plain);
    assert_eq!(t.plate.base, 0);
    assert!(t.formula.is_none() && t.macros.is_empty());
    none.targets = None;
    assert_eq!(
        today(&none, &plain).water.goal_ml,
        2000,
        "the bot's goal without a weight"
    );
}

#[test]
fn the_bank_splits_its_days_into_cuts_and_credits() {
    let tz = tz();
    let d = |day: i8, delta: i32, reasons: &[&str]| pb::BankDay {
        date: Some(hz_core::time::date_to_proto(date(2026, 12, day))),
        base_kcal: 2100,
        delta_kcal: delta,
        effective_kcal: 2100 + delta,
        entries: reasons.len() as i32,
        reasons: reasons.iter().map(|s| s.to_string()).collect(),
    };
    let walk = pb::ActivityEntry {
        id: 9,
        kind: "walk".into(),
        minutes: 25,
        credited_kcal: 72,
        km: 2.1,
        done_at: Some(to_proto(at(10, 5))),
        source: pb::DataSource::AppleHealth as i32,
        external_id: "HK-1".into(),
        ..Default::default()
    };
    // The board's bank: −200 for three days, the walk repaid 72 of today's.
    let b = pb::Bank {
        days: vec![
            d(26, -128, &["carry:2026-12-25", "burn:walk:25"]),
            d(27, -200, &["carry:2026-12-25"]),
            d(28, -200, &["carry:2026-12-25"]),
        ],
        total_kcal: -528,
        debt_kcal: 528,
        ..Default::default()
    };
    let v = bank(
        &b,
        std::slice::from_ref(&walk),
        None,
        date(2026, 12, 26),
        &tz,
    );
    assert_eq!(v.norm, 2100);
    assert_eq!(v.days[0].carried, -200);
    assert_eq!(v.days[0].credits, vec![("прогулка".into(), 72)]);
    assert_eq!(v.days[0].effective(), 1972);
    assert_eq!(v.total(), -528);
    assert_eq!(v.debt(), 528);
    assert_eq!(v.credits.len(), 1);
    assert_eq!(v.credits[0].sub(), "2,1\u{00A0}км · из Здоровья, 10:05");
    assert_eq!(
        v.story.as_deref(),
        Some(
            "Вчера перебор 600 — бывает. Разложили на 3\u{00A0}дня по \u{2212}200, прогулка из Здоровья уже вернула 72."
        )
    );
    assert_eq!(
        today_split(&v, date(2026, 12, 26)),
        Some((200, vec![("прогулка".into(), 72)]))
    );
    let note = carry_note(&v, &b, date(2026, 12, 25)).unwrap();
    assert!(note.surplus);
    assert_eq!(note.days.len(), 3);
    // A run of 330 repaid all of today's 200 and 130 of tomorrow's.
    let run = pb::ActivityEntry {
        id: 10,
        kind: "run".into(),
        minutes: 33,
        credited_kcal: 330,
        ..Default::default()
    };
    let b2 = pb::Bank {
        days: vec![
            d(26, 0, &["carry:2026-12-25", "burn:run:33"]),
            d(27, -70, &["carry:2026-12-25", "burn:run:33"]),
            d(28, -200, &["carry:2026-12-25"]),
        ],
        ..Default::default()
    };
    let v = bank(&b2, &[run], None, date(2026, 12, 26), &tz);
    assert_eq!(
        v.days
            .iter()
            .map(|d| (d.carried, d.credits.iter().map(|c| c.1).sum::<i64>()))
            .collect::<Vec<_>>(),
        vec![(-200, 200), (-200, 130), (-200, 0)]
    );
    // An empty bank still has today, and an incomplete yesterday gets its note.
    let v = bank(
        &pb::Bank::default(),
        &[],
        Some(pb::CarrySkip::IncompleteDay),
        date(2026, 12, 26),
        &tz,
    );
    assert_eq!(v.days.len(), 1);
    assert!(v.is_empty());
    assert!(v.note.unwrap().starts_with("Вчера одна запись"));
}

#[test]
fn a_report_draws_targets_ticks_and_the_estimate() {
    let tz = tz();
    let today = date(2026, 12, 26);
    let bar = |d: i8, kcal: f64, state: pb::BarState, cum: f64| pb::Bar {
        from: Some(hz_core::time::date_to_proto(date(2026, 12, d))),
        to: Some(hz_core::time::date_to_proto(date(2026, 12, d))),
        kcal,
        state: state as i32,
        counted_days: i32::from(state == pb::BarState::Counted),
        cum_kg: cum,
        ..Default::default()
    };
    let r = pb::Report {
        period: pb::Period::Week as i32,
        from: Some(hz_core::time::date_to_proto(date(2026, 12, 20))),
        to: Some(hz_core::time::date_to_proto(today)),
        norm_kcal: 2100.,
        maintenance_kcal: 2471.,
        avg_kcal: 2061.,
        counted: 5,
        missing: 1,
        bars: vec![
            bar(20, 1890., pb::BarState::Counted, -0.08),
            bar(21, 2070., pb::BarState::Counted, -0.13),
            bar(22, 1950., pb::BarState::Counted, -0.2),
            bar(23, 0., pb::BarState::Empty, -0.2),
            bar(24, 1960., pb::BarState::Counted, -0.27),
            bar(25, 2700., pb::BarState::Counted, -0.24),
            bar(26, 1067., pb::BarState::Partial, -0.24),
        ],
        ..Default::default()
    };
    let mut targets = BTreeMap::new();
    targets.insert(date(2026, 12, 26), 1972);
    let weights = vec![pb::WeightPoint {
        measured_at: Some(to_proto(at(-24 * 4 + 8, 0))),
        kg: 84.4,
        ..Default::default()
    }];
    let v = report(&r, &weights, &targets, Period::Week, today, None, &tz);
    assert_eq!(v.calories.days.len(), 7);
    assert_eq!(v.calories.days[6].state, BarState::Today);
    assert_eq!(v.calories.days[6].target, 1972);
    assert_eq!(v.calories.days[0].target, 2100, "no day summary: the norm");
    assert_eq!(v.calories.days[5].label, "пт, 25\u{00A0}дек");
    assert_eq!(
        v.calories.ticks.last().map(|t| t.1.as_str()),
        Some("сегодня")
    );
    let w = v.weight.as_ref().unwrap();
    // The weigh-in of the 22nd anchors the estimate: 84,4 at the end of that day.
    assert!((w.estimate[2] - 84.4).abs() < 1e-9);
    assert_eq!(w.weigh_ins, vec![(2, 84.4)]);
    assert!(w.spread[6] > w.spread[0]);
    assert_eq!(v.weigh_ins, vec![(date(2026, 12, 22), 84.4)]);
    assert!(v.has_estimate());
    // No weigh-in: no weight chart.
    assert!(
        report(&r, &[], &targets, Period::Week, today, None, &tz)
            .weight
            .is_none()
    );
}

/// The server's report ends with yesterday (`views.ReportRange`): today's bar comes from «Сегодня», drawn as not
/// finished and counted in nothing; the weight line stays at yesterday's. Weekly reports, or a day not loaded yet,
/// keep the server's bars.
#[test]
fn a_report_of_finished_days_gets_todays_bar() {
    let tz = tz();
    let today = date(2026, 12, 26);
    let bar = |d: i8, kcal: f64, state: pb::BarState, cum: f64| pb::Bar {
        from: Some(hz_core::time::date_to_proto(date(2026, 12, d))),
        to: Some(hz_core::time::date_to_proto(date(2026, 12, d))),
        kcal,
        state: state as i32,
        counted_days: i32::from(state == pb::BarState::Counted),
        cum_kg: cum,
        ..Default::default()
    };
    let r = pb::Report {
        period: pb::Period::Week as i32,
        from: Some(hz_core::time::date_to_proto(date(2026, 12, 19))),
        to: Some(hz_core::time::date_to_proto(date(2026, 12, 25))),
        norm_kcal: 2100.,
        maintenance_kcal: 2471.,
        counted: 6,
        missing: 1,
        bars: vec![
            bar(19, 2000., pb::BarState::Counted, -0.05),
            bar(20, 1890., pb::BarState::Counted, -0.13),
            bar(21, 2070., pb::BarState::Counted, -0.18),
            bar(22, 1950., pb::BarState::Counted, -0.25),
            bar(23, 0., pb::BarState::Empty, -0.25),
            bar(24, 1960., pb::BarState::Counted, -0.32),
            bar(25, 2700., pb::BarState::Counted, -0.29),
        ],
        ..Default::default()
    };
    let weights = vec![pb::WeightPoint {
        measured_at: Some(to_proto(at(-24 * 4 + 8, 0))),
        kg: 84.4,
        ..Default::default()
    }];
    let v = report(
        &r,
        &weights,
        &BTreeMap::new(),
        Period::Week,
        today,
        Some((1100, 1972)),
        &tz,
    );
    assert_eq!(v.calories.days.len(), 8);
    let last = v.calories.days.last().unwrap();
    assert_eq!(
        (last.eaten, last.target, last.state),
        (1100, 1972, BarState::Today)
    );
    assert_eq!(v.to, today, "the range ends today");
    assert_eq!(v.from, date(2026, 12, 19));
    assert_eq!(
        v.calories.ticks.last().map(|t| t.1.as_str()),
        Some("сегодня")
    );
    assert_eq!(v.default_selected(), Some(6), "the last finished day");
    assert_eq!(v.rows().len(), 7, "the table has the finished days only");
    assert!(!v.no_days());
    let w = v.weight.as_ref().unwrap();
    assert_eq!(w.estimate.len(), 8);
    assert_eq!(w.estimate[7], w.estimate[6]);
    assert_eq!(w.spread[7], w.spread[6]);
    assert!((w.estimate[3] - 84.4).abs() < 1e-9, "anchored on the 22nd");
    // The day not known yet: the server's bars.
    let plain = report(&r, &[], &BTreeMap::new(), Period::Week, today, None, &tz);
    assert_eq!(plain.calories.days.len(), 7);
    assert_eq!(plain.to, date(2026, 12, 25));
    // A weekly report keeps its weeks.
    let weekly = pb::Report {
        weekly: true,
        ..r.clone()
    };
    let wk = report(
        &weekly,
        &[],
        &BTreeMap::new(),
        Period::Quarter,
        today,
        Some((1100, 1972)),
        &tz,
    );
    assert_eq!(wk.calories.days.len(), 7);
    // A report that already has today (or ends earlier than yesterday) gets no second one.
    let late = pb::Report {
        to: Some(hz_core::time::date_to_proto(date(2026, 12, 24))),
        bars: r.bars[..6].to_vec(),
        ..r.clone()
    };
    assert_eq!(
        report(
            &late,
            &[],
            &BTreeMap::new(),
            Period::Week,
            today,
            Some((1, 1)),
            &tz
        )
        .calories
        .days
        .len(),
        6
    );
}

#[test]
fn receipts_meals_and_water_read_as_the_screens_want() {
    let tz = tz();
    let r = pb::Receipt {
        id: 5,
        purchased_at: Some(to_proto(at(-5, -48))),
        store: "REWE".into(),
        total: 41.8,
        currency: "EUR".into(),
        source: pb::ReceiptSource::Photo as i32,
        items: vec![
            pb::ReceiptItem {
                line_no: 1,
                raw_name: "Putenbrust geräuch.".into(),
                name: "Индейка копчёная".into(),
                quantity: 0.18,
                unit: "кг".into(),
                price: 3.29,
                per_100g: macros(104., 22., 1.5, 1., 0.),
                enrich_source: "openfoodfacts".into(),
                ..Default::default()
            },
            pb::ReceiptItem {
                line_no: 2,
                raw_name: "Tüte".into(),
                not_food: true,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let v = receipt(&r, &tz);
    assert_eq!(v.title(), "REWE · 41,80\u{00A0}€");
    assert_eq!(v.day, date(2026, 12, 25));
    assert_eq!(v.edible(), 1);
    assert_eq!(v.enriched(), 1);
    assert_eq!(v.lines[0].source, LineSource::OpenFoodFacts);
    assert_eq!(v.lines[1].name, "Tüte", "the printed name until it is read");

    let m = meal(
        &pb::Meal {
            id: 3,
            water_ml: 250,
            ..lunch_meal()
        },
        &tz,
        true,
    );
    assert_eq!(m.kcal(), 273, "the sum of the items as shown");
    assert_eq!(
        m.dateline(date(2026, 12, 26)),
        "обед · сб, 26\u{00A0}декабря, 13:05"
    );
    assert_eq!(m.water.as_ref().map(|w| w.ml), Some(250));
    let items = meal_items_pb(&m);
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].macros.unwrap().kcal, 245.);
    assert_eq!(
        repeat_text(&lunch_meal()),
        "Борщ, бутерброд с сельдью, салат: борщ с говядиной 350\u{00A0}г, чай с лимоном 250\u{00A0}г"
    );

    let w = pb::WaterDay {
        ml: 750,
        goal_ml: 2700,
        entries: vec![
            pb::WaterEntry {
                id: 1,
                drunk_at: Some(to_proto(at(13, 5))),
                ml: 250,
                meal_id: 3,
                ..Default::default()
            },
            pb::WaterEntry {
                id: 2,
                drunk_at: Some(to_proto(at(9, 40))),
                ml: 500,
                source: pb::DataSource::AppleHealth as i32,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let mut meals = HashMap::new();
    meals.insert(3, ("Борщ".to_string(), MealType::Lunch));
    let e = water_entries(&w, &meals, &tz);
    assert_eq!(e[0].sub(), "13:05 · из обеда");
    assert!(!e[0].removable());
    assert_eq!(e[1].source, WaterSource::Health);
    assert_eq!(e[1].title, "Бутылка");
}

#[test]
fn the_account_round_trips_its_profile_and_reads_its_zone() {
    let p = account::Profile {
        sex: Some(account::Sex::Male),
        age: Some(41),
        height_cm: Some(180),
        weight_kg: Some(84.),
        pal: 1.4,
        goal: Some(account::Goal::Lose),
        weight_from_health: true,
    };
    assert_eq!(profile(&profile_pb(&p)), p);
    assert_eq!(
        profile(&pb::Profile::default()),
        account::Profile::default()
    );
    let d = pb::DerivedTargets {
        targets: Some(pb::DailyTargets {
            kcal: 2100,
            protein_g: 151,
            fat_g: 63,
            carbs_g: 232,
        }),
        bmr_kcal: 1765,
        tdee_kcal: 2471,
        fiber_goal_g: 29,
        water_goal_ml: 2700,
        ..Default::default()
    };
    assert_eq!(derived(&d, &p), account::derive(&p));
    let view = pb::ProfileView {
        profile: Some(profile_pb(&p)),
        profile_set: true,
        targets: d.targets,
        targets_set: true,
        derived: Some(d.clone()),
        ..Default::default()
    };
    let t = targets(&view).unwrap();
    assert!(!t.manual);
    let manual = pb::ProfileView {
        targets: Some(pb::DailyTargets {
            kcal: 1800,
            ..Default::default()
        }),
        ..view
    };
    assert!(targets(&manual).unwrap().manual);

    let m = pb::Me {
        user_id: -5,
        timezone: "Europe/Berlin".into(),
        telegram_linked: true,
        telegram_username: "@sasha".into(),
        ai_consent: true,
        ..Default::default()
    };
    let v = me(&m, "Europe/Berlin", None, 412);
    assert!(v.zone.follows_phone);
    assert_eq!(v.zone.iana, "Europe/Berlin");
    assert_eq!(v.telegram.unwrap().username, "sasha");
    let picked = me(&m, "Europe/Moscow", Some("Europe/Berlin"), 0);
    assert!(!picked.zone.follows_phone);
    assert_eq!(picked.zone.iana, "Europe/Berlin");

    let tz = tz();
    let pv = link_preview(
        &pb::LinkPreview {
            telegram_name: "Саша".into(),
            telegram_meals: 412,
            telegram_since: Some(to_proto(at(-24 * 298, 12))),
            app_meals: 3,
            app_water: 2,
            ..Default::default()
        },
        &tz,
    );
    assert_eq!(pv.telegram_since, Some(date(2026, 3, 3)));
    assert!(
        pv.moving()
            .unwrap()
            .contains("3\u{00A0}приёма и 2\u{00A0}записи воды")
    );

    let u = user(
        &pb::UserUsage {
            user_id: -5,
            display_name: "Саша".into(),
            username: "sasha".into(),
            access: pb::Access::Approved as i32,
            app_account: true,
            telegram: true,
            meals_week: 26,
            created_at: Some(to_proto(at(9, 12))),
            ..Default::default()
        },
        (-5, true),
        &tz,
    );
    assert_eq!(u.name, "Саша (ты)");
    assert!(u.is_me && u.is_admin);
    assert_eq!(u.handle, "sasha");
    assert_eq!(
        system(&pb::GetSystemStatusResponse {
            storage_up: true,
            llm_provider: "claude".into(),
            drafts_queued: 1,
            ..Default::default()
        })
        .line(),
        "Сервер в порядке · ИИ: Claude · очередь: 1\u{00A0}черновик · фото: хранилище доступно"
    );
}

#[test]
fn instants_and_local_times_agree() {
    let tz = tz();
    let ms = instant(date(2026, 12, 26), Clock::hm(13, 5), &tz).unwrap();
    assert_eq!(ms, at(13, 5));
    assert_eq!(local(ms, &tz), (date(2026, 12, 26), Clock::hm(13, 5)));
    let offer = carry_offer(&pb::CarryPlan {
        source_date: Some(hz_core::time::date_to_proto(date(2026, 12, 25))),
        amount_kcal: 600,
        eaten_kcal: 2700,
        target_kcal: 2100,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(offer.amount, 600);
    assert!(!offer.deficit);
    assert!(
        carry_offer(&pb::CarryPlan {
            skip: pb::CarrySkip::AlreadyCarried as i32,
            amount_kcal: 600,
            ..Default::default()
        })
        .is_none()
    );
}

#[test]
fn bank_credits_use_each_workout_once_and_only_where_the_day_says_so() {
    let tz = tz();
    let today = date(2026, 12, 26);
    let d = |day: i8, delta: i32, reasons: &[&str]| pb::BankDay {
        date: Some(hz_core::time::date_to_proto(date(2026, 12, day))),
        base_kcal: 2100,
        delta_kcal: delta,
        effective_kcal: 2100 + delta,
        entries: reasons.len() as i32,
        reasons: reasons.iter().map(|s| s.to_string()).collect(),
    };
    let walk = |id: i64, credit: i32, done: i64| pb::ActivityEntry {
        id,
        kind: "walk".into(),
        minutes: 30,
        credited_kcal: credit,
        done_at: Some(to_proto(done)),
        ..Default::default()
    };
    let sums = |v: &[Vec<(String, i64)>]| -> Vec<Vec<i64>> {
        v.iter().map(|c| c.iter().map(|x| x.1).collect()).collect()
    };
    // Two 30-minute walks today, both into today's 200 (the server lists their tag once).
    let both = [
        d(26, -48, &["carry:2026-12-25", "burn:walk:30"]),
        d(27, -200, &["carry:2026-12-25"]),
    ];
    let acts = [walk(9, 72, at(9, 0)), walk(11, 80, at(15, 0))];
    assert_eq!(
        sums(&bank_credits(&both, &acts, today, &tz)),
        vec![vec![72, 80], vec![]]
    );
    // Yesterday's walk was used up yesterday; today's repaid 80: today's cut is 200, not 272.
    let one = [
        d(26, -120, &["carry:2026-12-25", "burn:walk:30"]),
        d(27, -200, &["carry:2026-12-25"]),
    ];
    let acts = [walk(9, 72, at(-4, 0)), walk(11, 80, at(15, 0))];
    let got = bank_credits(&one, &acts, today, &tz);
    assert_eq!(sums(&got), vec![vec![80], vec![]]);
    let v = bank(
        &pb::Bank {
            days: one.to_vec(),
            ..Default::default()
        },
        &acts,
        None,
        today,
        &tz,
    );
    assert_eq!(
        today_split(&v, today),
        Some((200, vec![("прогулка".into(), 80)]))
    );
    // Today paid off and gone from the bank: what the run left on tomorrow is all that shows.
    let spill = [
        d(27, -70, &["carry:2026-12-25", "burn:run:33"]),
        d(28, -200, &["carry:2026-12-25"]),
    ];
    let run = pb::ActivityEntry {
        id: 12,
        kind: "run".into(),
        minutes: 33,
        credited_kcal: 330,
        done_at: Some(to_proto(at(7, 0))),
        ..Default::default()
    };
    assert_eq!(
        sums(&bank_credits(
            &spill,
            std::slice::from_ref(&run),
            today,
            &tz
        )),
        vec![vec![130], vec![]]
    );
    // A one-day carry has no sibling: a walk of today repaid there fully; yesterday's is not guessed.
    let lone = [d(26, -128, &["carry:2026-12-25", "burn:walk:30"])];
    assert_eq!(
        sums(&bank_credits(&lone, &[walk(9, 72, at(10, 5))], today, &tz)),
        vec![vec![72]]
    );
    assert_eq!(
        sums(&bank_credits(&lone, &[walk(9, 72, at(-3, 0))], today, &tz)),
        vec![Vec::<i64>::new()]
    );
    // Never more than a workout repaid, whatever the tags say.
    let many = [
        d(26, -10, &["carry:2026-12-25", "burn:walk:30"]),
        d(27, -10, &["carry:2026-12-25", "burn:walk:30"]),
        d(28, -200, &["carry:2026-12-25"]),
    ];
    let acts = [walk(9, 100, at(9, 0))];
    let got = bank_credits(&many, &acts, today, &tz);
    let total: i64 = got.iter().flatten().map(|c| c.1).sum();
    assert_eq!(total, 100, "{got:?}");
}

#[test]
fn a_changed_time_dates_the_card() {
    let tz = tz();
    let ctx = DraftCtx {
        tz: &tz,
        now_ms: at(13, 30),
        auto_confirm_hours: 0,
        eta_s: 40,
    };
    let mut src = pb::Draft {
        id: 5,
        version: 2,
        status: pb::DraftStatus::Ready as i32,
        captured_from: Some(to_proto(at(13, 29))),
        captured_to: Some(to_proto(at(13, 29))),
        proposal: Some(lunch_meal()),
        ..Default::default()
    };
    let card = draft(&src, &ctx).unwrap();
    assert!(card.just_now);
    // Moved to yesterday evening: the card says so, and it is no longer «только что».
    let moved = with_eaten_at(card.clone(), &src, at(-4, 0), &tz);
    assert_eq!(moved.day, date(2026, 12, 25));
    assert_eq!((moved.from, moved.to), (Clock::hm(20, 0), Clock::hm(20, 0)));
    assert!(!moved.just_now);
    assert!(moved.dateline().contains("20:00"), "{}", moved.dateline());
    // Without a meal type from the AI the hour names it.
    src.proposal.as_mut().unwrap().meal_type = pb::MealType::Unspecified as i32;
    let card = draft(&src, &ctx).unwrap();
    assert_eq!(
        with_eaten_at(card, &src, at(8, 15), &tz).meal,
        MealType::of_hour(8)
    );
}

#[test]
fn failed_reads_say_offline_or_the_servers_words() {
    let off = hz_core::api::ApiError::new(hz_core::api::Code::Unavailable, "transport error");
    let e = load_error(&off);
    assert!(e.offline);
    assert!(e.message.starts_with("Нет связи"));
    let server = hz_core::api::ApiError::new(
        hz_core::api::Code::Internal,
        "Ошибка сервера, попробуй ещё раз.",
    );
    assert_eq!(
        load_error(&server),
        crate::stores::LoadError {
            message: "Ошибка сервера, попробуй ещё раз.".into(),
            offline: false
        }
    );
}

#[test]
fn the_server_as_the_screens_name_it() {
    let info = pb::GetServerInfoResponse {
        server_version: "2.0.0".into(),
        instance_name: "Семейный дневник 🍲".into(),
        ai_provider: "OpenRouter (Qwen3-VL)".into(),
        operator_name: "Иван Иванов".into(),
        contact: "ivan@example.org".into(),
        ..Default::default()
    };
    let v = server_view(
        "192.168.1.10:9090",
        Some(&info),
        hz_core::server::AuthMode::Local,
        "",
        false,
    );
    assert_eq!(v.url, "http://192.168.1.10:9090");
    assert_eq!(v.host, "192.168.1.10:9090");
    assert_eq!(v.instance, "Семейный дневник", "no emoji");
    assert!(v.insecure && !v.official);
    assert_eq!(v.operator, "Иван Иванов");
    // The official server before ADR-0002: nothing said, the OIDC issuer named by host.
    let old = server_view(
        "https://hvatit.siriusfrk.me",
        None,
        hz_core::server::AuthMode::Oidc,
        "https://login.example.org/auth/realms/master",
        true,
    );
    assert_eq!(old.issuer_host, "login.example.org");
    assert_eq!(old.host, "hvatit.siriusfrk.me");
    assert_eq!(old.own_name(), None);
    assert_eq!(old.provider().as_deref(), Some("Claude (Anthropic)"));
    assert!(!old.insecure && !old.login_insecure);
    assert!(!old.without_bot, "a server before ADR-0002 has its bot");
    assert_eq!(issuer_host(""), "");
    // A self-hosted OIDC server on the home network over plain HTTP, without a bot.
    let lan = server_view(
        "https://hvatit.lan",
        Some(&pb::GetServerInfoResponse {
            api_revision: 2,
            ..info.clone()
        }),
        hz_core::server::AuthMode::Oidc,
        "http://keycloak.lan:8080/realms/home",
        false,
    );
    assert!(lan.login_insecure && !lan.insecure);
    assert_eq!(lan.issuer_host, "keycloak.lan:8080");
    assert!(lan.without_bot);
    let with_bot = server_view(
        "https://hvatit.example.org",
        Some(&pb::GetServerInfoResponse {
            api_revision: 2,
            telegram_bot: "hvatit_bot".into(),
            ..info
        }),
        hz_core::server::AuthMode::Local,
        "",
        false,
    );
    assert!(!with_bot.without_bot && !with_bot.login_insecure);
}

#[test]
fn only_https_pages_of_the_server_are_opened() {
    use crate::live::server::{privacy_of, safe_page};
    assert_eq!(
        safe_page(" https://hvatit.example.org/privacy "),
        "https://hvatit.example.org/privacy"
    );
    assert_eq!(
        safe_page("http://192.168.1.10:9090/privacy"),
        "http://192.168.1.10:9090/privacy"
    );
    for bad in [
        "tel:+4930123456",
        "ru.siriusfrk.hvatit:/join?server=https://evil.example&code=AAAA-BBBB-CCCC",
        "hvatit://add",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "http://evil.example/privacy",
        "",
    ] {
        assert_eq!(safe_page(bad), "", "{bad}");
    }
    let view = |server: &str, privacy: &str| hz_core::auth::SessionView {
        server: server.into(),
        server_info: Some(pb::GetServerInfoResponse {
            privacy_url: privacy.into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert_eq!(
        privacy_of(&view("https://x.example", "tel:123"), false),
        "",
        "hidden, not opened"
    );
    assert_eq!(
        privacy_of(
            &view("https://x.example", "https://x.example/privacy"),
            false
        ),
        "https://x.example/privacy"
    );
    // The build's own server before it says its page.
    let official = hz_core::auth::SessionView {
        server: "https://hvatit.siriusfrk.me".into(),
        ..Default::default()
    };
    assert_eq!(
        privacy_of(&official, true),
        "https://hvatit.siriusfrk.me/privacy"
    );
    assert_eq!(privacy_of(&official, false), "");
}

#[test]
fn only_open_invites_are_listed() {
    let tz = jiff::tz::TimeZone::get("Europe/Berlin").unwrap();
    let now = at(12, 0);
    let open = pb::Invite {
        id: 7,
        display_name: "Мама".into(),
        admin: true,
        expires_at: Some(to_proto(now + 7 * 86_400_000)),
        ..Default::default()
    };
    let i = invite(&open, now, &tz).unwrap();
    assert_eq!((i.id, i.name.as_str(), i.admin), (7, "Мама", true));
    assert_eq!(i.expires, date(2027, 1, 2));
    assert!(!i.second_device);
    let used = pb::Invite {
        used_at: Some(to_proto(now)),
        ..open.clone()
    };
    assert_eq!(invite(&used, now, &tz), None);
    let revoked = pb::Invite {
        revoked: true,
        ..open.clone()
    };
    assert_eq!(invite(&revoked, now, &tz), None);
    let expired = pb::Invite {
        expires_at: Some(to_proto(now - 1)),
        ..open.clone()
    };
    assert_eq!(invite(&expired, now, &tz), None);
    let second = pb::Invite {
        for_user_id: -3,
        ..open.clone()
    };
    assert!(invite(&second, now, &tz).unwrap().second_device);
    let created = created_invite(
        &pb::CreateInviteResponse {
            invite: Some(open),
            code: "k7qm3xpv9dna".into(),
            join_url: " https://hvatit.example.org/join#code=K7QM-3XPV-9DNA ".into(),
        },
        now,
        &tz,
    )
    .unwrap();
    assert_eq!(created.code, "K7QM-3XPV-9DNA");
    assert_eq!(
        created.join_url,
        "https://hvatit.example.org/join#code=K7QM-3XPV-9DNA"
    );
    assert!(
        created_invite(
            &pb::CreateInviteResponse {
                code: "short".into(),
                ..Default::default()
            },
            now,
            &tz
        )
        .is_none()
    );
}

/// `GetRecipeContext` as S41 reads it: the remainder rounded, the purchases without emoji or blanks.
#[test]
fn the_recipe_context_reads_the_remainder_and_the_purchases() {
    let c = recipe_context(
        macros(904.6, 85.2, 16.8, 139.4, 17.).as_ref(),
        &["Творог 5% 🧀".into(), "  ".into(), "Яйца".into()],
        true,
    );
    assert_eq!(
        (c.kcal, c.protein, c.fat, c.carbs, c.fiber),
        (905, 85, 17, 139, 17)
    );
    assert_eq!(c.purchases, vec!["Творог 5%".to_string(), "Яйца".into()]);
    assert!(c.has_room());
    let none = recipe_context(None, &[], false);
    assert!(!none.targets_set && !none.has_room() && none.kcal == 0);
}

#[test]
fn chips_with_patches_apply_at_once_and_joined_photos_are_named() {
    let tz = tz();
    let mut d = pb::Draft {
        id: 7,
        version: 4,
        status: pb::DraftStatus::Ready as i32,
        created_at: Some(to_proto(at(13, 5))),
        captured_from: Some(to_proto(at(13, 5))),
        proposal: Some(lunch_meal()),
        refinements: vec!["Порция 450 г".into(), "Без чая".into()],
        refinement_patches: vec![
            pb::DraftPatch {
                id: "r0".into(),
                label: "Порция 450 г".into(),
                ops: vec![hz_core::patch::set_grams("i1", 450.)],
                // The fixture's totals (553) are not the sum of its two items (273): the patch's are (343).
                totals: macros(343., 0., 0., 0., 0.),
            },
            // No usable patch: this chip asks the AI.
            pb::DraftPatch {
                label: "Без чая".into(),
                ..Default::default()
            },
        ],
        joins: vec![pb::DraftJoin {
            client_group_id: "g1".into(),
            photo_keys: vec!["k2".into()],
            origin: pb::DraftOrigin::Camera as i32,
            at: Some(to_proto(at(13, 28))),
        }],
        can_undo: true,
        water: None,
        ..Default::default()
    };
    let v = draft(&d, &ctx(&tz)).unwrap();
    let pr = v.proposal.as_ref().unwrap();
    assert_eq!(
        pr.items[0].key, "i1",
        "keys of an old proposal follow the order"
    );
    assert_eq!(pr.items[1].macros.carbs, 7.);
    assert_eq!(v.instant(0).map(|i| i.kcal_after), Some(343));
    assert!(v.instant(1).is_none());
    assert_eq!(
        v.chip_kind(0),
        crate::components::chips::ChipKind::Instant(Some("\u{2212}210".into()))
    );
    assert_eq!(v.chip_kind(1), crate::components::chips::ChipKind::Ai);
    assert!(v.can_undo);
    assert_eq!(v.joins[0].id, "g1");
    assert_eq!(v.joins[0].at, Some(Clock::hm(13, 28)));
    // The app's guess of the chip is the server's: the borscht at 450 g.
    let e = crate::model::edit::DraftEdit::Chip {
        label: "Порция 450 г".into(),
        patch: v.instant(0).unwrap().patch.clone(),
    };
    let after = crate::model::edit::apply(&v, &e, None).unwrap();
    assert_eq!(after.proposal.as_ref().unwrap().kcal, 343);
    assert_eq!(after.refinements, vec!["Без чая".to_string()]);
    // An old server: no patches, every chip asks the AI.
    d.refinement_patches.clear();
    let v = draft(&d, &ctx(&tz)).unwrap();
    assert!(v.refinement_patches.is_empty());
    assert_eq!(v.chip_kind(0), crate::components::chips::ChipKind::Ai);
}

#[test]
fn products_of_the_search_read_with_their_portion() {
    let f = food(&pb::FoodSuggestion {
        name: "Творог 5%".into(),
        per_100g: macros(121., 17., 5., 3., 0.),
        grams: 0.,
        source: pb::FoodSource::Purchase as i32,
        detail: "REWE, 22 дек".into(),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(f.grams, 100., "no portion: 100 g");
    assert_eq!(f.source, crate::screens::meal::model::FoodSource::Purchase);
    assert!(food(&pb::FoodSuggestion::default()).is_none());
}
