//! What «История» and «День» read (S23–S24): the summaries of the days loaded so far (`ListDays`), which dates
//! the server answered for (a day without entries has no summary but is known), the finished days opened
//! (`GetDay(date)`), which month or week is on screen. The screens ask for what they show with
//! [`HistoryStore::ensure_visible`] and [`HistoryStore::open_day`]; the wiring step answers
//! [`Intent::LoadDays`] / [`Intent::LoadDay`] with [`HistoryStore::set_days`] / [`HistoryStore::set_day`], or
//! with [`HistoryStore::days_failed`] / [`HistoryStore::day_failed`]: the screen then says why, with «Повторить»
//! ([`HistoryStore::retry`], [`HistoryStore::retry_day`]), and nothing is asked again by itself.
//!
//! The same cache feeds the day feed under «Сегодня» (S17b–S17d): [`HistoryStore::feed_until`] is the oldest
//! day it reaches, [`HistoryStore::feed_more`] adds a page of [`FEED_PAGE`] days, [`HistoryStore::feed_ensure`]
//! asks for what the feed shows (the summaries in long `ListDays` spans, then `GetDay` of each day with
//! entries) and [`HistoryStore::feed_start`] says where the diary begins. A change to a meal asks its days
//! again ([`HistoryStore::meal_changed`], [`HistoryStore::refresh_days`]) while the old ones stay on screen.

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
    /// The oldest day the feed under «Сегодня» reaches (it grows by [`FEED_PAGE`] days as it is scrolled).
    feed_until: Date,
    /// Where the gallery wants the feed scrolled (taken by «Сегодня» on its next frame).
    pub feed_jump: Option<FeedJump>,
    backend: Rc<dyn Backend>,
}

/// Days the feed adds at a time.
pub const FEED_PAGE: i64 = 7;
/// The span of one `ListDays` the feed asks for (the server takes at most 400 days): the summaries are small,
/// so a year is one call and the feed rarely asks again.
const FEED_SPAN: i64 = 365;
/// A year with nothing before the oldest entry: the diary starts at that entry.
const FEED_GAP: i64 = 365;

/// Where the diary begins, as far as the feed knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedStart {
    /// Not known yet: there may be older days.
    Unknown,
    /// Nothing was ever logged before today.
    Nothing,
    /// The oldest day with entries after a year without any (only inferred: an imported diary may have older
    /// entries, which «Вся история» still reaches).
    At(Date),
}

/// Where the gallery scrolls the feed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedJump {
    Top,
    /// The first past day at the top of the screen.
    Feed,
    Bottom,
    /// The end of today's block in the lower part of the screen (its «Съедено» and «Что приготовить»).
    TodayEnd,
}

