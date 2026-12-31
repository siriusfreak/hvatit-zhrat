//! A draft as the inbox shows it (DESIGN.md §9.12) and the inbox rules: the order of sections, what
//! «Записать все» takes, the badge count, the card's dateline.

use gpui::SharedString;
use hz_core::pb;
use jiff::civil::Date;

use super::{Confidence, Macros, MealType};
use crate::{
    fmt::{self, Clock, NBSP},
    screens::meal::model::ItemSource,
};

/// One line of a proposal: «Борщ с говядиной · 350 г · 245».
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    pub amount: f64,
    /// «г» or «мл».
    pub unit: &'static str,
    pub kcal: i64,
    /// From the purchase log (`¹`).
    pub footnote: bool,
    /// (old name, old kcal) when the person corrected it.
    pub was: Option<(String, i64)>,
    /// The item's key in the proposal («i1»; ADR-0004): edits by hand name it. Empty before the key is known.
    pub key: String,
    /// The exact figures (S22 «Позиция» shows and edits them): kcal unrounded and the macros.
    pub kcal_exact: f64,
    pub macros: Macros,
    pub source: ItemSource,
}

impl Item {
    pub fn new(name: &str, amount: f64, kcal: i64) -> Self {
        Self {
            name: name.into(),
            amount,
            unit: fmt::units::g(),
            kcal,
            footnote: false,
            was: None,
            key: String::new(),
            kcal_exact: kcal as f64,
            macros: Macros::default(),
            source: ItemSource::Model,
        }
    }

    pub fn ml(mut self) -> Self {
        self.unit = fmt::units::ml();
        self
    }

    /// «350 г».
    pub fn amount_text(&self) -> String {
        format!("{}{NBSP}{}", fmt::decimal(self.amount, 1), self.unit)
    }
}

/// The AI's proposal of a READY draft.
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    pub title: String,
    pub items: Vec<Item>,
    pub kcal: i64,
    /// «±90» when confidence is below HIGH.
    pub kcal_pm: Option<i64>,
    pub macros: Macros,
    pub confidence: Confidence,
    /// The proposal as the server sent it (keys ensured): instant edits are applied to it (`hz_core::patch`).
    /// None for the design's mock, which has only the lines: [`Proposal::meal_pb`] makes one from them.
    pub raw: Option<pb::Meal>,
}

impl Proposal {
    /// «≈» before the total when confidence < HIGH.
    pub fn approximate(&self) -> bool {
        self.confidence != Confidence::High
    }

    /// The proposal as `pb::Meal`, keys ensured: the server's copy, or one made from the lines (the mock's lines
    /// carry kcal only: their macros are the totals' shared by kcal).
    pub fn meal_pb(&self) -> pb::Meal {
        if let Some(m) = &self.raw {
            let mut m = m.clone();
            hz_core::patch::ensure_keys(&mut m);
            return m;
        }
        let total: f64 = self.items.iter().map(|i| i.kcal_exact).sum();
        let share = |i: &Item, v: f64| {
            if total > 0. {
                hz_core::patch::round1(v * i.kcal_exact / total)
            } else {
                0.
            }
        };
        let items: Vec<pb::MealItem> = self
            .items
            .iter()
            .enumerate()
            .map(|(n, i)| {
                let exact = i.macros != Macros::default();
                pb::MealItem {
                    name: i.name.clone(),
                    grams: i.amount,
                    macros: Some(pb::Macros {
                        kcal: i.kcal_exact,
                        protein_g: if exact {
                            i.macros.protein
                        } else {
                            share(i, self.macros.protein)
                        },
                        fat_g: if exact {
                            i.macros.fat
                        } else {
                            share(i, self.macros.fat)
                        },
                        carbs_g: if exact {
                            i.macros.carbs
                        } else {
                            share(i, self.macros.carbs)
                        },
                        fiber_g: if exact {
                            i.macros.fiber
                        } else {
                            share(i, self.macros.fiber)
                        },
                    }),
                    source: match i.source {
                        ItemSource::Model => pb::ItemSource::Model,
                        ItemSource::OpenFoodFacts => pb::ItemSource::Openfoodfacts,
                        ItemSource::User => pb::ItemSource::User,
                    } as i32,
                    key: if i.key.is_empty() {
                        format!("i{}", n + 1)
                    } else {
                        i.key.clone()
                    },
                }
            })
            .collect();
        pb::Meal {
            description: self.title.clone(),
            totals: Some(hz_core::patch::sum_totals(&items)),
            items,
            confidence: match self.confidence {
                Confidence::High => pb::Confidence::High,
                Confidence::Medium => pb::Confidence::Medium,
                Confidence::Low => pb::Confidence::Low,
            } as i32,
            ..Default::default()
        }
    }

