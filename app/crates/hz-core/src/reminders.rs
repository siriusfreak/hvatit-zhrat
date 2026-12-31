//! The local notification plan for the next 48 hours (ADR A15), recomputed on every app open and background
//! run and handed to `notify.schedule`, which replaces the previous plan.
//!
//! [`plan`] is pure: the device zone, today's numbers and the settings in, at most [`MAX_NOTIFICATIONS`]
//! notifications out, sorted by time, with stable ids («meal-20261226-1330») so a re-plan replaces rather than
//! duplicates. What it knows about the future is only today's day: tomorrow's meal check-ins are always
//! planned, today's are skipped when a meal is already logged within 2 h before; water nudges only while
//! behind the pace of the goal; nothing inside the quiet hours.
use jiff::{civil::Date, tz::TimeZone};

use crate::{
    format::{self, words},
    pb,
    platform::{LocalNotification, NotifyCategory},
    storage::{ClockTime, ReminderSettings},
    time::{self, HOUR_MS, MINUTE_MS},
};

pub const HORIZON_MS: i64 = 48 * HOUR_MS;
/// iOS keeps 64 pending requests per app; leave room for what the system or a show() adds.
pub const MAX_NOTIFICATIONS: usize = 60;
/// A meal logged this long before a check-in makes it unnecessary.
pub const MEAL_LOOKBACK_MS: i64 = 2 * HOUR_MS;
/// Water nudges: every 2 hours 10:00–20:00.
pub const WATER_HOURS: [u8; 6] = [10, 12, 14, 16, 18, 20];
/// Drunk + this much below the pace still counts as on track.
pub const WATER_SLACK_ML: f64 = 150.0;
/// The waking day of the pace (as the server's Day.day_progress): 07:00–22:00.
const WAKE_FROM_MIN: f64 = 7.0 * 60.0;
const WAKE_LEN_MIN: f64 = 15.0 * 60.0;
/// Nothing is scheduled closer to now than this (it would fire while the plan is being written).
const MIN_LEAD_MS: i64 = MINUTE_MS;

pub const LINK_ADD: &str = "hvatit://add";
pub const LINK_TODAY: &str = "hvatit://today";
pub const LINK_INBOX: &str = "hvatit://inbox";

/// `hvatit://inbox?drafts=12:3,15:1`: the inbox, naming the drafts (id:version) a notification offers to
/// «Записать все» — the action confirms exactly those versions (DESIGN.md §11). No drafts: the plain inbox link.
pub fn inbox_link(named: &[pb::DraftRef]) -> String {
    if named.is_empty() {
        return LINK_INBOX.to_string();
    }
    let list = named
        .iter()
        .map(|r| format!("{}:{}", r.draft_id, r.version))
        .collect::<Vec<_>>()
        .join(",");
    format!("{LINK_INBOX}?drafts={list}")
}

/// The drafts a notification payload names (see [`inbox_link`]); empty when it names none. Malformed entries and
/// repeats are skipped.
pub fn named_drafts(payload: &str) -> Vec<pb::DraftRef> {
    let Some(list) = crate::fake::query_param(payload, "drafts") else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    list.split(',')
        .filter_map(|item| {
            let (id, version) = item.trim().split_once(':')?;
            let r = pb::DraftRef {
                draft_id: id.trim().parse().ok()?,
                version: version.trim().parse().ok()?,
            };
            (r.draft_id > 0 && seen.insert(r.draft_id)).then_some(r)
        })
        .collect()
}

/// What is known about today (from `DiaryService.GetDay`).
#[derive(Clone, Debug, PartialEq)]
pub struct DayFacts {
    /// The local date these numbers belong to; ignored when it is not today.
    pub date: Date,
    pub eaten_kcal: f64,
    /// Effective target of the day; 0 = no targets.
    pub target_kcal: i32,
    pub water_ml: i32,
    pub water_goal_ml: i32,
    /// eaten_at of every meal of the day.
    pub meal_times_ms: Vec<i64>,
}

impl DayFacts {
    pub fn from_day(day: &pb::Day) -> Option<Self> {
        let date = time::date_from_proto(day.date.as_ref()?)?;
        let targets = day.targets.unwrap_or_default();
        Some(Self {
            date,
            eaten_kcal: day.totals.as_ref().map(|t| t.kcal).unwrap_or(0.0),
            target_kcal: if day.targets_set {
                targets.effective_kcal
            } else {
                0
            },
            water_ml: day.water_ml,
            water_goal_ml: targets.water_ml,
            meal_times_ms: day
                .meals
                .iter()
                .filter_map(|m| time::opt_ms(&m.eaten_at))
                .collect(),
        })
    }
}

