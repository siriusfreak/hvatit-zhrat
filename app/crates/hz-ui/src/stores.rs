//! State the views read: a [`Stores`] bag of entities holding view-models. Views observe them and re-render on
//! `cx.notify()`. What the person does goes out as an [`Intent`] to the [`Backend`]: the wiring step implements
//! it over `hz_core::Core` (and feeds the stores from `WatchDrafts`, `GetDay`, the session); [`crate::mock`]
//! fills the stores with the design's mock numbers and answers with a [`MockBackend`].
//!
//! The undo windows of DESIGN.md §9.12 live here: a confirm or a reject is held locally while its undo toast is
//! on screen (6 s for one, 8 s for all; a toast queued behind another starts its window when it shows) and sent
//! when the toast ends ([`Toasts::on_end`]), when the app goes to the background or on navigation away
//! ([`InboxStore::flush`], which also takes the toast away); «Отменить» simply puts the card back.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Duration,
};

use gpui::{App, AppContext as _, Context, Entity, SharedString, Task, WeakEntity};
use jiff::civil::Date;

use crate::{
    design::{TOAST_INFO, UNDO_ALL, UNDO_ONE},
    fmt::{self, Clock, NBSP},
    icons::Ic,
    model::{
        day::Today,
        draft::{ConfirmAll, Draft, Status, confirm_all},
    },
};

/// Why a draft is rejected (`RejectReason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejectReason {
    NotFood,
    NotMine,
    Duplicate,
    Other,
}

/// Everything the UI asks of the core.
#[derive(Clone, Debug, PartialEq)]
pub enum Intent {
    /// S01 «Войти»: the server's login page in the system browser (OIDC; a development server lets in at once).
    SignIn,
    SignOut,
    /// «Свой сервер», the invite entry and «Сменить сервер» (ADR-0002): `screens::entry::server`.
    Server(crate::screens::entry::server::ServerIntent),
    /// S02 «Проверить ещё раз»: `GetMe`.
    CheckAccess,
    ConfirmDraft {
        id: i64,
        version: i32,
        answer: Option<usize>,
    },
    /// «Подтвердить все»: (id, version, answer).
    ConfirmDrafts {
        items: Vec<(i64, i32, Option<usize>)>,
    },
    RejectDraft {
        id: i64,
        reason: RejectReason,
        delete_receipt: bool,
    },
    AnswerQuestion {
        id: i64,
        version: i32,
        option: usize,
    },
    ApplyRefinement {
        id: i64,
        version: i32,
        index: usize,
    },
    RetryDraft {
        id: i64,
    },
    /// A collecting group: submit it now.
    SubmitGroup {
        id: i64,
    },
    /// The upload queue: try again.
    RetryUploads,
    AddWater {
        ml: i32,
    },
    UndoWater {
        ml: i32,
    },
    /// Pull to refresh of a screen.
    Refresh,
    // ------------------------------------------------ the account: S02–S12, S32–S36 (`screens::settings::account`)
    Account(crate::screens::settings::account::AccountIntent),
    // ------------------------------------------------ capture: S19 «Что добавим?», S20 «Наговорить»
    /// «Сфотографировать»: the system camera, then `UploadPhoto` + `SubmitPhotoGroup` (origin CAMERA).
    CapturePhoto,
    /// «Из галереи»: the system photo picker, then `SubmitPhotoGroup` (origin GALLERY).
    PickPhotos,
    /// «Чек из магазина»: the camera with the receipt hint, or a PDF (`AddReceipt`).
    CaptureReceipt,
    /// The text sheet: `SubmitText`; no `eaten_at` = now (the AI may still read a time from the text).
    SubmitText {
        text: String,
        eaten_at: Option<(Date, Clock)>,
    },
    /// «Повторить: как вчера утром»: `SubmitText` with that meal's description and items (a READY draft).
    RepeatMeal {
        meal_id: i64,
    },
    /// The recorder starts (S20 and the mic of the composers).
    StartVoice {
        purpose: VoiceFor,
    },
    /// The recorder stops capturing and keeps what it has: the person taps the transcript to correct it, or a
    /// limit is reached (15 min, the server's; 2 min without a sound). A `StopVoice` follows: sent (the kept
    /// audio, or the corrected text) or thrown away; «Заново» throws it away and starts a new recording.
    PauseVoice {
        purpose: VoiceFor,
    },
    /// The recorder stops. `send`: the recording goes out (`SubmitVoice`, or `Transcribe` and then the correction
    /// the purpose names); otherwise it is thrown away. `text`: the transcript as the person edited it, sent as
    /// text instead of the audio.
    StopVoice {
        purpose: VoiceFor,
        send: bool,
        text: Option<String>,
    },
    // ------------------------------------------------ a draft: S16
    AmendDraft {
        id: i64,
        version: i32,
        text: String,
    },
    SetDraftSplit {
        id: i64,
        version: i32,
        days: u32,
    },
    /// «Изменить время»: the core keeps it and sends it as `ConfirmDraft.eaten_at`.
    SetDraftTime {
        id: i64,
        version: i32,
        day: Date,
        at: Clock,
    },
    // ------------------------------------------------ a meal: S21, S22
    /// `GetMeal` (a meal opened before its data arrived).
    LoadMeal {
        id: i64,
    },
    /// `UpdateMeal(items)`: the name and grams of every item; the server recomputes the totals from them.
    UpdateMealItems {
        id: i64,
        items: Vec<(String, f64)>,
    },
    /// `UpdateMeal(eaten_at)`.
    UpdateMealTime {
        id: i64,
        day: Date,
        at: Clock,
    },
    /// The composer of S21: `EditMealWithText` → an EDIT draft.
    EditMealWithText {
        id: i64,
        text: String,
    },
    /// «Разбить на дни» of a saved meal: `EditMealWithText` and `SetDraftSplit` on that EDIT draft.
    SplitMeal {
        id: i64,
        days: u32,
    },
    /// Sent when the undo window of «Удалить приём» ends.
    DeleteMeal {
        id: i64,
    },
    // ------------------------------------------------ receipts: S29, S30
    /// `ListReceipts(days 30)`.
    LoadReceipts,
    /// `GetReceipt`.
    LoadReceipt {
        id: i64,
    },
    /// «Добавить PDF или список покупок»: the document picker, then `AddReceipt`.
    AddReceipt,
    /// «Что не так? …»: `FixReceiptsByText` over these receipts.
    FixReceiptsByText {
        ids: Vec<i64>,
        text: String,
    },
    /// `EditReceiptItem`: a new name (None = unchanged), «не еда», the figures per 100 g.
    EditReceiptItem {
        id: i64,
        line: i32,
        name: Option<String>,
        not_food: bool,
        per_100g: Option<Per100>,
    },
    DeleteReceipt {
        id: i64,
    },
    // ------------------------------------------------ the day's numbers: S17/S18, S23–S28, S31
    /// S17 pulled down: `GetDay` + `ListDrafts`, answered with `TodayStore::set_day` (which ends the spinner).
    LoadToday,
    /// S17: the news banner closed; `ListAnnouncements(after_id = id)` remembers the one the person read.
    DismissAnnouncement {
        id: i64,
    },
    /// S18 «Разложить на 3 дня» / «Добавить на 3 дня»: `ApplyCarry(spread_days)`.
    ApplyCarry {
        days: u32,
    },
    /// S18 «Не переносить» / «Не надо»: nothing is carried; the card stays hidden for that day.
    SkipCarry {
        date: Date,
    },
    /// S23: `ListDays(from, to)` of the month or week on screen.
    LoadDays {
        from: Date,
        to: Date,
    },
    /// S24: `GetDay(date)`.
    LoadDay {
        date: Date,
    },
    /// S25: `GetReport(period)` and the weigh-ins of its range.
    LoadReport {
        period: crate::screens::charts::model::Period,
    },
    /// S27 / S28 opened (or a new day): `GetBank` + `PreviewSpread`, `ListActivityKinds` and the profile's
    /// weight, answered with `BankStore::set_bank` and `BankStore::set_kinds`.
    LoadBank,
    /// S27 «Разложить на 5 дней · −106 в день»: `SpreadBank(days)`.
    SpreadBank {
        days: u32,
    },
    /// S28 «Записать»: `LogActivity(kind, amount, done_at)`; km and floors 0 = by minutes. `ended`: the local day
    /// and time the workout ended (the wiring reads it in the device zone), None = now.
    LogActivity {
        kind: String,
        minutes: u32,
        km: f64,
        floors: u32,
        ended: Option<(Date, Clock)>,
    },
    /// S27 «Не засчитывать», or «Отменить» on a Health credit's toast: `DeleteActivity`; a health store's
    /// workout also joins the local exclusion list, so the next import does not bring it back.
    DeleteActivity {
        id: i64,
        external_id: Option<String>,
    },
    /// S31 opened, or the day's water moved outside the app (a meal's soup, Health): `GetWater`, answered with
    /// `WaterStore::set_entries`.
    LoadWater,
    /// S31 «Убрать последний»: `UndoLastWater`.
    UndoLastWater,
    /// S26 «…» → «Записать вес»: `AddWeight(kg, update_profile)`.
    AddWeight {
        kg: f64,
        update_profile: bool,
    },
}

