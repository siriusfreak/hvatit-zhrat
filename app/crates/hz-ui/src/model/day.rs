//! A day as «Сегодня» shows it (DESIGN.md §9.13–§9.17, S17): the plate, the formula line, the day's open drafts,
//! macro meters with their lights, water, movement and the meals eaten.

use gpui::SharedString;

use super::{Light, MealType};
use crate::fmt::{self, Clock, NBSP};

/// The plate's numbers: the base norm, the effective target (base + bank + credits) and what was eaten.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plate {
    /// `DayTargets.base_kcal`; 0 = no targets.
    pub base: i64,
    pub effective: i64,
    pub eaten: i64,
}

/// The state the plate is drawn in (§9.14 table).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlateState {
    NoTargets,
    /// Nothing eaten yet.
    Morning,
    Within,
    /// Over by ≤ 10 %: mustard.
    OverLittle,
    /// Over by more than 10 %: beet.
    Over,
}

impl Plate {
    pub fn state(&self) -> PlateState {
        // A base norm the bank took whole is still a norm (of zero), not a day without one.
        if self.base <= 0 {
            PlateState::NoTargets
        } else if self.eaten <= 0 {
            PlateState::Morning
        } else if self.eaten <= self.effective {
            PlateState::Within
        } else if (self.eaten as f64) <= self.effective as f64 * 1.1 {
            PlateState::OverLittle
        } else {
            PlateState::Over
        }
    }

    /// The full rim: the base norm, or the effective target when the bank added.
    pub fn rim(&self) -> i64 {
        self.base.max(self.effective).max(1)
    }

    /// What the bank cut today (the hatched bite), kcal ≥ 0.
    pub fn cut(&self) -> i64 {
        (self.base - self.effective).max(0)
    }

    /// The bank's net change today: −128 when it took.
    pub fn bank_delta(&self) -> i64 {
        self.effective - self.base
    }

    /// The number, the word and the line in the well.
    pub fn centre(&self) -> (Option<String>, &'static str, String) {
        match self.state() {
            PlateState::NoTargets if self.eaten > 0 => (
                Some(fmt::int(self.eaten)),
                t!("ккал съедено", "kcal eaten"),
                t!("нормы нет", "no target").into(),
            ),
            PlateState::NoTargets => (None, t!("нормы нет", "no target"), String::new()),
            PlateState::Morning => (
                Some(fmt::int(self.effective)),
                t!("ккал впереди", "kcal ahead"),
                tf!("съедено {}", "eaten {}", 0),
            ),
            PlateState::Within => (
                Some(fmt::int(self.effective - self.eaten)),
                t!("ккал осталось", "kcal left"),
                {
                    let eaten = fmt::int(self.eaten);
                    tf!("съедено {eaten}", "eaten {eaten}")
                },
            ),
            PlateState::OverLittle | PlateState::Over => (
                Some(fmt::signed(self.eaten - self.effective)),
                t!("перебор", "over"),
                fmt::of(self.eaten, self.effective),
            ),
        }
    }

    /// One accessible description of the plate (§12).
    pub fn a11y_value(&self, credits: &[(String, i64)]) -> String {
        match self.state() {
            PlateState::NoTargets if self.eaten > 0 => {
                let eaten = fmt::kcal(self.eaten as f64);
                tf!("Съедено {eaten}. Нормы нет", "Eaten {eaten}. No target")
            }
            PlateState::NoTargets => t!("Нормы нет", "No target").into(),
            PlateState::Morning => tf!(
                "Впереди {} ккал, пока ничего не съедено",
                "{} kcal ahead, nothing eaten yet",
                fmt::int(self.effective)
            ),
            PlateState::Within | PlateState::OverLittle | PlateState::Over => {
                let mut s = if self.eaten <= self.effective {
                    tf!(
                        "Осталось {} ккал из {}. Съедено {}.",
                        "{} kcal left of {}. Eaten {}.",
                        fmt::int(self.effective - self.eaten),
                        fmt::int(self.effective),
                        fmt::int(self.eaten)
                    )
                } else {
                    tf!(
                        "Перебор {} ккал. Съедено {} из {}.",
                        "{} kcal over. Eaten {} of {}.",
                        fmt::int(self.eaten - self.effective),
                        fmt::int(self.eaten),
                        fmt::int(self.effective)
                    )
                };
                let cut = self.base - self.effective;
                if cut > 0 {
                    s.push_str(&tf!(" Банк минус {}", " Bank minus {}", fmt::int(cut)));
                    for (title, kcal) in credits {
                        let verb = super::Gender::gave_back(title);
                        s.push_str(&format!(", {title} {verb} {}", fmt::int(*kcal)));
                    }
                } else if cut < 0 {
                    s.push_str(&tf!(" Банк плюс {}", " Bank plus {}", fmt::int(-cut)));
                }
                s
            }
        }
    }
}

