//! S18 · Утро: перенос вчерашнего (DESIGN.md §10): while yesterday's balance can be carried
//! (`GetDay.carry_offer`, the bot's `PlanCarry`), «Сегодня» opens with a card on top. A surplus is spread
//! over 2 / 3 / 5 days and lowers their targets; a deficit (at most 25 % of the norm) raises them. The person
//! decides: «Разложить на 3 дня» (`ApplyCarry(spread_days)`) or «Не переносить» (nothing is carried, the card
//! stays hidden for the day).

use std::rc::Rc;

use gpui::{
    App, Context, Div, ElementId, Entity, ParentElement as _, SharedString, Styled as _, div, px,
};
use jiff::civil::Date;

use crate::{
    components::{
        Action, Btn, BtnKind, BtnSize,
        chips::{TagKind, option_chip, tag},
        col, overline, row,
        surface::card,
        text,
    },
    design::{CAPTION, H3, Look, R_CARD, TOAST_INFO},
    fmt::{self, NBSP},
    icons::Ic,
    marks,
    screens::bank::store::BankStore,
    stores::{Backend, Intent, ToastAction, Toasts, TodayStore},
};

/// The bot's `CarryDefaultDays`.
pub const DEFAULT_DAYS: u32 = 3;
/// The spans a surplus can be spread over on the card.
pub const OPTIONS: [u32; 3] = [2, 3, 5];

/// Yesterday's balance that can be carried (`CarryPlan` with no skip reason).
#[derive(Clone, Debug, PartialEq)]
pub struct CarryOffer {
    /// The day the balance comes from.
    pub date: Date,
    pub eaten: i64,
    /// That day's effective target.
    pub target: i64,
    /// What would be carried (the magnitude).
    pub amount: i64,
    /// A deficit raises the next days; a surplus lowers them.
    pub deficit: bool,
    /// The deficit before the 25 % cap.
    pub capped_from: Option<i64>,
    /// A headline about the day (the agent's, from the biggest meal): «Ужин у друзей удался — бывает».
    pub headline: Option<String>,
}

impl CarryOffer {
    /// «≈ X в день»: the amount divided up, rounded up (the server's `CarryPerDay`).
    pub fn per_day(&self, days: u32) -> i64 {
        let d = days.max(1) as i64;
        (self.amount + d - 1) / d
    }

    /// What each day gets, as `ApplyCarry` writes it (`CarryRows`): the first `amount mod days` days one kcal
    /// more; negative for a surplus.
    pub fn rows(&self, days: u32) -> Vec<i64> {
        let d = days.max(1) as i64;
        let (base, rem) = (self.amount / d, self.amount % d);
        let sign = if self.deficit { 1 } else { -1 };
        (0..d)
            .map(|k| sign * (base + i64::from(k < rem)))
            .filter(|v| *v != 0)
            .collect()
    }

    /// «вчера, пт 25 декабря».
    pub fn overline(&self, today: Date) -> String {
        let day = format!(
            "{} {}",
            fmt::weekday_short(self.date.weekday()),
            fmt::date_long(self.date, today.year())
        );
        if today.yesterday().ok() == Some(self.date) {
            format!("вчера, {day}")
        } else {
            day
        }
    }

    /// «перебор 600» (mustard) or «недобор» (herb).
    pub fn tag(&self) -> (TagKind, String) {
        if self.deficit {
            (TagKind::Good, "недобор".into())
        } else {
            (TagKind::Warn, format!("перебор {}", fmt::int(self.amount)))
        }
    }

    /// The headline, or «Перебор 600 — бывает» / «Недобор 640 ккал».
    pub fn title(&self) -> String {
        if let Some(h) = &self.headline {
            return h.clone();
        }
        if self.deficit {
            format!(
                "Недобор {}",
                fmt::kcal(self.capped_from.unwrap_or(self.amount) as f64)
            )
        } else {
            format!("Перебор {} — бывает", fmt::int(self.amount))
        }
    }

    /// The card's caption: the day's numbers and what carrying does.
    pub fn body(&self) -> String {
        let of = format!(
            "{} из {}",
            fmt::int(self.eaten),
            fmt::kcal(self.target as f64)
        );
        if !self.deficit {
            format!(
                "{of}. Разложить {} на следующие дни? Норма станет ниже, пока не вернёшь — тренировки вернут часть сами.",
                fmt::int(self.amount)
            )
        } else if self.capped_from.is_some() {
            format!(
                "{of}. Добавлю не больше {} — это 25{NBSP}% нормы: пропущенный обед не повод для пира.",
                fmt::int(self.amount)
            )
        } else {
            format!("{of}. Добавить {} к следующим дням?", fmt::int(self.amount))
        }
    }

    /// An option chip: («3 дня», «−200 в день»); «в день» stays together when a narrow chip wraps it.
    pub fn option(&self, days: u32) -> (String, String) {
        let sign = if self.deficit { '+' } else { fmt::MINUS };
        (
            fmt::count(days as i64, fmt::words::DAYS),
            format!("{sign}{} в{NBSP}день", fmt::int(self.per_day(days))),
        )
    }