    /// The item with `key`.
    pub fn item(&self, key: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.key == key)
    }
}

/// A chip or an answer that changes the proposal at once (ADR-0004): its patch and the total it leads to.
#[derive(Clone, Debug, PartialEq)]
pub struct Instant {
    pub patch: pb::DraftPatch,
    /// The proposal's kcal after the patch (the server's `DraftPatch.totals`).
    pub kcal_after: i64,
}

impl Instant {
    /// «+60» / «−45»: the change of the total (None when it does not move, e.g. the default answer).
    pub fn delta(&self, kcal_before: i64) -> Option<String> {
        let d = self.kcal_after - kcal_before;
        match d.signum() {
            0 => None,
            1 => Some(format!("+{}", fmt::int(d))),
            _ => Some(format!("\u{2212}{}", fmt::int(-d))),
        }
    }
}

/// Photos the person added by hand that joined this draft (`Draft.joins`): each can be split off.
#[derive(Clone, Debug, PartialEq)]
pub struct Join {
    /// `DraftJoin.client_group_id`: `DetachDraftPhotos.join_id`.
    pub id: String,
    pub photos: Vec<SharedString>,
    /// When they joined.
    pub at: Option<Clock>,
}

/// The AI's question (`DraftQuestion`).
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub text: String,
    pub options: Vec<String>,
    /// The option the proposal already assumes (`default_option`, preselected).
    pub default_option: Option<usize>,
    /// The person's choice so far, if any.
    pub chosen: Option<usize>,
    /// Parallel to `options` (or empty): the instant correction of each answer; None = answering asks the AI.
    pub option_patches: Vec<Option<Instant>>,
}

impl Question {
    /// The instant patch of option `i`, if it has one.
    pub fn instant(&self, i: usize) -> Option<&Instant> {
        self.option_patches.get(i).and_then(Option::as_ref)
    }
}

impl Question {
    /// The chip shown as selected: the person's choice, else the default.
    pub fn selected(&self) -> Option<usize> {
        self.chosen.or(self.default_option)
    }

    /// The caption under the chips: what is assumed and what happens without an answer (§9.12, §14 #1).
    pub fn caption(&self, needs_answer: bool) -> String {
        if needs_answer {
            return t!("Не входит в «Записать все».", "Not included in Log all.").into();
        }
        match self.default_option.and_then(|i| self.options.get(i)) {
            Some(o) => tf!(
                "Сейчас посчитано «{}». Не ответишь — так и запишу.",
                "Counted as “{}” for now. No answer — that's what I'll log.",
                lower_first(o)
            ),
            None => t!(
                "Сейчас посчитано по фото, без ответа.",
                "Counted from the photo for now, without an answer."
            )
            .into(),
        }
    }
}

fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().chain(c).collect(),
        None => String::new(),
    }
}

/// Where the draft is (`DraftStatus` and the two local states).
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Local: the group is not settled (< 20 min of silence).
    Collecting {
        send_in_min: u32,
    },
    /// Local: in the upload queue without a network (or storage unavailable).
    WaitingNetwork,
    Queued,
    Processing {
        status_line: String,
        eta_s: u32,
    },
    Ready,
    NeedsAnswer,
    Receipt {
        store: String,
        positions: u32,
        total: String,
        when: String,
    },
    NotFood {
        agent_text: String,
    },
    Failed,
    /// `EditMealWithText` of a saved meal: the request and the old total.
    Edit {
        meal_label: String,
        request: String,
        before_kcal: i64,
        note: String,
    },
}

