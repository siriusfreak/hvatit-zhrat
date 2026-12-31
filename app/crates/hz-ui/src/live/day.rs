//! The day's numbers live (DESIGN.md S17/S18, S23–S28, S31): «Сегодня» from `GetDay` with the bank's split of
//! the formula line, the news and yesterday's carry; the history, the reports, the bank and its workouts, water
//! and weight, each read when its screen asks and after every change that moves it.

use std::collections::{BTreeMap, HashMap};

use gpui::Context;
use hz_core::{
    api::ApiError,
    pb,
    time::{date_from_proto, date_to_proto, to_proto},
};
use jiff::civil::Date;

use super::{LiveApp, map, rpc};
use crate::{
    fmt::Clock,
    model::MealType,
    screens::{capture::store::Repeat, charts::model::Period, charts::model::Report},
};

fn ymd(d: Date) -> String {
    format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day())
}

fn days_before(d: Date, n: i64) -> Date {
    d.checked_sub(jiff::Span::new().days(n)).unwrap_or(d)
}

/// «как вчера утром» for the meal type of now.
fn repeat_when(m: MealType) -> &'static str {
    match m {
        MealType::Breakfast => t!("как вчера утром", "like yesterday morning"),
        MealType::Lunch => t!("как вчера днём", "like yesterday afternoon"),
        MealType::Dinner => t!("как вчера вечером", "like yesterday evening"),
        MealType::Snack => t!("как вчера", "like yesterday"),
    }
}

/// The screen's «nothing yet» report of a period that could not be read.
pub(crate) fn empty_report(period: Period, today: Date) -> Report {
    Report {
        period,
        from: today,
        to: today,
        maintenance: 0,
        norm: 0,
        avg: 0,
        counted: 0,
        missing: 0,
        partial: 0,
        burn: 0,
        balance: 0,
        kg: 0.,
        kg_spread: 0.,
        calories: crate::model::charts::CaloriesChart {
            days: vec![],
            maintenance: 0,
            norm: 0,
            ticks: vec![],
        },
        weight: None,
        weigh_ins: vec![],
        estimate_now: None,
    }
}

/// A report as the server sent it (`GetReport` and the targets of its days), kept to draw it again with today's bar
/// when «Сегодня» changes; `today` is the day it was asked on.
pub(super) struct RawReport {
    resp: pb::GetReportResponse,
    targets: BTreeMap<Date, i64>,
    today: Date,
}

impl LiveApp {
    /// The reports of «Графики» may be behind the server: the one on screen is asked for again, the others when they
    /// are looked at.
    pub(super) fn reports_moved(&self, cx: &mut Context<Self>) {
        self.stores.charts.update(cx, |c, cx| c.outdated(cx));
    }

    // ------------------------------------------------ «Сегодня»