/// Who a segment of the plate is. A draft confirmed here keeps its key when the server's meal takes its place, so the
/// segment stays the same one on the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Meal(i64),
    Draft(i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliceKind {
    Meal,
    /// Not counted until it is confirmed.
    Draft,
}

/// A meal or a draft on the plate.
#[derive(Clone, Debug, PartialEq)]
pub struct Slice {
    pub key: Key,
    pub kind: SliceKind,
    pub kcal: i64,
    pub approximate: bool,
    pub title: String,
    /// «08:40, завтрак», «черновик, 13:25».
    pub sub: String,
    pub photo: Option<SharedString>,
    /// What a tap on its name opens: the meal or the draft; nothing while a confirmed draft has no meal yet.
    pub open: Option<Key>,
}

impl Slice {
    pub fn meal(m: &MealRow) -> Self {
        Self {
            key: Key::Meal(m.id),
            kind: SliceKind::Meal,
            kcal: m.kcal,
            approximate: false,
            title: m.title.clone(),
            sub: m.sub(),
            photo: m.photo.clone(),
            open: Some(Key::Meal(m.id)),
        }
    }

    pub fn draft(d: &DayDraft) -> Self {
        let at = d.at.list();
        Self {
            key: Key::Draft(d.id),
            kind: SliceKind::Draft,
            kcal: d.kcal,
            approximate: d.approximate,
            title: d.title.clone(),
            sub: tf!("черновик, {at}", "draft, {at}"),
            photo: d.photo.clone(),
            open: Some(Key::Draft(d.id)),
        }
    }

    /// A confirmed draft before its meal came back.
    pub fn logged(d: &DayDraft) -> Self {
        Self {
            kind: SliceKind::Meal,
            sub: format!("{}, {}", d.at.list(), d.meal.word()),
            open: None,
            ..Self::draft(d)
        }
    }

    pub fn kcal_text(&self) -> String {
        if self.approximate {
            fmt::approx(self.kcal)
        } else {
            fmt::int(self.kcal)
        }
    }

    /// «Сырники со сметаной, 430 ккал, 08:40, завтрак».
    pub fn a11y(&self) -> String {
        format!(
            "{}, {}, {}",
            self.title,
            fmt::kcal(self.kcal as f64),
            self.sub
        )
    }
}

/// What the person tapped on the plate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Slice(Key),
    /// The bank's share.
    Bank,
}

/// The formula line under the plate: «2 100 − 200 банк + 72 прогулка = 1 972 ›».
#[derive(Clone, Debug, PartialEq)]
pub struct Formula {
    pub base: i64,
    /// The bank's cut (positive) or what it added (negative cut = «+ 140 банк»).
    pub bank_cut: i64,
    /// Health credits of the day: («прогулка», 72).
    pub credits: Vec<(String, i64)>,
    pub result: i64,
}

impl Formula {
    /// Without bank and credits the line is «норма 2 100 · банк пуст».
    pub fn is_plain(&self) -> bool {
        self.bank_cut == 0 && self.credits.is_empty()
    }

    pub fn a11y(&self) -> String {
        let mut s = tf!(
            "Норма на сегодня {}: {}",
            "Today's target {}: {}",
            fmt::int(self.result),
            fmt::int(self.base)
        );
        if self.bank_cut > 0 {
            s.push_str(&tf!(
                " минус {} банк",
                " minus {} bank",
                fmt::int(self.bank_cut)
            ));
        } else if self.bank_cut < 0 {
            s.push_str(&tf!(
                " плюс {} банк",
                " plus {} bank",
                fmt::int(-self.bank_cut)
            ));
        }
        for (t, k) in &self.credits {
            s.push_str(&tf!(" плюс {} {t}", " plus {} {t}", fmt::int(*k)));
        }
        s.push_str(t!(". Открыть банк", ". Open the bank"));
        s
    }
}