/// `d` moved by `days` (the date itself when that leaves the calendar).
fn shift(d: Date, days: i64) -> Date {
    d.checked_add(jiff::Span::new().days(days)).unwrap_or(d)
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
            feed_until: shift(today, -FEED_PAGE),
            feed_jump: None,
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
        self.feed_until = shift(today, -FEED_PAGE);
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
        self.days.retain(|d, _| *d < from || *d > to);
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

    /// `GetDay(date)` arrived. A known day's summary follows it (the day is newer than the last `ListDays`).
    pub fn set_day(&mut self, day: PastDay, cx: &mut Context<Self>) {
        self.requested.remove(&day.date);
        self.day_errors.remove(&day.date);
        if self.known.contains(&day.date) {
            if day.meals.is_empty() {
                self.days.remove(&day.date);
            } else {
                let workouts = self.days.get(&day.date).map_or(0, |s| s.workouts);
                self.days.insert(
                    day.date,
                    DaySummary {
                        date: day.date,
                        eaten: day.plate.eaten,
                        target: day.plate.effective,
                        entries: day.meals.len() as u32,
                        water_ml: day.water_ml,
                        workouts,
                    },
                );
            }
        }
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

    /// The days the summary over the list or the calendar is of: the week shown, or the month up to today.
    pub fn summary_span(&self) -> (Date, Date) {
        match self.mode {
            HistoryMode::Week => (self.week_start(), self.week_end),
            HistoryMode::Month => {
                let (from, to) = super::model::month_span(self.month.0, self.month.1)
                    .unwrap_or((self.today, self.today));
                (from, to.min(self.today).max(from))
            }
        }
    }

    /// That summary.
    pub fn overview(&self) -> WeekSummary {
        let (from, to) = self.summary_span();
        WeekSummary::of(&self.range(from, to), from, to, self.today)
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

// ---------------------------------------------------------------- the feed under «Сегодня»

impl HistoryStore {
    /// The oldest day the feed reaches.
    pub fn feed_until(&self) -> Date {
        self.feed_until
    }

    /// The gallery: the feed reaches back to `date`.
    pub fn set_feed_until(&mut self, date: Date, cx: &mut Context<Self>) {
        self.feed_until = date.min(shift(self.today, -1));
        cx.notify();
        self.feed_ensure(cx);
    }

    /// The oldest date from which every day up to yesterday is known.
    fn known_from(&self) -> Date {
        let mut d = shift(self.today, -1);
        while self.known.contains(&d) {
            match d.yesterday() {
                Ok(y) => d = y,
                Err(_) => return d,
            }
        }
        shift(d, 1)
    }

    /// Where the diary begins: the oldest entry once a year before it is known to be empty.
    pub fn feed_start(&self) -> FeedStart {
        let from = self.known_from();
        let yesterday = shift(self.today, -1);
        match self
            .days
            .range(from.min(self.today)..self.today)
            .find(|(_, s)| s.entries > 0)
            .map(|(d, _)| *d)
        {
            Some(first) if from <= shift(first, -FEED_GAP) => FeedStart::At(first),
            Some(_) => FeedStart::Unknown,
            None if from <= shift(yesterday, 1 - FEED_GAP) => FeedStart::Nothing,
            None => FeedStart::Unknown,
        }
    }

    /// The oldest day the feed shows: [`Self::feed_until`], or the first day of the diary when that is later.
    pub fn feed_floor(&self) -> Date {
        match self.feed_start() {
            FeedStart::At(first) => self.feed_until.max(first),
            FeedStart::Nothing => self.today,
            FeedStart::Unknown => self.feed_until,
        }
    }

    /// Every day the feed shows is known and the diary goes on before them: another page may come.
    pub fn feed_can_grow(&self) -> bool {
        let older = match self.feed_start() {
            FeedStart::Unknown => true,
            FeedStart::At(first) => self.feed_until > first,
            FeedStart::Nothing => false,
        };
        self.failed.is_none() && older && self.known_from() <= self.feed_until
    }

    /// The end of the feed came near: [`FEED_PAGE`] older days.
    pub fn feed_more(&mut self, cx: &mut Context<Self>) {
        if !self.feed_can_grow() {
            return;
        }
        self.feed_until = shift(self.feed_until, -FEED_PAGE);
        cx.notify();
        self.feed_ensure(cx);
    }

    /// Asks for what the feed shows: a year of summaries before the oldest known day while the feed (with a
    /// page ahead) or the search for the first day needs it, then `GetDay` of every shown day with entries.
    pub fn feed_ensure(&mut self, cx: &mut Context<Self>) {
        let from = self.known_from();
        let ahead = shift(self.feed_until, -FEED_PAGE);
        let older_entry = from < self.feed_until
            && self
                .days
                .range(from..self.feed_until)
                .any(|(_, s)| s.entries > 0);
        if self.feed_start() == FeedStart::Unknown && (from > ahead || !older_entry) {
            self.ensure(shift(from, -FEED_SPAN), shift(from, -1), cx);
        }
        let floor = self.feed_floor().min(self.today);
        let shown: Vec<Date> = self
            .days
            .range(floor..self.today)
            .filter(|(_, s)| s.entries > 0)
            .map(|(d, _)| *d)
            .collect();
        for d in shown {
            self.open_day(d, cx);
        }
    }

    /// The feed's «Повторить»: the failed summaries and days are asked again.
    pub fn retry_feed(&mut self, cx: &mut Context<Self>) {
        let floor = self.feed_floor();
        let failed: Vec<Date> = self
            .day_errors
            .keys()
            .copied()
            .filter(|d| *d >= floor)
            .collect();
        for d in &failed {
            self.day_errors.remove(d);
        }
        if self.failed.take().is_some() || !failed.is_empty() {
            cx.notify();
        }
        self.feed_ensure(cx);
    }

    /// Asks `GetDay` of past days again (a meal there changed); what is on screen stays until the answer.
    pub fn refresh_days(&mut self, dates: impl IntoIterator<Item = Date>, cx: &mut Context<Self>) {
        for d in dates {
            if d >= self.today || !(self.known.contains(&d) || self.details.contains_key(&d)) {
                continue;
            }
            self.day_errors.remove(&d);
            if self.requested.insert(d) {
                self.backend.send(Intent::LoadDay { date: d }, cx);
            }
        }
    }

    /// A meal was saved, moved, confirmed or deleted: the past days that showed it and the day it is on now.
    pub fn meal_changed(&mut self, id: i64, day: Option<Date>, cx: &mut Context<Self>) {
        let mut dates: Vec<Date> = self
            .details
            .iter()
            .filter(|(_, d)| d.meals.iter().any(|m| m.id == id))
            .map(|(d, _)| *d)
            .collect();
        dates.extend(day);
        dates.sort();
        dates.dedup();
        self.refresh_days(dates, cx);
    }

    /// The pull to refresh of «Сегодня»: the summaries of the days the feed shows and every one of them opened.
    pub fn refresh_feed(&mut self, cx: &mut Context<Self>) {
        let (from, to) = (self.feed_floor(), shift(self.today, -1));
        if from > to {
            return;
        }
        for (start, end) in spans(from, to) {
            if !self.pending.iter().any(|(f, t)| *f <= start && *t >= end) {
                self.pending.push((start, end));
                self.backend.send(
                    Intent::LoadDays {
                        from: start,
                        to: end,
                    },
                    cx,
                );
            }
        }
        let opened: Vec<Date> = self
            .details
            .keys()
            .copied()
            .filter(|d| *d >= from && *d <= to)
            .collect();
        self.refresh_days(opened, cx);
    }

    /// The gallery's loading state: nothing before `from` is known and its summaries are on their way.
    pub fn hold_before(&mut self, from: Date, cx: &mut Context<Self>) {
        self.known.retain(|d| *d >= from);
        self.days.retain(|d, _| *d >= from);
        self.details.retain(|d, _| *d >= from);
        self.pending
            .push((shift(from, -FEED_SPAN), shift(from, -1)));
        cx.notify();
    }
}

/// `from..=to` in `ListDays` spans of at most [`FEED_SPAN`] days (the server takes at most 400 a call), the
/// newest first.
fn spans(from: Date, to: Date) -> Vec<(Date, Date)> {
    let mut out = vec![];
    let mut end = to;
    while end >= from {
        let start = shift(end, 1 - FEED_SPAN).max(from);
        out.push((start, end));
        match start.yesterday() {
            Ok(y) => end = y,
            Err(_) => break,
        }
    }
    out
}

/// The number of days of `from..=to`.
fn span_len(from: Date, to: Date) -> usize {
    if to < from {
        0
    } else {
        (to - from).get_days().max(0) as usize + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    #[test]
    fn refresh_spans_stay_within_the_server_limit() {
        let (from, to) = (date(2024, 1, 1), date(2026, 12, 25));
        let s = spans(from, to);
        assert_eq!(s.first().map(|x| x.1), Some(to));
        assert_eq!(s.last().map(|x| x.0), Some(from));
        for (i, (f, t)) in s.iter().enumerate() {
            assert!(span_len(*f, *t) <= FEED_SPAN as usize && span_len(*f, *t) <= 400);
            if let Some((_, older_end)) = s.get(i + 1) {
                assert_eq!(older_end.tomorrow().ok(), Some(*f));
            }
        }
        assert_eq!(
            spans(date(2026, 12, 20), date(2026, 12, 25)),
            vec![(date(2026, 12, 20), date(2026, 12, 25))]
        );
        assert!(spans(date(2026, 12, 26), date(2026, 12, 25)).is_empty());
    }
}