impl Intent {
    /// The intent's name for logs: no keys, texts or numbers of the person («LinkTelegram», not its code).
    pub fn name(&self) -> &'static str {
        use crate::screens::{
            entry::server::ServerIntent as Srv, settings::account::AccountIntent as A,
        };
        match self {
            Intent::SignIn => "SignIn",
            Intent::SignOut => "SignOut",
            Intent::Server(s) => match s {
                Srv::Probe { .. } => "Server::Probe",
                Srv::Connect { .. } => "Server::Connect",
                Srv::Redeem { .. } => "Server::Redeem",
                Srv::SignOutAndChange => "Server::SignOutAndChange",
            },
            Intent::CheckAccess => "CheckAccess",
            Intent::ConfirmDraft { .. } => "ConfirmDraft",
            Intent::ConfirmDrafts { .. } => "ConfirmDrafts",
            Intent::RejectDraft { .. } => "RejectDraft",
            Intent::AnswerQuestion { .. } => "AnswerQuestion",
            Intent::ApplyRefinement { .. } => "ApplyRefinement",
            Intent::RetryDraft { .. } => "RetryDraft",
            Intent::SubmitGroup { .. } => "SubmitGroup",
            Intent::RetryUploads => "RetryUploads",
            Intent::AddWater { .. } => "AddWater",
            Intent::UndoWater { .. } => "UndoWater",
            Intent::Refresh => "Refresh",
            Intent::Account(a) => match a {
                A::SetConsent { .. } => "Account::SetConsent",
                A::StepDone { .. } => "Account::StepDone",
                A::LinkTelegram { .. } => "Account::LinkTelegram",
                A::RequestPhotos => "Account::RequestPhotos",
                A::ManageLimitedPhotos => "Account::ManageLimitedPhotos",
                A::OpenSystemSettings => "Account::OpenSystemSettings",
                A::SetAutoImport { .. } => "Account::SetAutoImport",
                A::RequestHealth { .. } => "Account::RequestHealth",
                A::SetHealth { .. } => "Account::SetHealth",
                A::InstallHealthConnect => "Account::InstallHealthConnect",
                A::RequestNotifications { .. } => "Account::RequestNotifications",
                A::SaveReminders { .. } => "Account::SaveReminders",
                A::PreviewTargets { .. } => "Account::PreviewTargets",
                A::SaveProfile { .. } => "Account::SaveProfile",
                A::SetTimezone { .. } => "Account::SetTimezone",
                A::SetAutoConfirm { .. } => "Account::SetAutoConfirm",
                A::SaveTheme { .. } => "Account::SaveTheme",
                A::DeleteAccount => "Account::DeleteAccount",
                A::OpenUrl { .. } => "Account::OpenUrl",
                A::LoadAdmin => "Account::LoadAdmin",
                A::SetAccess { .. } => "Account::SetAccess",
                A::Publish { .. } => "Account::Publish",
                A::LoadSummary => "Account::LoadSummary",
                A::LoadInvites => "Account::LoadInvites",
                A::CreateInvite { .. } => "Account::CreateInvite",
                A::RevokeInvite { .. } => "Account::RevokeInvite",
                A::ShareInvite { .. } => "Account::ShareInvite",
            },
            Intent::CapturePhoto => "CapturePhoto",
            Intent::PickPhotos => "PickPhotos",
            Intent::CaptureReceipt => "CaptureReceipt",
            Intent::SubmitText { .. } => "SubmitText",
            Intent::RepeatMeal { .. } => "RepeatMeal",
            Intent::StartVoice { .. } => "StartVoice",
            Intent::PauseVoice { .. } => "PauseVoice",
            Intent::StopVoice { .. } => "StopVoice",
            Intent::AmendDraft { .. } => "AmendDraft",
            Intent::SetDraftSplit { .. } => "SetDraftSplit",
            Intent::SetDraftTime { .. } => "SetDraftTime",
            Intent::LoadMeal { .. } => "LoadMeal",
            Intent::UpdateMealItems { .. } => "UpdateMealItems",
            Intent::UpdateMealTime { .. } => "UpdateMealTime",
            Intent::EditMealWithText { .. } => "EditMealWithText",
            Intent::SplitMeal { .. } => "SplitMeal",
            Intent::DeleteMeal { .. } => "DeleteMeal",
            Intent::LoadReceipts => "LoadReceipts",
            Intent::LoadReceipt { .. } => "LoadReceipt",
            Intent::AddReceipt => "AddReceipt",
            Intent::FixReceiptsByText { .. } => "FixReceiptsByText",
            Intent::EditReceiptItem { .. } => "EditReceiptItem",
            Intent::DeleteReceipt { .. } => "DeleteReceipt",
            Intent::LoadToday => "LoadToday",
            Intent::DismissAnnouncement { .. } => "DismissAnnouncement",
            Intent::ApplyCarry { .. } => "ApplyCarry",
            Intent::SkipCarry { .. } => "SkipCarry",
            Intent::LoadDays { .. } => "LoadDays",
            Intent::LoadDay { .. } => "LoadDay",
            Intent::LoadReport { .. } => "LoadReport",
            Intent::LoadBank => "LoadBank",
            Intent::SpreadBank { .. } => "SpreadBank",
            Intent::LogActivity { .. } => "LogActivity",
            Intent::DeleteActivity { .. } => "DeleteActivity",
            Intent::LoadWater => "LoadWater",
            Intent::UndoLastWater => "UndoLastWater",
            Intent::AddWeight { .. } => "AddWeight",
        }
    }
}