pub struct PlanInput<'a> {
    pub now_ms: i64,
    /// The device zone.
    pub tz: &'a TimeZone,
    pub settings: &'a ReminderSettings,
    pub today: Option<&'a DayFacts>,
    /// Drafts that wait for the person (ListDrafts.open_count).
    pub open_drafts: u32,
    /// The drafts the «Черновики ждут» reminders offer to «Записать все» (confirmable when planned, at those
    /// versions; a draft changed by then is skipped).
    pub named_drafts: &'a [pb::DraftRef],
    /// When the person last weighed (Health or the app), for the morning weigh-in.
    pub last_weight_ms: Option<i64>,
}

/// The plan: ≤ 60 notifications in the next 48 hours, sorted by time.
pub fn plan(input: &PlanInput) -> Vec<LocalNotification> {
    let s = input.settings;
    if !s.enabled {
        return Vec::new();
    }
    let tz = input.tz;
    let today = time::local_date(input.now_ms, tz);
    let facts = input.today.filter(|f| f.date == today);
    let window = (input.now_ms + MIN_LEAD_MS, input.now_ms + HORIZON_MS);
    let mut out = Vec::new();
    let mut day = today;
    for offset in 0..=2 {
        if offset > 0 {
            match day.tomorrow() {
                Ok(d) => day = d,
                Err(_) => break,
            }
        }
        let p = DayPlanner {
            day,
            tz,
            s,
            window,
            facts: if offset == 0 { facts } else { None },
            input,
        };
        p.meals(&mut out);
        p.water(&mut out);
        p.weigh_in(&mut out);
        p.summary(&mut out);
        p.drafts(&mut out);
    }
    out.sort_by(|a, b| a.at_ms.cmp(&b.at_ms).then_with(|| a.id.cmp(&b.id)));
    out.dedup_by(|a, b| a.id == b.id);
    out.truncate(MAX_NOTIFICATIONS);
    out
}

/// Is a local time of day inside the quiet hours [from, to) (wrapping past midnight)?
pub fn in_quiet_hours(t: ClockTime, from: ClockTime, to: ClockTime) -> bool {
    let (t, a, b) = (t.minutes(), from.minutes(), to.minutes());
    match a.cmp(&b) {
        std::cmp::Ordering::Equal => false,
        std::cmp::Ordering::Less => t >= a && t < b,
        std::cmp::Ordering::Greater => t >= a || t < b,
    }
}

/// Share of the waking day 07:00–22:00 gone at a local time (0..1).
pub fn day_progress(t: ClockTime) -> f64 {
    ((f64::from(t.minutes()) - WAKE_FROM_MIN) / WAKE_LEN_MIN).clamp(0.0, 1.0)
}

/// The instant of a local wall-clock time on `day` (a time inside a DST gap moves forward, as clocks do).
pub fn instant_of(day: Date, t: ClockTime, tz: &TimeZone) -> Option<i64> {
    let dt = day.at(t.hour() as i8, t.minute() as i8, 0, 0);
    dt.to_zoned_datetime(tz.clone())
        .ok()
        .map(|z| z.timestamp().as_millisecond())
}

struct DayPlanner<'a> {
    day: Date,
    tz: &'a TimeZone,
    s: &'a ReminderSettings,
    window: (i64, i64),
    /// Today's numbers, only for today.
    facts: Option<&'a DayFacts>,
    input: &'a PlanInput<'a>,
}

