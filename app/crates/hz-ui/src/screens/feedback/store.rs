//! What «Сообщить о проблеме», the admin's reports and the tour show (ADR-0006), and what they ask the backend.
//!
//! - The sheet's draft ([`Draft`]) lives here, not in the sheet: closing the sheet keeps the text, and a report
//!   the server refused (the limit) comes back with its words. [`FeedbackStore::send`] builds the queued report
//!   (`hz_core::feedback::Queued`) and the sheet closes at once; the backend answers with [`FeedbackStore::sent`].
//! - The shake's question (S46b) is [`FeedbackStore::asking`]; the shell draws it over any screen.
//! - The admin's list (S47) and one report (S47b) are [`FeedbackStore::reports`].
//! - The tour (S48): its card and whether this device has seen [`hz_core::TOUR_VERSION`].
//!
//! On a server without `FeedbackService` ([`FeedbackStore::supported`] false) nothing of the report exists: the
//! Settings row opens the support contact, the phone's shake is not listened to, the admin has no row.

use std::{collections::HashMap, rc::Rc, time::Instant};

use gpui::{Context, Entity, EventEmitter, SharedString};
use hz_core::feedback::{self as core, Diagnostics, Kind, Queued, Report, Shot, Source, Status};

use crate::{
    design::TOAST_INFO,
    icons::Ic,
    shell::routes::Route,
    stores::{Backend, Intent, LoadError, Toasts},
};

/// A shake within this long after the last question asks nothing (ADR-0006 §5.4).
pub const ASK_PAUSE: std::time::Duration = std::time::Duration::from_secs(10);

/// A screenshot as the sheet shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct ShotView {
    /// The photo cache key (`file:…`, `mock:…`).
    pub key: SharedString,
    pub width: u32,
    pub height: u32,
    /// The file the report sends (None in the mock).
    pub shot: Option<Shot>,
}

impl ShotView {
    pub fn of(shot: Shot) -> Self {
        Self {
            key: crate::live::photos::file_key(&shot.path).into(),
            width: shot.width,
            height: shot.height,
            shot: Some(shot),
        }
    }

    /// Height over width (2.16 for a phone; a missing size is a phone's).
    pub fn ratio(&self) -> f32 {
        if self.width == 0 || self.height == 0 {
            2.16
        } else {
            self.height as f32 / self.width as f32
        }
    }
}

/// The report being written (S46).
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub client_id: String,
    pub source: Source,
    pub kind: Kind,
    pub text: String,
    pub shot: Option<ShotView>,
    /// The screenshot is being drawn.
    pub shot_pending: bool,
    /// «Снимок убран».
    pub shot_removed: bool,
    /// The app's details (None while they are collected).
    pub diagnostics: Option<Diagnostics>,
    /// «Сведения о приложении» on.
    pub include_details: bool,
    /// «Показать»: the details unfolded.
    pub details_open: bool,
    /// The server's words of a refused report (the limit).
    pub error: Option<String>,
    /// Bumped when the text is set from outside (a refused report back): the sheet fills its field once.
    pub filled: u64,
}

impl Draft {
    fn new(source: Source) -> Self {
        Self {
            client_id: uuid::Uuid::new_v4().to_string(),
            source,
            kind: Kind::Bug,
            text: String::new(),
            shot: None,
            shot_pending: false,
            shot_removed: false,
            diagnostics: None,
            include_details: true,
            details_open: false,
            error: None,
            filled: 0,
        }
    }

    /// «Отправить» is on.
    pub fn sendable(&self) -> bool {
        core::check_text(&self.text).is_ok()
    }
}

/// S47's segments.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Filter {
    #[default]
    New,
    All,
    Done,
}

impl Filter {
    pub const ALL: [Filter; 3] = [Filter::New, Filter::All, Filter::Done];