/// A draft captured today, shown in the day (§9.13).
#[derive(Clone, Debug, PartialEq)]
pub struct DayDraft {
    pub id: i64,
    pub version: i32,
    pub meal: MealType,
    pub at: Clock,
    pub title: String,
    pub kcal: i64,
    pub approximate: bool,
    pub needs_answer: bool,
    pub photo: Option<SharedString>,
    /// Over how many days the person spread it («Разбить на дни»), 1 for one meal: `kcal` and `macros` are today's
    /// share.
    pub days: u32,
    pub macros: super::Macros,
}

impl DayDraft {
    /// «13:25, черновик ждёт» / «13:25, черновик на 3 дня» / «16:40, нужен ответ».
    pub fn caption(&self) -> String {
        let what = if self.needs_answer {
            t!("нужен ответ", "needs an answer").to_string()
        } else if self.days > 1 {
            let days = fmt::count(self.days as i64, fmt::words::DAYS);
            tf!("черновик на {days}", "draft over {days}")
        } else {
            t!("черновик ждёт", "draft waiting").to_string()
        };
        format!("{}, {what}", self.at.list())
    }

    /// The server's meal of this draft is called `title`: «Борщ», or «Борщ (1/3)» of one spread over days.
    pub fn names(&self, title: &str) -> bool {
        match title.strip_prefix(self.title.as_str()) {
            Some("") => self.days <= 1,
            Some(rest) => self.days > 1 && rest == format!(" (1/{})", self.days),
            None => false,
        }
    }

    /// «≈ 290» on the confirm button.
    pub fn kcal_text(&self) -> String {
        if self.approximate {
            fmt::approx(self.kcal)
        } else {
            fmt::int(self.kcal)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MacroKind {
    Protein,
    Fat,
    Carbs,
    Fiber,
}

impl MacroKind {
    pub fn name(self) -> &'static str {
        match self {
            MacroKind::Protein => fmt::macro_names()[0],
            MacroKind::Fat => fmt::macro_names()[1],
            MacroKind::Carbs => fmt::macro_names()[2],
            MacroKind::Fiber => fmt::macro_names()[3],
        }
    }

    /// Protein and fiber are goals against the day's pace; fat and carbs are budgets.
    pub fn is_goal(self) -> bool {
        matches!(self, MacroKind::Protein | MacroKind::Fiber)
    }
}

/// One macro meter.
#[derive(Clone, Debug, PartialEq)]
pub struct MacroMeter {
    pub kind: MacroKind,
    pub value: f64,
    pub goal: f64,
    pub light: Light,
    pub word: &'static str,
}

/// Adds `m` to the day's meters; their lights follow.
pub fn add_macros(meters: &mut [MacroMeter], m: &super::Macros, day_progress: f64) {
    for x in meters {
        let add = match x.kind {
            MacroKind::Protein => m.protein,
            MacroKind::Fat => m.fat,
            MacroKind::Carbs => m.carbs,
            MacroKind::Fiber => m.fiber,
        };
        *x = MacroMeter::new(x.kind, x.value + add, x.goal, day_progress);
    }
}

impl MacroMeter {
    /// The bot's lights (§9.16): goals against the pace of 07:00–22:00 (≥ 90 % of expected «по графику», ≥ 60 %
    /// «маловато», less beet); budgets ≤ 100 % herb, ≤ 115 % «чуть больше», above «перебор».
    pub fn new(kind: MacroKind, value: f64, goal: f64, day_progress: f64) -> Self {
        let (light, word) = if kind.is_goal() {
            let expected = goal * day_progress.clamp(0., 1.);
            let r = if expected <= 0. { 1. } else { value / expected };
            if r >= 0.9 {
                (Light::Good, t!("по графику", "on track"))
            } else if r >= 0.6 {
                (Light::Warn, t!("маловато", "a bit low"))
            } else {
                (Light::Bad, t!("маловато", "a bit low"))
            }
        } else {
            let r = if goal <= 0. { 0. } else { value / goal };
            if r <= 1.0 {
                (Light::Good, t!("в норме", "within target"))
            } else if r <= 1.15 {
                (Light::Warn, t!("чуть больше", "a bit over"))
            } else {
                (Light::Bad, t!("перебор", "over"))
            }
        };
        Self {
            kind,
            value,
            goal,
            light,
            word,
        }
    }

    /// A word appears only when there is something to say.
    pub fn notable(&self) -> bool {
        self.light != Light::Good
    }

    pub fn fraction(&self) -> f32 {
        if self.goal <= 0. {
            0.
        } else {
            (self.value / self.goal).clamp(0., 1.) as f32
        }
    }

    /// «66» and « / 151» of the row on «Сегодня» (grams go without saying there; the accessible text says them).
    pub fn parts(&self) -> (String, String) {
        (
            fmt::int(self.value.round() as i64),
            format!(" / {}", fmt::int(self.goal.round() as i64)),
        )
    }

    /// «66 / 151 г».
    pub fn value_text(&self) -> String {
        fmt::of_grams(self.value, self.goal)
    }

    /// «66 из 151 грамма, по графику».
    pub fn a11y(&self) -> String {
        let g = fmt::plural(
            self.goal.round() as i64,
            fmt::forms(["грамма", "граммов", "граммов"], ["gram", "grams"]),
        );
        tf!(
            "{} из {} {g}, {}",
            "{} of {} {g}, {}",
            fmt::number(self.value),
            fmt::number(self.goal),
            self.word
        )
    }
}

/// The water card.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Water {
    pub ml: i64,
    pub goal_ml: i64,
}

impl Water {
    pub fn fraction(&self) -> f32 {
        if self.goal_ml <= 0 {
            0.
        } else {
            (self.ml as f32 / self.goal_ml as f32).clamp(0., 1.)
        }
    }