    /// `GetDay` of today, the news since the last one read and — with targets — the bank (the formula line names
    /// what carries cut and what workouts repaid).
    pub(super) fn load_today(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        if !self.signed_in() {
            return;
        }
        // Whatever moved the day (a meal of any day) moved the reports too.
        self.reports_moved(cx);
        // An answer older than one already on screen is dropped (a pull, a pass and a confirm may overlap).
        self.day_gen += 1;
        let seq = self.day_gen;
        let api = core.api.clone();
        let read = self.ui.announcement_read;
        let today = self.today;
        let fut = async move {
            let (day, news) = futures::join!(
                api.unary(pb::GetDayRequest { date: None }, |c, r| async move {
                    c.diary().get_day(r).await
                }),
                api.unary(
                    pb::ListAnnouncementsRequest { after_id: read },
                    |c, r| async move { c.account().list_announcements(r).await }
                )
            );
            let day = day?;
            let targets = day.day.as_ref().is_some_and(|d| d.targets_set);
            let bank = if targets {
                let (bank, acts) = futures::join!(
                    api.unary(pb::GetBankRequest { horizon_days: 0 }, |c, r| async move {
                        c.bank().get_bank(r).await
                    }),
                    api.unary(
                        pb::ListActivitiesRequest {
                            from: Some(date_to_proto(days_before(today, 2))),
                            to: Some(date_to_proto(today)),
                        },
                        |c, r| async move { c.activity().list_activities(r).await }
                    )
                );
                match (bank, acts) {
                    (Ok(b), Ok(a)) => b.bank.map(|b| (b, a.entries)),
                    _ => None,
                }
            } else {
                None
            };
            Ok::<_, ApiError>((day, news.ok(), bank))
        };
        let tz = self.tz();
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(_) if seq <= a.day_shown || !a.signed_in() => {
                log::debug!("live: an older GetDay of today dropped");
            }
            Ok((day, news, bank)) => {
                a.day_shown = seq;
                if let Some((raw, acts)) = bank {
                    a.note_credits(&acts, cx);
                    let view = map::bank(&raw, &acts, None, a.today, &tz);
                    a.bank_raw = Some(raw);
                    a.bank_view = Some(view);
                }
                if let Some(n) = news {
                    a.announcement = n
                        .announcements
                        .iter()
                        .filter(|x| x.id > a.ui.announcement_read)
                        .max_by_key(|x| x.id)
                        .map(map::announcement);
                }
                // The reminders plan from it (written to the core's cache with them, off the UI thread).
                a.day_raw = Some(day.clone());
                a.show_day(day, cx);
                a.replan();
            }
            // A newer read already answered: nothing to say.
            Err(_) if seq <= a.day_shown => {}
            Err(e) => {
                if e.is_offline() && a.inbox.offline_since.is_none() {
                    a.inbox.offline_since = Some(a.clock_now());
                    a.publish(cx);
                }
                // The spinner of a pull ends; what is on screen stays.
                a.stores.today.update(cx, |t, cx| t.refresh_ended(cx));
                if !e.is_offline() && !e.is_unauthenticated() {
                    a.error(e.message, cx);
                }
            }
        });
    }

    /// A `GetDay` of today onto «Сегодня» (also the cached one and the one a confirm answers with).
    pub(super) fn show_day(&mut self, resp: pb::GetDayResponse, cx: &mut Context<Self>) {
        let Some(day) = resp.day.as_ref() else { return };
        let date = day.date.as_ref().and_then(date_from_proto);
        if date.is_some_and(|d| d != self.today) {
            return;
        }
        let tz = self.tz();
        let letter = self.stores.today.read(cx).day.letter.clone();
        let split = self
            .bank_view
            .as_ref()
            .and_then(|b| map::today_split(b, self.today))
            .filter(|(cut, credits)| {
                // The bank and the day agree on today's target (else the day is newer: its net stands).
                let t = day.targets.unwrap_or_default();
                t.base_kcal as i64 - cut + credits.iter().map(|c| c.1).sum::<i64>()
                    == t.effective_kcal as i64
            });
        let ctx = map::DayCtx {
            tz: &tz,
            today: self.today,
            letter,
            split,
        };
        let mut today = map::today(day, &ctx);
        today.announcement = self.announcement.clone();
        // Meals in their undo window of deletion stay off the day (the server still has them).
        let held = self.stores.meals.read(cx).held_deletions();
        if !held.is_empty() {
            let gone: i64 = today
                .meals
                .iter()
                .filter(|m| held.contains(&m.id))
                .map(|m| m.kcal)
                .sum();
            today.meals.retain(|m| !held.contains(&m.id));
            today.plate.eaten = (today.plate.eaten - gone).max(0);
        }
        self.meal_names = day
            .meals
            .iter()
            .map(|m| {
                let row = map::meal_row(m, &tz);
                (m.id, (row.title, row.meal))
            })
            .collect();
        let plate = today.plate;
        self.stores.today.update(cx, |t, cx| {
            // The open drafts stay what the inbox has; `publish` puts them in.
            today.drafts = t.day.drafts.clone();
            today.more_drafts = t.day.more_drafts;
            t.set_day(today, cx)
        });
        // «Графики» keeps today's bar in step with the plate.
        self.redraw_reports(plate, cx);
        let skipped = self.ui.carry_skipped.clone();
        let offer = resp
            .carry_offer
            .as_ref()
            .and_then(map::carry_offer)
            .filter(|o| ymd(o.date) != skipped);
        self.stores.carry.update(cx, |c, cx| c.set_offer(offer, cx));
        self.publish(cx);
    }

    // ------------------------------------------------ S18, the bank, workouts

    pub(super) fn apply_carry(&mut self, days: u32, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let fut = rpc!(
            core,
            bank.apply_carry(pb::ApplyCarryRequest {
                spread_days: days.clamp(1, 14) as i32
            })
        );
        self.call(cx, fut, |a, res, cx| {
            match res {
                Ok(r) => {
                    if let Some(b) = r.bank {
                        a.bank_answered(b);
                    }
                }
                // Applied before (another device, a double tap): the server's state is the truth.
                Err(e) if e.has_reason(pb::Reason::AlreadyDone) => {}
                Err(e) => a.error(e.message, cx),
            }
            a.load_today(cx);
            a.load_bank(cx);
        });
    }

    /// A bank the server answered with (carry, spread): the screen and the formula follow.
    fn bank_answered(&mut self, raw: pb::Bank) {
        let tz = self.tz();
        let view = map::bank(&raw, &[], None, self.today, &tz);
        self.bank_raw = Some(raw);
        self.bank_view = Some(view);
    }

    /// S27/S28: the bank, what cleared its debt, the kinds and the weight the quote needs.
    pub(super) fn load_bank(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let api = core.api.clone();
        let today = self.today;
        let fut = async move {
            let (bank, carry, kinds, profile, acts) = futures::join!(
                api.unary(pb::GetBankRequest { horizon_days: 0 }, |c, r| async move {
                    c.bank().get_bank(r).await
                }),
                api.unary(pb::PreviewCarryRequest {}, |c, r| async move {
                    c.bank().preview_carry(r).await
                }),
                api.unary(pb::ListActivityKindsRequest {}, |c, r| async move {
                    c.activity().list_activity_kinds(r).await
                }),
                api.unary(pb::GetProfileRequest {}, |c, r| async move {
                    c.profile().get_profile(r).await
                }),
                api.unary(
                    pb::ListActivitiesRequest {
                        from: Some(date_to_proto(days_before(today, 2))),
                        to: Some(date_to_proto(today)),
                    },
                    |c, r| async move { c.activity().list_activities(r).await }
                )
            );
            Ok::<_, ApiError>((
                bank,
                carry.ok(),
                kinds.ok(),
                profile.ok(),
                acts.map(|a| a.entries).unwrap_or_default(),
            ))
        };
        let tz = self.tz();
        self.call(cx, fut, move |a, res, cx| {
            let Ok((bank, carry, kinds, profile, acts)) = res else {
                return;
            };
            let weight = profile
                .and_then(|p| p.view)
                .and_then(|v| v.profile)
                .map(|p| p.weight_kg)
                .unwrap_or(0.);
            if let Some(k) = kinds {
                let kinds = k.kinds.iter().map(map::activity_kind).collect();
                a.stores.bank.update(cx, |b, cx| b.set_kinds(kinds, cx));
            }
            a.note_credits(&acts, cx);
            let skip = carry
                .and_then(|c| c.plan)
                .and_then(|p| pb::CarrySkip::try_from(p.skip).ok());
            let today = a.today;
            match bank {
                Ok(r) => {
                    let raw = r.bank.unwrap_or_default();
                    let v = map::bank(&raw, &acts, skip, today, &tz);
                    a.bank_raw = Some(raw);
                    a.bank_view = Some(v.clone());
                    a.stores
                        .bank
                        .update(cx, |b, cx| b.set_bank(today, v, weight, cx));
                }
                // No targets: no bank (S27 offers to set a norm), nothing made up.
                Err(e) if e.has_reason(pb::Reason::NoTargets) => {
                    a.stores
                        .bank
                        .update(cx, |b, cx| b.set_no_targets(today, cx));
                }
                Err(e) => {
                    a.report(&e, cx);
                    let err = map::load_error(&e);
                    a.stores.bank.update(cx, |b, cx| b.bank_failed(err, cx));
                }
            }
        });
    }

    pub(super) fn spread_bank(&mut self, days: u32, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let fut = rpc!(
            core,
            bank.spread_bank(pb::SpreadBankRequest {
                days: days.clamp(1, 14) as i32
            })
        );
        self.call(cx, fut, |a, res, cx| {
            match res {
                Ok(r) => {
                    if let Some(b) = r.bank {
                        a.bank_answered(b);
                    }
                }
                Err(e) => a.error(e.message, cx),
            }
            a.load_bank(cx);
            a.load_today(cx);
        });
    }

    pub(super) fn log_activity(
        &mut self,
        kind: String,
        minutes: u32,
        km: f64,
        floors: u32,
        ended: Option<(Date, Clock)>,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core() else { return };
        let amount = if km > 0. {
            pb::ActivityAmount {
                km,
                ..Default::default()
            }
        } else if floors > 0 {
            pb::ActivityAmount {
                floors: floors as i32,
                ..Default::default()
            }
        } else {
            pb::ActivityAmount {
                minutes: minutes as i32,
                ..Default::default()
            }
        };
        let tz = self.tz();
        let req = pb::LogActivityRequest {
            kind,
            amount: Some(amount),
            done_at: ended
                .and_then(|(d, t)| map::instant(d, t, &tz))
                .map(to_proto),
            ..Default::default()
        };
        let fut = rpc!(core, activity.log_activity(req));
        self.call(cx, fut, |a, res, cx| {
            if let Err(e) = res {
                a.error(e.message, cx);
            }
            a.load_bank(cx);
            a.load_today(cx);
        });
    }

    pub(super) fn delete_activity(
        &mut self,
        id: i64,
        external_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core() else { return };
        if id <= 0 {
            // Logged on this screen a moment ago: its server id comes with the next read of the bank.
            log::info!("live: «Не засчитывать» of a workout not read back yet ({external_id:?})");
            self.load_bank(cx);
            return;
        }
        let fut = rpc!(
            core,
            activity.delete_activity(pb::DeleteActivityRequest { activity_id: id })
        );
        self.call(cx, fut, |a, res, cx| {
            if let Err(e) = res {
                a.error(e.message, cx);
            }
            a.load_bank(cx);
            a.load_today(cx);
        });
    }

    // ------------------------------------------------ water and weight

    fn water_answered(&mut self, w: pb::WaterDay, cx: &mut Context<Self>) {
        // The reminders («Вода») plan from the day as it is now.
        if let Some(d) = self.day_raw.as_mut().and_then(|r| r.day.as_mut()) {
            d.water_ml = w.ml;
        }
        let tz = self.tz();
        let entries = map::water_entries(&w, &self.meal_names, &tz);
        let now = self.clock_now();
        let ml = w.ml as i64;
        self.stores.today.update(cx, |t, cx| {
            if t.day.water.ml != ml {
                t.day.water.ml = ml;
                cx.notify();
            }
        });
        self.stores
            .water
            .update(cx, |s, cx| s.set_entries(entries, now, cx));
    }

    pub(super) fn add_water(&mut self, ml: i32, cx: &mut Context<Self>) {
        self.add_water_req(
            pb::AddWaterRequest {
                ml: ml.clamp(10, 5000),
                drunk_at: None,
                source: pb::DataSource::Manual as i32,
                external_id: String::new(),
                container_id: 0,
                fraction: 0.,
            },
            cx,
        );
    }

    /// `AddWater` (also from a container, ADR-0005): the day's water from its answer.
    pub(super) fn add_water_req(&mut self, req: pb::AddWaterRequest, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let fut = rpc!(core, water.add_water(req));
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(r) => {
                if let Some(w) = r.water {
                    a.water_answered(w, cx);
                }
                a.replan();
                a.health_sync(cx);
            }
            Err(e) => {
                a.error(e.message, cx);
                a.load_water(cx);
            }
        });
    }

    pub(super) fn undo_water(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let fut = rpc!(core, water.undo_last_water(pb::UndoLastWaterRequest {}));
        self.call(cx, fut, |a, res, cx| match res {
            Ok(r) => {
                if let Some(w) = r.water {
                    a.water_answered(w, cx);
                }
                a.replan();
                a.health_sync(cx);
            }
            Err(e) => {
                a.error(e.message, cx);
                a.load_water(cx);
            }
        });
    }

    pub(super) fn load_water(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let fut = rpc!(core, water.get_water(pb::GetWaterRequest { date: None }));
        self.call(cx, fut, |a, res, cx| match res {
            Ok(r) => {
                if let Some(w) = r.water {
                    a.water_answered(w, cx);
                }
            }
            Err(e) => {
                let now = a.clock_now();
                // The skeleton ends with what the app knows.
                a.stores.water.update(cx, |s, cx| {
                    let list = s.entries();
                    s.set_entries(list, now, cx)
                });
                if !e.is_offline() {
                    a.error(e.message, cx);
                }
            }
        });
    }

    pub(super) fn add_weight(&mut self, kg: f64, update_profile: bool, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let req = pb::AddWeightRequest {
            kg,
            measured_at: None,
            update_profile,
        };
        let fut = rpc!(core, progress.add_weight(req));
        self.call(cx, fut, move |a, res, cx| {
            match res {
                Ok(_) => {
                    a.weighed();
                    if update_profile {
                        a.load_profile(cx);
                        a.load_today(cx);
                    }
                }
                Err(e) => a.error(e.message, cx),
            }
            a.stores.charts.update(cx, |c, cx| c.clear(cx));
        });
    }

    // ------------------------------------------------ workouts from Health

    /// Workouts that repaid debt: the first read learns them; a new one from Health afterwards gets the toast of
    /// §10 S17 «Прогулка 25 мин погасила 72 ккал долга — Отменить» (the bank store holds its undo).
    pub(super) fn note_credits(&mut self, acts: &[pb::ActivityEntry], cx: &mut Context<Self>) {
        let first = self.known_credits.is_none();
        let known = self.known_credits.get_or_insert_with(Default::default);
        let fresh: Vec<pb::ActivityEntry> = acts
            .iter()
            .filter(|a| a.credited_kcal > 0 && known.insert(a.id))
            .cloned()
            .collect();
        if first {
            return;
        }
        let tz = self.tz();
        for a in fresh.iter().filter(|a| map::credit_from_health(a)) {
            let credit = map::credit(a, &tz);
            let bank_known = self.stores.bank.read(cx).bank.is_some();
            if bank_known {
                self.stores
                    .bank
                    .update(cx, |b, cx| b.health_credit(credit, cx));
            } else {
                let verb = crate::model::Gender::paid_off(&credit.title);
                self.info(
                    crate::icons::Ic::HeartPulse,
                    tf!(
                        "{} {verb} {} долга",
                        "{} {verb} {} of debt",
                        credit.title,
                        crate::fmt::kcal(credit.repaid as f64)
                    ),
                    cx,
                );
            }
        }
    }

    /// After a Health import: what the workouts repaid (yesterday and today).
    pub(super) fn check_credits(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let today = self.today;
        let fut = rpc!(
            core,
            activity.list_activities(pb::ListActivitiesRequest {
                from: Some(date_to_proto(days_before(today, 1))),
                to: Some(date_to_proto(today)),
            })
        );
        self.call(cx, fut, |a, res, cx| {
            if let Ok(r) = res {
                a.note_credits(&r.entries, cx);
                if a.known_credits.as_ref().is_some_and(|k| !k.is_empty()) {
                    a.load_today(cx);
                }
            }
        });
    }

    // ------------------------------------------------ the history and the reports

    pub(super) fn load_days(&mut self, from: Date, to: Date, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let api = core.api.clone();
        let fut = async move {
            let (days, acts) = futures::join!(
                api.unary(
                    pb::ListDaysRequest {
                        from: Some(date_to_proto(from)),
                        to: Some(date_to_proto(to)),
                    },
                    |c, r| async move { c.diary().list_days(r).await }
                ),
                api.unary(
                    pb::ListActivitiesRequest {
                        from: Some(date_to_proto(from)),
                        to: Some(date_to_proto(to)),
                    },
                    |c, r| async move { c.activity().list_activities(r).await }
                )
            );
            Ok::<_, ApiError>((days?, acts.map(|a| a.entries).unwrap_or_default()))
        };
        let tz = self.tz();
        self.call(cx, fut, move |a, res, cx| match res {
            Ok((days, acts)) => {
                let mut workouts: HashMap<Date, u32> = HashMap::new();
                for e in &acts {
                    if let Some(ms) = hz_core::time::opt_ms(&e.done_at) {
                        *workouts.entry(map::local(ms, &tz).0).or_default() += 1;
                    }
                }
                let list = days
                    .days
                    .iter()
                    .filter(|d| d.entries > 0)
                    .filter_map(|d| {
                        let date = d.date.as_ref().and_then(date_from_proto)?;
                        map::day_summary(d, workouts.get(&date).copied().unwrap_or(0))
                    })
                    .collect();
                a.stores
                    .history
                    .update(cx, |h, cx| h.set_days(from, to, list, cx));
            }
            // S23 says why, with «Повторить» (its skeletons would wait for ever).
            Err(e) => {
                let err = map::load_error(&e);
                a.stores
                    .history
                    .update(cx, |h, cx| h.days_failed(from, to, err, cx));
            }
        });
    }

    pub(super) fn load_day(&mut self, date: Date, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let fut = rpc!(
            core,
            diary.get_day(pb::GetDayRequest {
                date: Some(date_to_proto(date))
            })
        );
        let tz = self.tz();
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(r) => {
                let note = match (&a.bank_view, &a.bank_raw) {
                    (Some(v), Some(raw)) => map::carry_note(v, raw, date),
                    _ => None,
                };
                if let Some(day) = r.day.as_ref().and_then(|d| map::past_day(d, &tz, note)) {
                    a.stores.history.update(cx, |h, cx| h.set_day(day, cx));
                }
            }
            Err(e) => {
                let err = map::load_error(&e);
                a.stores
                    .history
                    .update(cx, |h, cx| h.day_failed(date, err, cx));
            }
        });
    }

    /// S25: the report of a period, the effective targets of its days (`ListDays`: the step line), its weigh-ins.
    pub(super) fn load_report(&mut self, period: Period, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let api = core.api.clone();
        let fut = async move {
            let r = api
                .unary(
                    pb::GetReportRequest {
                        period: map::period_pb(period) as i32,
                    },
                    |c, r| async move { c.progress().get_report(r).await },
                )
                .await?;
            let rep = r.report.clone().unwrap_or_default();
            let days = match (rep.from, rep.to) {
                (Some(from), Some(to)) => api
                    .unary(
                        pb::ListDaysRequest {
                            from: Some(from),
                            to: Some(to),
                        },
                        |c, r| async move { c.diary().list_days(r).await },
                    )
                    .await
                    .map(|d| d.days)
                    .unwrap_or_default(),
                _ => vec![],
            };
            Ok::<_, ApiError>((r, days))
        };
        let tz = self.tz();
        self.call(cx, fut, move |a, res, cx| {
            let today = a.today;
            let report = match res {
                Ok(_) if !a.signed_in() => return,
                Ok((r, days)) => {
                    // Today's bar is what «Сегодня» shows (the server's report ends yesterday).
                    let today_day = a.today_numbers(cx);
                    let targets: BTreeMap<Date, i64> = days
                        .iter()
                        .filter_map(|d| {
                            Some((
                                d.date.as_ref().and_then(date_from_proto)?,
                                d.effective_kcal as i64,
                            ))
                        })
                        .collect();
                    let report = match r.report.as_ref() {
                        Some(rep) => {
                            map::report(rep, &r.weights, &targets, period, today, today_day, &tz)
                        }
                        None => empty_report(period, today),
                    };
                    a.reports_raw.insert(
                        period,
                        RawReport {
                            resp: r,
                            targets,
                            today,
                        },
                    );
                    report
                }
                // No norm or no profile yet is the screen's own state («заполни профиль»), not an error.
                Err(e)
                    if e.has_reason(pb::Reason::NoTargets)
                        || e.has_reason(pb::Reason::NoProfile) =>
                {
                    empty_report(period, today)
                }
                // Anything else is not cached: the screen says why, with «Повторить».
                Err(e) => {
                    let err = map::load_error(&e);
                    a.stores
                        .charts
                        .update(cx, |c, cx| c.report_failed(period, err, cx));
                    return;
                }
            };
            a.stores.charts.update(cx, |c, cx| c.set_report(report, cx));
        });
    }

    /// What today's bar of «Графики» shows: «Сегодня»'s plate (eaten, the target with the bank), once today's
    /// day is known.
    fn today_numbers(&self, cx: &Context<Self>) -> Option<(i64, i64)> {
        let today = self.today;
        self.day_raw
            .as_ref()
            .and_then(|d| d.day.as_ref())
            .and_then(|d| d.date.as_ref().and_then(date_from_proto))
            .filter(|d| *d == today)
            .map(|_| {
                let p = self.stores.today.read(cx).day.plate;
                (p.eaten, p.effective)
            })
    }

    /// «Сегодня» changed: every report on hand is drawn again from what the server sent, with today's bar at the
    /// new `plate` (the server's report ends yesterday; that bar is the app's own). Reports of another day, or
    /// forgotten by the store since (a new day, another person), are left to their next `GetReport`.
    pub(super) fn redraw_reports(
        &mut self,
        plate: crate::model::day::Plate,
        cx: &mut Context<Self>,
    ) {
        let today = self.today;
        let tz = self.tz();
        let numbers = Some((plate.eaten, plate.effective));
        let fresh: Vec<Report> = {
            let charts = self.stores.charts.read(cx);
            self.reports_raw
                .iter()
                .filter(|(p, raw)| raw.today == today && charts.report_of(**p).is_some())
                .filter_map(|(p, raw)| {
                    let rep = raw.resp.report.as_ref()?;
                    let r = map::report(
                        rep,
                        &raw.resp.weights,
                        &raw.targets,
                        *p,
                        today,
                        numbers,
                        &tz,
                    );
                    (charts.report_of(*p) != Some(&r)).then_some(r)
                })
                .collect()
        };
        for r in fresh {
            self.stores.charts.update(cx, |c, cx| c.set_report(r, cx));
        }
    }

    /// The add sheet's «Повторить»: the meal of yesterday of the same kind as now.
    pub(super) fn load_repeat(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let yesterday = days_before(self.today, 1);
        let fut = rpc!(
            core,
            diary.get_day(pb::GetDayRequest {
                date: Some(date_to_proto(yesterday))
            })
        );
        let tz = self.tz();
        let kind = MealType::of_hour(self.clock_now().hour());
        self.call(cx, fut, move |a, res, cx| {
            let Ok(r) = res else { return };
            let meal = r.day.as_ref().and_then(|d| {
                d.meals
                    .iter()
                    .filter(|m| map::meal_row(m, &tz).meal == kind)
                    .max_by_key(|m| hz_core::time::opt_ms(&m.eaten_at).unwrap_or(0))
                    .cloned()
            });
            let repeat = meal.map(|m| {
                let row = map::meal_row(&m, &tz);
                Repeat {
                    meal_id: m.id,
                    when: repeat_when(kind).to_string(),
                    title: row.title,
                    kcal: row.kcal,
                }
            });
            a.stores.capture.update(cx, |c, cx| {
                if c.repeat != repeat {
                    c.repeat = repeat;
                    cx.notify();
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    #[test]
    fn small_helpers() {
        assert_eq!(ymd(date(2026, 3, 5)), "2026-03-05");
        assert_eq!(days_before(date(2026, 12, 1), 2), date(2026, 11, 29));
        assert_eq!(repeat_when(MealType::Breakfast), "как вчера утром");
        let r = empty_report(Period::Month, date(2026, 12, 26));
        assert!(r.no_days());
        assert!(!r.has_estimate());
    }
}
