//! What «Банк» and «Записать тренировку» read (S27–S28): the bank (`GetBank` + `PreviewSpread`), the activity
//! kinds and the weight the quote needs, the span chosen in «Разложить заново», the last workout's settings.
//! Actions change the bank and today's target at once and go out as intents; the server's answer replaces
//! both ([`BankStore::set_bank`], `TodayStore::set_day`). Without targets there is no bank
//! ([`BankStore::no_targets`]); a read that failed says why, with «Повторить» ([`BankStore::bank_failed`]).

use std::rc::Rc;

use gpui::{Context, Entity, SharedString, Task};
use jiff::civil::Date;

use super::model::{
    ActivityKind, Bank, Credit, CreditSource, SpreadOption, Unit, activity_message, carry_story,
};
use crate::{
    design::{TOAST_INFO, UNDO_ONE},
    fmt::{self, Clock, NBSP},
    icons::Ic,
    model::day::{Formula, Plate},
    screens::today::carry::CarryOffer,
    stores::{Backend, Intent, LoadError, ToastAction, Toasts, TodayStore},
};

/// A workout as the sheet describes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Workout {
    pub kind: String,
    pub unit: Unit,
    pub km: f64,
    pub minutes: u32,
    pub floors: u32,
    /// The local day and time it ended; None = now («сейчас»).
    pub ended: Option<(Date, Clock)>,
}

impl Workout {
    /// The minutes the quote counts with, whatever the unit.
    pub fn duration(&self, k: &ActivityKind) -> u32 {
        match self.unit {
            Unit::Km => k.minutes_for_km(self.km),
            Unit::Minutes => self.minutes,
            Unit::Floors => k.minutes_for_floors(self.floors),
        }
    }
}

/// What a workout would do (`QuoteActivity`), computed with the bot's formulas.
#[derive(Clone, Debug, PartialEq)]
pub struct Quote {
    pub minutes: u32,
    pub kcal: i64,
    pub debt: i64,
    pub would_repay: i64,
    /// The amount of this kind that clears the debt, in the sheet's unit (None without a debt).
    pub to_clear: Option<Workout>,
}

impl Quote {
    pub fn of(k: &ActivityKind, w: &Workout, kg: f64, debt: i64) -> Self {
        let minutes = w.duration(k);
        let kcal = k.burned(minutes, kg);
        let debt = debt.max(0);
        let to_clear = (debt > 0).then(|| {
            let m = k.minutes_for(debt, kg);
            let mut c = w.clone();
            match w.unit {
                Unit::Km => c.km = super::model::round1(k.km_for_minutes(m)),
                Unit::Minutes => c.minutes = m,
                Unit::Floors => c.floors = k.floors_for_minutes(m),
            }
            c
        });
        Self {
            minutes,
            kcal,
            debt,
            would_repay: kcal.min(debt),
            to_clear,
        }
    }

    /// «330 ккал движения — это −330 долга, останется 198.» (the numbers in Medium, the repayment in herb).
    pub fn sentence(&self) -> (String, Vec<(std::ops::Range<usize>, bool)>) {
        if self.debt <= 0 {
            return (
                t!(
                    "Долга нет — запишу в расчёт веса, норма не меняется",
                    "No debt — I'll count it toward your weight estimate, the target stays the same"
                )
                .into(),
                vec![],
            );
        }
        let kcal = fmt::kcal(self.kcal as f64);
        let (minus, n) = (fmt::MINUS, fmt::int(self.would_repay));
        let repay = tf!("{minus}{n} долга", "{n} of debt");
        let tail = if self.would_repay >= self.debt {
            t!(", долг закрыт.", " — debt cleared.").to_string()
        } else {
            let left = fmt::int(self.debt - self.would_repay);
            tf!(", останется {left}.", " — {left} left.")
        };
        let head = t!(" движения — это ", " of activity pays off ");
        let s = format!("{kcal}{head}{repay}{tail}");
        let a = 0..kcal.len();
        let b0 = kcal.len() + head.len();
        let b = b0..b0 + repay.len();
        (s, vec![(a, false), (b, true)])
    }
}