    /// «1 250» and «из 2 700 мл» of the strip on «Сегодня».
    pub fn ml_parts(&self) -> (String, String) {
        let goal = fmt::int(self.goal_ml);
        let ml = fmt::units::ml();
        (
            fmt::int(self.ml),
            tf!("из {goal}{NBSP}{ml}", "of {goal}{NBSP}{ml}"),
        )
    }

    /// «1,25» and « из 2,7 л».
    pub fn parts(&self) -> (String, String) {
        if self.ml < 1000 {
            (
                fmt::int(self.ml),
                tf!(
                    " из {}{NBSP}{}",
                    " of {}{NBSP}{}",
                    fmt::liters_number(self.goal_ml, 2),
                    fmt::units::l()
                ),
            )
        } else {
            (
                fmt::liters_number(self.ml, 2),
                tf!(
                    " из {}{NBSP}{}",
                    " of {}{NBSP}{}",
                    fmt::liters_number(self.goal_ml, 2),
                    fmt::units::l()
                ),
            )
        }
    }
}

/// The movement card (display only: steps and active energy never raise the norm).
#[derive(Clone, Debug, PartialEq)]
pub struct Movement {
    pub steps: i64,
    /// («Прогулка 25 мин», 72): a workout from Health that repaid debt.
    pub credit: Option<(String, i64)>,
    /// «из Здоровья, 10:05».
    pub source: String,
}

/// A meal row of «Съедено».
#[derive(Clone, Debug, PartialEq)]
pub struct MealRow {
    pub id: i64,
    pub title: String,
    pub at: Clock,
    pub meal: MealType,
    pub kcal: i64,
    pub photo: Option<SharedString>,
}

impl MealRow {
    /// «08:40, завтрак».
    pub fn sub(&self) -> String {
        format!("{}, {}", self.at.list(), self.meal.word())
    }
}

/// An unread announcement of the admins (`ListAnnouncements`): «Новости: …» on top of «Сегодня».
#[derive(Clone, Debug, PartialEq)]
pub struct Announcement {
    /// Closing it sends this id as `after_id`: a newer one that arrived meanwhile still shows.
    pub id: i64,
    pub text: String,
}

/// Everything «Сегодня» shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Today {
    /// «сб, 26 декабря».
    pub date_label: String,
    /// The avatar's letter.
    pub letter: String,
    pub announcement: Option<Announcement>,
    pub plate: Plate,
    pub formula: Option<Formula>,
    pub drafts: Vec<DayDraft>,
    /// Open drafts of other days: with those of today that do not fit, «ещё 2 в «Нашлось» ›».
    pub more_drafts: usize,
    pub macros: Vec<MacroMeter>,
    pub water: Water,
    pub movement: Option<Movement>,
    pub meals: Vec<MealRow>,
    /// The day in the 07:00–22:00 window, for the pace of goals.
    pub day_progress: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plate_states_follow_the_table() {
        let p = |eaten| Plate {
            base: 2100,
            effective: 1972,
            eaten,
        };
        assert_eq!(p(1067).state(), PlateState::Within);
        assert_eq!(
            p(1067).centre(),
            (
                Some("905".into()),
                "ккал осталось",
                "съедено 1\u{202F}067".into()
            )
        );
        assert_eq!(p(2030).state(), PlateState::OverLittle);
        assert_eq!(p(2030).centre().0.as_deref(), Some("+58"));
        assert_eq!(p(2340).state(), PlateState::Over);
        assert_eq!(
            p(2340).centre(),
            (
                Some("+368".into()),
                "перебор",
                "2\u{202F}340 из 1\u{202F}972".into()
            )
        );
        let morning = Plate {
            base: 2100,
            effective: 2100,
            eaten: 0,
        };
        assert_eq!(
            morning.centre(),
            (
                Some("2\u{202F}100".into()),
                "ккал впереди",
                "съедено 0".into()
            )
        );
        let added = Plate {
            base: 2100,
            effective: 2240,
            eaten: 1200,
        };
        assert_eq!(
            added.centre(),
            (
                Some("1\u{202F}040".into()),
                "ккал осталось",
                "съедено 1\u{202F}200".into()
            )
        );
        assert_eq!(added.rim(), 2240);
        assert_eq!(
            Plate {
                base: 0,
                effective: 0,
                eaten: 300
            }
            .state(),
            PlateState::NoTargets
        );
        assert_eq!(p(1067).bank_delta(), -128);
        // The bank took all of it: a norm of zero, not «нормы нет».
        let zero = |eaten| Plate {
            base: 2100,
            effective: 0,
            eaten,
        };
        assert_eq!(zero(0).state(), PlateState::Morning);
        assert_eq!(zero(300).state(), PlateState::Over);
        let free = Plate {
            base: 0,
            effective: 0,
            eaten: 900,
        };
        assert_eq!(
            free.centre(),
            (Some("900".into()), "ккал съедено", "нормы нет".into())
        );
    }