    /// «Разложить на 3 дня» / «Добавить на 3 дня · +175».
    pub fn apply_label(&self, days: u32) -> String {
        if self.deficit {
            format!(
                "Добавить на {} · +{}",
                fmt::count(days as i64, fmt::words::DAYS),
                fmt::int(self.per_day(days))
            )
        } else {
            format!("Разложить на {}", fmt::count(days as i64, fmt::words::DAYS))
        }
    }

    pub fn skip_label(&self) -> &'static str {
        if self.deficit {
            "Не надо"
        } else {
            "Не переносить"
        }
    }

    /// «Разложил 600 на 3 дня — по −200» / «Добавил 525 на 3 дня — по +175».
    pub fn done(&self, days: u32) -> String {
        let (verb, sign) = if self.deficit {
            ("Добавил", '+')
        } else {
            ("Разложил", fmt::MINUS)
        };
        format!(
            "{verb} {} на {} — по {sign}{}",
            fmt::int(self.amount),
            fmt::count(days as i64, fmt::words::DAYS),
            fmt::int(self.per_day(days))
        )
    }
}

/// The offer of the day and the person's choice on the card.
pub struct CarryStore {
    pub offer: Option<CarryOffer>,
    /// The span chosen on the card.
    pub days: u32,
    /// «Не переносить» for the offer of this date.
    hidden: Option<Date>,
    backend: Rc<dyn Backend>,
    toasts: Entity<Toasts>,
    today: Entity<TodayStore>,
    bank: Entity<BankStore>,
}

impl CarryStore {
    pub fn new(
        backend: Rc<dyn Backend>,
        toasts: Entity<Toasts>,
        today: Entity<TodayStore>,
        bank: Entity<BankStore>,
    ) -> Self {
        Self {
            offer: None,
            days: DEFAULT_DAYS,
            hidden: None,
            backend,
            toasts,
            today,
            bank,
        }
    }

    /// `GetDay.carry_offer` (None when yesterday cannot or need not be carried).
    pub fn set_offer(&mut self, offer: Option<CarryOffer>, cx: &mut Context<Self>) {
        if offer.as_ref().map(|o| o.date) != self.offer.as_ref().map(|o| o.date) {
            self.days = DEFAULT_DAYS;
            self.hidden = None;
        }
        self.offer = offer;
        cx.notify();
    }

    /// The card to show: the offer unless the person said «Не переносить» today.
    pub fn visible(&self) -> Option<&CarryOffer> {
        self.offer.as_ref().filter(|o| self.hidden != Some(o.date))
    }

    pub fn choose(&mut self, days: u32, cx: &mut Context<Self>) {
        if self.days != days {
            self.days = days;
            cx.notify();
        }
    }

    /// «Разложить на 3 дня»: `ApplyCarry`, today's target and the bank follow at once (the server's answer
    /// replaces them), a toast with «Изменить» (`change`: the bank's spread).
    pub fn apply(&mut self, change: Action, cx: &mut Context<Self>) {
        let Some(offer) = self.offer.take() else {
            return;
        };
        let days = if offer.deficit {
            DEFAULT_DAYS
        } else {
            self.days
        };
        let rows = offer.rows(days);
        self.backend.send(Intent::ApplyCarry { days }, cx);
        if let Some(first) = rows.first().copied() {
            self.today.update(cx, |t, cx| {
                t.day.plate.effective += first;
                if let Some(f) = t.day.formula.as_mut() {
                    f.bank_cut -= first;
                    f.result = t.day.plate.effective;
                }
                cx.notify();
            });
        }
        let today_date = self.bank.read(cx).today;
        self.bank
            .update(cx, |b, cx| b.carried(&offer, &rows, today_date, cx));
        let act = ToastAction {
            label: "Изменить".into(),
            run: change,
        };
        let text: SharedString = offer.done(days).into();
        self.toasts.update(cx, |t, cx| {
            t.show(Ic::PiggyBank, text, Some(act), Some(TOAST_INFO), false, cx);
        });
        cx.notify();
    }

    /// «Не переносить»: nothing is carried; the card stays hidden for this offer.
    pub fn skip(&mut self, cx: &mut Context<Self>) {
        let Some(date) = self.offer.as_ref().map(|o| o.date) else {
            return;
        };
        self.hidden = Some(date);
        self.backend.send(Intent::SkipCarry { date }, cx);
        cx.notify();
    }
}

