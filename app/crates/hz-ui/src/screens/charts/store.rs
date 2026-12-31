//! What «Графики» reads (S25–S26): the reports loaded per period, the period on screen, the scrubbed bar, the
//! table mode, and a one-shot request to scroll to a section (S26 is a scroll position of S25; deep links and
//! the gallery ask for it). The screen asks for the period it shows ([`ChartsStore::ensure`]); the wiring step
//! answers [`Intent::LoadReport`] with [`ChartsStore::set_report`], or [`ChartsStore::report_failed`]: the screen
//! then says why, with «Повторить» ([`ChartsStore::retry`]), and that period is not asked again by itself.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use gpui::{Context, Entity};

use super::model::{Period, Report};
use crate::{
    fmt,
    icons::Ic,
    stores::{Backend, Intent, LoadError, Toasts},
};

/// Where the screen scrolls to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Top,
    /// S26: the weight card under the periods.
    Weight,
}

pub struct ChartsStore {
    pub period: Period,
    reports: HashMap<Period, Report>,
    /// `LoadReport` on its way.
    loading: HashSet<Period>,
    /// `LoadReport` failed for these periods.
    failed: HashMap<Period, LoadError>,
    /// Drawn, but something was written since: asked again when the screen shows it.
    stale: HashSet<Period>,
    /// «Таблица»: every chart as rows.
    pub table: bool,
    /// The bar under the finger; None = the report's default (the last finished day).
    pub selected: Option<usize>,
    reveal: Option<Section>,
    backend: Rc<dyn Backend>,
    toasts: Entity<Toasts>,
}

impl ChartsStore {
    pub fn new(backend: Rc<dyn Backend>, toasts: Entity<Toasts>) -> Self {
        Self {
            period: Period::Month,
            reports: HashMap::new(),
            loading: HashSet::new(),
            failed: HashMap::new(),
            stale: HashSet::new(),
            table: false,
            selected: None,
            reveal: None,
            backend,
            toasts,
        }
    }

    pub fn report(&self) -> Option<&Report> {
        self.reports.get(&self.period)
    }

    /// `GetReport` arrived.
    pub fn set_report(&mut self, report: Report, cx: &mut Context<Self>) {
        self.loading.remove(&report.period);
        self.failed.remove(&report.period);
        self.reports.insert(report.period, report);
        cx.notify();
    }

    /// The report of `period` when it is known (the one on screen is [`ChartsStore::report`]).
    pub fn report_of(&self, period: Period) -> Option<&Report> {
        self.reports.get(&period)
    }

    /// `GetReport` of `period` failed: nothing is cached for it, the screen shows `error` with «Повторить».
    pub fn report_failed(&mut self, period: Period, error: LoadError, cx: &mut Context<Self>) {
        self.loading.remove(&period);
        // The report on screen stays: the next change or the next return asks again.
        if !self.reports.contains_key(&period) {
            self.failed.insert(period, error);
        }
        cx.notify();
    }

    /// Why the period on screen has no report.
    pub fn failure(&self) -> Option<&LoadError> {
        self.failed.get(&self.period)
    }

    /// «Повторить» (also: the network is back): every failed period is asked again when it is on screen.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if !self.failed.is_empty() {
            self.failed.clear();
            cx.notify();
        }
        self.ensure(cx);
    }

    /// Forgets the reports (a new day: every period moved); the period on screen is asked for again.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.reports.clear();
        self.loading.clear();
        self.failed.clear();
        self.stale.clear();
        self.selected = None;
        cx.notify();
        self.ensure(cx);
    }

    /// Meals, weight or workouts changed, or the app was away: what is drawn stays until the new report comes.
    pub fn outdated(&mut self, cx: &mut Context<Self>) {
        // Also one on its way: it may have been read before the change.
        self.stale.extend(self.reports.keys().chain(&self.loading));
        cx.notify();
    }

    /// Asks for the report of the period on screen unless it is known, on its way or failed (its «Повторить»
    /// asks again).
    pub fn ensure(&mut self, cx: &mut Context<Self>) {
        let period = self.period;
        let wanted = !self.reports.contains_key(&period) || self.stale.contains(&period);
        if wanted && !self.failed.contains_key(&period) && self.loading.insert(period) {
            self.stale.remove(&period);
            self.backend.send(Intent::LoadReport { period }, cx);
        }
    }

    pub fn select_period(&mut self, period: Period, cx: &mut Context<Self>) {
        if self.period == period {
            return;
        }
        self.period = period;
        self.selected = None;
        cx.notify();
        self.ensure(cx);
    }

    pub fn toggle_table(&mut self, cx: &mut Context<Self>) {
        self.table = !self.table;
        cx.notify();
    }

    pub fn set_table(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.table != on {
            self.table = on;
            cx.notify();
        }
    }

    /// Long-press and drag over the bars.
    pub fn scrub(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.selected != Some(index) {
            self.selected = Some(index);
            cx.notify();
        }
    }

    /// The bar drawn selected now.
    pub fn selected_bar(&self) -> Option<usize> {
        let r = self.report()?;
        self.selected
            .filter(|i| *i < r.calories.days.len())
            .or_else(|| r.default_selected())
    }

    /// Asks the screen to scroll to `section` on its next frame.
    pub fn reveal(&mut self, section: Section, cx: &mut Context<Self>) {
        self.reveal = Some(section);
        cx.notify();
    }

    /// The pending scroll request (the screen takes it once).
    pub fn take_reveal(&mut self) -> Option<Section> {
        self.reveal.take()
    }

    /// The latest weigh-in (of the report on screen, else of any): where «Записать вес» starts.
    pub fn last_weight(&self) -> Option<f64> {
        self.report()
            .and_then(|r| r.weigh_ins.last())
            .or_else(|| {
                self.reports
                    .values()
                    .filter_map(|r| r.weigh_ins.last())
                    .max_by_key(|w| w.0)
            })
            .map(|w| w.1)
    }

    /// «Записать вес»: `AddWeight(kg, update_profile)`; the weigh-in joins every report at its last day.
    pub fn add_weight(&mut self, kg: f64, update_profile: bool, cx: &mut Context<Self>) {
        self.backend
            .send(Intent::AddWeight { kg, update_profile }, cx);
        for r in self.reports.values_mut() {
            let day = r.to;
            r.weigh_ins.retain(|w| w.0 != day);
            r.weigh_ins.push((day, kg));
            if let Some(w) = r.weight.as_mut() {
                let last = w.estimate.len().saturating_sub(1);
                w.weigh_ins.retain(|x| x.0 != last);
                w.weigh_ins.push((last, kg));
            }
        }
        let text = tf!("Записал {}", "Logged {}", fmt::kg(kg));
        self.toasts.update(cx, |t, cx| {
            t.info(Ic::Scale, text, None, cx);
        });
        cx.notify();
    }
}