impl Status {
    /// Waiting for a worker, the AI or the network: shown after the day's ready drafts.
    pub fn in_flight(&self) -> bool {
        matches!(
            self,
            Status::Collecting { .. }
                | Status::WaitingNetwork
                | Status::Queued
                | Status::Processing { .. }
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub id: i64,
    pub version: i32,
    pub status: Status,
    /// The local day of the first photo.
    pub day: Date,
    pub meal: MealType,
    pub from: Clock,
    pub to: Clock,
    /// Spread over that many days from `day` on (`Draft.split_days`); 0 or 1: one meal.
    pub split_days: u32,
    /// Created less than 2 minutes ago: the dateline says «только что».
    pub just_now: bool,
    /// Photo keys (the first three are shown) and how many there are.
    pub photos: Vec<SharedString>,
    pub photo_count: u32,
    pub proposal: Option<Proposal>,
    /// The title of a draft without a proposal (NEEDS_ANSWER: «Что в кружке?»).
    pub headline: Option<String>,
    pub refinements: Vec<String>,
    pub question: Option<Question>,
    /// «Подтвердится само в 19:05» (auto-confirm on and `confident`).
    pub auto_confirm_at: Option<Clock>,
    /// `REASON_STALE_VERSION` on confirm: «Черновик обновился — проверь»; the old total.
    pub stale_before: Option<i64>,
    /// `AddPhotosToDraft`: «+1 фото».
    pub added_photos: u32,
    /// The AI re-ran after a correction: «ИИ пересчитал».
    pub recounted: bool,
    /// A failed `ConfirmDrafts` item: the server's Russian error.
    pub confirm_error: Option<String>,
    /// Parallel to `refinements` (or empty): the instant patch of each chip; None = the chip asks the AI.
    pub refinement_patches: Vec<Option<Instant>>,
    /// Photos added by hand that joined the draft (ADR-0004 §5).
    pub joins: Vec<Join>,
    /// The last change was an instant edit the server can revert (`Draft.can_undo`).
    pub can_undo: bool,
    /// The water of the proposal from a container, or all the draft is (ADR-0005 `Draft.water`); None = none, or
    /// a meal's tea that is only `water_ml`.
    pub water: Option<DraftWater>,
}

/// The water of a draft's proposal (ADR-0005 `DraftWater`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DraftWater {
    /// 0 = water without a known container.
    pub container_id: i64,
    /// The container's name now; "" without one.
    pub name: String,
    pub ml: i32,
    /// Nothing eaten: confirming writes only a water entry («Записать воду», «Не пил»).
    pub water_only: bool,
}

impl Draft {
    /// A water-only draft (ADR-0005): its card is the water's, its edits are the amount of water.
    pub fn water_only(&self) -> bool {
        self.water.as_ref().is_some_and(|w| w.water_only)
    }

    /// The instant patch of refinement chip `i`, if it has one.
    pub fn instant(&self, i: usize) -> Option<&Instant> {
        self.refinement_patches.get(i).and_then(Option::as_ref)
    }

    /// How chip `i` looks: instant with the change of the total, or one that asks the AI.
    pub fn chip_kind(&self, i: usize) -> crate::components::chips::ChipKind {
        use crate::components::chips::ChipKind;
        match (self.instant(i), self.proposal.as_ref()) {
            (Some(x), Some(pr)) => ChipKind::Instant(x.delta(pr.kcal)),
            _ => ChipKind::Ai,
        }
    }

    /// The proposal can be edited by hand now: READY (or an EDIT draft) with a proposal, not being recounted.
    pub fn editable(&self) -> bool {
        self.proposal.is_some() && matches!(self.status, Status::Ready | Status::Edit { .. })
    }