    #[test]
    fn plate_reads_as_one_sentence() {
        let p = Plate {
            base: 2100,
            effective: 1972,
            eaten: 1067,
        };
        assert_eq!(
            p.a11y_value(&[("прогулка".into(), 72)]),
            "Осталось 905 ккал из 1\u{202F}972. Съедено 1\u{202F}067. Банк минус 128, прогулка вернула 72"
        );
    }

    #[test]
    fn macro_lights() {
        // 13:40: 44 % of the waking day gone.
        let pace = 400. / 900.;
        let m = MacroMeter::new(MacroKind::Protein, 66., 151., pace);
        assert_eq!((m.light, m.notable()), (Light::Good, false));
        assert_eq!(
            MacroMeter::new(MacroKind::Fiber, 8., 29., pace).light,
            Light::Warn
        );
        assert_eq!(
            MacroMeter::new(MacroKind::Fiber, 3., 29., pace).light,
            Light::Bad
        );
        assert_eq!(
            MacroMeter::new(MacroKind::Fat, 68., 63., pace).word,
            "чуть больше"
        );
        let carbs = MacroMeter::new(MacroKind::Carbs, 290., 232., pace);
        assert_eq!((carbs.light, carbs.word), (Light::Bad, "перебор"));
        assert_eq!(m.value_text(), "66 / 151\u{00A0}г");
        assert!((m.fraction() - 66. / 151.).abs() < 1e-6);
    }

    #[test]
    fn water_parts() {
        assert_eq!(
            Water {
                ml: 1250,
                goal_ml: 2700
            }
            .parts(),
            ("1,25".into(), " из 2,7\u{00A0}л".into())
        );
        assert_eq!(
            Water {
                ml: 750,
                goal_ml: 2700
            }
            .parts()
            .0,
            "750"
        );
    }

    #[test]
    fn formula_reads_aloud() {
        let f = Formula {
            base: 2100,
            bank_cut: 200,
            credits: vec![("прогулка".into(), 72)],
            result: 1972,
        };
        assert_eq!(
            f.a11y(),
            "Норма на сегодня 1\u{202F}972: 2\u{202F}100 минус 200 банк плюс 72 прогулка. Открыть банк"
        );
        assert!(!f.is_plain());
    }
}
