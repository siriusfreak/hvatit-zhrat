//! A draft as the inbox shows it (DESIGN.md §9.12) and the inbox rules: the order of sections, what
//! «Подтвердить все» takes, the badge count, the card's dateline.

use gpui::SharedString;
use jiff::civil::Date;

use super::{Confidence, Macros, MealType};
use crate::fmt::{self, Clock, NBSP};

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
}

impl Item {
    pub fn new(name: &str, amount: f64, kcal: i64) -> Self {
        Self {
            name: name.into(),
            amount,
            unit: "г",
            kcal,
            footnote: false,
            was: None,
        }
    }

    pub fn ml(mut self) -> Self {
        self.unit = "мл";
        self
    }

    /// «350 г».
    pub fn amount_text(&self) -> String {
        format!("{}{NBSP}{}", fmt::number(self.amount), self.unit)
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
}

impl Proposal {
    /// «≈» before the total when confidence < HIGH.
    pub fn approximate(&self) -> bool {
        self.confidence != Confidence::High
    }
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
}

impl Question {
    /// The chip shown as selected: the person's choice, else the default.
    pub fn selected(&self) -> Option<usize> {
        self.chosen.or(self.default_option)
    }

    /// The caption under the chips: what is assumed and what happens without an answer (§9.12, §14 #1).
    pub fn caption(&self, needs_answer: bool) -> String {
        if needs_answer {
            return "Не входит в «Подтвердить все».".into();
        }
        match self.default_option.and_then(|i| self.options.get(i)) {
            Some(o) => format!(
                "Сейчас посчитано «{}». Не ответишь — так и запишу.",
                lower_first(o)
            ),
            None => "Сейчас посчитано по фото, без ответа.".into(),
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
}

impl Draft {
    /// Counted in the badge and the header (`open_count`): READY, NEEDS_ANSWER, FAILED.
    pub fn open(&self) -> bool {
        matches!(
            self.status,
            Status::Ready | Status::NeedsAnswer | Status::Failed
        )
    }

    /// Taken by «Подтвердить все»: READY (with the default answer when there is a question), not «наугад», not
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

    /// The card has «Подтвердить» (also LOW confidence: one by one).
    pub fn confirmable(&self) -> bool {
        self.status == Status::Ready && self.proposal.is_some()
    }

    /// The dateline: «обед · 13:05–13:20 · 3 фото», «только что · 13:22», «перекус · 16:40».
    pub fn dateline(&self) -> String {
        if let Status::Edit { meal_label, .. } = &self.status {
            return format!("правка приёма · {meal_label}");
        }
        let lead = if self.just_now {
            "только что"
        } else {
            self.meal.word()
        };
        let time = fmt::span(self.from, self.to);
        let photos = match self.status {
            Status::NeedsAnswer | Status::Collecting { .. } => None,
            _ if self.photo_count > 0 => Some(format!("{}{NBSP}фото", self.photo_count)),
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
}

/// What the dock's «Подтвердить все» will send.
#[derive(Clone, Debug, PartialEq)]
pub struct ConfirmAll {
    /// (id, version, the answer it is confirmed with)
    pub items: Vec<(i64, i32, Option<usize>)>,
    pub kcal: i64,
    pub approximate: bool,
}

impl ConfirmAll {
    /// «Подтвердить все · 2 · ≈ 983 ккал» (X = Σ proposal kcal, «≈» if any is approximate).
    pub fn label(&self) -> String {
        let kcal = if self.approximate {
            fmt::approx(self.kcal)
        } else {
            fmt::int(self.kcal)
        };
        format!("Подтвердить все · {} · {kcal}{NBSP}ккал", self.items.len())
    }
}

/// The drafts «Подтвердить все» takes; None when there is nothing to confirm (no dock).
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
            title: "ждут тебя".into(),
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
                "в пути".to_string()
            } else {
                format!("{label} · в пути")
            }
        } else if day == today {
            "сегодня · по времени".to_string()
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
            title: "без калорий".into(),
            drafts: no_kcal,
        });
    }
    out
}