    /// Counted in the badge and the header (`open_count`): READY, NEEDS_ANSWER, FAILED.
    pub fn open(&self) -> bool {
        matches!(
            self.status,
            Status::Ready | Status::NeedsAnswer | Status::Failed
        )
    }

    /// Taken by «Записать все»: READY (with the default answer when there is a question), not «наугад», not
    /// changed under the person's eyes, not a failed confirm.
    pub fn in_confirm_all(&self) -> bool {
        self.status == Status::Ready
            && self.stale_before.is_none()
            && self.confirm_error.is_none()
            && self
                .proposal
                .as_ref()
                .is_some_and(|p| p.confidence != Confidence::Low)
    }

    /// The card has «Записать» (also LOW confidence: one by one).
    pub fn confirmable(&self) -> bool {
        self.status == Status::Ready && self.proposal.is_some()
    }

    /// The dateline: «обед · 13:05–13:20 · 3 фото», «только что · 13:22», «перекус · 16:40».
    pub fn dateline(&self) -> String {
        if let Status::Edit { meal_label, .. } = &self.status {
            return tf!("правка приёма · {meal_label}", "meal fix · {meal_label}");
        }
        let lead = if self.just_now {
            t!("только что", "just now")
        } else {
            self.meal.word()
        };
        let time = fmt::span(self.from, self.to);
        let photos = match self.status {
            Status::NeedsAnswer | Status::Collecting { .. } => None,
            _ if self.photo_count > 0 => {
                Some(fmt::count(self.photo_count as i64, fmt::words::PHOTOS))
            }
            _ => None,
        };
        match photos {
            Some(p) if !self.just_now => format!("{lead} · {time} · {p}"),
            _ => format!("{lead} · {time}"),
        }
    }

    /// A short name for toasts: «обед», «завтрак».
    pub fn meal_word(&self) -> &'static str {
        self.meal.word()
    }

    /// The part of `total` that one day gets.
    pub fn share(&self, total: i64) -> i64 {
        (total as f64 / self.split_days.max(1) as f64).round() as i64
    }

    /// «на 3 дня» when it is spread over days.
    pub fn over_days(&self) -> Option<String> {
        over_days(self.split_days)
    }

    /// What was done with it, for the header and the toast: «Записал обед · 553 ккал», «Записал обед на 3 дня · по 184 ккал».
    pub fn done(&self, verb: &str) -> String {
        let kcal = self.proposal.as_ref().map_or(0, |p| p.kcal);
        let word = self.meal_word();
        match self.over_days() {
            Some(days) => {
                let share = fmt::kcal(self.share(kcal) as f64);
                tf!(
                    "{verb} {word} {days} · по {share}",
                    "{verb} {word} {days} · {share} each"
                )
            }
            None => format!("{verb} {word} · {}", fmt::kcal(kcal as f64)),
        }
    }
}

/// «на 3 дня» («over 3 days»); None for one meal.
pub fn over_days(days: u32) -> Option<String> {
    (days > 1).then(|| {
        let days = fmt::count(days as i64, fmt::words::DAYS);
        tf!("на {days}", "over {days}")
    })
}

/// What the dock's «Записать все» will send.
#[derive(Clone, Debug, PartialEq)]
pub struct ConfirmAll {
    /// (id, version, the answer it is confirmed with)
    pub items: Vec<(i64, i32, Option<usize>)>,
    pub kcal: i64,
    pub approximate: bool,
}

impl ConfirmAll {
    /// «Записать все · 2 · ≈ 983 ккал» (X = Σ proposal kcal, «≈» if any is approximate).
    pub fn label(&self) -> String {
        let kcal = if self.approximate {
            fmt::approx(self.kcal)
        } else {
            fmt::int(self.kcal)
        };
        tf!(
            "Записать все · {} · {kcal}{NBSP}ккал",
            "Log all · {} · {kcal}{NBSP}kcal",
            self.items.len()
        )
    }
}

