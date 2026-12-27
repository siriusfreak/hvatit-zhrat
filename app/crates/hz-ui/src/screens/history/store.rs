//! What «История» and «День» read (S23–S24): the summaries of the days loaded so far (`ListDays`), which dates
//! the server answered for (a day without entries has no summary but is known), the finished days opened
//! (`GetDay(date)`), which month or week is on screen. The screens ask for what they show with
//! [`HistoryStore::ensure_visible`] and [`HistoryStore::open_day`]; the wiring step answers
//! [`Intent::LoadDays`] / [`Intent::LoadDay`] with [`HistoryStore::set_days`] / [`HistoryStore::set_day`], or
//! with [`HistoryStore::days_failed`] / [`HistoryStore::day_failed`]: the screen then says why, with «Повторить»
//! ([`HistoryStore::retry`], [`HistoryStore::retry_day`]), and nothing is asked again by itself.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    rc::Rc,
};

use gpui::Context;
use jiff::civil::Date;

use super::model::{DaySummary, PastDay, WeekSummary, month_span, shift_month};
use crate::stores::{Backend, Intent, LoadError};

/// «Неделя / Месяц» of S23.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HistoryMode {
    Week,
    #[default]
    Month,
}

pub struct HistoryStore {
    pub today: Date,
    pub mode: HistoryMode,
    /// The month of the calendar.
    pub month: (i16, i8),
    /// The last day of the week the week card and the week list show.
    pub week_end: Date,
    days: BTreeMap<Date, DaySummary>,
    /// The dates `ListDays` answered for.
    known: BTreeSet<Date>,
    /// `ListDays` ranges on their way.
    pending: Vec<(Date, Date)>,
    details: HashMap<Date, PastDay>,
    /// `GetDay` on its way.
    requested: HashSet<Date>,
    /// The last `ListDays` failed: S23 shows why instead of its skeletons.
    failed: Option<LoadError>,
    /// `GetDay` of these days failed (S24).
    day_errors: HashMap<Date, LoadError>,
    backend: Rc<dyn Backend>,
}

impl HistoryStore {
    pub fn new(today: Date, backend: Rc<dyn Backend>) -> Self {
        Self {
            today,
            mode: HistoryMode::Month,
            month: (today.year(), today.month()),
            week_end: today.yesterday().unwrap_or(today),
            days: BTreeMap::new(),
            known: BTreeSet::new(),
            pending: vec![],
            details: HashMap::new(),
            requested: HashSet::new(),
            failed: None,
            day_errors: HashMap::new(),
            backend,
        }
    }

    /// Back to today's month and the last seven finished days (a new day, a new session, the gallery). What is
    /// known of the days before the new today stays; from it on (yesterday has just finished) it is asked for
    /// again.
    pub fn reset(&mut self, today: Date, cx: &mut Context<Self>) {
        let keep = self.today.min(today);
        self.today = today;
        self.mode = HistoryMode::Month;
        self.month = (today.year(), today.month());
        self.week_end = today.yesterday().unwrap_or(today);
        self.days.retain(|d, _| *d < keep);
        self.known.retain(|d| *d < keep);
        self.details.retain(|d, _| *d < keep);
        // What was on its way or failed is asked again (a late answer still lands where it belongs).
        self.pending.clear();
        self.requested.clear();
        self.failed = None;
        self.day_errors.clear();
        cx.notify();
    }

    /// Everything of the person goes (a sign-out, another account): nothing of the last one stays known.
    pub fn forget(&mut self, today: Date, cx: &mut Context<Self>) {
        self.days.clear();
        self.known.clear();
        self.details.clear();
        self.reset(today, cx);
    }

    /// `ListDays(from, to)` arrived: the summaries replace what was known of those dates; a date of the range
    /// without a summary is a day without entries.
    pub fn set_days(
        &mut self,
        from: Date,
        to: Date,
        days: Vec<DaySummary>,
        cx: &mut Context<Self>,
    ) {
        for d in days {
            self.days.insert(d.date, d);
        }
        let mut d = from;
        while d <= to.min(self.today) {
            self.known.insert(d);
            match d.tomorrow() {
                Ok(n) => d = n,
                Err(_) => break,
            }
        }
        self.pending.retain(|(f, t)| !(*f >= from && *t <= to));
        self.failed = None;
        cx.notify();
    }

    /// `ListDays(from, to)` failed: the range is no longer on its way and S23 shows `error` with «Повторить».
    pub fn days_failed(&mut self, from: Date, to: Date, error: LoadError, cx: &mut Context<Self>) {
        self.pending.retain(|(f, t)| !(*f == from && *t == to));
        self.failed = Some(error);
        cx.notify();
    }

    /// `GetDay(date)` arrived.
    pub fn set_day(&mut self, day: PastDay, cx: &mut Context<Self>) {
        self.requested.remove(&day.date);
        self.day_errors.remove(&day.date);
        self.details.insert(day.date, day);
        cx.notify();
    }