/// A read that did not come back (S21, S23–S27, S34): what the screen shows instead of its skeleton, with
/// «Повторить». Nothing is asked again by itself until then (or until the app is back online).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadError {
    /// Russian, presentable (the server's words, or ours for no network).
    pub message: String,
    /// No network (the `subtle` banner of §9.19) rather than a server error (`bad_tint`).
    pub offline: bool,
}

/// Where a recording goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceFor {
    /// S20: a new draft (`SubmitVoice`).
    NewDraft,
    /// S16's composer: `Transcribe`, then `AmendDraft` with the transcript.
    Amend { id: i64 },
    /// S21's composer: `Transcribe`, then `EditMealWithText`.
    EditMeal { id: i64 },
    /// The composer of S29 (all receipts) or S30 (one): `Transcribe`, then `FixReceiptsByText`.
    FixReceipts { id: Option<i64> },
}

/// Figures per 100 g of a receipt line (kcal in (0, 900], protein + fat + carbs ≤ 105).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Per100 {
    pub kcal: f64,
    pub protein: f64,
    pub fat: f64,
    pub carbs: f64,
}

/// The core behind the UI.
pub trait Backend: 'static {
    fn send(&self, intent: Intent, cx: &mut App);
}

// ---------------------------------------------------------------- toasts

/// A toast's action.
#[derive(Clone)]
pub struct ToastAction {
    pub label: SharedString,
    pub run: crate::components::Action,
}

#[derive(Clone)]
pub struct Toast {
    pub id: u64,
    pub icon: Ic,
    pub text: SharedString,
    pub action: Option<ToastAction>,
    /// None: stays until tapped (errors).
    pub duration: Option<Duration>,
    /// An undo window: shows the time left and is never replaced by an info toast.
    pub undo: bool,
}

/// What runs once a toast has left the screen.
type OnEnd = Box<dyn FnOnce(&mut App)>;

/// One toast at a time (§9.18): the newest replaces older info toasts but never an undo toast.
pub struct Toasts {
    current: Option<Toast>,
    queue: Vec<Toast>,
    next: u64,
    _timer: Option<Task<()>>,
    ends: HashMap<u64, OnEnd>,
}

impl Toasts {
    pub fn new() -> Self {
        Self {
            current: None,
            queue: vec![],
            next: 1,
            _timer: None,
            ends: HashMap::new(),
        }
    }

    /// Runs `f` once toast `id` has left the screen for whatever reason: its time ran out, it was dismissed (its
    /// action, a flush), it was replaced, or it was taken off the queue before it showed. An undo window commits
    /// its held action here, so the window is exactly the time its toast is on screen (§9.12 «sent when the toast
    /// ends»), however long the toast waited behind another undo toast. `f` runs after the current update: the
    /// store that owns the window may be the one dismissing the toast.
    pub fn on_end(&mut self, id: u64, f: impl FnOnce(&mut App) + 'static) {
        self.ends.insert(id, Box::new(f));
    }

    fn ended(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(f) = self.ends.remove(&id) {
            cx.defer(f);
        }
    }

    pub fn current(&self) -> Option<&Toast> {
        self.current.as_ref()
    }

    /// An id for a toast whose action must name it (an undo that also hides its toast).
    pub fn reserve(&mut self) -> u64 {
        let id = self.next;
        self.next += 1;
        id
    }

    /// Shows a toast; returns its id.
    pub fn show(
        &mut self,
        icon: Ic,
        text: impl Into<SharedString>,
        action: Option<ToastAction>,
        duration: Option<Duration>,
        undo: bool,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.reserve();
        self.show_as(id, icon, text, action, duration, undo, cx);
        id
    }

    /// Shows a toast under an id from [`Toasts::reserve`].
    #[allow(clippy::too_many_arguments)]
    pub fn show_as(
        &mut self,
        id: u64,
        icon: Ic,
        text: impl Into<SharedString>,
        action: Option<ToastAction>,
        duration: Option<Duration>,
        undo: bool,
        cx: &mut Context<Self>,
    ) {
        let t = Toast {
            id,
            icon,
            text: text.into(),
            action,
            duration,
            undo,
        };
        match &self.current {
            Some(c) if c.undo => self.queue.push(t),
            _ => self.start(t, cx),
        }
        cx.notify();
    }