/// The card: a 3 px `warn` rule along the top edge (the board's inset shadow, which follows the rounded
/// corners: a `warn` cap with a `surface` cap over it, 3 px lower), the dateline and its tag, the headline,
/// the numbers in words, the spans and the two actions.
pub fn carry_card(
    l: &Look,
    offer: &CarryOffer,
    days: u32,
    today: Date,
    store: &Entity<CarryStore>,
    change: Action,
) -> Div {
    let p = l.p;
    let (kind, tag_text) = offer.tag();
    let mut content = col()
        .relative()
        .p(px(14.))
        .gap(px(10.))
        .child(
            row()
                .justify_between()
                .gap(px(8.))
                // On a narrow phone or at a large text size the date takes a second line, not an ellipsis.
                .child(
                    overline(l, &offer.overline(today))
                        .whitespace_normal()
                        .line_clamp(2),
                )
                .child(tag(l, kind, None, tag_text)),
        )
        .child(text(l, H3, p.ink, offer.title()).mt(px(-4.)))
        .child(text(l, CAPTION, p.ink2, offer.body()));
    if !offer.deficit {
        content = content.child(row().gap(px(6.)).children(OPTIONS.iter().map(|&d| {
            let (title, sub) = offer.option(d);
            let s = store.clone();
            let name = format!("today-carry-days-{d}");
            option_chip(
                l,
                ElementId::Name(name.clone().into()),
                &title,
                &sub,
                d == days,
                move |_, _, cx| s.update(cx, |c, cx| c.choose(d, cx)),
            )
            .min_h(px(52.))
            .relative()
            .child(marks::mark(name))
        })));
    }
    let days = if offer.deficit { DEFAULT_DAYS } else { days };
    let apply_kind = if offer.deficit {
        BtnKind::Secondary
    } else {
        BtnKind::Primary
    };
    let (apply_store, skip_store) = (store.clone(), store.clone());
    let apply = Btn::new("today-carry-apply", apply_kind, BtnSize::S)
        .label(offer.apply_label(days))
        .height(44.)
        .mark("today-carry-apply")
        .on_click(move |_, _, cx: &mut App| {
            let change = change.clone();
            apply_store.update(cx, |c, cx| c.apply(change, cx))
        });
    let skip = Btn::new("today-carry-skip", BtnKind::Tertiary, BtnSize::S)
        .label(offer.skip_label())
        .height(44.)
        .mark("today-carry-skip")
        .on_click(move |_, _, cx| skip_store.update(cx, |c, cx| c.skip(cx)));
    // §4.4: from ×1,2 the decision takes the full width and «Не переносить» goes under it.
    content = content.child(if l.large_text() {
        col().gap(px(6.)).child(apply.block()).child(skip.block())
    } else {
        row().gap(px(6.)).child(apply.grow()).child(skip)
    });
    let cap = |top: f32, colour| {
        div()
            .absolute()
            .left_0()
            .right_0()
            .top(px(top))
            .h(px(R_CARD + 4.))
            .rounded_tl(px(R_CARD - 1.))
            .rounded_tr(px(R_CARD - 1.))
            .bg(colour)
    };
    card(l)
        .relative()
        .child(cap(0., p.warn))
        .child(cap(3., p.surface))
        .child(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn surplus() -> CarryOffer {
        CarryOffer {
            date: date(2026, 12, 25),
            eaten: 2700,
            target: 2100,
            amount: 600,
            deficit: false,
            capped_from: None,
            headline: Some("Ужин у друзей удался — бывает".into()),
        }
    }

    #[test]
    fn the_morning_card_reads_as_the_board() {
        let o = surplus();
        let today = date(2026, 12, 26);
        assert_eq!(o.overline(today), "вчера, пт 25\u{00A0}декабря");
        assert_eq!(o.tag().1, "перебор 600");
        assert_eq!(
            o.body(),
            "2\u{202F}700 из 2\u{202F}100\u{00A0}ккал. Разложить 600 на следующие дни? Норма станет ниже, пока не вернёшь — тренировки вернут часть сами."
        );
        let opts: Vec<_> = OPTIONS.iter().map(|&d| o.option(d)).collect();
        assert_eq!(
            opts,
            vec![
                ("2\u{00A0}дня".into(), "\u{2212}300 в\u{00A0}день".into()),
                ("3\u{00A0}дня".into(), "\u{2212}200 в\u{00A0}день".into()),
                ("5\u{00A0}дней".into(), "\u{2212}120 в\u{00A0}день".into()),
            ]
        );
        assert_eq!(o.apply_label(3), "Разложить на 3\u{00A0}дня");
        assert_eq!(o.done(3), "Разложил 600 на 3\u{00A0}дня — по \u{2212}200");
        assert_eq!(o.rows(3), vec![-200, -200, -200]);
        assert_eq!(o.rows(7).iter().sum::<i64>(), -600);
        assert_eq!(o.rows(7)[0], -86);
    }

    #[test]
    fn a_deficit_is_capped_and_raises() {
        let o = CarryOffer {
            date: date(2026, 12, 25),
            eaten: 1460,
            target: 2100,
            amount: 525,
            deficit: true,
            capped_from: Some(640),
            headline: None,
        };
        assert_eq!(o.title(), "Недобор 640\u{00A0}ккал");
        assert_eq!(o.tag(), (TagKind::Good, "недобор".into()));
        assert!(o.body().ends_with(
            "Добавлю не больше 525 — это 25\u{00A0}% нормы: пропущенный обед не повод для пира."
        ));
        assert_eq!(o.apply_label(3), "Добавить на 3\u{00A0}дня · +175");
        assert_eq!(o.skip_label(), "Не надо");
        assert_eq!(o.rows(3), vec![175, 175, 175]);
        assert_eq!(o.per_day(2), 263, "rounded up");
    }
}