/// One undo window of «Не засчитывать».
struct Held {
    credit: i64,
    before: (Bank, Plate, Option<Formula>),
    _timer: Task<()>,
}

pub struct BankStore {
    pub today: Date,
    /// None until `LoadBank` answers.
    pub bank: Option<Bank>,
    /// `LoadBank` is on its way.
    loading: bool,
    /// The last `LoadBank` failed: S27 shows why instead of its skeleton.
    pub failed: Option<LoadError>,
    /// The server has no norm for the person (`NO_TARGETS`): S27 offers to set one.
    pub no_targets: bool,
    pub kinds: Vec<ActivityKind>,
    /// The weight of the profile (the quote and the equivalents need it).
    pub weight_kg: f64,
    /// The span picked in «Разложить заново»; None = the preselected one.
    pub spread: Option<u32>,
    /// The sheet opens with the last workout's kind and amount.
    pub last: Workout,
    held: Vec<Held>,
    next_id: i64,
    backend: Rc<dyn Backend>,
    toasts: Entity<Toasts>,
    today_store: Entity<TodayStore>,
}

impl BankStore {
    pub fn new(
        today: Date,
        backend: Rc<dyn Backend>,
        toasts: Entity<Toasts>,
        today_store: Entity<TodayStore>,
    ) -> Self {
        Self {
            today,
            bank: None,
            loading: false,
            failed: None,
            no_targets: false,
            kinds: super::model::activity_kinds(),
            weight_kg: 0.,
            spread: None,
            last: Workout {
                kind: "walk".into(),
                unit: Unit::Km,
                km: 3.,
                minutes: 30,
                floors: 20,
                ended: None,
            },
            held: vec![],
            next_id: -1,
            backend,
            toasts,
            today_store,
        }
    }

    /// `GetBank` (+ `PreviewSpread`, `ListActivityKinds` and the profile's weight).
    pub fn set_bank(&mut self, today: Date, bank: Bank, weight_kg: f64, cx: &mut Context<Self>) {
        self.today = today;
        self.bank = Some(bank);
        self.weight_kg = weight_kg;
        self.spread = None;
        self.held.clear();
        self.loading = false;
        self.failed = None;
        self.no_targets = false;
        cx.notify();
    }

    /// `GetBank` answered `NO_TARGETS`: there is no bank without a norm.
    pub fn set_no_targets(&mut self, today: Date, cx: &mut Context<Self>) {
        self.today = today;
        self.bank = None;
        self.loading = false;
        self.failed = None;
        self.no_targets = true;
        cx.notify();
    }

    /// `LoadBank` failed: nothing is made up (no «банк пуст»), S27 shows `error` with «Повторить».
    pub fn bank_failed(&mut self, error: LoadError, cx: &mut Context<Self>) {
        self.loading = false;
        self.failed = Some(error);
        cx.notify();
    }