impl DayPlanner<'_> {
    /// The instant of `t` on this day, when it is in the window and outside quiet hours.
    fn slot(&self, t: ClockTime) -> Option<i64> {
        if in_quiet_hours(t, self.s.quiet_from, self.s.quiet_to) {
            return None;
        }
        let at = instant_of(self.day, t, self.tz)?;
        (at >= self.window.0 && at <= self.window.1).then_some(at)
    }

    fn ymd(&self) -> String {
        time::ymd_compact(self.day)
    }

    fn variant(&self, salt: usize, len: usize) -> usize {
        ((time::day_ordinal(self.day).rem_euclid(1 << 20) as usize) + salt) % len.max(1)
    }

    fn meals(&self, out: &mut Vec<LocalNotification>) {
        for (i, slot) in self.s.meals.iter().enumerate().filter(|(_, m)| m.enabled) {
            let Some(at) = self.slot(slot.time) else {
                continue;
            };
            if let Some(f) = self.facts
                && f.meal_times_ms
                    .iter()
                    .any(|&m| m <= at && m >= at - MEAL_LOOKBACK_MS)
            {
                continue;
            }
            let label = slot.display_label();
            let meal = label.to_lowercase();
            let body = match self.variant(i, 5) {
                0 => t!(
                    "Сфотографируй тарелку — остальное посчитаю сам.",
                    "Snap your plate — I'll do the counting."
                )
                .to_string(),
                1 => t!(
                    "Еда уже на столе? Сфоткай, пока не остыла, — дальше моя забота.",
                    "Food on the table? Snap it before it gets cold — the rest is on me."
                )
                .to_string(),
                2 => tf!(
                    "Одно фото — и {meal} в дневнике. Считать калории — моя работа.",
                    "One photo and your {meal} is in the diary. Counting calories is my job."
                ),
                3 => t!(
                    "Дневник ждёт. Даже если там «всего лишь печенье» — я не осуждаю.",
                    "The diary is waiting. Even if it was “just a cookie” — no judgment."
                )
                .to_string(),
                _ => t!(
                    "Тарелка уже пустая? Расскажи парой слов, что на ней было.",
                    "Plate already empty? Tell me in a few words what was on it."
                )
                .to_string(),
            };
            out.push(LocalNotification {
                id: format!("meal-{}-{}", self.ymd(), slot.time.compact()),
                at_ms: at,
                title: format!("{label}?"),
                body,
                category: NotifyCategory::Reminder,
                payload: LINK_ADD.into(),
                thread: "reminders".into(),
            });
        }
    }

    fn water(&self, out: &mut Vec<LocalNotification>) {
        if !self.s.water {
            return;
        }
        // The goal comes from today's day; tomorrow is planned with the same goal, from zero.
        let Some(goal) = self.input.today.map(|f| f.water_goal_ml).filter(|g| *g > 0) else {
            return;
        };
        let drunk = self.facts.map(|f| f.water_ml).unwrap_or(0);
        for (i, hour) in WATER_HOURS.iter().enumerate() {
            let t = ClockTime::new(*hour, 0);
            let Some(at) = self.slot(t) else { continue };
            let expected = f64::from(goal) * day_progress(t);
            if f64::from(drunk) + WATER_SLACK_ML >= expected {
                continue;
            }
            let body = if self.facts.is_some() {
                let (d, g, e) = (
                    format::water(drunk.into()),
                    format::water(goal.into()),
                    format::water(expected.round() as i64),
                );
                match self.variant(i, 3) {
                    0 => tf!(
                        "Сегодня {d} из {g}. Стакан воды — и график снова в норме.",
                        "{d} of {g} today. One glass of water and you're back on track."
                    ),
                    1 => tf!(
                        "К этому часу по плану {e}, а записано {d}. Один стакан решает.",
                        "The plan says {e} by now, the diary says {d}. One glass fixes that."
                    ),
                    _ => tf!(
                        "Пора попить: {d} из {g}. Чай тоже считается, если без сахара.",
                        "Time for a drink: {d} of {g}. Tea counts too, if there's no sugar."
                    ),
                }
            } else {
                match self.variant(i, 2) {
                    0 => t!(
                        "Стакан воды сейчас — плюс к норме и минус к ложному голоду.",
                        "A glass of water now: closer to your target, and less fake hunger."
                    )
                    .to_string(),
                    _ => t!(
                        "Напоминаю про воду. Это быстрее, чем кажется.",
                        "A reminder about water. It's quicker than it seems."
                    )
                    .to_string(),
                }
            };
            out.push(LocalNotification {
                id: format!("water-{}-{}", self.ymd(), t.compact()),
                at_ms: at,
                title: t!("Вода", "Water").into(),
                body,
                category: NotifyCategory::Water,
                payload: LINK_TODAY.into(),
                thread: "water".into(),
            });
        }
    }

    fn weigh_in(&self, out: &mut Vec<LocalNotification>) {
        if !self.s.weigh_in {
            return;
        }
        let Some(at) = self.slot(self.s.weigh_in_time) else {
            return;
        };
        if self
            .input
            .last_weight_ms
            .is_some_and(|ms| time::local_date(ms, self.tz) == self.day)
        {
            return;
        }
        let body = match self.variant(0, 3) {
            0 => t!(
                "Утро — лучшее время для весов: до завтрака и кофе. Просто цифра, без оценок.",
                "Morning is the best time to weigh in: before breakfast and coffee. Just a number, no verdicts."
            ),
            1 => t!(
                "Встань на весы и сфоткай экран — запишу сам.",
                "Step on the scale and snap the display — I'll log it."
            ),
            _ => t!(
                "Весы ждут. Цифра — это просто данные, а не приговор.",
                "The scale is waiting. A number is just data, not a verdict."
            ),
        };
        out.push(LocalNotification {
            id: format!("weight-{}", self.ymd()),
            at_ms: at,
            title: t!("Взвешивание", "Weigh-in").into(),
            body: body.into(),
            category: NotifyCategory::Weight,
            payload: LINK_TODAY.into(),
            thread: "weight".into(),
        });
    }

    fn summary(&self, out: &mut Vec<LocalNotification>) {
        if !self.s.summary {
            return;
        }
        let Some(at) = self.slot(self.s.summary_time) else {
            return;
        };
        let body = match self.facts {
            Some(f) if f.meal_times_ms.is_empty() => t!(
                "В дневнике сегодня пусто. Если что-то было — ещё не поздно записать.",
                "Nothing in the diary today. If you ate something, it's not too late to log it."
            )
            .to_string(),
            Some(f) => {
                let eaten = format::kcal(f.eaten_kcal);
                let water = if f.water_goal_ml > 0 {
                    tf!(
                        " Вода — {} из {}.",
                        " Water: {} of {}.",
                        format::water(f.water_ml.into()),
                        format::water(f.water_goal_ml.into())
                    )
                } else if f.water_ml > 0 {
                    tf!(
                        " Вода — {}.",
                        " Water: {}.",
                        format::water(f.water_ml.into())
                    )
                } else {
                    String::new()
                };
                if f.target_kcal <= 0 {
                    let n = format::count(f.meal_times_ms.len() as i64, words::MEALS);
                    tf!(
                        "Сегодня {eaten}, {n}.{water}",
                        "Today: {eaten}, {n}.{water}"
                    )
                } else {
                    let target = format::kcal(f64::from(f.target_kcal));
                    let left = f64::from(f.target_kcal) - f.eaten_kcal;
                    if left >= 0.0 {
                        tf!(
                            "Сегодня {eaten} из {target}, осталось {}.{water}",
                            "Today: {eaten} of {target}, {} left.{water}",
                            format::kcal(left)
                        )
                    } else {
                        tf!(
                            "Сегодня {eaten} из {target}: перебор {}. Ничего страшного — банк разложит.{water}",
                            "Today: {eaten} of {target}, {} over. No big deal — the bank will spread it out.{water}",
                            format::kcal(-left)
                        )
                    }
                }
            }
            None => t!(
                "Загляни в итоги дня: там всё честно посчитано.",
                "Check your day's summary: it's all counted, no fudging."
            )
            .to_string(),
        };
        out.push(LocalNotification {
            id: format!("summary-{}", self.ymd()),
            at_ms: at,
            title: t!("Итоги дня", "Daily summary").into(),
            body,
            category: NotifyCategory::Summary,
            payload: LINK_TODAY.into(),
            thread: "summary".into(),
        });
    }

    fn drafts(&self, out: &mut Vec<LocalNotification>) {
        let n = i64::from(self.input.open_drafts);
        if !self.s.drafts || n == 0 {
            return;
        }
        for (i, t) in self.s.drafts_times.iter().enumerate() {
            let Some(at) = self.slot(*t) else { continue };
            out.push(LocalNotification {
                id: format!("drafts-{}-{}", self.ymd(), t.compact()),
                at_ms: at,
                title: t!("Черновики ждут", "Drafts are waiting").into(),
                body: drafts_body(n, self.variant(i, 3)),
                category: NotifyCategory::Drafts,
                payload: inbox_link(self.input.named_drafts),
                thread: "drafts".into(),
            });
        }
    }
}