    pub fn info(
        &mut self,
        icon: Ic,
        text: impl Into<SharedString>,
        action: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) -> u64 {
        self.show(icon, text, action, Some(TOAST_INFO), false, cx)
    }

    fn start(&mut self, t: Toast, cx: &mut Context<Self>) {
        let (id, dur) = (t.id, t.duration);
        if let Some(old) = self.current.replace(t)
            && old.id != id
        {
            self.ended(old.id, cx);
        }
        self._timer = dur.map(|d| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(d).await;
                let _ = this.update(cx, |t, cx| t.dismiss(id, cx));
            })
        });
    }

    /// Hides toast `id` (its window ended or the person acted) and shows the next one.
    pub fn dismiss(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.current.as_ref().is_some_and(|c| c.id == id) {
            self.current = None;
            self._timer = None;
            self.ended(id, cx);
            if !self.queue.is_empty() {
                let next = self.queue.remove(0);
                self.start(next, cx);
            }
            cx.notify();
        } else if let Some(i) = self.queue.iter().position(|t| t.id == id) {
            self.queue.remove(i);
            self.ended(id, cx);
        }
    }
}

impl Default for Toasts {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------- session

/// The route guard's state (DESIGN.md §2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    /// The stored session is being checked: the splash.
    Restoring,
    SignedOut,
    /// `Me.access = PENDING`.
    Pending,
    /// `ACCESS_BLOCKED`.
    Blocked,
    /// No AI consent yet.
    Consent,
    Ready,
}

pub struct Session {
    pub gate: Gate,
    /// The system browser is open.
    pub busy: bool,
    /// «Нет связи с сервером входа. Проверь интернет или VPN.»
    pub error: Option<String>,
    /// «Саша».
    pub name: String,
    /// «sasha@… · Google».
    pub account: String,
    /// The server the app talks to (S01's row, S03's provider and operator, S32's row, S35's invites).
    pub server: crate::screens::entry::server::ServerView,
    backend: Rc<dyn Backend>,
}

impl Session {
    pub fn new(gate: Gate, name: &str, account: &str, backend: Rc<dyn Backend>) -> Self {
        Self {
            gate,
            busy: false,
            error: None,
            name: name.into(),
            account: account.into(),
            server: Default::default(),
            backend,
        }
    }

    /// The server changed (a probe, a switch, a session restored against it).
    pub fn set_server(
        &mut self,
        server: crate::screens::entry::server::ServerView,
        cx: &mut Context<Self>,
    ) {
        if self.server != server {
            self.server = server;
            cx.notify();
        }
    }

    /// The avatar's letter.
    pub fn letter(&self) -> String {
        self.name
            .chars()
            .next()
            .map(|c| c.to_uppercase().collect())
            .unwrap_or_else(|| "?".into())
    }

    pub fn sign_in(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        self.backend.send(Intent::SignIn, cx);
    }

    /// The result of the browser step: the next gate, or the error the login screen shows.
    pub fn finish_sign_in(&mut self, result: Result<Gate, String>, cx: &mut Context<Self>) {
        self.busy = false;
        match result {
            Ok(g) => self.gate = g,
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    pub fn set_gate(&mut self, gate: Gate, cx: &mut Context<Self>) {
        if self.gate != gate {
            self.gate = gate;
            cx.notify();
        }
    }
}

// ---------------------------------------------------------------- inbox

/// A banner at the top of the inbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InboxBanner {
    /// No AI consent: «ИИ не видит фото · Согласиться».
    NoConsent,
    /// Photo access limited or denied.
    PhotoAccess,
    /// Offline: the cached list since `Clock`.
    Offline(Clock),
    /// «Сервер не ответил. Показываю сохранённое.»
    ServerError,
}

struct Held {
    key: u64,
    ids: Vec<i64>,
    intent: Intent,
    /// The undo toast: the window is the time it is on screen.
    toast: u64,
}

/// How long the inbox's pull to refresh waits for the list before it gives up the spinner.
const INBOX_REFRESH_TIMEOUT: Duration = Duration::from_secs(15);

pub struct InboxStore {
    pub today: Date,
    pub drafts: Vec<Draft>,
    /// The last library scan: (new photos seen, of them food) for «из 11 новых снимков еда на 6».
    pub scan: Option<(u32, u32)>,
    /// `open_count` from the server.
    pub open_count: u32,
    /// «галерею проверил в 21:38».
    pub checked_at: Option<Clock>,
    pub banners: Vec<InboxBanner>,
    pub loading: bool,
    /// S13 was pulled down and waits for the list (`ListDrafts`): the spinner on top.
    pub refreshing: bool,
    held: Vec<Held>,
    next_key: u64,
    /// STALE drafts the person has looked at: they go with «Подтвердить все» again («yes, after a look»).
    stale_seen: HashSet<i64>,
    refresh_timeout: Option<Task<()>>,
    backend: Rc<dyn Backend>,
    toasts: Entity<Toasts>,
}

impl InboxStore {
    pub fn new(today: Date, backend: Rc<dyn Backend>, toasts: Entity<Toasts>) -> Self {
        Self {
            today,
            drafts: vec![],
            scan: None,
            open_count: 0,
            checked_at: None,
            banners: vec![],
            loading: false,
            refreshing: false,
            held: vec![],
            next_key: 1,
            stale_seen: HashSet::new(),
            refresh_timeout: None,
            backend,
            toasts,
        }
    }

    /// The drafts on screen: everything not held in an undo window.
    pub fn visible(&self) -> Vec<Draft> {
        self.drafts
            .iter()
            .filter(|d| !self.is_held(d.id))
            .cloned()
            .collect()
    }

    /// Draft `id` waits in an undo window (confirmed, saved or rejected, not sent yet).
    pub fn is_held(&self, id: i64) -> bool {
        self.held.iter().any(|h| h.ids.contains(&id))
    }

    /// What goes out for draft `id` when its undo toast ends: a `ConfirmDraft(s)` or a `RejectDraft`.
    pub fn held_intent(&self, id: i64) -> Option<&Intent> {
        self.held
            .iter()
            .find(|h| h.ids.contains(&id))
            .map(|h| &h.intent)
    }