    /// S27's «Повторить» (also: the network is back).
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if self.failed.take().is_some() {
            cx.notify();
        }
        self.ensure(cx);
    }

    /// S27 or S28 opened: asks for the bank unless it is known, on its way, failed (its «Повторить» asks again)
    /// or there is no norm (a new day: [`BankStore::reset`] first).
    pub fn ensure(&mut self, cx: &mut Context<Self>) {
        if self.bank.is_none() && !self.loading && self.failed.is_none() && !self.no_targets {
            self.loading = true;
            cx.notify();
            self.backend.send(Intent::LoadBank, cx);
        }
    }

    /// A new day (or new targets): the bank of yesterday is gone; the screens ask again.
    pub fn reset(&mut self, today: Date, cx: &mut Context<Self>) {
        self.today = today;
        self.bank = None;
        self.spread = None;
        self.held.clear();
        self.loading = false;
        self.failed = None;
        self.no_targets = false;
        cx.notify();
    }

    /// The quote and the burn equivalents need the bank and the profile's weight.
    pub fn ready(&self) -> bool {
        self.bank.is_some() && self.weight_kg > 0.
    }

    pub fn set_kinds(&mut self, kinds: Vec<ActivityKind>, cx: &mut Context<Self>) {
        self.kinds = kinds;
        cx.notify();
    }

    pub fn set_last(&mut self, w: Workout, cx: &mut Context<Self>) {
        self.last = w;
        cx.notify();
    }

    pub fn kind(&self, kind: &str) -> Option<&ActivityKind> {
        self.kinds.iter().find(|k| k.kind == kind)
    }

    pub fn debt(&self) -> i64 {
        self.bank.as_ref().map(|b| b.debt()).unwrap_or(0)
    }

    /// The credits on screen: everything not in an undo window.
    pub fn credits(&self) -> Vec<Credit> {
        self.bank
            .as_ref()
            .map(|b| {
                b.credits
                    .iter()
                    .filter(|c| !self.held.iter().any(|h| h.credit == c.id))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The span «Разложить заново» shows as chosen.
    pub fn spread_choice(&self) -> Option<SpreadOption> {
        let bank = self.bank.as_ref()?;
        let opts = bank.spread_options();
        self.spread
            .and_then(|d| opts.iter().find(|o| o.days == d).copied())
            .or_else(|| bank.default_spread())
    }

    pub fn choose_spread(&mut self, days: u32, cx: &mut Context<Self>) {
        self.spread = Some(days);
        cx.notify();
    }

    fn snapshot(&self, cx: &Context<Self>) -> Option<(Bank, Plate, Option<Formula>)> {
        let t = self.today_store.read(cx);
        Some((self.bank.clone()?, t.day.plate, t.day.formula.clone()))
    }

    /// Today's target follows the bank's first day.
    fn sync_today(&self, cx: &mut Context<Self>) {
        let Some(day) = self
            .bank
            .as_ref()
            .and_then(|b| b.days.iter().find(|d| d.date == self.today).cloned())
        else {
            return;
        };
        self.today_store.update(cx, |t, cx| {
            t.day.plate.effective = day.effective();
            if let Some(f) = t.day.formula.as_mut() {
                f.bank_cut = -day.carried;
                f.credits = day.credits.clone();
                f.result = day.effective();
            }
            cx.notify();
        });
    }

    /// «Разложить на 5 дней · −106 в день»: `SpreadBank(days)`.
    pub fn spread_bank(&mut self, cx: &mut Context<Self>) {
        let Some(choice) = self.spread_choice() else {
            return;
        };
        let today = self.today;
        let Some(bank) = self.bank.as_mut() else {
            return;
        };
        let total = bank.total();
        bank.respread(choice.days, today);
        self.spread = None;
        self.backend
            .send(Intent::SpreadBank { days: choice.days }, cx);
        self.sync_today(cx);
        let text = tf!(
            "Разложил {} на {} — по {}",
            "Spread {} over {} — {} a day",
            fmt::int(total.abs()),
            fmt::count(choice.days as i64, fmt::words::DAYS),
            fmt::signed(choice.per_day)
        );
        self.toasts.update(cx, |t, cx| {
            t.info(Ic::PiggyBank, text, None, cx);
        });
        cx.notify();
    }

    /// S18 applied a carry: its rows go into the schedule.
    pub fn carried(
        &mut self,
        offer: &CarryOffer,
        rows: &[i64],
        today: Date,
        cx: &mut Context<Self>,
    ) {
        let norm = self.today_store.read(cx).day.plate.base.max(offer.target);
        let bank = self.bank.get_or_insert_with(|| Bank::empty(today, norm));
        bank.carry(rows, today);
        bank.story = Some(carry_story(
            offer.amount,
            offer.deficit,
            rows.len() as u32,
            rows.iter().map(|r| r.abs()).max().unwrap_or(0),
            &bank.credits,
        ));
        cx.notify();
    }

    /// «Записать»: `LogActivity`; the debt, the schedule and today's target follow; the toast says what the
    /// bot says.
    pub fn log(&mut self, w: Workout, cx: &mut Context<Self>) {
        let Some(k) = self.kind(&w.kind).cloned() else {
            return;
        };
        let q = Quote::of(&k, &w, self.weight_kg, self.debt());
        let (word, _) = k.credit_word();
        self.backend.send(
            Intent::LogActivity {
                kind: w.kind.clone(),
                minutes: q.minutes,
                km: if w.unit == Unit::Km { w.km } else { 0. },
                floors: if w.unit == Unit::Floors { w.floors } else { 0 },
                ended: w.ended,
            },
            cx,
        );
        let id = self.next_id;
        self.next_id -= 1;
        let at = w.ended.map(|e| e.1).unwrap_or_else(|| {
            let now = crate::platform::now(cx);
            Clock::hm(now.hour() as u16, now.minute() as u16)
        });
        let title = format!("{} {}", k.name, super::model::duration(q.minutes));
        let km = match w.unit {
            Unit::Km => w.km,
            _ => k.km_for_minutes(q.minutes),
        };
        if let Some(bank) = self.bank.as_mut() {
            let paid = bank.repay(q.kcal, word);
            let repaid: i64 = paid.iter().map(|p| p.1).sum();
            bank.credits.insert(
                0,
                Credit {
                    id,
                    kind: k.kind.clone(),
                    title,
                    km,
                    repaid,
                    source: CreditSource::Manual,
                    external_id: None,
                    at,
                },
            );
        }
        self.sync_today(cx);
        self.last = w;
        let message = activity_message(q.kcal, q.would_repay, q.debt);
        self.toasts.update(cx, |t, cx| {
            t.info(Ic::Activity, message, None, cx);
        });
        cx.notify();
    }

    /// «Не засчитывать» on a counted workout: the debt comes back at once, `DeleteActivity` goes out when the
    /// undo window ends; «Вернуть» puts everything back.
    pub fn uncount(&mut self, credit_id: i64, cx: &mut Context<Self>) {
        let Some(before) = self.snapshot(cx) else {
            return;
        };
        let Some(credit) = before.0.credits.iter().find(|c| c.id == credit_id).cloned() else {
            return;
        };
        if let Some(bank) = self.bank.as_mut() {
            bank.credits.retain(|c| c.id != credit_id);
            // The days' words may be of the language before a switch: either one is this credit's.
            let words =
                crate::i18n::Locale::ALL.map(|l| super::model::credit_word_in(l, &credit.kind).0);
            let mut left = credit.repaid;
            for d in bank.days.iter_mut() {
                if left == 0 {
                    break;
                }
                if let Some(pos) = d.credits.iter().position(|c| words.contains(&c.0.as_str())) {
                    let take = d.credits[pos].1.min(left);
                    d.credits[pos].1 -= take;
                    left -= take;
                    if d.credits[pos].1 == 0 {
                        d.credits.remove(pos);
                    }
                }
            }
        }
        self.sync_today(cx);
        let external_id = credit.external_id.clone();
        let timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNDO_ONE).await;
            let _ = this.update(cx, |s: &mut BankStore, cx| {
                if let Some(i) = s.held.iter().position(|h| h.credit == credit_id) {
                    // This runs inside the held task itself: let it finish instead of cancelling it.
                    s.held.remove(i)._timer.detach();
                    s.backend.send(
                        Intent::DeleteActivity {
                            id: credit_id,
                            external_id,
                        },
                        cx,
                    );
                }
            });
        });
        self.held.push(Held {
            credit: credit_id,
            before,
            _timer: timer,
        });
        let toast_id = self.toasts.update(cx, |t, _| t.reserve());
        let this = cx.entity().downgrade();
        let toasts = self.toasts.downgrade();
        let act = ToastAction {
            label: t!("Вернуть", "Undo").into(),
            run: Rc::new(move |_, cx| {
                let _ = this.update(cx, |s: &mut BankStore, cx| s.restore(credit_id, cx));
                let _ = toasts.update(cx, |t, cx| t.dismiss(toast_id, cx));
            }),
        };
        let title = fmt::capitalize(&credit.title);
        let text: SharedString = tf!("Не засчитываю: {title}", "Not counting: {title}").into();
        self.toasts.update(cx, |t, cx| {
            t.show_as(toast_id, Ic::Ban, text, Some(act), Some(UNDO_ONE), true, cx)
        });
        cx.notify();
    }

    /// «Вернуть»: the state before «Не засчитывать».
    fn restore(&mut self, credit_id: i64, cx: &mut Context<Self>) {
        let Some(i) = self.held.iter().position(|h| h.credit == credit_id) else {
            return;
        };
        let h = self.held.remove(i);
        let (bank, plate, formula) = h.before;
        self.bank = Some(bank);
        self.today_store.update(cx, |t, cx| {
            t.day.plate = plate;
            t.day.formula = formula;
            cx.notify();
        });
        cx.notify();
    }

    /// A workout from Health was counted while the app is open (§10 S17): «Прогулка 25 мин погасила 72 ккал
    /// долга — Отменить». The undo is `DeleteActivity` plus the local exclusion of its external id.
    pub fn health_credit(&mut self, credit: Credit, cx: &mut Context<Self>) {
        let Some(before) = self.snapshot(cx) else {
            return;
        };
        let (word, _) = credit_word_of(&credit);
        let mut credit = credit;
        if let Some(bank) = self.bank.as_mut() {
            let paid = bank.repay(credit.repaid, word);
            credit.repaid = paid.iter().map(|p| p.1).sum();
            bank.credits.insert(0, credit.clone());
        }
        self.sync_today(cx);
        let toast_id = self.toasts.update(cx, |t, _| t.reserve());
        let this = cx.entity().downgrade();
        let toasts = self.toasts.downgrade();
        let (id, external_id) = (credit.id, credit.external_id.clone());
        let act = ToastAction {
            label: t!("Отменить", "Undo").into(),
            run: Rc::new(move |_, cx| {
                let before = before.clone();
                let external_id = external_id.clone();
                let _ = this.update(cx, |s: &mut BankStore, cx| {
                    let (bank, plate, formula) = before;
                    s.bank = Some(bank);
                    s.today_store.update(cx, |t, cx| {
                        t.day.plate = plate;
                        t.day.formula = formula;
                        cx.notify();
                    });
                    s.backend
                        .send(Intent::DeleteActivity { id, external_id }, cx);
                    cx.notify();
                });
                let _ = toasts.update(cx, |t, cx| t.dismiss(toast_id, cx));
            }),
        };
        let (title, verb, kcal) = (
            &credit.title,
            crate::model::Gender::paid_off(&credit.title),
            fmt::int(credit.repaid),
        );
        let text = tf!(
            "{title} {verb} {kcal}{NBSP}ккал долга",
            "{title} {verb} {kcal}{NBSP}kcal of debt"
        );
        self.toasts.update(cx, |t, cx| {
            t.show_as(
                toast_id,
                Ic::HeartPulse,
                text,
                Some(act),
                Some(TOAST_INFO.max(UNDO_ONE)),
                true,
                cx,
            )
        });
        cx.notify();
    }
}

fn credit_word_of(c: &Credit) -> (&'static str, super::model::Gender) {
    super::model::credit_word(&c.kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::bank::model::activity_kinds;

    #[test]
    fn the_quote_of_five_km_of_running() {
        let run = activity_kinds()
            .into_iter()
            .find(|k| k.kind == "run")
            .unwrap();
        let w = Workout {
            kind: "run".into(),
            unit: Unit::Km,
            km: 5.,
            minutes: 0,
            floors: 0,
            ended: None,
        };
        let q = Quote::of(&run, &w, 84., 528);
        assert_eq!((q.minutes, q.kcal, q.would_repay), (33, 330, 330));
        let (s, hl) = q.sentence();
        assert_eq!(
            s,
            "330\u{00A0}ккал движения — это \u{2212}330 долга, останется 198."
        );
        assert_eq!(&s[hl[1].0.clone()], "\u{2212}330 долга");
        assert_eq!(q.to_clear.as_ref().map(|c| c.km), Some(7.9));
        let none = Quote::of(&run, &w, 84., 0);
        assert_eq!(
            none.sentence().0,
            "Долга нет — запишу в расчёт веса, норма не меняется"
        );
        assert!(none.to_clear.is_none());
    }
}