/// The drafts «Записать все» takes; None when there is nothing to confirm (no dock).
pub fn confirm_all<'a>(drafts: impl IntoIterator<Item = &'a Draft>) -> Option<ConfirmAll> {
    let mut out = ConfirmAll {
        items: vec![],
        kcal: 0,
        approximate: false,
    };
    for d in drafts.into_iter().filter(|d| d.in_confirm_all()) {
        let p = d
            .proposal
            .as_ref()
            .expect("in_confirm_all needs a proposal");
        out.items.push((
            d.id,
            d.version,
            d.question.as_ref().and_then(|q| q.selected()),
        ));
        out.kcal += p.kcal;
        out.approximate |= p.approximate();
    }
    (!out.items.is_empty()).then_some(out)
}

/// One section of the inbox.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub title: String,
    pub drafts: Vec<Draft>,
}

/// The inbox order (§9.12): «ждут тебя» (NEEDS_ANSWER, FAILED) first; then per day, newest day first, the
/// drafts in meal-time order with that day's in-flight ones after its ready ones (a day of in-flight drafts
/// only is «в пути»); «без калорий» (RECEIPT, NOT_FOOD) last. EDIT drafts sit with their day.
pub fn arrange(drafts: &[Draft], today: Date) -> Vec<Section> {
    let mut waiting: Vec<Draft> = drafts
        .iter()
        .filter(|d| matches!(d.status, Status::NeedsAnswer | Status::Failed))
        .cloned()
        .collect();
    waiting.sort_by_key(|d| (d.day, d.from));
    let mut no_kcal: Vec<Draft> = drafts
        .iter()
        .filter(|d| matches!(d.status, Status::Receipt { .. } | Status::NotFood { .. }))
        .cloned()
        .collect();
    no_kcal.sort_by_key(|d| (d.day, d.from));
    let rest: Vec<&Draft> = drafts
        .iter()
        .filter(|d| {
            !matches!(
                d.status,
                Status::NeedsAnswer
                    | Status::Failed
                    | Status::Receipt { .. }
                    | Status::NotFood { .. }
            )
        })
        .collect();
    let mut days: Vec<Date> = rest.iter().map(|d| d.day).collect();
    days.sort_unstable_by(|a, b| b.cmp(a));
    days.dedup();

    let mut out = Vec::new();
    if !waiting.is_empty() {
        out.push(Section {
            title: t!("ждут тебя", "waiting for you").into(),
            drafts: waiting,
        });
    }
    for day in days {
        let mut ready: Vec<Draft> = rest
            .iter()
            .filter(|d| d.day == day && !d.status.in_flight())
            .map(|d| (*d).clone())
            .collect();
        let mut flight: Vec<Draft> = rest
            .iter()
            .filter(|d| d.day == day && d.status.in_flight())
            .map(|d| (*d).clone())
            .collect();
        ready.sort_by_key(|d| d.from);
        flight.sort_by_key(|d| d.from);
        let label = fmt::day_label(day, today);
        let title = if ready.is_empty() {
            if day == today {
                t!("в пути", "on the way").to_string()
            } else {
                tf!("{label} · в пути", "{label} · on the way")
            }
        } else if day == today {
            t!("сегодня · по времени", "today · by time").to_string()
        } else {
            label
        };
        ready.extend(flight);
        out.push(Section {
            title,
            drafts: ready,
        });
    }
    if !no_kcal.is_empty() {
        out.push(Section {
            title: t!("без калорий", "no calories").into(),
            drafts: no_kcal,
        });
    }
    out
}