    /// The badge and header count, minus what is held.
    pub fn open_now(&self) -> u32 {
        let held_open = self
            .drafts
            .iter()
            .filter(|d| d.open() && self.is_held(d.id))
            .count() as u32;
        self.open_count.saturating_sub(held_open)
    }

    /// The list from the core (`WatchDrafts`, `ListDrafts`); it also ends a pull to refresh.
    pub fn set_drafts(&mut self, drafts: Vec<Draft>, open_count: u32, cx: &mut Context<Self>) {
        self.stale_seen.retain(|id| {
            drafts
                .iter()
                .any(|d| d.id == *id && d.stale_before.is_some())
        });
        self.drafts = drafts;
        self.open_count = open_count;
        self.loading = false;
        self.refreshing = false;
        self.refresh_timeout = None;
        cx.notify();
    }

    /// S13's pull to refresh: `ListDrafts` (`Intent::Refresh`); the spinner stays until the list arrives
    /// ([`InboxStore::set_drafts`]), 15 s at most.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            return;
        }
        self.refreshing = true;
        self.refresh_timeout = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(INBOX_REFRESH_TIMEOUT).await;
            let _ = this.update(cx, |s, cx| {
                s.refreshing = false;
                cx.notify();
            });
        }));
        cx.notify();
        self.backend.send(Intent::Refresh, cx);
    }

    /// The person looked at STALE draft `id` (S16, or its card on screen for a moment): its new version goes with
    /// «Подтвердить все» again. The card keeps «Черновик обновился — проверь» until it is confirmed.
    pub fn seen(&mut self, id: i64, cx: &mut Context<Self>) {
        let stale = self
            .drafts
            .iter()
            .any(|d| d.id == id && d.stale_before.is_some());
        if stale && self.stale_seen.insert(id) {
            cx.notify();
        }
    }

    /// The person has looked at STALE draft `id`.
    pub fn stale_seen(&self, id: i64) -> bool {
        self.stale_seen.contains(&id)
    }

    /// What the dock's «Подтвердить все» takes now: the visible drafts of §9.12, a STALE one once looked at.
    pub fn confirmable_all(&self) -> Option<ConfirmAll> {
        let looked: Vec<Draft> = self
            .visible()
            .into_iter()
            .map(|mut d| {
                if self.stale_seen.contains(&d.id) {
                    d.stale_before = None;
                }
                d
            })
            .collect();
        confirm_all(&looked)
    }

    /// Holds `intent` for the drafts `ids` while its undo toast (`text`, `window` long) is on screen; the toast's
    /// `action` («Отменить», «Вернуть») puts them back. The intent goes out when the toast ends.
    #[allow(clippy::too_many_arguments)]
    fn hold(
        &mut self,
        ids: Vec<i64>,
        intent: Intent,
        ic: Ic,
        text: String,
        action: &str,
        window: Duration,
        cx: &mut Context<Self>,
    ) -> u64 {
        let key = self.next_key;
        self.next_key += 1;
        let toast = self.toasts.update(cx, |t, _| t.reserve());
        self.held.push(Held {
            key,
            ids,
            intent,
            toast,
        });
        cx.notify();
        let this = cx.entity().downgrade();
        let undo = this.clone();
        let act = ToastAction {
            label: action.to_string().into(),
            run: Rc::new(move |_, cx| {
                let _ = undo.update(cx, |s, cx| s.undo(key, cx));
            }),
        };
        self.toasts.update(cx, |t, cx| {
            t.on_end(toast, move |cx| {
                let _ = this.update(cx, |s, cx| s.commit(key, cx));
            });
            t.show_as(toast, ic, text, Some(act), Some(window), true, cx)
        });
        key
    }

    /// Sends held action `key`: its toast ended, or [`InboxStore::flush`].
    fn commit(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(i) = self.held.iter().position(|h| h.key == key) else {
            return;
        };
        let h = self.held.remove(i);
        // The sent drafts stop counting at once (the server's next `open_count` agrees).
        let sent_open = self
            .drafts
            .iter()
            .filter(|d| d.open() && h.ids.contains(&d.id))
            .count() as u32;
        self.open_count = self.open_count.saturating_sub(sent_open);
        self.drafts.retain(|d| !h.ids.contains(&d.id));
        self.backend.send(h.intent, cx);
        cx.notify();
        // Sent before its toast ended (a flush): its «Отменить» has nothing left to undo.
        self.toasts.update(cx, |t, cx| t.dismiss(h.toast, cx));
    }

    /// «Отменить» / «Вернуть»: the cards come back, nothing was sent; the toast goes.
    pub fn undo(&mut self, key: u64, cx: &mut Context<Self>) {
        if let Some(i) = self.held.iter().position(|h| h.key == key) {
            let h = self.held.remove(i);
            cx.notify();
            self.toasts.update(cx, |t, cx| t.dismiss(h.toast, cx));
        }
    }

    /// Sends every held action now and takes their toasts away: the app goes to the background or the person
    /// navigates away.
    pub fn flush(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<u64> = self.held.iter().map(|h| h.key).collect();
        for k in keys {
            self.commit(k, cx);
        }
    }

    /// «Подтвердить» on a card.
    pub fn confirm(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(d) = self
            .drafts
            .iter()
            .find(|d| d.id == id && d.confirmable())
            .cloned()
        else {
            return;
        };
        if self.is_held(id) {
            return;
        }
        let pr = d
            .proposal
            .as_ref()
            .expect("confirmable drafts have a proposal");
        let answer = d.question.as_ref().and_then(|q| q.selected());
        let text = format!("Записал {} · {}", d.meal_word(), fmt::kcal(pr.kcal as f64));
        self.hold(
            vec![id],
            Intent::ConfirmDraft {
                id,
                version: d.version,
                answer,
            },
            Ic::Check,
            text,
            "Отменить",
            UNDO_ONE,
            cx,
        );
    }

    /// «Сохранить правку» of an EDIT draft (a correction of a saved meal, §9.12): the same undo window as a
    /// confirm; `ConfirmDraft` applies the edit to the meal when the toast ends.
    pub fn save_edit(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(d) = self
            .drafts
            .iter()
            .find(|d| d.id == id && matches!(d.status, Status::Edit { .. }))
            .cloned()
        else {
            return;
        };
        let Some(pr) = d.proposal.as_ref() else {
            return;
        };
        if self.is_held(id) {
            return;
        }
        let text = format!("Поправил {} · {}", d.meal_word(), fmt::kcal(pr.kcal as f64));
        self.hold(
            vec![id],
            Intent::ConfirmDraft {
                id,
                version: d.version,
                answer: None,
            },
            Ic::Check,
            text,
            "Отменить",
            UNDO_ONE,
            cx,
        );
    }

    /// The dock's «Подтвердить все».
    pub fn confirm_all(&mut self, cx: &mut Context<Self>) {
        let Some(all) = self.confirmable_all() else {
            return;
        };
        let ids: Vec<i64> = all.items.iter().map(|i| i.0).collect();
        let n = ids.len() as i64;
        let text = format!(
            "Записал {} · {}",
            fmt::count(n, fmt::words::MEALS),
            fmt::kcal(all.kcal as f64)
        );
        self.hold(
            ids,
            Intent::ConfirmDrafts { items: all.items },
            Ic::Check,
            text,
            "Отменить",
            UNDO_ALL,
            cx,
        );
    }

    /// Confirms exactly these drafts with the window of «Подтвердить все» (the «Повторить» of a partial failure);
    /// one draft goes as a single confirm.
    pub fn confirm_ids(&mut self, ids: &[i64], cx: &mut Context<Self>) {
        let picked: Vec<Draft> = self
            .visible()
            .into_iter()
            .filter(|d| ids.contains(&d.id) && d.confirmable())
            .collect();
        match picked.as_slice() {
            [] => {}
            [one] => self.confirm(one.id, cx),
            _ => {
                let items: Vec<(i64, i32, Option<usize>)> = picked
                    .iter()
                    .map(|d| {
                        (
                            d.id,
                            d.version,
                            d.question.as_ref().and_then(|q| q.selected()),
                        )
                    })
                    .collect();
                let kcal: i64 = picked
                    .iter()
                    .filter_map(|d| d.proposal.as_ref())
                    .map(|p| p.kcal)
                    .sum();
                let n = picked.len() as i64;
                let text = format!(
                    "Записал {} · {}",
                    fmt::count(n, fmt::words::MEALS),
                    fmt::kcal(kcal as f64)
                );
                self.hold(
                    picked.iter().map(|d| d.id).collect(),
                    Intent::ConfirmDrafts { items },
                    Ic::Check,
                    text,
                    "Отменить",
                    UNDO_ALL,
                    cx,
                );
            }
        }
    }

    /// The answer to a `ConfirmDrafts` that partly failed (§9.12): `written` went in; each failed draft comes back
    /// (in its current version) with the server's Russian `ConfirmDraftResult.error` under it, and the toast
    /// «Записал 2 · 1 не вышло — Повторить» (an error toast: it stays until tapped) sends them again.
    pub fn confirm_failed(
        &mut self,
        written: usize,
        failed: Vec<(Draft, String)>,
        cx: &mut Context<Self>,
    ) {
        if failed.is_empty() {
            return;
        }
        let ids: Vec<i64> = failed.iter().map(|(d, _)| d.id).collect();
        let n = failed.len() as i64;
        for (mut d, err) in failed {
            d.confirm_error = Some(err);
            if d.open() && !self.drafts.iter().any(|x| x.id == d.id) {
                self.open_count += 1;
            }
            self.drafts.retain(|x| x.id != d.id);
            self.drafts.push(d);
        }
        cx.notify();
        let toast_id = self.toasts.update(cx, |t, _| t.reserve());
        let this = cx.entity().downgrade();
        let toasts = self.toasts.downgrade();
        let act = ToastAction {
            label: "Повторить".into(),
            run: Rc::new(move |_, cx| {
                let _ = toasts.update(cx, |t, cx| t.dismiss(toast_id, cx));
                let _ = this.update(cx, |s, cx| s.confirm_ids(&ids, cx));
            }),
        };
        let text = format!(
            "Записал {} · {} не вышло",
            fmt::int(written as i64),
            fmt::int(n)
        );
        self.toasts.update(cx, |t, cx| {
            t.show_as(
                toast_id,
                Ic::TriangleAlert,
                text,
                Some(act),
                None,
                false,
                cx,
            )
        });
    }

    /// `REASON_STALE_VERSION` on a confirm: the draft changed under the person's eyes. It comes back in its new
    /// version with «Черновик обновился — проверь» and the old total struck (`before_kcal`); its own
    /// «Подтвердить» confirms the new version.
    pub fn mark_stale(&mut self, mut fresh: Draft, before_kcal: i64, cx: &mut Context<Self>) {
        fresh.stale_before = Some(before_kcal);
        fresh.confirm_error = None;
        // Changed again: it needs a new look before «Подтвердить все» takes it.
        self.stale_seen.remove(&fresh.id);
        if !self.drafts.iter().any(|x| x.id == fresh.id) && fresh.open() {
            self.open_count += 1;
        }
        self.drafts.retain(|x| x.id != fresh.id);
        self.drafts.push(fresh);
        cx.notify();
    }

    /// «Не еда» (and the other reasons of the «…» menu).
    pub fn reject(&mut self, id: i64, reason: RejectReason, cx: &mut Context<Self>) {
        let Some(photos) = self
            .drafts
            .iter()
            .find(|d| d.id == id)
            .map(|d| d.photo_count)
        else {
            return;
        };
        if self.is_held(id) {
            return;
        }
        let text = match reason {
            // A meal in words or a recording has no photo to keep off the server.
            RejectReason::NotFood if photos == 0 => "Не еда — убрал",
            RejectReason::NotFood => "Не еда — убрал. Это фото больше не загружу",
            RejectReason::NotMine => "Не моё — убрал",
            RejectReason::Duplicate => "Уже записано — убрал",
            RejectReason::Other => "Убрал черновик",
        };
        self.hold(
            vec![id],
            Intent::RejectDraft {
                id,
                reason,
                delete_receipt: false,
            },
            Ic::Ban,
            text.into(),
            "Вернуть",
            UNDO_ONE,
            cx,
        );
    }

    /// A receipt card: «Понятно» hides it, «Удалить» deletes the receipt too.
    pub fn dismiss_receipt(&mut self, id: i64, delete: bool, cx: &mut Context<Self>) {
        if self.is_held(id) {
            return;
        }
        let text = if delete {
            "Чек удалён"
        } else {
            "Убрал из «Нашлось»"
        };
        self.hold(
            vec![id],
            Intent::RejectDraft {
                id,
                reason: RejectReason::Other,
                delete_receipt: delete,
            },
            if delete { Ic::Trash } else { Ic::Check },
            text.into(),
            "Вернуть",
            UNDO_ONE,
            cx,
        );
    }

    /// An answer chip: the AI re-runs with the answer (the card goes to PROCESSING).
    pub fn answer(&mut self, id: i64, option: usize, cx: &mut Context<Self>) {
        let Some(d) = self.drafts.iter_mut().find(|d| d.id == id) else {
            return;
        };
        let version = d.version;
        if let Some(q) = d.question.as_mut() {
            q.chosen = Some(option);
        }
        d.status = Status::Processing {
            status_line: "Пересчитываю…".into(),
            eta_s: 20,
        };
        cx.notify();
        self.backend.send(
            Intent::AnswerQuestion {
                id,
                version,
                option,
            },
            cx,
        );
    }

    pub fn refine(&mut self, id: i64, index: usize, cx: &mut Context<Self>) {
        let Some(d) = self.drafts.iter_mut().find(|d| d.id == id) else {
            return;
        };
        let version = d.version;
        d.status = Status::Processing {
            status_line: "Пересчитываю…".into(),
            eta_s: 20,
        };
        cx.notify();
        self.backend
            .send(Intent::ApplyRefinement { id, version, index }, cx);
    }

    pub fn send(&mut self, intent: Intent, cx: &mut Context<Self>) {
        self.backend.send(intent, cx);
    }
}