    /// `GetDay(date)` failed: S24 shows `error` with «Повторить» instead of its skeleton.
    pub fn day_failed(&mut self, date: Date, error: LoadError, cx: &mut Context<Self>) {
        self.requested.remove(&date);
        self.day_errors.insert(date, error);
        cx.notify();
    }

    /// Why the days on screen are not there (S23).
    pub fn failure(&self) -> Option<&LoadError> {
        self.failed.as_ref()
    }

    /// Why S24 of `date` has nothing to show.
    pub fn day_failure(&self, date: Date) -> Option<&LoadError> {
        self.day_errors.get(&date)
    }

    /// S23's «Повторить» (also: the network is back).
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if self.failed.take().is_some() {
            cx.notify();
        }
        self.ensure_visible(cx);
    }

    /// S24's «Повторить».
    pub fn retry_day(&mut self, date: Date, cx: &mut Context<Self>) {
        if self.day_errors.remove(&date).is_some() {
            cx.notify();
        }
        self.open_day(date, cx);
    }

    /// Every failed read is asked again (the network is back).
    pub fn retry_all(&mut self, cx: &mut Context<Self>) {
        let days: Vec<Date> = self.day_errors.keys().copied().collect();
        if self.failed.is_some() {
            self.retry(cx);
        }
        for d in days {
            self.retry_day(d, cx);
        }
    }

    pub fn summary(&self, date: Date) -> Option<&DaySummary> {
        self.days.get(&date)
    }

    pub fn detail(&self, date: Date) -> Option<&PastDay> {
        self.details.get(&date)
    }

    /// The server has told about `date` (the days ahead have nothing to tell).
    pub fn is_known(&self, date: Date) -> bool {
        date > self.today || self.known.contains(&date)
    }

    /// Every date of `from..=to` is known.
    pub fn range_known(&self, from: Date, to: Date) -> bool {
        let to = to.min(self.today);
        from > to || self.known.range(from..=to).count() == span_len(from, to)
    }

    /// The summaries of `from..=to` that are known.
    pub fn range(&self, from: Date, to: Date) -> Vec<DaySummary> {
        self.days.range(from..=to).map(|(_, d)| d.clone()).collect()
    }

    /// The week card: the seven days up to `week_end`.
    pub fn week(&self) -> WeekSummary {
        let from = self.week_start();
        WeekSummary::of(
            &self.range(from, self.week_end),
            from,
            self.week_end,
            self.today,
        )
    }

    pub fn week_start(&self) -> Date {
        self.week_end
            .checked_sub(jiff::Span::new().days(6))
            .unwrap_or(self.week_end)
    }

    pub fn set_mode(&mut self, mode: HistoryMode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            cx.notify();
            self.ensure_visible(cx);
        }
    }

    /// The calendar cannot go past the current month.
    pub fn can_go_forward(&self) -> bool {
        match self.mode {
            HistoryMode::Month => self.month < (self.today.year(), self.today.month()),
            HistoryMode::Week => self.week_end < self.today.yesterday().unwrap_or(self.today),
        }
    }

    /// ‹ / › of the month card or the week list.
    pub fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if forward && !self.can_go_forward() {
            return;
        }
        match self.mode {
            HistoryMode::Month => {
                self.month = shift_month(self.month.0, self.month.1, if forward { 1 } else { -1 });
            }
            HistoryMode::Week => {
                let shift = jiff::Span::new().days(if forward { 7 } else { -7 });
                self.week_end = self.week_end.checked_add(shift).unwrap_or(self.week_end);
            }
        }
        cx.notify();
        self.ensure_visible(cx);
    }

    /// Asks for the days of the week card and of the month or week on screen that are not known yet.
    pub fn ensure_visible(&mut self, cx: &mut Context<Self>) {
        let week = (self.week_start(), self.week_end);
        self.ensure(week.0, week.1, cx);
        if self.mode == HistoryMode::Month
            && let Some((from, to)) = month_span(self.month.0, self.month.1)
        {
            self.ensure(from, to, cx);
        }
    }

    /// `ListDays(from, to)` unless every day is known or the range is on its way (or the last try failed: its
    /// «Повторить» asks again).
    pub fn ensure(&mut self, from: Date, to: Date, cx: &mut Context<Self>) {
        if self.failed.is_some()
            || self.range_known(from, to)
            || self
                .pending
                .iter()
                .any(|(f, t)| *f <= from && *t >= to.min(self.today))
        {
            return;
        }
        self.pending.push((from, to));
        self.backend.send(Intent::LoadDays { from, to }, cx);
    }

    /// S24 opened: asks for the day unless it is known, on its way or failed.
    pub fn open_day(&mut self, date: Date, cx: &mut Context<Self>) {
        if !self.details.contains_key(&date)
            && !self.day_errors.contains_key(&date)
            && self.requested.insert(date)
        {
            self.backend.send(Intent::LoadDay { date }, cx);
        }
    }
}

/// The number of days of `from..=to`.
fn span_len(from: Date, to: Date) -> usize {
    if to < from {
        0
    } else {
        (to - from).get_days().max(0) as usize + 1
    }
}