    pub fn label(self) -> &'static str {
        match self {
            Filter::New => t!("Новые", "New"),
            Filter::All => t!("Все", "All"),
            Filter::Done => t!("Готово", "Done"),
        }
    }

    /// `ListFeedbackRequest.statuses`.
    pub fn statuses(self) -> Vec<Status> {
        match self {
            Filter::New => vec![Status::New],
            Filter::All => vec![],
            Filter::Done => vec![Status::Done],
        }
    }

    pub fn takes(self, s: Status) -> bool {
        match self {
            Filter::New => s == Status::New,
            Filter::All => true,
            Filter::Done => s == Status::Done,
        }
    }
}

/// The question after a shake (S46b).
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub shot: Option<ShotView>,
}

/// What the feedback screens ask the backend (`Intent::Feedback`).
#[derive(Clone, Debug, PartialEq)]
pub enum FeedbackIntent {
    /// The sheet opened: the app's details are collected for `screen` (the route the person was on), and the
    /// screenshot of `shot` is made (None: the sheet has one already, from the shake).
    Prepare {
        client_id: String,
        screen: String,
        shot: Option<Route>,
    },
    /// «Отправить»: queued, then sent (answered with `FeedbackStore::sent`).
    Submit { report: Box<Queued> },
    /// No reports on this server: the support contact (`contact` / `support_url`), the text kept in the
    /// clipboard by the screen.
    Contact,
    /// Settings «Встряхнуть, чтобы сообщить» (`app.shake enabled`), remembered on the device.
    SetShake { on: bool },
    /// The tour was skipped or done: `Settings.tour_seen = TOUR_VERSION`.
    TourSeen,
    /// S47: `ListFeedback(statuses, before_id)`; 0 = the first page.
    LoadReports { filter: Filter, before_id: i64 },
    /// S47b «Готово» / «Снова новый», and the «seen» of opening it.
    SetStatus { id: i64, status: Status },
    /// A report's screenshot: `GetFeedbackScreenshot`, at the thumbnail edge for S47's rows (`thumb`) or at
    /// 1280 for S47b; answered with `set_screenshot`.
    LoadScreenshot { id: i64, thumb: bool },
    /// «Скопировать сведения»: the system share sheet with this text.
    Share { text: String },
    /// «Написать в Telegram».
    OpenUrl { url: String },
}

impl FeedbackIntent {
    pub fn name(&self) -> &'static str {
        match self {
            FeedbackIntent::Prepare { .. } => "Feedback::Prepare",
            FeedbackIntent::Submit { .. } => "Feedback::Submit",
            FeedbackIntent::Contact => "Feedback::Contact",
            FeedbackIntent::SetShake { .. } => "Feedback::SetShake",
            FeedbackIntent::TourSeen => "Feedback::TourSeen",
            FeedbackIntent::LoadReports { .. } => "Feedback::LoadReports",
            FeedbackIntent::SetStatus { .. } => "Feedback::SetStatus",
            FeedbackIntent::LoadScreenshot { .. } => "Feedback::LoadScreenshot",
            FeedbackIntent::Share { .. } => "Feedback::Share",
            FeedbackIntent::OpenUrl { .. } => "Feedback::OpenUrl",
        }
    }
}

/// How a report went (the backend's answer to `Submit`).
#[derive(Clone, Debug, PartialEq)]
pub enum SendResult {
    /// «Спасибо! Отправил — №123».
    Sent { feedback_id: i64 },
    /// No network: «Отправлю, как появится связь».
    Queued,
    /// The server refused it (the limit of 10 a day): the sheet comes back with its words.
    Refused {
        message: String,
        report: Box<Queued>,
    },
    /// The server takes no reports (an older one): the contact instead, the text in the clipboard.
    Unsupported { text: String },
}

/// What the shell does for the store (it has the navigation).
#[derive(Clone, Debug, PartialEq)]
pub enum FeedbackEvent {
    /// Open S46 (after «Сообщить» of S46b, a refused report back).
    OpenSheet,
    /// Close S46 (sent).
    CloseSheet,
}