// ---------------------------------------------------------------- today

/// Water the person added or took back in the app (S17's card, S19, S31, the toast's «Убрать»), emitted before
/// the total changes: «Вода» keeps its list of the day in step with these without asking the server, and asks
/// (`LoadWater`) when the total moves for any other reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaterChange {
    Added(i64),
    Removed(i64),
}

/// How long S17's pull to refresh waits for `GetDay` before it gives up the spinner.
const REFRESH_TIMEOUT: Duration = Duration::from_secs(15);

pub struct TodayStore {
    pub day: Today,
    /// S17 was pulled down and waits for `GetDay` (the spinner on top).
    pub refreshing: bool,
    held: Vec<(i64, Task<()>)>,
    refresh_timeout: Option<Task<()>>,
    backend: Rc<dyn Backend>,
    toasts: Entity<Toasts>,
}

impl gpui::EventEmitter<WaterChange> for TodayStore {}

impl TodayStore {
    pub fn new(day: Today, backend: Rc<dyn Backend>, toasts: Entity<Toasts>) -> Self {
        Self {
            day,
            refreshing: false,
            held: vec![],
            refresh_timeout: None,
            backend,
            toasts,
        }
    }

    /// `GetDay` arrived (also the answer to a pull to refresh).
    pub fn set_day(&mut self, day: Today, cx: &mut Context<Self>) {
        self.day = day;
        self.refreshing = false;
        self.refresh_timeout = None;
        cx.notify();
    }