/// The inbox header's sub line (S13–S15): «из 11 новых снимков еда на 6 · 3 черновика» (the client's scan stats +
/// the open count); with nothing ready but drafts waiting or on their way «2 ждут тебя · 2 в пути»; with nothing
/// open «галерею проверил в 21:38».
pub fn inbox_sub(
    drafts: &[Draft],
    open: u32,
    scan: Option<(u32, u32)>,
    checked_at: Option<Clock>,
) -> String {
    let ready = drafts.iter().any(|d| d.status == Status::Ready);
    let waiting = drafts
        .iter()
        .filter(|d| matches!(d.status, Status::NeedsAnswer | Status::Failed))
        .count() as i64;
    let flight = drafts.iter().filter(|d| d.status.in_flight()).count() as i64;
    if !ready && (waiting > 0 || flight > 0) {
        let mut parts = vec![];
        if waiting > 0 {
            let verb = if fmt::plural_of(waiting) == fmt::Plural::One {
                "ждёт"
            } else {
                "ждут"
            };
            parts.push(format!("{} {verb} тебя", fmt::int(waiting)));
        }
        if flight > 0 {
            parts.push(format!("{} в пути", fmt::int(flight)));
        }
        return parts.join(" · ");
    }
    if open == 0
        && let Some(at) = checked_at
    {
        return format!("галерею проверил в {}", at.sentence());
    }
    let count = fmt::count(open as i64, fmt::words::DRAFTS);
    match scan {
        Some((seen, food)) => format!(
            "из {} новых снимков еда на {} · {count}",
            fmt::int(seen as i64),
            fmt::int(food as i64)
        ),
        None => count,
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
            just_now: false,
            photos: vec![],
            photo_count: 1,
            proposal: Some(Proposal {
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
        assert_eq!(c.label(), "Подтвердить все · 2 · ≈\u{00A0}300\u{00A0}ккал");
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
        assert_eq!(q.caption(true), "Не входит в «Подтвердить все».");
    }

    #[test]
    fn inbox_sub_lines() {
        let today = date(2026, 12, 26);
        let ready = draft(1, Status::Ready, today, Clock::hm(8, 40), Confidence::High);
        let processing = draft(
            2,
            Status::Processing {
                status_line: "".into(),
                eta_s: 40,
            },
            today,
            Clock::hm(13, 22),
            Confidence::High,
        );
        assert_eq!(
            inbox_sub(&[ready.clone(), processing.clone()], 3, Some((11, 6)), None),
            "из 11 новых снимков еда на 6 · 3\u{00A0}черновика"
        );
        assert_eq!(inbox_sub(&[ready], 1, None, None), "1\u{00A0}черновик");
        let needs = draft(
            3,
            Status::NeedsAnswer,
            today,
            Clock::hm(16, 40),
            Confidence::Medium,
        );
        let failed = draft(
            4,
            Status::Failed,
            today,
            Clock::hm(19, 30),
            Confidence::High,
        );
        let waiting = draft(
            5,
            Status::WaitingNetwork,
            today,
            Clock::hm(20, 5),
            Confidence::High,
        );
        assert_eq!(
            inbox_sub(
                &[needs.clone(), failed, processing.clone(), waiting],
                2,
                None,
                None
            ),
            "2 ждут тебя · 2 в пути"
        );
        assert_eq!(inbox_sub(&[needs], 1, None, None), "1 ждёт тебя");
        assert_eq!(inbox_sub(&[processing], 0, None, None), "1 в пути");
        let receipt = draft(
            6,
            Status::NotFood {
                agent_text: "".into(),
            },
            today,
            Clock::hm(20, 15),
            Confidence::High,
        );
        assert_eq!(
            inbox_sub(&[receipt], 0, None, Some(Clock::hm(21, 38))),
            "галерею проверил в 21:38"
        );
    }
}