pub struct FeedbackStore {
    /// The server has `FeedbackService` (`GetServerInfo.feedback`).
    pub supported: bool,
    /// The phone can tell a shake (`app.shake` answered `supported`).
    pub shake_supported: bool,
    /// Settings «Встряхнуть, чтобы сообщить».
    pub shake_on: bool,
    /// The server publishes a way to reach its people (`contact` or `support_url`).
    pub has_contact: bool,
    pub draft: Option<Draft>,
    pub asking: Option<Ask>,
    last_ask: Option<Instant>,
    // ---- the admin
    pub filter: Filter,
    pub reports: Vec<Report>,
    pub new_count: i32,
    /// `ListFeedback.next_before_id` (0 = no more).
    pub next_before: i64,
    pub loading: bool,
    pub loaded: bool,
    pub error: Option<LoadError>,
    /// Screenshots of reports by id, as S47b shows them: their photo cache key.
    pub screenshots: HashMap<i64, SharedString>,
    /// The same, small, for S47's rows (a full one does too when it is there).
    pub thumbs: HashMap<i64, SharedString>,
    // ---- the tour
    /// `Settings.tour_seen` of this device.
    pub tour_seen: u32,
    pub tour_card: usize,
    backend: Rc<dyn Backend>,
    toasts: Entity<Toasts>,
}

impl EventEmitter<FeedbackEvent> for FeedbackStore {}

impl FeedbackStore {
    pub fn new(backend: Rc<dyn Backend>, toasts: Entity<Toasts>) -> Self {
        Self {
            supported: false,
            shake_supported: false,
            shake_on: true,
            has_contact: false,
            draft: None,
            asking: None,
            last_ask: None,
            filter: Filter::New,
            reports: vec![],
            new_count: 0,
            next_before: 0,
            loading: false,
            loaded: false,
            error: None,
            screenshots: HashMap::new(),
            thumbs: HashMap::new(),
            tour_seen: hz_core::TOUR_VERSION,
            tour_card: 0,
            backend,
            toasts,
        }
    }

    fn send_intent(&self, i: FeedbackIntent, cx: &mut Context<Self>) {
        self.backend.send(Intent::Feedback(i), cx);
    }

    /// The shake is listened to: the setting, the phone and the server.
    pub fn shake_active(&self) -> bool {
        self.shake_on && self.shake_supported && self.supported
    }

    /// The Settings row exists: reports on this server, or a contact to write to.
    pub fn reachable(&self) -> bool {
        self.supported || self.has_contact
    }

    // ------------------------------------------------ what the backend tells

    pub fn set_supported(&mut self, on: bool, has_contact: bool, cx: &mut Context<Self>) {
        if self.supported != on || self.has_contact != has_contact {
            self.supported = on;
            self.has_contact = has_contact;
            cx.notify();
        }
    }

    pub fn set_shake(&mut self, on: bool, supported: bool, cx: &mut Context<Self>) {
        if self.shake_on != on || self.shake_supported != supported {
            self.shake_on = on;
            self.shake_supported = supported;
            cx.notify();
        }
    }

    pub fn set_tour_seen(&mut self, v: u32, cx: &mut Context<Self>) {
        if self.tour_seen != v {
            self.tour_seen = v;
            cx.notify();
        }
    }

    /// The app's details arrived for the draft `client_id`.
    pub fn prepared(&mut self, client_id: &str, d: Diagnostics, cx: &mut Context<Self>) {
        if let Some(dr) = self.draft.as_mut()
            && dr.client_id == client_id
        {
            dr.diagnostics = Some(d);
            cx.notify();
        }
    }

    /// The screenshot of the draft `client_id` (None: none could be made).
    pub fn shot_taken(&mut self, client_id: &str, shot: Option<ShotView>, cx: &mut Context<Self>) {
        if let Some(dr) = self.draft.as_mut()
            && dr.client_id == client_id
        {
            dr.shot_pending = false;
            if !dr.shot_removed {
                dr.shot = shot;
            }
            cx.notify();
        }
    }