    /// S17's pull to refresh: `LoadToday`; the spinner stays until the day arrives (or for 15 s at most).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            return;
        }
        self.refreshing = true;
        self.refresh_timeout = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REFRESH_TIMEOUT).await;
            let _ = this.update(cx, |s, cx| {
                s.refreshing = false;
                cx.notify();
            });
        }));
        cx.notify();
        self.backend.send(Intent::LoadToday, cx);
    }

    /// The news banner closed: hidden at once, `DismissAnnouncement` with its id.
    pub fn dismiss_announcement(&mut self, cx: &mut Context<Self>) {
        if let Some(a) = self.day.announcement.take() {
            cx.notify();
            self.backend
                .send(Intent::DismissAnnouncement { id: a.id }, cx);
        }
    }

    /// The day's drafts minus those in an undo window.
    pub fn visible_drafts(&self) -> Vec<crate::model::day::DayDraft> {
        self.day
            .drafts
            .iter()
            .filter(|d| !self.held.iter().any(|h| h.0 == d.id))
            .cloned()
            .collect()
    }

    /// «✓ ≈ 290» on a draft row: the same undo window as in the inbox.
    pub fn confirm_draft(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(d) = self.day.drafts.iter().find(|d| d.id == id).cloned() else {
            return;
        };
        let version = d.version;
        let timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNDO_ONE).await;
            let _ = this.update(cx, |s, cx| {
                if let Some(i) = s.held.iter().position(|h| h.0 == id) {
                    // This runs inside the held task itself: let it finish instead of cancelling it.
                    s.held.remove(i).1.detach();
                    s.day.drafts.retain(|d| d.id != id);
                    s.backend.send(
                        Intent::ConfirmDraft {
                            id,
                            version,
                            answer: None,
                        },
                        cx,
                    );
                    cx.notify();
                }
            });
        });
        self.held.push((id, timer));
        cx.notify();
        let toast_id = self.toasts.update(cx, |t, _| t.reserve());
        let this = cx.entity().downgrade();
        let toasts = self.toasts.downgrade();
        let act = ToastAction {
            label: "Отменить".into(),
            run: Rc::new(move |_, cx| {
                let _ = this.update(cx, |s: &mut TodayStore, cx| {
                    s.held.retain(|h| h.0 != id);
                    cx.notify();
                });
                let _ = toasts.update(cx, |t, cx| t.dismiss(toast_id, cx));
            }),
        };
        let text = format!("Записал {} · {}", d.meal.word(), fmt::kcal(d.kcal as f64));
        self.toasts.update(cx, |t, cx| {
            t.show_as(
                toast_id,
                Ic::Check,
                text,
                Some(act),
                Some(UNDO_ONE),
                true,
                cx,
            )
        });
    }

    /// «+250 мл»: added at once, «Убрать» takes it back.
    pub fn add_water(&mut self, ml: i32, cx: &mut Context<Self>) {
        self.day.water.ml += ml as i64;
        cx.emit(WaterChange::Added(ml as i64));
        cx.notify();
        self.backend.send(Intent::AddWater { ml }, cx);
        let this = cx.entity().downgrade();
        let act = ToastAction {
            label: "Убрать".into(),
            run: Rc::new(move |_, cx| {
                let _ = this.update(cx, |s: &mut TodayStore, cx| {
                    let taken = (ml as i64).min(s.day.water.ml);
                    s.day.water.ml -= taken;
                    cx.emit(WaterChange::Removed(taken));
                    s.backend.send(Intent::UndoWater { ml }, cx);
                    cx.notify();
                });
            }),
        };
        self.toasts.update(cx, |t, cx| {
            t.info(
                Ic::GlassWater,
                format!("+{}{NBSP}мл", fmt::int(ml as i64)),
                Some(act),
                cx,
            );
        });
    }
}