/// «2 черновика ждут в «Нашлось»…» (verb agrees with the count).
pub fn drafts_body(n: i64, variant: usize) -> String {
    let c = format::count(n, words::DRAFTS);
    let one = format::plural_of(n) == format::Plural::One;
    let (waits, hangs) = match (crate::i18n::current(), one) {
        (crate::i18n::Locale::Ru, true) => ("ждёт", "висит"),
        (crate::i18n::Locale::Ru, false) => ("ждут", "висят"),
        (crate::i18n::Locale::En, true) => ("is waiting", "is sitting"),
        (crate::i18n::Locale::En, false) => ("are waiting", "are sitting"),
    };
    match variant % 3 {
        0 => tf!(
            "{c} {waits} в «Нашлось». Проверь — это быстрее, чем кажется.",
            "{c} {waits} in Found. Take a look — it's quicker than it seems."
        ),
        1 => tf!(
            "Я разобрал фото: {c} {waits} твоего «да».",
            "I've gone through your photos: {c} {waits} for your “yes”."
        ),
        _ => tf!(
            "{c} {hangs} в «Нашлось». Одно касание — и всё в дневнике.",
            "{c} {hangs} in Found. One tap and it's all in the diary."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::MealSlot;
    use jiff::civil::date;

    fn berlin() -> TimeZone {
        TimeZone::get("Europe/Berlin").unwrap()
    }

    fn at(d: Date, h: u8, m: u8, tz: &TimeZone) -> i64 {
        instant_of(d, ClockTime::new(h, m), tz).unwrap()
    }

    fn facts(d: Date) -> DayFacts {
        DayFacts {
            date: d,
            eaten_kcal: 0.0,
            target_kcal: 2100,
            water_ml: 0,
            water_goal_ml: 2000,
            meal_times_ms: vec![],
        }
    }

    fn ids(v: &[LocalNotification]) -> Vec<&str> {
        v.iter().map(|n| n.id.as_str()).collect()
    }

    #[test]
    fn default_day_plan_with_stable_ids() {
        let tz = berlin();
        let today = date(2026, 12, 26);
        let now = at(today, 7, 0, &tz);
        let s = ReminderSettings::default();
        let f = facts(today);
        let plan = plan(&PlanInput {
            now_ms: now,
            tz: &tz,
            settings: &s,
            today: Some(&f),
            open_drafts: 0,
            named_drafts: &[],
            last_weight_ms: None,
        });
        let got = ids(&plan);
        for want in [
            "meal-20261226-0900",
            "meal-20261226-1330",
            "meal-20261226-1930",
            "water-20261226-1000",
            "water-20261226-2000",
            "summary-20261226",
            "meal-20261227-0900",
            "meal-20261227-1930",
            "summary-20261227",
        ] {
            assert!(got.contains(&want), "{want} missing in {got:?}");
        }
        // 48 h from 07:00 on the 26th ends 07:00 on the 28th: nothing of the 28th (quiet until 07:30).
        assert!(got.iter().all(|id| !id.contains("20261228")), "{got:?}");
        // No weigh-in by default, no drafts without open drafts.
        assert!(
            got.iter()
                .all(|id| !id.starts_with("weight") && !id.starts_with("drafts"))
        );
        // Sorted, unique, within the window.
        assert!(plan.windows(2).all(|w| w[0].at_ms <= w[1].at_ms));
        assert!(
            plan.iter()
                .all(|n| n.at_ms > now && n.at_ms <= now + HORIZON_MS)
        );
        let lunch = plan.iter().find(|n| n.id == "meal-20261226-1330").unwrap();
        assert_eq!(lunch.title, "Обед?");
        assert_eq!(lunch.at_ms, 1_798_288_200_000); // 13:30 CET = 12:30Z
        assert_eq!(lunch.payload, LINK_ADD);
        assert_eq!(lunch.category, NotifyCategory::Reminder);
    }

    #[test]
    fn meal_logged_within_two_hours_skips_the_check_in() {
        let tz = berlin();
        let today = date(2026, 12, 26);
        let s = ReminderSettings::default();
        let mut f = facts(today);
        f.meal_times_ms = vec![at(today, 12, 0, &tz)]; // lunch at 12:00, 1.5 h before 13:30
        let plan = plan(&PlanInput {
            now_ms: at(today, 12, 30, &tz),
            tz: &tz,
            settings: &s,
            today: Some(&f),
            open_drafts: 0,
            named_drafts: &[],
            last_weight_ms: None,
        });
        let got = ids(&plan);
        assert!(!got.contains(&"meal-20261226-1330"), "{got:?}");
        assert!(got.contains(&"meal-20261226-1930"));
        // Tomorrow's lunch is still planned: nothing is known about tomorrow.
        assert!(got.contains(&"meal-20261227-1330"));
        // A meal 2.5 h before does not count.
        f.meal_times_ms = vec![at(today, 11, 0, &tz)];
        let plan2 = super::plan(&PlanInput {
            now_ms: at(today, 12, 30, &tz),
            tz: &tz,
            settings: &s,
            today: Some(&f),
            open_drafts: 0,
            named_drafts: &[],
            last_weight_ms: None,
        });
        assert!(ids(&plan2).contains(&"meal-20261226-1330"));
    }

    #[test]
    fn water_only_when_behind_the_pace() {
        let tz = berlin();
        let today = date(2026, 12, 26);
        let s = ReminderSettings::default();
        let mut f = facts(today);
        f.water_ml = 1500; // by 16:00 the pace is 2000 × 9/15 = 1200: on track until 18:00 (1467) and 20:00 (1733)
        let plan = plan(&PlanInput {
            now_ms: at(today, 15, 0, &tz),
            tz: &tz,
            settings: &s,
            today: Some(&f),
            open_drafts: 0,
            named_drafts: &[],
            last_weight_ms: None,
        });
        let water: Vec<_> = plan
            .iter()
            .filter(|n| n.id.starts_with("water-20261226"))
            .map(|n| n.id.as_str())
            .collect();
        assert_eq!(water, vec!["water-20261226-2000"]);
        let n = plan.iter().find(|n| n.id == "water-20261226-2000").unwrap();
        assert!(n.body.contains("1,5\u{00A0}л"), "{}", n.body);
        assert_eq!(n.category, NotifyCategory::Water);
        // Tomorrow starts from zero, so every slot from 10:00 is planned.
        assert!(ids(&plan).contains(&"water-20261227-1000"));
        // No goal → no water nudges at all.
        f.water_goal_ml = 0;
        let none = super::plan(&PlanInput {
            now_ms: at(today, 9, 0, &tz),
            tz: &tz,
            settings: &s,
            today: Some(&f),
            open_drafts: 0,
            named_drafts: &[],
            last_weight_ms: None,
        });
        assert!(none.iter().all(|n| !n.id.starts_with("water")));
    }

    #[test]
    fn quiet_hours_drop_everything_inside() {
        assert!(in_quiet_hours(
            ClockTime::new(23, 0),
            ClockTime::new(22, 30),
            ClockTime::new(7, 30)
        ));
        assert!(in_quiet_hours(
            ClockTime::new(6, 59),
            ClockTime::new(22, 30),
            ClockTime::new(7, 30)
        ));
        assert!(!in_quiet_hours(
            ClockTime::new(7, 30),
            ClockTime::new(22, 30),
            ClockTime::new(7, 30)
        ));
        assert!(in_quiet_hours(
            ClockTime::new(13, 0),
            ClockTime::new(12, 0),
            ClockTime::new(14, 0)
        ));
        assert!(!in_quiet_hours(
            ClockTime::new(13, 0),
            ClockTime::new(9, 0),
            ClockTime::new(9, 0)
        ));

        let tz = berlin();
        let today = date(2026, 12, 26);
        let mut s = ReminderSettings::default();
        s.meals.push(MealSlot {
            time: ClockTime::new(23, 15),
            label: "Перекус".into(),
            enabled: true,
        });
        s.meals.push(MealSlot {
            time: ClockTime::new(7, 0),
            label: "Ранний завтрак".into(),
            enabled: true,
        });
        let f = facts(today);
        let plan = plan(&PlanInput {
            now_ms: at(today, 8, 0, &tz),
            tz: &tz,
            settings: &s,
            today: Some(&f),
            open_drafts: 0,
            named_drafts: &[],
            last_weight_ms: None,
        });
        assert!(
            plan.iter()
                .all(|n| !n.id.ends_with("-2315") && !n.id.ends_with("-0700")),
            "{:?}",
            ids(&plan)
        );
        // Without quiet hours the late snack is planned.
        s.quiet_from = ClockTime::new(0, 0);
        s.quiet_to = ClockTime::new(0, 0);
        let plan = super::plan(&PlanInput {
            now_ms: at(today, 8, 0, &tz),
            tz: &tz,
            settings: &s,
            today: Some(&f),
            open_drafts: 0,
            named_drafts: &[],
            last_weight_ms: None,
        });
        let snack = plan.iter().find(|n| n.id == "meal-20261226-2315").unwrap();
        assert_eq!(snack.title, "Перекус?");
    }

    #[test]
    fn dst_spring_forward_keeps_local_times() {
        // Berlin switches to summer time on 2027-03-28 at 02:00 → 03:00.
        let tz = berlin();
        let sat = date(2027, 3, 27);
        let now = 1_806_174_000_000; // 2027-03-27T20:00:00+01:00
        assert_eq!(now, at(sat, 20, 0, &tz));
        let s = ReminderSettings::default();
        let plan = plan(&PlanInput {
            now_ms: now,
            tz: &tz,
            settings: &s,
            today: None,
            open_drafts: 0,
            named_drafts: &[],
            last_weight_ms: None,
        });
        let lunch = plan.iter().find(|n| n.id == "meal-20270328-1330").unwrap();
        // 13:30 CEST = 11:30Z (UTC+2), one hour "earlier" in UTC than a CET day would give.
        assert_eq!(lunch.at_ms, 1_806_233_400_000);
        let breakfast_mon = plan.iter().find(|n| n.id == "meal-20270329-0900").unwrap();
        assert_eq!(
            breakfast_mon.at_ms - lunch.at_ms,
            19 * HOUR_MS + 30 * MINUTE_MS
        );
        // The window is 48 real hours: until 2027-03-29 21:00 CEST, so Monday's 19:30 dinner is in, the 21:30
        // summary is out.
        let got = ids(&plan);
        assert!(got.contains(&"meal-20270329-1930"), "{got:?}");
        assert!(!got.contains(&"summary-20270329"), "{got:?}");
        assert!(got.contains(&"summary-20270328"));
        // A wall time inside the gap moves forward instead of disappearing.
        let gap = instant_of(date(2027, 3, 28), ClockTime::new(2, 30), &tz).unwrap();
        assert_eq!(gap, 1_806_197_400_000); // 03:30 CEST = 01:30Z
    }

    #[test]
    fn dst_fall_back_day() {
        // 2026-10-25: 03:00 CEST → 02:00 CET, a 25-hour day.
        let tz = berlin();
        let d = date(2026, 10, 25);
        let lunch = instant_of(d, ClockTime::new(13, 30), &tz).unwrap();
        let next = instant_of(date(2026, 10, 26), ClockTime::new(13, 30), &tz).unwrap();
        assert_eq!(next - lunch, 24 * HOUR_MS);
        let before = instant_of(date(2026, 10, 24), ClockTime::new(13, 30), &tz).unwrap();
        assert_eq!(lunch - before, 25 * HOUR_MS);
    }

    #[test]
    fn weigh_in_skips_a_weighed_day() {
        let tz = berlin();
        let today = date(2026, 12, 26);
        let s = ReminderSettings {
            weigh_in: true,
            ..Default::default()
        };
        let now = at(today, 7, 45, &tz);
        let p = plan(&PlanInput {
            now_ms: now,
            tz: &tz,
            settings: &s,
            today: None,
            open_drafts: 0,
            named_drafts: &[],
            last_weight_ms: None,
        });
        assert!(ids(&p).contains(&"weight-20261226"));
        assert!(ids(&p).contains(&"weight-20261227"));
        let p = plan(&PlanInput {
            now_ms: now,
            tz: &tz,
            settings: &s,
            today: None,
            open_drafts: 0,
            named_drafts: &[],
            last_weight_ms: Some(at(today, 7, 10, &tz)),
        });
        assert!(!ids(&p).contains(&"weight-20261226"));
        assert!(ids(&p).contains(&"weight-20261227"));
        let w = p.iter().find(|n| n.id == "weight-20261227").unwrap();
        assert_eq!(w.category, NotifyCategory::Weight);
    }

    #[test]
    fn summary_has_todays_numbers() {
        let tz = berlin();
        let today = date(2026, 12, 26);
        let s = ReminderSettings::default();
        let mut f = facts(today);
        f.eaten_kcal = 1840.0;
        f.water_ml = 1500;
        f.meal_times_ms = vec![at(today, 9, 0, &tz), at(today, 13, 0, &tz)];
        let p = plan(&PlanInput {
            now_ms: at(today, 18, 0, &tz),
            tz: &tz,
            settings: &s,
            today: Some(&f),
            open_drafts: 0,
            named_drafts: &[],
            last_weight_ms: None,
        });
        let sum = p.iter().find(|n| n.id == "summary-20261226").unwrap();
        assert_eq!(
            sum.body,
            "Сегодня 1\u{202F}840\u{00A0}ккал из 2\u{202F}100\u{00A0}ккал, осталось 260\u{00A0}ккал. Вода — 1,5\u{00A0}л из 2\u{00A0}л."
        );
        f.eaten_kcal = 2300.0;
        let p = plan(&PlanInput {
            now_ms: at(today, 18, 0, &tz),
            tz: &tz,
            settings: &s,
            today: Some(&f),
            open_drafts: 0,
            named_drafts: &[],
            last_weight_ms: None,
        });
        let sum = p.iter().find(|n| n.id == "summary-20261226").unwrap();
        assert!(sum.body.contains("перебор 200\u{00A0}ккал"), "{}", sum.body);
        // Tomorrow's summary cannot know numbers.
        let tomorrow = p.iter().find(|n| n.id == "summary-20261227").unwrap();
        assert!(!tomorrow.body.contains("ккал"));
        // Facts of another day are ignored.
        let stale = facts(date(2026, 12, 25));
        let p = plan(&PlanInput {
            now_ms: at(today, 18, 0, &tz),
            tz: &tz,
            settings: &s,
            today: Some(&stale),
            open_drafts: 0,
            named_drafts: &[],
            last_weight_ms: None,
        });
        let sum = p.iter().find(|n| n.id == "summary-20261226").unwrap();
        assert!(!sum.body.contains("ккал"));
    }

    #[test]
    fn payloads_name_drafts() {
        assert_eq!(inbox_link(&[]), LINK_INBOX);
        assert!(named_drafts(LINK_INBOX).is_empty());
        assert!(named_drafts("").is_empty());
        // Junk, zero ids and repeats are skipped; the first version of a repeated id wins.
        assert_eq!(
            named_drafts("hvatit://inbox?drafts=7:2,x:1,0:1,8,9:z,7:5,%31%30:4"),
            vec![
                pb::DraftRef {
                    draft_id: 7,
                    version: 2
                },
                pb::DraftRef {
                    draft_id: 10,
                    version: 4
                }
            ]
        );
    }

    #[test]
    fn drafts_reminders_when_drafts_wait() {
        let tz = berlin();
        let today = date(2026, 12, 26);
        let s = ReminderSettings::default();
        let p = plan(&PlanInput {
            now_ms: at(today, 11, 0, &tz),
            tz: &tz,
            settings: &s,
            today: None,
            open_drafts: 3,
            named_drafts: &[],
            last_weight_ms: None,
        });
        let d: Vec<_> = p
            .iter()
            .filter(|n| n.category == NotifyCategory::Drafts)
            .collect();
        assert_eq!(
            ids(&d.iter().map(|n| (*n).clone()).collect::<Vec<_>>()),
            vec![
                "drafts-20261226-1200",
                "drafts-20261226-1800",
                "drafts-20261227-1200",
                "drafts-20261227-1800"
            ]
        );
        assert!(
            d.iter()
                .all(|n| n.payload == LINK_INBOX && n.body.contains("3\u{00A0}черновика"))
        );
        // The confirmable ones are named: «Записать все» on the reminder confirms exactly those versions.
        let named = [
            pb::DraftRef {
                draft_id: 12,
                version: 3,
            },
            pb::DraftRef {
                draft_id: 15,
                version: 1,
            },
        ];
        let p = plan(&PlanInput {
            now_ms: at(today, 11, 0, &tz),
            tz: &tz,
            settings: &s,
            today: None,
            open_drafts: 3,
            named_drafts: &named,
            last_weight_ms: None,
        });
        let r = p.iter().find(|n| n.id == "drafts-20261226-1200").unwrap();
        assert_eq!(r.payload, "hvatit://inbox?drafts=12:3,15:1");
        assert_eq!(named_drafts(&r.payload), named.to_vec());
        assert!(drafts_body(1, 0).contains("1\u{00A0}черновик ждёт"));
        assert!(drafts_body(21, 2).contains("висит"));
        assert!(drafts_body(5, 1).contains("5\u{00A0}черновиков ждут"));
    }

    #[test]
    fn copy_rotates_by_date_and_is_capped() {
        let tz = berlin();
        let s = ReminderSettings::default();
        let bodies: std::collections::HashSet<String> = (20..27)
            .map(|day| {
                let d = date(2026, 12, day);
                let p = plan(&PlanInput {
                    now_ms: at(d, 7, 45, &tz),
                    tz: &tz,
                    settings: &s,
                    today: None,
                    open_drafts: 0,
                    named_drafts: &[],
                    last_weight_ms: None,
                });
                p.iter()
                    .find(|n| n.id.ends_with("-0900"))
                    .unwrap()
                    .body
                    .clone()
            })
            .collect();
        assert!(bodies.len() >= 4, "{bodies:?}");
        // Many slots: still at most 60.
        let many = ReminderSettings {
            quiet_from: ClockTime::new(0, 0),
            quiet_to: ClockTime::new(0, 0),
            meals: (0..24)
                .flat_map(|h| {
                    [0u8, 30].map(|m| MealSlot {
                        time: ClockTime::new(h, m),
                        label: "Еда".into(),
                        enabled: true,
                    })
                })
                .collect(),
            ..Default::default()
        };
        let d = date(2026, 12, 26);
        let p = plan(&PlanInput {
            now_ms: at(d, 0, 10, &tz),
            tz: &tz,
            settings: &many,
            today: None,
            open_drafts: 2,
            named_drafts: &[],
            last_weight_ms: None,
        });
        assert_eq!(p.len(), MAX_NOTIFICATIONS);
        // Disabled reminders plan nothing.
        let off = ReminderSettings {
            enabled: false,
            ..Default::default()
        };
        assert!(
            plan(&PlanInput {
                now_ms: at(d, 8, 0, &tz),
                tz: &tz,
                settings: &off,
                today: None,
                open_drafts: 2,
                named_drafts: &[],
                last_weight_ms: None
            })
            .is_empty()
        );
    }

    #[test]
    fn facts_from_a_day() {
        let day = pb::Day {
            date: Some(pb::LocalDate {
                year: 2026,
                month: 12,
                day: 26,
            }),
            targets_set: true,
            totals: Some(pb::Macros {
                kcal: 640.0,
                ..Default::default()
            }),
            targets: Some(pb::DayTargets {
                effective_kcal: 2050,
                water_ml: 2200,
                ..Default::default()
            }),
            water_ml: 500,
            meals: vec![pb::Meal {
                eaten_at: Some(crate::time::to_proto(1_798_275_600_000)),
                ..Default::default()
            }],
            ..Default::default()
        };
        let f = DayFacts::from_day(&day).unwrap();
        assert_eq!(f.date, date(2026, 12, 26));
        assert_eq!(
            (f.target_kcal, f.water_goal_ml, f.water_ml),
            (2050, 2200, 500)
        );
        assert_eq!(f.meal_times_ms, vec![1_798_275_600_000]);
        assert!(DayFacts::from_day(&pb::Day::default()).is_none());
    }
}