    /// How the report went.
    pub fn sent(&mut self, r: SendResult, cx: &mut Context<Self>) {
        match r {
            SendResult::Sent { feedback_id } => {
                let n = crate::fmt::int(feedback_id);
                self.toast(
                    Ic::Check,
                    tf!("Спасибо! Отправил — №{n}", "Thanks! Sent — #{n}"),
                    cx,
                );
            }
            SendResult::Queued => self.toast(
                Ic::WifiOff,
                t!(
                    "Отправлю, как появится связь",
                    "I'll send it when you're back online"
                ),
                cx,
            ),
            SendResult::Refused { message, report } => {
                let mut d = Draft::new(report.source);
                d.client_id = uuid::Uuid::new_v4().to_string();
                d.kind = report.kind;
                d.text = report.text.clone();
                d.include_details = report.diagnostics.is_some();
                d.diagnostics = report.diagnostics.clone();
                d.shot = report.shot.clone().map(ShotView::of);
                d.error = Some(message);
                d.filled = 1;
                self.draft = Some(d);
                cx.emit(FeedbackEvent::OpenSheet);
                cx.notify();
            }
            SendResult::Unsupported { text } => {
                let _ = text;
                self.toast(
                    Ic::Info,
                    t!(
                        "Этот сервер не принимает сообщения — открыл контакт поддержки, текст в буфере обмена",
                        "This server takes no reports: the support contact is open, the text is in the clipboard"
                    ),
                    cx,
                );
                self.send_intent(FeedbackIntent::Contact, cx);
            }
        }
    }

    fn toast(&self, ic: Ic, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        self.toasts.update(cx, |t, cx| {
            t.show(ic, text, None, Some(TOAST_INFO), false, cx);
        });
    }

    // ------------------------------------------------ the sheet (S46)

    /// A sheet opens: the draft kept from before (its text), or a new one; a new screenshot is on its way
    /// (`shot_pending`) unless `shot` brings one.
    pub fn begin(
        &mut self,
        source: Source,
        under: Route,
        shot: Option<Option<ShotView>>,
        cx: &mut Context<Self>,
    ) {
        let screen = under.path().to_string();
        let capture = shot.is_none().then_some(under);
        let mut d = match self.draft.take() {
            Some(old) if !old.text.trim().is_empty() => {
                let mut d = Draft::new(source);
                d.kind = old.kind;
                d.text = old.text;
                d.include_details = old.include_details;
                d.filled = old.filled + 1;
                d
            }
            _ => Draft::new(source),
        };
        match shot {
            Some(s) => d.shot = s,
            None => d.shot_pending = true,
        }
        let client_id = d.client_id.clone();
        self.draft = Some(d);
        self.asking = None;
        self.send_intent(
            FeedbackIntent::Prepare {
                client_id,
                screen,
                shot: capture,
            },
            cx,
        );
        cx.notify();
    }

    pub fn edit(&mut self, f: impl FnOnce(&mut Draft), cx: &mut Context<Self>) {
        if let Some(d) = self.draft.as_mut() {
            f(d);
            cx.notify();
        }
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(d) = self.draft.as_mut()
            && d.text != text
        {
            d.text = text.to_string();
            d.error = None;
            cx.notify();
        }
    }

    pub fn remove_shot(&mut self, cx: &mut Context<Self>) {
        self.edit(
            |d| {
                d.shot = None;
                d.shot_pending = false;
                d.shot_removed = true;
            },
            cx,
        );
    }

    /// «Отправить»: the report goes to the queue; false when the text is not one (the sheet stays).
    pub fn send(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.draft.as_ref() else {
            return false;
        };
        let Ok(text) = core::check_text(&d.text) else {
            return false;
        };
        let mut q = Queued::new(
            d.kind,
            d.source,
            text,
            if d.include_details {
                d.diagnostics.clone()
            } else {
                None
            },
            d.shot.as_ref().and_then(|s| s.shot.clone()),
        );
        q.client_id = d.client_id.clone();
        self.draft = None;
        self.send_intent(
            FeedbackIntent::Submit {
                report: Box::new(q),
            },
            cx,
        );
        cx.emit(FeedbackEvent::CloseSheet);
        cx.notify();
        true
    }

    // ------------------------------------------------ the shake (S46b)

    /// A shake may ask now (the pause after the last question is over, nothing of S46 is open).
    pub fn may_ask(&self) -> bool {
        self.shake_active()
            && self.asking.is_none()
            && self.last_ask.is_none_or(|t| t.elapsed() >= ASK_PAUSE)
    }