// ---------------------------------------------------------------- the bag

/// Everything the views share, created once per window.
#[derive(Clone)]
pub struct Stores {
    pub session: Entity<Session>,
    pub inbox: Entity<InboxStore>,
    pub today: Entity<TodayStore>,
    pub toasts: Entity<Toasts>,
    /// The account: consent, profile and targets, the Telegram key, device settings, onboarding, admin (S02–S12,
    /// S32–S36).
    pub account: Entity<crate::screens::settings::account::AccountStore>,
    /// S16 corrections, the S19 add sheet, the S20 recorder.
    pub capture: Entity<crate::screens::capture::store::CaptureStore>,
    /// S21 meals and S22 grams.
    pub meals: Entity<crate::screens::meal::store::MealsStore>,
    /// S29 / S30 receipts.
    pub receipts: Entity<crate::screens::receipts::store::ReceiptsStore>,
    /// S18: yesterday's balance to carry.
    pub carry: Entity<crate::screens::today::carry::CarryStore>,
    /// S23 / S24: the calendar, the week, past days.
    pub history: Entity<crate::screens::history::store::HistoryStore>,
    /// S25 / S26: the reports per period.
    pub charts: Entity<crate::screens::charts::store::ChartsStore>,
    /// S27 / S28: the bank, its spread, the workouts.
    pub bank: Entity<crate::screens::bank::store::BankStore>,
    /// S31: today's water entries.
    pub water: Entity<crate::screens::water::store::WaterStore>,
    /// «Свой сервер» and the invite entry of S01 (ADR-0002).
    pub server: Entity<crate::screens::entry::server::ServerStore>,
}

impl Stores {
    pub fn downgrade(&self) -> WeakStores {
        WeakStores {
            session: self.session.downgrade(),
            inbox: self.inbox.downgrade(),
            today: self.today.downgrade(),
            toasts: self.toasts.downgrade(),
            account: self.account.downgrade(),
            capture: self.capture.downgrade(),
            meals: self.meals.downgrade(),
            receipts: self.receipts.downgrade(),
            carry: self.carry.downgrade(),
            history: self.history.downgrade(),
            charts: self.charts.downgrade(),
            bank: self.bank.downgrade(),
            water: self.water.downgrade(),
            server: self.server.downgrade(),
        }
    }
}

/// The same handles without keeping the stores alive (for the backend, which the stores hold).
#[derive(Clone)]
pub struct WeakStores {
    pub session: WeakEntity<Session>,
    pub inbox: WeakEntity<InboxStore>,
    pub today: WeakEntity<TodayStore>,
    pub toasts: WeakEntity<Toasts>,
    pub account: WeakEntity<crate::screens::settings::account::AccountStore>,
    pub capture: WeakEntity<crate::screens::capture::store::CaptureStore>,
    pub meals: WeakEntity<crate::screens::meal::store::MealsStore>,
    pub receipts: WeakEntity<crate::screens::receipts::store::ReceiptsStore>,
    pub carry: WeakEntity<crate::screens::today::carry::CarryStore>,
    pub history: WeakEntity<crate::screens::history::store::HistoryStore>,
    pub charts: WeakEntity<crate::screens::charts::store::ChartsStore>,
    pub bank: WeakEntity<crate::screens::bank::store::BankStore>,
    pub water: WeakEntity<crate::screens::water::store::WaterStore>,
    pub server: WeakEntity<crate::screens::entry::server::ServerStore>,
}

/// Builds the bag around `backend` with the given first state.
pub fn build(
    backend: Rc<dyn Backend>,
    gate: Gate,
    today_date: Date,
    day: Today,
    cx: &mut App,
) -> Stores {
    let toasts = cx.new(|_| Toasts::new());
    let session = cx.new(|_| Session::new(gate, "", "", backend.clone()));
    let inbox = cx.new(|_| InboxStore::new(today_date, backend.clone(), toasts.clone()));
    let today = cx.new(|_| TodayStore::new(day, backend.clone(), toasts.clone()));
    let account = cx.new(|cx| {
        crate::screens::settings::account::AccountStore::new(
            today_date,
            backend.clone(),
            toasts.clone(),
            &session,
            cx,
        )
    });
    let capture = cx.new(|_| {
        crate::screens::capture::store::CaptureStore::new(backend.clone(), toasts.clone())
    });
    let meals =
        cx.new(|_| crate::screens::meal::store::MealsStore::new(backend.clone(), toasts.clone()));
    let receipts = cx.new(|_| {
        crate::screens::receipts::store::ReceiptsStore::new(backend.clone(), toasts.clone())
    });
    let bank = cx.new(|_| {
        crate::screens::bank::store::BankStore::new(
            today_date,
            backend.clone(),
            toasts.clone(),
            today.clone(),
        )
    });
    let carry = cx.new(|_| {
        crate::screens::today::carry::CarryStore::new(
            backend.clone(),
            toasts.clone(),
            today.clone(),
            bank.clone(),
        )
    });
    let history =
        cx.new(|_| crate::screens::history::store::HistoryStore::new(today_date, backend.clone()));
    let charts = cx
        .new(|_| crate::screens::charts::store::ChartsStore::new(backend.clone(), toasts.clone()));
    let water = cx.new(|cx| {
        crate::screens::water::store::WaterStore::new(
            backend.clone(),
            toasts.clone(),
            today.clone(),
            cx,
        )
    });
    let server = cx
        .new(|_| crate::screens::entry::server::ServerStore::new(backend.clone(), toasts.clone()));
    Stores {
        session,
        inbox,
        today,
        toasts,
        account,
        capture,
        meals,
        receipts,
        carry,
        history,
        charts,
        bank,
        water,
        server,
    }
}