/// The header's sub line of «Нашлось» (S13–S15): «3 приёма ждут решения» while the deck holds meals, «2 без
/// калорий» when only receipts and «не еда» are left in it, «1 в пути» while everything is still on its way; empty
/// «галерею проверил в 21:38».
pub fn inbox_sub(cards: &[Draft], checked_at: Option<Clock>) -> String {
    let count = |f: fn(&Draft) -> bool| cards.iter().filter(|d| f(d)).count() as i64;
    let meals = count(|d| d.open() || matches!(d.status, Status::Edit { .. }));
    let other = count(|d| matches!(d.status, Status::Receipt { .. } | Status::NotFood { .. }));
    if meals > 0 {
        // «3 приёма»; with water among them «3 записи».
        let water = cards.iter().any(|d| d.open() && d.water_only());
        let n = fmt::count(
            meals,
            if water {
                fmt::words::ENTRIES
            } else {
                fmt::words::MEALS
            },
        );
        return if fmt::plural_of(meals) == fmt::Plural::One {
            tf!("{n} ждёт решения", "{n} to decide")
        } else {
            tf!("{n} ждут решения", "{n} to decide")
        };
    }
    if other > 0 {
        let n = fmt::int(other);
        return tf!("{n} без калорий", "{n} without calories");
    }
    if !cards.is_empty() {
        let n = fmt::int(cards.len() as i64);
        return tf!("{n} в пути", "{n} on the way");
    }
    match checked_at {
        Some(at) => tf!(
            "галерею проверил в {}",
            "gallery checked at {}",
            at.sentence()
        ),
        None => t!("пока пусто", "nothing yet").into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn draft(id: i64, status: Status, day: Date, from: Clock, conf: Confidence) -> Draft {
        Draft {
            id,
            version: 1,
            status,
            day,
            meal: MealType::of_hour(from.hour()),
            from,
            to: from,
            split_days: 0,
            just_now: false,
            photos: vec![],
            photo_count: 1,
            proposal: Some(Proposal {
                raw: None,
                title: "x".into(),
                items: vec![],
                kcal: 100 * id,
                kcal_pm: None,
                macros: Macros::default(),
                confidence: conf,
            }),
            headline: None,
            refinements: vec![],
            question: None,
            auto_confirm_at: None,
            stale_before: None,
            added_photos: 0,
            recounted: false,
            confirm_error: None,
            refinement_patches: vec![],
            joins: vec![],
            can_undo: false,
            water: None,
        }
    }

    #[test]
    fn confirm_all_takes_ready_drafts_except_low_confidence() {
        let today = date(2026, 12, 26);
        let mut q = draft(
            1,
            Status::Ready,
            today,
            Clock::hm(8, 40),
            Confidence::Medium,
        );
        q.question = Some(Question {
            text: "?".into(),
            options: vec!["На масле".into(), "В духовке".into()],
            default_option: Some(0),
            chosen: None,
            option_patches: vec![],
        });
        let lunch = draft(2, Status::Ready, today, Clock::hm(13, 5), Confidence::High);
        let low = draft(3, Status::Ready, today, Clock::hm(14, 0), Confidence::Low);
        let needs = draft(
            4,
            Status::NeedsAnswer,
            today,
            Clock::hm(16, 40),
            Confidence::Medium,
        );
        let processing = draft(
            5,
            Status::Processing {
                status_line: "".into(),
                eta_s: 40,
            },
            today,
            Clock::hm(13, 22),
            Confidence::High,
        );
        let mut stale = draft(6, Status::Ready, today, Clock::hm(13, 22), Confidence::High);
        stale.stale_before = Some(290);
        let all = [q, lunch, low, needs, processing, stale];
        let c = confirm_all(&all).unwrap();
        assert_eq!(c.items, vec![(1, 1, Some(0)), (2, 1, None)]);
        assert_eq!(c.kcal, 300);
        assert!(c.approximate);
        assert_eq!(c.label(), "Записать все · 2 · ≈\u{00A0}300\u{00A0}ккал");
        assert!(confirm_all(&all[3..5]).is_none());
        assert_eq!(all.iter().filter(|d| d.open()).count(), 5);
    }

    #[test]
    fn the_inbox_is_ordered_as_the_spec_says() {
        let today = date(2026, 12, 26);
        let yesterday = date(2026, 12, 25);
        let f = Clock::hm;
        let drafts = vec![
            draft(
                1,
                Status::Processing {
                    status_line: "".into(),
                    eta_s: 40,
                },
                today,
                f(13, 22),
                Confidence::High,
            ),
            draft(2, Status::Ready, today, f(13, 5), Confidence::High),
            draft(3, Status::Ready, today, f(8, 40), Confidence::Medium),
            draft(4, Status::Failed, today, f(19, 30), Confidence::High),
            draft(5, Status::NeedsAnswer, today, f(16, 40), Confidence::Medium),
            draft(
                6,
                Status::Receipt {
                    store: "REWE".into(),
                    positions: 23,
                    total: "41,80 €".into(),
                    when: "вчера, 18:12".into(),
                },
                yesterday,
                f(18, 12),
                Confidence::High,
            ),
            draft(7, Status::Ready, yesterday, f(20, 15), Confidence::High),
            draft(
                8,
                Status::WaitingNetwork,
                yesterday,
                f(21, 0),
                Confidence::High,
            ),
        ];
        let s = arrange(&drafts, today);
        let titles: Vec<&str> = s.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(
            titles,
            vec!["ждут тебя", "сегодня · по времени", "вчера", "без калорий"]
        );
        let ids = |i: usize| s[i].drafts.iter().map(|d| d.id).collect::<Vec<_>>();
        assert_eq!(ids(0), vec![5, 4]);
        assert_eq!(ids(1), vec![3, 2, 1]);
        assert_eq!(ids(2), vec![7, 8]);
        assert_eq!(ids(3), vec![6]);
        // A day with nothing ready is «в пути».
        let only = arrange(&drafts[0..1], today);
        assert_eq!(only[0].title, "в пути");
    }

    #[test]
    fn datelines_name_the_meal_the_time_and_the_photos() {
        let today = date(2026, 12, 26);
        let mut d = draft(1, Status::Ready, today, Clock::hm(13, 5), Confidence::High);
        d.to = Clock::hm(13, 20);
        d.photo_count = 3;
        assert_eq!(d.dateline(), "обед · 13:05–13:20 · 3\u{00A0}фото");
        d.just_now = true;
        d.status = Status::Processing {
            status_line: "".into(),
            eta_s: 40,
        };
        d.to = d.from;
        assert_eq!(d.dateline(), "только что · 13:05");
        let mut n = draft(
            2,
            Status::NeedsAnswer,
            today,
            Clock::hm(16, 40),
            Confidence::Medium,
        );
        n.meal = MealType::Snack;
        assert_eq!(n.dateline(), "перекус · 16:40");
    }

    #[test]
    fn question_captions() {
        let mut q = Question {
            text: "?".into(),
            options: vec!["На масле".into(), "В духовке".into()],
            default_option: Some(0),
            chosen: None,
            option_patches: vec![],
        };
        assert_eq!(
            q.caption(false),
            "Сейчас посчитано «на масле». Не ответишь — так и запишу."
        );
        assert_eq!(q.selected(), Some(0));
        q.chosen = Some(1);
        assert_eq!(q.selected(), Some(1));
        q.default_option = None;
        assert_eq!(q.caption(false), "Сейчас посчитано по фото, без ответа.");
        assert_eq!(q.caption(true), "Не входит в «Записать все».");
    }

    #[test]
    fn inbox_sub_lines() {
        let today = date(2026, 12, 26);
        let at = |id, status| draft(id, status, today, Clock::hm(8, 40), Confidence::High);
        let ready = at(1, Status::Ready);
        let way = at(2, Status::Queued);
        let failed = at(3, Status::Failed);
        let menu = at(
            4,
            Status::NotFood {
                agent_text: "".into(),
            },
        );
        let sub = |v: &[Draft]| inbox_sub(v, Some(Clock::hm(21, 38)));
        assert_eq!(
            sub(&[ready.clone(), failed, menu.clone()]),
            "2\u{00A0}приёма ждут решения"
        );
        assert_eq!(sub(&[ready]), "1\u{00A0}приём ждёт решения");
        assert_eq!(sub(&[menu]), "1 без калорий");
        assert_eq!(sub(&[way]), "1 в пути");
        assert_eq!(sub(&[]), "галерею проверил в 21:38");
        assert_eq!(inbox_sub(&[], None), "пока пусто");
    }
}