    pub fn ask(&mut self, shot: Option<ShotView>, cx: &mut Context<Self>) {
        self.asking = Some(Ask { shot });
        self.last_ask = Some(Instant::now());
        cx.notify();
    }

    /// «Отмена».
    pub fn dismiss_ask(&mut self, cx: &mut Context<Self>) {
        if self.asking.take().is_some() {
            cx.notify();
        }
    }

    /// «Сообщить»: the sheet with the shake's screenshot.
    pub fn accept_ask(&mut self, under: Route, cx: &mut Context<Self>) {
        let shot = self.asking.take().map(|a| a.shot);
        self.begin(Source::Shake, under, Some(shot.flatten()), cx);
        cx.emit(FeedbackEvent::OpenSheet);
    }

    /// «Не спрашивать при встряхивании».
    pub fn never_ask(&mut self, cx: &mut Context<Self>) {
        self.asking = None;
        self.set_shake_on(false, cx);
        self.toast(
            Ic::Check,
            t!(
                "Выключил. Включить — в Настройках",
                "Turned off. Turn it on in Settings"
            ),
            cx,
        );
    }

    /// Settings «Встряхнуть, чтобы сообщить».
    pub fn set_shake_on(&mut self, on: bool, cx: &mut Context<Self>) {
        self.shake_on = on;
        self.send_intent(FeedbackIntent::SetShake { on }, cx);
        cx.notify();
    }

    // ------------------------------------------------ the admin (S47, S47b)

    pub fn select(&mut self, f: Filter, cx: &mut Context<Self>) {
        if self.filter != f {
            self.filter = f;
            self.reports.clear();
            self.loaded = false;
        }
        self.load(cx);
    }

    /// The first page of the filter.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        let filter = self.filter;
        self.send_intent(
            FeedbackIntent::LoadReports {
                filter,
                before_id: 0,
            },
            cx,
        );
        cx.notify();
    }

    /// «Ещё».
    pub fn more(&mut self, cx: &mut Context<Self>) {
        if self.next_before == 0 || self.loading {
            return;
        }
        self.loading = true;
        let (filter, before_id) = (self.filter, self.next_before);
        self.send_intent(FeedbackIntent::LoadReports { filter, before_id }, cx);
        cx.notify();
    }

    /// A page arrived (`before_id` 0: the first, it replaces the list).
    pub fn set_reports(
        &mut self,
        filter: Filter,
        before_id: i64,
        reports: Vec<Report>,
        new_count: i32,
        next_before: i64,
        cx: &mut Context<Self>,
    ) {
        self.new_count = new_count;
        if filter != self.filter {
            cx.notify();
            return;
        }
        if before_id == 0 {
            self.reports = reports;
        } else {
            for r in reports {
                if !self.reports.iter().any(|x| x.id == r.id) {
                    self.reports.push(r);
                }
            }
        }
        self.next_before = next_before;
        self.loading = false;
        self.loaded = true;
        self.error = None;
        cx.notify();
    }

    pub fn reports_failed(&mut self, e: LoadError, cx: &mut Context<Self>) {
        self.loading = false;
        self.error = Some(e);
        cx.notify();
    }

    /// The new count alone (S32 / S35 badges, `ListFeedback(limit 1)`).
    pub fn set_new_count(&mut self, n: i32, cx: &mut Context<Self>) {
        if self.new_count != n {
            self.new_count = n;
            cx.notify();
        }
    }

    pub fn report(&self, id: i64) -> Option<&Report> {
        self.reports.iter().find(|r| r.id == id)
    }

    /// A status set here (optimistic) or by the server's answer.
    pub fn set_status(&mut self, id: i64, status: Status, cx: &mut Context<Self>) {
        let mut sent = false;
        if let Some(r) = self.reports.iter_mut().find(|r| r.id == id)
            && r.status != status
        {
            if r.status == Status::New {
                self.new_count = (self.new_count - 1).max(0);
            } else if status == Status::New {
                self.new_count += 1;
            }
            r.status = status;
            sent = true;
        }
        if sent {
            self.send_intent(FeedbackIntent::SetStatus { id, status }, cx);
            cx.notify();
        }
    }

    /// S47b opened: a new report is «seen» from now on (no waiting for the answer).
    pub fn opened(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(r) = self.report(id) else { return };
        let (status, has_shot) = (r.status, r.has_screenshot);
        if status == Status::New {
            self.set_status(id, Status::Seen, cx);
        }
        if has_shot && !self.screenshots.contains_key(&id) {
            self.send_intent(FeedbackIntent::LoadScreenshot { id, thumb: false }, cx);
        }
    }

    /// The server's answer to a status: the report as it holds it now.
    pub fn status_saved(&mut self, report: Report, new_count: i32, cx: &mut Context<Self>) {
        if let Some(r) = self.reports.iter_mut().find(|r| r.id == report.id) {
            *r = report;
        }
        self.new_count = new_count;
        cx.notify();
    }

    pub fn set_screenshot(
        &mut self,
        id: i64,
        key: SharedString,
        thumb: bool,
        cx: &mut Context<Self>,
    ) {
        if thumb {
            self.thumbs.insert(id, key);
        } else {
            self.screenshots.insert(id, key);
        }
        cx.notify();
    }

    /// The key S47's row shows: the thumbnail, else the full screenshot.
    pub fn thumb(&self, id: i64) -> Option<SharedString> {
        self.thumbs
            .get(&id)
            .or_else(|| self.screenshots.get(&id))
            .cloned()
    }

    pub fn share(&self, text: String, cx: &mut Context<Self>) {
        self.send_intent(FeedbackIntent::Share { text }, cx);
    }

    pub fn open_url(&self, url: String, cx: &mut Context<Self>) {
        self.send_intent(FeedbackIntent::OpenUrl { url }, cx);
    }

    /// «Написать» of S32 on a server without reports.
    pub fn contact(&self, cx: &mut Context<Self>) {
        self.send_intent(FeedbackIntent::Contact, cx);
    }

    // ------------------------------------------------ the tour (S48)

    /// The tour is due on this device.
    pub fn tour_due(&self) -> bool {
        self.tour_seen < hz_core::TOUR_VERSION
    }

    pub fn tour_start(&mut self, cx: &mut Context<Self>) {
        self.tour_card = 0;
        cx.notify();
    }

    pub fn tour_go(&mut self, card: usize, cx: &mut Context<Self>) {
        if self.tour_card != card {
            self.tour_card = card;
            cx.notify();
        }
    }

    /// «Пропустить», «Понятно», «Назад» on the first card.
    pub fn tour_done(&mut self, cx: &mut Context<Self>) {
        self.tour_card = 0;
        if self.tour_seen < hz_core::TOUR_VERSION {
            self.tour_seen = hz_core::TOUR_VERSION;
            self.send_intent(FeedbackIntent::TourSeen, cx);
        }
        cx.notify();
    }

    /// A sign-out: nothing of the person's reports stays (the device's settings do).
    pub fn forget(&mut self, cx: &mut Context<Self>) {
        self.draft = None;
        self.asking = None;
        self.reports.clear();
        self.new_count = 0;
        self.next_before = 0;
        self.loaded = false;
        self.screenshots.clear();
        self.thumbs.clear();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filters_say_which_statuses_they_take() {
        assert_eq!(Filter::New.statuses(), vec![Status::New]);
        assert!(Filter::All.statuses().is_empty());
        assert!(Filter::Done.takes(Status::Done) && !Filter::Done.takes(Status::Seen));
        assert!(Filter::All.takes(Status::Seen));
    }

    #[test]
    fn a_draft_is_sendable_with_text_only() {
        let mut d = Draft::new(Source::Settings);
        assert!(!d.sendable());
        d.text = "  ".into();
        assert!(!d.sendable());
        d.text = "Не грузится лента".into();
        assert!(d.sendable());
        assert!(d.include_details, "the details go by default");
    }

    #[test]
    fn a_shot_of_unknown_size_is_a_phones() {
        let s = ShotView {
            key: "mock:x".into(),
            width: 0,
            height: 0,
            shot: None,
        };
        assert!((s.ratio() - 2.16).abs() < 0.01);
    }
}
